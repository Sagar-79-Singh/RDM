use anyhow::{Context, Result, bail};
use rdm_engine::{Checksum, DownloadSpec, Engine, Status, data_dir};
use rdm_runner::{CommandRunner, CommandStatus, OutputStream, RunOptions};
use serde_json::Value;
use std::{path::PathBuf, time::Duration};

pub const HELP: &str = "RDM — Rusty Download Manager\n\nUsage:\n  rdm                         Open the native Windows app\n  rdm --background            Start hidden in the tray\n  rdm get <url> [options]     Download and wait\n  rdm run [--admin] <command> Run a command and stream output\n  rdm --help                  Show this help\n  rdm --version               Show version\n\nGet options: --output <path>, --connections <1-64>, --limit <bytes/s>,\n             --header <Name: value>, --checksum <sha256:hex|md5:hex>\nRun options: --admin, --no-winget-accelerator, --accelerate-urls\n";

pub fn parse_get(args: &[String]) -> Result<DownloadSpec> {
    let mut i = 0;
    let url = args.get(i).context("usage: rdm get <url>")?.clone();
    i += 1;
    let mut spec = DownloadSpec::new(url);
    while i < args.len() {
        let key = args[i].as_str();
        let value = args
            .get(i + 1)
            .with_context(|| format!("missing value for {key}"))?;
        match key {
            "--output" | "-o" => {
                let path = PathBuf::from(value);
                if let Some(parent) = path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    spec.folder = Some(parent.to_owned());
                }
                spec.filename = path.file_name().map(|s| s.to_string_lossy().into_owned());
            }
            "--connections" | "-c" => {
                spec.connections = Some(value.parse().context("connections must be a number")?)
            }
            "--limit" => {
                spec.speed_limit = Some(value.parse().context("limit must be bytes per second")?)
            }
            "--header" => {
                let (key, value) = value
                    .split_once(':')
                    .context("header must be Name: value")?;
                spec.headers
                    .insert(key.trim().to_owned(), value.trim().to_owned());
            }
            "--checksum" => spec.checksum = Some(Checksum::parse(value)?),
            _ => bail!("unknown option: {key}"),
        }
        i += 2;
    }
    spec.validate()?;
    Ok(spec)
}

