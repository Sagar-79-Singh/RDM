use std::path::PathBuf;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WingetInstall {
    pub id: String,
    pub source: Option<String>,
    pub version: Option<String>,
    pub manifest: Option<PathBuf>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installer {
    pub url: String,
    pub kind: Option<String>,
    pub architecture: Option<String>,
    pub sha256: Option<String>,
    pub silent: Option<String>,
    pub silent_progress: Option<String>,
}

pub fn words(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && quote != Some('\'') && chars.peek() == Some(&'"') {
            if let Some(next) = chars.next() {
                current.push(next);
            }
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                current.push(c);
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
        } else if c.is_whitespace() {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
        } else {
            current.push(c);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

pub fn winget_install(command: &str) -> Option<WingetInstall> {
    let args = words(command);
    if args.len() < 3
        || !args[0].eq_ignore_ascii_case("winget")
        || !args[1].eq_ignore_ascii_case("install")
    {
        return None;
    }
    let mut id = None;
    let mut source = None;
    let mut version = None;
    let mut manifest = None;
    let mut i = 2;
    while i < args.len() {
        let arg = &args[i];
        let key = arg.to_ascii_lowercase();
        if matches!(
            key.as_str(),
            "--id" | "-i" | "--source" | "-s" | "--version" | "-v" | "--manifest" | "-m"
        ) {
            if let Some(value) = args.get(i + 1) {
                match key.as_str() {
                    "--id" | "-i" => id = Some(value.clone()),
                    "--source" | "-s" => source = Some(value.clone()),
                    "--version" | "-v" => version = Some(value.clone()),
                    _ => manifest = Some(PathBuf::from(value)),
                }
            }
            i += 2;
        } else if matches!(
            key.as_str(),
            "--override"
                | "--custom"
                | "--location"
                | "-l"
                | "--architecture"
                | "-a"
                | "--installer-type"
                | "--locale"
                | "--scope"
                | "--header"
        ) {
            i += 2;
        } else if arg.starts_with('-') {
            i += 1;
        } else {
            if id.is_none() {
                id = Some(arg.clone());
            }
            i += 1;
        }
    }
    if let Some(path) = &manifest {
        return Some(WingetInstall {
            id: id.unwrap_or_else(|| {
                path.file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "manifest".into())
            }),
            source,
            version,
            manifest: Some(path.clone()),
        });
    }
    id.map(|id| WingetInstall {
        id,
        source,
        version,
        manifest: None,
    })
}

pub fn installers(output: &str) -> Vec<Installer> {
    let mut result = Vec::new();
    let mut current = Installer {
        url: String::new(),
        kind: None,
        architecture: None,
        sha256: None,
        silent: None,
        silent_progress: None,
    };
    for raw in output.lines() {
        let line = raw.trim();
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match key.as_str() {
            "installer" if value.is_empty() && !current.url.is_empty() => {
                result.push(current.clone());
                current = Installer {
                    url: String::new(),
                    kind: None,
                    architecture: None,
                    sha256: None,
                    silent: None,
                    silent_progress: None,
                };
            }
            "installer url" | "download url" | "installer download url" => {
                if !current.url.is_empty() {
                    result.push(current.clone());
                    current = Installer {
                        url: String::new(),
                        kind: None,
                        architecture: None,
                        sha256: None,
                        silent: None,
                        silent_progress: None,
                    };
                }
                current.url = value.to_owned();
            }
            "installer type" | "type" => {
                if !current.url.is_empty() && current.kind.is_some() {
                    result.push(current.clone());
                    current = Installer {
                        url: String::new(),
                        kind: None,
                        architecture: None,
                        sha256: None,
                        silent: None,
                        silent_progress: None,
                    };
                }
                current.kind = Some(value.to_ascii_lowercase());
            }
            "architecture" | "installer architecture" => {
                if !current.url.is_empty() && current.architecture.is_some() {
                    result.push(current.clone());
                    current = Installer {
                        url: String::new(),
                        kind: None,
                        architecture: None,
                        sha256: None,
                        silent: None,
                        silent_progress: None,
                    };
                }
                current.architecture = Some(value.to_ascii_lowercase());
            }
            "installer sha256" | "sha256" => current.sha256 = Some(value.to_owned()),
            "silent" => current.silent = Some(value.to_owned()),
            "silent with progress" | "silentwithprogress" => {
                current.silent_progress = Some(value.to_owned())
            }
            _ => {}
        }
    }
    if !current.url.is_empty() {
        result.push(current);
    }
    result
}

pub fn choose_installer(output: &str) -> Option<Installer> {
    choose_from(&installers(output))
}

fn choose_from(list: &[Installer]) -> Option<Installer> {
    list.iter()
        .find(|i| {
            matches!(
                i.architecture.as_deref().unwrap_or(""),
                "x64" | "x86_64" | "amd64"
            )
        })
        .or_else(|| {
            list.iter().find(|i| {
                matches!(
                    i.architecture.as_deref().unwrap_or(""),
                    "x86" | "i386" | "neutral" | ""
                )
            })
        })
        .cloned()
}

pub fn manifest_installer(path: &std::path::Path) -> anyhow::Result<Installer> {
    let mut paths = Vec::new();
    if path.is_dir() {
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            if entry
                .path()
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("yaml") || e.eq_ignore_ascii_case("yml"))
            {
                paths.push(entry.path());
            }
        }
        paths.sort();
    } else {
        paths.push(path.to_path_buf());
    }
    let mut list = Vec::new();
    for path in paths {
        let data = std::fs::read_to_string(&path)?;
        for document in serde_yaml::Deserializer::from_str(&data) {
            let doc = serde_yaml::Value::deserialize(document)?;
            let Some(entries) = field(&doc, "installers").and_then(serde_yaml::Value::as_sequence)
            else {
                continue;
            };
            for entry in entries {
                let Some(url) = text(entry, "installerurl") else {
                    continue;
                };
                let default_kind = text(&doc, "installertype");
                let kind = text(entry, "installertype").or(default_kind);
                let switches =
                    field(entry, "installerswitches").or_else(|| field(&doc, "installerswitches"));
                let silent = switches.and_then(|s| text(s, "silent"));
                let silent_progress = switches.and_then(|s| text(s, "silentwithprogress"));
                list.push(Installer {
                    url,
                    kind: kind.map(|s| s.to_ascii_lowercase()),
                    architecture: text(entry, "architecture").map(|s| s.to_ascii_lowercase()),
                    sha256: text(entry, "installersha256"),
                    silent,
                    silent_progress,
                });
            }
        }
    }
    choose_from(&list)
        .ok_or_else(|| anyhow::anyhow!("manifest contains no Windows x64/x86 installer"))
}

