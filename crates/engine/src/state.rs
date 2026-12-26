use anyhow::{Context, Result};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let data = match fs::read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    serde_json::from_slice(&data)
        .with_context(|| format!("invalid state file {}", path.display()))
        .map(Some)
}

pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension().and_then(|s| s.to_str()).unwrap_or("json")
    ));
    let data = serde_json::to_vec_pretty(value)?;
    fs::write(&tmp, data)?;
    if let Err(error) = fs::rename(&tmp, path) {
        if path.exists() {
            let backup = path.with_extension(format!(
                "{}.bak",
                path.extension().and_then(|s| s.to_str()).unwrap_or("json")
            ));
            if backup.exists() {
                fs::remove_file(&backup)?;
            }
            fs::rename(path, &backup)?;
            if let Err(error) = fs::rename(&tmp, path) {
                let _ = fs::rename(&backup, path);
                return Err(error.into());
            }
            let _ = fs::remove_file(backup);
        } else {
            return Err(error.into());
        }
    }
    Ok(())
}

pub fn unique_path(folder: &Path, filename: &str) -> PathBuf {
    let mut candidate = folder.join(filename);
    if !candidate.exists() && !part_path(&candidate).exists() {
        return candidate;
    }
    let p = Path::new(filename);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("download");
    let ext = p.extension().and_then(|s| s.to_str());
    for n in 1..100_000 {
        let name = if let Some(ext) = ext {
            format!("{stem} ({n}).{ext}")
        } else {
            format!("{stem} ({n})")
        };
        candidate = folder.join(name);
        if !candidate.exists() && !part_path(&candidate).exists() {
            return candidate;
        }
    }
    folder.join(format!("{stem}-{}", uuid::Uuid::new_v4()))
}

pub fn part_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".part");
    PathBuf::from(name)
}

pub fn token(path: &Path) -> Result<String> {
    if let Ok(value) = fs::read_to_string(path)
        && value.trim().len() >= 32
    {
        return Ok(value.trim().to_owned());
    }
    let value =
        uuid::Uuid::new_v4().simple().to_string() + &uuid::Uuid::new_v4().simple().to_string();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(mut file) => {
            use std::io::Write;
            file.write_all(value.as_bytes())?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            for _ in 0..20 {
                if let Ok(value) = fs::read_to_string(path)
                    && value.trim().len() >= 32
                {
                    return Ok(value.trim().to_owned());
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            anyhow::bail!("bridge token file is being written by another process");
        }
        Err(error) => return Err(error.into()),
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(value)
}
