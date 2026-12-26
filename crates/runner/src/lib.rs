//! Streaming command runner and Winget acceleration for RDM.
mod parse;
mod process;
pub use parse::{
    Installer, WingetInstall, choose_installer, generic_headers, generic_urls, installers,
    manifest_installer, output_path, safe_generic, safe_switches, winget_install,
};

use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use rdm_engine::{Checksum, DownloadSpec, Engine, Status, now};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputStream {
    Stdout,
    Stderr,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}
impl CommandStatus {
    pub fn terminal(&self) -> bool {
        *self != Self::Running
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputLine {
    pub stream: OutputStream,
    pub text: String,
    #[serde(default)]
    pub sequence: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandRecord {
    pub id: String,
    pub command: String,
    pub admin: bool,
    pub status: CommandStatus,
    pub exit_code: Option<i32>,
    pub output: Vec<OutputLine>,
    pub started_at: u64,
    pub ended_at: Option<u64>,
    pub download_id: Option<String>,
}
#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    pub admin: bool,
    pub winget_accelerator: bool,
    pub accelerate_urls: bool,
}

struct Shared {
    dir: PathBuf,
    records: Mutex<Vec<CommandRecord>>,
    running: Mutex<HashMap<String, CancellationToken>>,
    notify: Notify,
}
#[derive(Clone)]
pub struct CommandRunner {
    shared: Arc<Shared>,
    engine: Engine,
}

impl CommandRunner {
    pub fn new(dir: impl Into<PathBuf>, engine: Engine) -> Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        let mut records: Vec<CommandRecord> = match fs::read(dir.join("commands.json")) {
            Ok(data) => serde_json::from_slice(&data).unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        for record in &mut records {
            if record.status == CommandStatus::Running {
                record.status = CommandStatus::Cancelled;
                record.ended_at = Some(now());
            }
            for (index, line) in record.output.iter_mut().enumerate() {
                if line.sequence == 0 {
                    line.sequence = index as u64 + 1;
                }
            }
        }
        Ok(Self {
            shared: Arc::new(Shared {
                dir,
                records: Mutex::new(records),
                running: Mutex::new(HashMap::new()),
                notify: Notify::new(),
            }),
            engine,
        })
    }
    pub fn snapshot(&self) -> Vec<CommandRecord> {
        self.shared.records.lock().clone()
    }
    pub fn get(&self, id: &str) -> Option<CommandRecord> {
        self.shared
            .records
            .lock()
            .iter()
            .find(|r| r.id == id)
            .cloned()
    }
    pub fn start(&self, command: impl Into<String>, options: RunOptions) -> String {
        let command = command.into();
        let id = Uuid::new_v4().to_string();
        let record = CommandRecord {
            id: id.clone(),
            command: command.clone(),
            admin: options.admin,
            status: CommandStatus::Running,
            exit_code: None,
            output: Vec::new(),
            started_at: now(),
            ended_at: None,
            download_id: None,
        };
        {
            let mut records = self.shared.records.lock();
            records.push(record);
            if records.len() > 100 {
                let excess = records.len() - 100;
                records.drain(0..excess);
            }
        }
        let token = CancellationToken::new();
        self.shared.running.lock().insert(id.clone(), token.clone());
        let runner = self.clone();
        let job = id.clone();
        tokio::spawn(async move {
            let result = runner.execute(&job, &command, options, &token).await;
            runner.finish(&job, &token, result);
        });
        self.shared.notify.notify_one();
        self.persist();
        id
    }
    pub fn cancel(&self, id: &str) {
        if let Some(token) = self.shared.running.lock().get(id) {
            token.cancel();
        }
        if let Some(download) = self.get(id).and_then(|r| r.download_id) {
            self.engine.pause(&download);
        }
    }
    pub fn clear_history(&self) {
        self.shared
            .records
            .lock()
            .retain(|r| r.status == CommandStatus::Running);
        self.persist();
    }
    pub fn persist(&self) {
        let records = self.shared.records.lock().clone();
        let path = self.shared.dir.join("commands.json");
        let tmp = path.with_extension("json.tmp");
        if let Ok(data) = serde_json::to_vec_pretty(&records)
            && fs::write(&tmp, data).is_ok()
            && fs::rename(&tmp, &path).is_err()
            && path.exists()
        {
            let backup = path.with_extension("json.bak");
            if backup.exists() {
                let _ = fs::remove_file(&backup);
            }
            if fs::rename(&path, &backup).is_ok() {
                if fs::rename(&tmp, &path).is_err() {
                    let _ = fs::rename(&backup, &path);
                } else {
                    let _ = fs::remove_file(backup);
                }
            }
        }
    }
    pub async fn wait(&self, id: &str) -> Option<CommandRecord> {
        loop {
            if let Some(r) = self.get(id)
                && r.status.terminal()
            {
                return Some(r);
            }
            tokio::select! { _=self.shared.notify.notified()=>{}, _=tokio::time::sleep(Duration::from_millis(100))=>{} }
        }
    }

    fn line(&self, id: &str, stream: OutputStream, text: String) {
        if let Some(r) = self.shared.records.lock().iter_mut().find(|r| r.id == id) {
            let sequence = r.output.last().map_or(0, |line| line.sequence) + 1;
            if r.output.len() >= 2000 {
                r.output.remove(0);
            }
            r.output.push(OutputLine {
                stream,
                text,
                sequence,
            });
        }
        self.shared.notify.notify_one();
    }
    fn finish(&self, id: &str, token: &CancellationToken, result: Result<i32>) {
        let mut records = self.shared.records.lock();
        if let Some(r) = records.iter_mut().find(|r| r.id == id) {
            r.ended_at = Some(now());
            if token.is_cancelled() || result.as_ref().is_ok_and(|c| *c == -1) {
                r.status = CommandStatus::Cancelled;
                r.exit_code = Some(-1);
            } else {
                match result {
                    Ok(code) => {
                        r.exit_code = Some(code);
                        r.status = if code == 0 {
                            CommandStatus::Completed
                        } else {
                            CommandStatus::Failed
                        };
                    }
                    Err(e) => {
                        r.status = CommandStatus::Failed;
                        r.exit_code = Some(1);
                        let sequence = r.output.last().map_or(0, |line| line.sequence) + 1;
                        if r.output.len() >= 2000 {
                            r.output.remove(0);
                        }
                        r.output.push(OutputLine {
                            stream: OutputStream::Stderr,
                            text: format!("{e:#}"),
                            sequence,
                        });
                    }
                }
            }
        }
        drop(records);
        self.shared.running.lock().remove(id);
        self.shared.notify.notify_one();
        self.persist();
    }

    async fn execute(
        &self,
        id: &str,
        command: &str,
        options: RunOptions,
        token: &CancellationToken,
    ) -> Result<i32> {
        if options.winget_accelerator
            && let Some(install) = winget_install(command)
        {
            match self.winget(id,&install,options.admin,token).await { Ok(0)=>return Ok(0), Ok(-1)=>return Ok(-1), Ok(code)=>self.line(id,OutputStream::Stderr,format!("Winget accelerator installer exited with {code}. Falling back to plain winget.")), Err(e)=>{ if token.is_cancelled() { return Ok(-1); } self.line(id,OutputStream::Stderr,format!("Winget accelerator: {e:#}. Falling back to plain winget.")); } }
        }
        if options.accelerate_urls {
            let urls = generic_urls(command);
            if !urls.is_empty() && safe_generic(command) {
                let headers = generic_headers(command);
                let mut paths = Vec::new();
                for url in urls {
                    let mut spec = DownloadSpec::new(url);
                    spec.connections = Some(64);
                    spec.headers = headers.clone();
                    if let Some(path) = output_path(command) {
                        if let Some(parent) = path.parent()
                            && !parent.as_os_str().is_empty()
                        {
                            spec.folder = Some(parent.to_path_buf());
                        }
                        if let Some(name) = path.file_name() {
                            spec.filename = Some(name.to_string_lossy().into_owned());
                        }
                    }
                    let download = self.engine.add(spec)?;
                    self.engine.start();
                    self.set_download(id, &download);
                    self.line(
                        id,
                        OutputStream::Stdout,
                        "Downloading command URL through RDM…".into(),
                    );
                    paths.push(self.wait_download(&download, token).await?);
                }
                for path in paths {
                    self.line(
                        id,
                        OutputStream::Stdout,
                        format!("RDM downloaded: {}", path.display()),
                    );
                }
                return Ok(0);
            } else if !urls.is_empty() {
                self.line(id,OutputStream::Stderr,"This command uses options RDM cannot safely accelerate; running the original command.".into());
            }
        }
        let runner = self.clone();
        let id = id.to_owned();
        process::run(command, options.admin, token, move |stream, text| {
            runner.line(&id, stream, text)
        })
        .await
    }

    async fn winget(
        &self,
        id: &str,
        install: &WingetInstall,
        admin: bool,
        token: &CancellationToken,
    ) -> Result<i32> {
        let installer = if let Some(path) = &install.manifest {
            self.line(
                id,
                OutputStream::Stdout,
                format!("Resolving local manifest {}…", path.display()),
            );
            manifest_installer(path)?
        } else {
            self.line(
                id,
                OutputStream::Stdout,
                format!("Resolving {} with winget show…", install.id),
            );
            let mut show = process::shell(&show_command(install));
            show.stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            let output = tokio::select! { _=token.cancelled()=>return Ok(-1), result=tokio::time::timeout(Duration::from_secs(30),show.output())=>result.context("winget show timed out")?? };
            if !output.status.success() {
                bail!("winget show exited with {}", output.status);
            }
            let text = String::from_utf8_lossy(&output.stdout);
            choose_installer(&text).context("winget show did not report an installer URL")?
        };
        let kind = installer.kind.as_deref().unwrap_or_else(|| {
            let path = url::Url::parse(&installer.url)
                .ok()
                .map(|u| u.path().to_ascii_lowercase())
                .unwrap_or_default();
            if path.ends_with(".msi") {
                "msi"
            } else if path.ends_with(".exe") {
                "exe"
            } else {
                ""
            }
        });
        if !matches!(
            kind,
            "exe" | "msi" | "burn" | "inno" | "nullsoft" | "wix" | "portable"
        ) {
            bail!("installer type {kind} is not supported for direct execution");
        }
        let silent = installer
            .silent_progress
            .as_ref()
            .or(installer.silent.as_ref())
            .cloned();
        if kind == "portable" {
            bail!("portable packages require winget to manage their installation");
        }
        if silent.as_deref().is_some_and(|s| !safe_switches(s)) {
            bail!("installer switches contain shell metacharacters; falling back to winget");
        }
        if kind != "msi" && kind != "wix" && silent.as_ref().is_none_or(|s| s.trim().is_empty()) {
            bail!("installer has no silent switches");
        }
        let mut spec = DownloadSpec::new(installer.url.clone());
        spec.connections = Some(64);
        let ext = if matches!(kind, "msi" | "wix") {
            "msi"
        } else {
            "exe"
        };
        spec.filename = Some(format!(
            "{}-installer.{ext}",
            rdm_engine::sanitize_filename(&install.id)
        ));
        if let Some(hash) = installer.sha256.as_deref() {
            spec.checksum = Some(
                Checksum::parse(&format!("sha256:{hash}"))
                    .context("invalid Winget installer SHA256")?,
            );
        }
        let download = self.engine.add(spec)?;
        self.engine.start();
        self.set_download(id, &download);
        self.line(
            id,
            OutputStream::Stdout,
            "Downloading installer with RDM (up to 64 connections)…".into(),
        );
        let path = self.wait_download(&download, token).await?;
        let command = if kind == "msi" || kind == "wix" {
            format!(
                "msiexec /i {} /qn /norestart{}",
                quote(&path),
                silent.as_ref().map(|s| format!(" {s}")).unwrap_or_default()
            )
        } else {
            format!("{} {}", quote(&path), silent.unwrap_or_default())
        };
        self.line(
            id,
            OutputStream::Stdout,
            format!("Running installer: {command}"),
        );
        let runner = self.clone();
        let id = id.to_owned();
        process::run(&command, admin, token, move |stream, text| {
            runner.line(&id, stream, text)
        })
        .await
    }

    fn set_download(&self, id: &str, download: &str) {
        if let Some(r) = self.shared.records.lock().iter_mut().find(|r| r.id == id) {
            r.download_id = Some(download.to_owned());
        }
        self.persist();
    }
    async fn wait_download(&self, id: &str, token: &CancellationToken) -> Result<PathBuf> {
        loop {
            if token.is_cancelled() {
                bail!("cancelled");
            }
            if let Some(record) = self.engine.get(id) {
                match record.status {
                    Status::Completed => return Ok(record.path),
                    Status::Failed => {
                        bail!("download failed: {}", record.error.unwrap_or_default())
                    }
                    Status::Paused => {
                        if token.is_cancelled() {
                            bail!("cancelled");
                        }
                    }
                    _ => {}
                }
            } else {
                bail!("download was removed");
            }
            tokio::select! { _=token.cancelled()=>bail!("cancelled"), _=tokio::time::sleep(Duration::from_millis(150))=>{} }
        }
    }
}

fn quote(path: &Path) -> String {
    format!("\"{}\"", path.to_string_lossy().replace('"', "\"\""))
}
fn show_command(install: &WingetInstall) -> String {
    let mut command = format!("winget show {}", quote(&PathBuf::from(&install.id)));
    if install.id.contains('.') {
        command.push_str(" --exact");
    }
    if let Some(source) = &install.source {
        command.push_str(&format!(" --source {}", quote(&PathBuf::from(source))));
    }
    if let Some(version) = &install.version {
        command.push_str(&format!(" --version {}", quote(&PathBuf::from(version))));
    }
    command
}