fn field<'a>(value: &'a serde_yaml::Value, key: &str) -> Option<&'a serde_yaml::Value> {
    value.as_mapping()?.iter().find_map(|(k, v)| {
        k.as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(key))
            .then_some(v)
    })
}
fn text(value: &serde_yaml::Value, key: &str) -> Option<String> {
    field(value, key)
        .and_then(serde_yaml::Value::as_str)
        .map(str::to_owned)
}

pub fn safe_switches(value: &str) -> bool {
    !value.chars().any(|c| {
        c.is_control() || matches!(c, '&' | '|' | '<' | '>' | '^' | '%' | '!' | ';' | '`' | '$')
    })
}

use serde::Deserialize;

pub fn generic_urls(command: &str) -> Vec<String> {
    let lower = command.trim().to_ascii_lowercase();
    if !(lower.starts_with("curl ")
        || lower.starts_with("wget ")
        || lower.starts_with("invoke-webrequest ")
        || lower.starts_with("iwr "))
    {
        return Vec::new();
    }
    let mut urls = Vec::new();
    for token in words(command).into_iter().skip(1) {
        let token = token.trim_matches(|c| matches!(c, '"' | '\'' | '<' | '>' | '(' | ')'));
        let candidate = if token.to_ascii_lowercase().starts_with("--url=") {
            &token[6..]
        } else if token.to_ascii_lowercase().starts_with("-uri:") {
            &token[5..]
        } else {
            token
        };
        if (candidate.to_ascii_lowercase().starts_with("http://")
            || candidate.to_ascii_lowercase().starts_with("https://"))
            && let Ok(url) = Url::parse(candidate)
            && !urls.iter().any(|u| u == url.as_str())
        {
            urls.push(url.to_string());
        }
    }
    urls
}