pub fn parse_run(args: &[String]) -> Result<(String, RunOptions)> {
    let mut options = RunOptions {
        admin: false,
        winget_accelerator: true,
        accelerate_urls: false,
    };
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        match arg.as_str() {
            "--admin" => options.admin = true,
            "--no-winget-accelerator" => options.winget_accelerator = false,
            "--accelerate-urls" => options.accelerate_urls = true,
            _ => break,
        }
        i += 1;
    }
    let command = args
        .get(i..)
        .filter(|a| !a.is_empty())
        .context("usage: rdm run <command>")?;
    let command = if command.len() == 1 {
        command[0].clone()
    } else {
        command
            .iter()
            .map(|s| {
                if s.contains([
                    ' ', '\t', '"', '&', '|', '<', '>', '^', '%', '!', ';', '(', ')', '$', '`',
                ]) {
                    format!("\"{}\"", s.replace('"', "\"\""))
                } else {
                    s.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    if command.trim().is_empty() {
        bail!("command cannot be empty");
    }
    Ok((command, options))
}

pub async fn bridge(engine: &Engine) -> Option<(String, String)> {
    let token = engine.token().ok()?;
    let port = engine.settings().bridge_port;
    let base = format!("http://127.0.0.1:{port}");
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(500))
        .build()
        .ok()?;
    let response = client.get(format!("{base}/health")).send().await.ok()?;
    if response.status().is_success()
        && response
            .json::<Value>()
            .await
            .ok()?
            .get("app")
            .and_then(Value::as_str)
            == Some("RDM")
    {
        Some((base, token))
    } else {
        None
    }
}
async fn request(base: &str, token: &str, path: &str, body: Value) -> Result<String> {
    let client = reqwest::Client::builder().no_proxy().build()?;
    let response = client
        .post(format!("{base}{path}"))
        .header("X-RDM-Token", token)
        .json(&body)
        .send()
        .await?;
    if !response.status().is_success() {
        bail!("bridge returned {}", response.status());
    }
    let value: Value = response.json().await?;
    value
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .context("bridge returned no ID")
}
async fn get(base: &str, token: &str, path: &str) -> Result<Value> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()?;
    let response = client
        .get(format!("{base}{path}"))
        .header("X-RDM-Token", token)
        .send()
        .await?;
    if !response.status().is_success() {
        bail!("bridge returned {}", response.status());
    }
    Ok(response.json().await?)
}

pub async fn get_url(spec: DownloadSpec) -> Result<i32> {
    let engine = Engine::new(data_dir())?;
    if let Some((base, token)) = bridge(&engine).await {
        let id = request(&base, &token, "/downloads", serde_json::to_value(&spec)?).await?;
        loop {
            let value = get(&base, &token, &format!("/downloads/{id}")).await?;
            let status = value.get("status").and_then(Value::as_str).unwrap_or("");
            if status == "completed" {
                println!(
                    "{}",
                    value.get("path").and_then(Value::as_str).unwrap_or(&id)
                );
                return Ok(0);
            }
            if status == "failed" {
                eprintln!(
                    "{}",
                    value
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("download failed")
                );
                return Ok(1);
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }
    engine.start();
    let id = engine.add(spec)?;
    loop {
        if let Some(record) = engine.get(&id) {
            if record.status == Status::Completed {
                println!("{}", record.path.display());
                return Ok(0);
            }
            if record.status == Status::Failed {
                eprintln!("{}", record.error.unwrap_or_default());
                return Ok(1);
            }
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

pub async fn run(command: String, options: RunOptions) -> Result<i32> {
    let engine = Engine::new(data_dir())?;
    if let Some((base, token)) = bridge(&engine).await {
        let id=request(&base,&token,"/commands",serde_json::json!({"command":command,"admin":options.admin,"winget_accelerator":options.winget_accelerator,"accelerate_urls":options.accelerate_urls})).await?;
        let mut printed = 0;
        loop {
            let value = get(&base, &token, &format!("/commands/{id}")).await?;
            if let Some(lines) = value.get("output").and_then(Value::as_array) {
                for line in lines.iter().filter(|line| {
                    line.get("sequence").and_then(Value::as_u64).unwrap_or(0) > printed
                }) {
                    let text = line.get("text").and_then(Value::as_str).unwrap_or("");
                    if line.get("stream").and_then(Value::as_str) == Some("stderr") {
                        eprintln!("{text}");
                    } else {
                        println!("{text}");
                    }
                    printed = line
                        .get("sequence")
                        .and_then(Value::as_u64)
                        .unwrap_or(printed);
                }
            }
            if let Some(status) = value.get("status").and_then(Value::as_str)
                && status != "running"
            {
                return Ok(value.get("exit_code").and_then(Value::as_i64).unwrap_or(1) as i32);
            }
            tokio::time::sleep(Duration::from_millis(75)).await;
        }
    }
    let runner = CommandRunner::new(data_dir(), engine)?;
    let id = runner.start(command, options);
    let mut printed = 0;
    loop {
        if let Some(record) = runner.get(&id) {
            for line in record.output.iter().filter(|line| line.sequence > printed) {
                if line.stream == OutputStream::Stderr {
                    eprintln!("{}", line.text);
                } else {
                    println!("{}", line.text);
                }
                printed = line.sequence;
            }
            if record.status == CommandStatus::Completed
                || record.status == CommandStatus::Failed
                || record.status == CommandStatus::Cancelled
            {
                return Ok(record.exit_code.unwrap_or(1));
            }
        }
        tokio::time::sleep(Duration::from_millis(75)).await;
    }
}
