use crate::OutputStream;
use anyhow::{Context, Result, bail};
use std::process::Stdio;
use tokio::{io::AsyncReadExt, process::Command};
use tokio_util::sync::CancellationToken;

pub fn shell(command: &str) -> Command {
    #[cfg(windows)]
    {
        let lower = command.trim().to_ascii_lowercase();
        let mut cmd = if lower.starts_with("invoke-webrequest ") || lower.starts_with("iwr ") {
            let mut c = Command::new("powershell.exe");
            c.args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                command,
            ]);
            c
        } else {
            let mut c = Command::new("cmd.exe");
            c.args(["/D", "/S", "/C", command]);
            c
        };
        use std::os::windows::process::CommandExt;
        cmd.as_std_mut().creation_flags(0x08000000);
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", command]);
        use std::os::unix::process::CommandExt;
        cmd.as_std_mut().process_group(0);
        cmd
    }
}

pub async fn run(
    command: &str,
    admin: bool,
    cancel: &CancellationToken,
    mut output: impl FnMut(OutputStream, String) + Send + 'static,
) -> Result<i32> {
    if admin {
        #[cfg(windows)]
        return elevated(command, cancel, output).await;
        #[cfg(not(windows))]
        {
            output(
                OutputStream::Stderr,
                "Run as admin is supported on Windows only".into(),
            );
            bail!("run as admin requires Windows");
        }
    }
    let mut child = shell(command)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("start command: {command}"))?;
    let stdout = child.stdout.take().context("stdout pipe")?;
    let stderr = child.stderr.take().context("stderr pipe")?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let a = tx.clone();
    let b = tx.clone();
    drop(tx);
    let out = tokio::spawn(async move {
        read_stream(stdout, OutputStream::Stdout, a).await;
    });
    let err = tokio::spawn(async move {
        read_stream(stderr, OutputStream::Stderr, b).await;
    });
    loop {
        tokio::select! { _=cancel.cancelled()=>{ kill(child.id()).await; let _=child.kill().await; return Ok(-1); }, line=rx.recv()=>{ if let Some((stream,line))=line { output(stream,line); } else { break; } }, status=child.wait()=>{ let status=status?; while let Ok((stream,line))=rx.try_recv() { output(stream,line); } let _=out.await; let _=err.await; while let Ok((stream,line))=rx.try_recv() { output(stream,line); } return Ok(status.code().unwrap_or(-1)); } }
    }
    let status = child.wait().await?;
    let _ = out.await;
    let _ = err.await;
    Ok(status.code().unwrap_or(-1))
}

async fn read_stream<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    stream: OutputStream,
    tx: tokio::sync::mpsc::UnboundedSender<(OutputStream, String)>,
) {
    let mut buffer = [0u8; 4096];
    let mut line = Vec::new();
    loop {
        match tokio::time::timeout(
            std::time::Duration::from_millis(150),
            reader.read(&mut buffer),
        )
        .await
        {
            Ok(Ok(0)) => break,
            Ok(Ok(n)) => {
                for byte in &buffer[..n] {
                    if *byte == b'\n' || *byte == b'\r' {
                        if !line.is_empty() {
                            if tx
                                .send((stream, String::from_utf8_lossy(&line).into_owned()))
                                .is_err()
                            {
                                return;
                            }
                            line.clear();
                        }
                    } else {
                        line.push(*byte);
                    }
                }
            }
            Ok(Err(_)) => break,
            Err(_) => {
                if !line.is_empty() {
                    if tx
                        .send((stream, String::from_utf8_lossy(&line).into_owned()))
                        .is_err()
                    {
                        return;
                    }
                    line.clear();
                }
            }
        }
    }
    if !line.is_empty() {
        let _ = tx.send((stream, String::from_utf8_lossy(&line).into_owned()));
    }
}