pub fn output_path(command: &str) -> Option<PathBuf> {
    let args = words(command);
    let lower = command.trim().to_ascii_lowercase();
    let curl = lower.starts_with("curl ");
    let wget = lower.starts_with("wget ");
    for (i, arg) in args.iter().enumerate() {
        let key = arg.to_ascii_lowercase();
        if (curl && (arg == "-o" || key == "--output"))
            || (wget && (arg == "-O" || key == "--output-document"))
            || key == "-outfile"
        {
            return args.get(i + 1).map(PathBuf::from);
        }
        if let Some(value) = arg.strip_prefix("--output=") {
            return Some(PathBuf::from(value));
        }
        if let Some(value) = arg.strip_prefix("--output-document=") {
            return Some(PathBuf::from(value));
        }
        if key.starts_with("-outfile:") {
            return Some(PathBuf::from(&arg[9..]));
        }
        let _ = i;
    }
    None
}

pub fn safe_generic(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    if shell_operator(command)
        || (generic_urls(command).len() > 1 && output_path(command).is_some())
    {
        return false;
    }
    let args = words(command);
    for (i, arg) in args.iter().enumerate() {
        let key = arg.to_ascii_lowercase();
        if matches!(
            key.as_str(),
            "-i" | "--head"
                | "-d"
                | "--data"
                | "--data-binary"
                | "--data-raw"
                | "--form"
                | "-t"
                | "--upload-file"
                | "--post-data"
                | "--post-file"
                | "--spider"
                | "--mirror"
                | "-body"
                | "-infile"
                | "-headers"
                | "--output-dir"
        ) || arg == "-F"
            || arg == "-D"
            || key.starts_with("--data=")
            || key.starts_with("--post-")
        {
            return false;
        }
        if matches!(key.as_str(), "-x" | "--request" | "-method" | "--method")
            && args
                .get(i + 1)
                .is_some_and(|v| !v.eq_ignore_ascii_case("get"))
        {
            return false;
        }
        if (lower.starts_with("wget ") && arg == "-o")
            || ((key == "-o"
                || key == "-outfile"
                || key == "--output"
                || key == "--output-document")
                && args.get(i + 1).is_some_and(|v| v == "-"))
        {
            return false;
        }
    }
    true
}

fn shell_operator(command: &str) -> bool {
    let mut quote = None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek().is_some_and(|n| matches!(n, '"' | '\'' | '\\')) {
            chars.next();
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
        } else if matches!(c, '|' | '&' | ';' | '<' | '>' | '`') {
            return true;
        }
    }
    false
}