pub async fn kill(pid: Option<u32>) {
    if let Some(pid) = pid {
        #[cfg(windows)]
        {
            let mut command = Command::new("taskkill");
            command.args(["/PID", &pid.to_string(), "/T", "/F"]);
            command.as_std_mut().creation_flags(0x08000000);
            let _ = command.status().await;
        }
        #[cfg(unix)]
        {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGTERM);
            }
        }
    }
}

#[cfg(windows)]
async fn elevated(
    command: &str,
    cancel: &CancellationToken,
    mut output: impl FnMut(OutputStream, String) + Send + 'static,
) -> Result<i32> {
    use std::{ffi::OsStr, os::windows::ffi::OsStrExt, time::Duration};
    use windows::{
        Win32::{
            Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
            System::{
                Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
                Threading::{GetExitCodeProcess, GetProcessId, WaitForSingleObject},
            },
            UI::{
                Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
                WindowsAndMessaging::SW_HIDE,
            },
        },
        core::PCWSTR,
    };
    let log = std::env::temp_dir().join(format!("rdm-command-{}.log", uuid::Uuid::new_v4()));
    std::fs::write(&log, [])?;
    let command = command.to_owned();
    let log_path = log.clone();
    let handle = tokio::task::spawn_blocking(move || -> Result<isize> {
        unsafe {
            let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let wide = |s: &str| {
                OsStr::new(s)
                    .encode_wide()
                    .chain(Some(0))
                    .collect::<Vec<_>>()
            };
            let program = wide("cmd.exe");
            let verb = wide("runas");
            let params = wide(&format!(
                "/D /S /C \"{} > \"{}\" 2>&1\"",
                command,
                log_path.display()
            ));
            let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            info.fMask = SEE_MASK_NOCLOSEPROCESS;
            info.lpVerb = PCWSTR(verb.as_ptr());
            info.lpFile = PCWSTR(program.as_ptr());
            info.lpParameters = PCWSTR(params.as_ptr());
            info.nShow = SW_HIDE.0;
            let result = ShellExecuteExW(&mut info);
            if initialized.is_ok() {
                CoUninitialize();
            }
            result.context("elevation was cancelled or unavailable")?;
            if info.hProcess.is_invalid() {
                bail!("elevated process has no handle");
            }
            Ok(info.hProcess.0 as isize)
        }
    })
    .await??;
    let pid = unsafe { GetProcessId(HANDLE(handle as *mut _)) };
    let mut offset = 0usize;
    let mut pending = String::new();
    loop {
        if cancel.is_cancelled() {
            kill(Some(pid)).await;
            unsafe {
                let _ = CloseHandle(HANDLE(handle as *mut _));
            }
            let _ = std::fs::remove_file(&log);
            return Ok(-1);
        }
        let data = tokio::fs::read(&log).await.unwrap_or_default();
        if data.len() > offset {
            let chunk = String::from_utf8_lossy(&data[offset..]);
            offset = data.len();
            pending.push_str(&chunk);
            while let Some(i) = pending.find('\n') {
                let line = pending.drain(..=i + 1).collect::<String>();
                let line = line.trim_end_matches(['\r', '\n']).to_owned();
                output(OutputStream::Stdout, line);
            }
        }
        let done = unsafe { WaitForSingleObject(HANDLE(handle as *mut _), 0) } == WAIT_OBJECT_0;
        if done {
            if !pending.is_empty() {
                output(OutputStream::Stdout, pending.clone());
            }
            let mut code = 0u32;
            unsafe {
                GetExitCodeProcess(HANDLE(handle as *mut _), &mut code)?;
                let _ = CloseHandle(HANDLE(handle as *mut _));
            }
            let _ = std::fs::remove_file(&log);
            return Ok(code as i32);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    #[tokio::test]
    async fn streams_output() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let output = lines.clone();
        let code = run(
            "echo RDM-test",
            false,
            &CancellationToken::new(),
            move |_, line| output.lock().unwrap().push(line),
        )
        .await
        .unwrap();
        assert_eq!(code, 0);
        assert!(
            lines
                .lock()
                .unwrap()
                .iter()
                .any(|line| line.contains("RDM-test"))
        );
    }
}