pub fn generic_headers(command: &str) -> std::collections::BTreeMap<String, String> {
    let args = words(command);
    let mut headers = std::collections::BTreeMap::new();
    for (i, arg) in args.iter().enumerate() {
        let key = arg.to_ascii_lowercase();
        let inline = arg.split_once('=').filter(|(k, _)| {
            matches!(
                k.to_ascii_lowercase().as_str(),
                "--header" | "--cookie" | "--user-agent"
            )
        });
        if let Some((name, value)) = inline {
            let name = name.to_ascii_lowercase();
            if name == "--cookie" {
                headers.insert("Cookie".into(), value.to_owned());
            } else if name == "--user-agent" {
                headers.insert("User-Agent".into(), value.to_owned());
            } else if let Some((key, value)) = value.split_once(':') {
                headers.insert(key.trim().into(), value.trim().into());
            }
        } else if (arg == "-H"
            || key == "--header"
            || key == "-b"
            || key == "--cookie"
            || arg == "-A"
            || key == "--user-agent"
            || key == "-useragent")
            && let Some(value) = args.get(i + 1)
        {
            if matches!(key.as_str(), "-b" | "--cookie") {
                headers.insert("Cookie".into(), value.clone());
            } else if arg == "-A" || key == "--user-agent" || key == "-useragent" {
                headers.insert("User-Agent".into(), value.clone());
            } else if let Some((name, value)) = value.split_once(':') {
                headers.insert(name.trim().into(), value.trim().into());
            }
        }
    }
    headers
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn winget_flags() {
        let p =
            winget_install("winget install --id LLVM.LLVM --source winget --version 18").unwrap();
        assert_eq!(p.id, "LLVM.LLVM");
        assert_eq!(p.source.as_deref(), Some("winget"));
    }
    #[test]
    fn parse_urls() {
        assert_eq!(
            generic_urls("curl -L 'https://example.com/a.zip' -o a.zip"),
            vec!["https://example.com/a.zip"]
        );
    }
    #[test]
    fn installer_fields() {
        let p=choose_installer("Installer Type: exe\nInstaller Url: https://example.com/x.exe\nInstaller SHA256: abc\nInstaller Switches:\n  Silent: /quiet\n").unwrap();
        assert_eq!(p.silent.as_deref(), Some("/quiet"));
    }
    #[test]
    fn output_flags_are_command_specific() {
        assert_eq!(
            output_path("curl -L https://example.com/a -o a.zip"),
            Some(PathBuf::from("a.zip"))
        );
        assert_eq!(
            output_path("wget -O a.zip https://example.com/a"),
            Some(PathBuf::from("a.zip"))
        );
        assert_eq!(output_path("wget -o log.txt https://example.com/a"), None);
        assert_eq!(
            output_path("Invoke-WebRequest -Uri https://example.com/a -OutFile a.zip"),
            Some(PathBuf::from("a.zip"))
        );
    }
    #[test]
    fn safe_get_and_headers() {
        assert!(safe_generic(
            "curl -L https://example.com/a -H 'Referer: https://example.com'"
        ));
        assert!(!safe_generic("curl -X POST https://example.com/a"));
        assert!(!safe_generic("curl https://example.com/a | powershell"));
        assert_eq!(
            generic_urls("curl -H 'Referer: https://example.com' https://download.example/file"),
            vec!["https://download.example/file"]
        );
        assert_eq!(
            generic_headers(
                "curl -H 'Referer: https://example.com' -A 'RDM test' https://example.com/a"
            )
            .get("User-Agent")
            .map(String::as_str),
            Some("RDM test")
        );
    }
    #[test]
    fn local_manifest_and_architecture() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("package.yaml");
        std::fs::write(&path, "PackageIdentifier: Example.App\nInstallerType: exe\nInstallerSwitches:\n  Silent: /quiet\nInstallers:\n  - Architecture: x86\n    InstallerUrl: https://example.com/x86.exe\n  - Architecture: x64\n    InstallerUrl: https://example.com/x64.exe\n    InstallerSha256: abc\n").unwrap();
        let install =
            winget_install(&format!("winget install --manifest \"{}\"", path.display())).unwrap();
        assert_eq!(install.manifest.as_deref(), Some(path.as_path()));
        let installer = manifest_installer(&path).unwrap();
        assert_eq!(installer.url, "https://example.com/x64.exe");
        assert_eq!(installer.silent.as_deref(), Some("/quiet"));
        assert_eq!(installer.sha256.as_deref(), Some("abc"));
        assert!(!safe_switches("/quiet & echo bad"));
    }
}
