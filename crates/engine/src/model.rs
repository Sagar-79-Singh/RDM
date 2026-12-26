use anyhow::{Context, Result, bail};
use directories::{BaseDirs, UserDirs};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
use url::Url;

pub const MAX_CONNECTIONS: usize = 64;
pub const DEFAULT_PORT: u16 = 17891;
fn default_global_connections() -> usize {
    16
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    Dark,
    Light,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub download_folder: PathBuf,
    pub connections: usize,
    #[serde(default = "default_global_connections")]
    pub global_connections: usize,
    pub max_concurrent: usize,
    pub global_speed_limit: Option<u64>,
    pub retries: usize,
    pub theme: Theme,
    pub proxy: Option<String>,
    pub minimize_to_tray: bool,
    pub start_with_windows: bool,
    pub clipboard_detection: bool,
    pub bridge_port: u16,
    pub winget_accelerator: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let folder = UserDirs::new()
            .and_then(|u| u.download_dir().map(PathBuf::from))
            .or_else(|| BaseDirs::new().map(|b| b.home_dir().join("Downloads")))
            .unwrap_or_else(|| std::env::temp_dir().join("RDM Downloads"));
        Self {
            download_folder: folder,
            connections: 16,
            global_connections: 16,
            max_concurrent: 3,
            global_speed_limit: None,
            retries: 3,
            theme: Theme::Dark,
            proxy: None,
            minimize_to_tray: true,
            start_with_windows: false,
            clipboard_detection: true,
            bridge_port: DEFAULT_PORT,
            winget_accelerator: true,
        }
    }
}

impl Settings {
    pub fn normalized(mut self) -> Self {
        self.connections = self.connections.clamp(1, MAX_CONNECTIONS);
        self.global_connections = self.global_connections.clamp(1, MAX_CONNECTIONS);
        self.max_concurrent = self.max_concurrent.clamp(1, 32);
        self.retries = self.retries.min(10);
        self.global_speed_limit = self.global_speed_limit.filter(|n| *n > 0);
        self.proxy = self
            .proxy
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim().to_owned());
        if self.bridge_port == 0 {
            self.bridge_port = DEFAULT_PORT;
        }
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Queued,
    Downloading,
    Paused,
    Verifying,
    Completed,
    Failed,
}
impl Status {
    pub fn terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Downloading => "Downloading",
            Self::Paused => "Paused",
            Self::Verifying => "Verifying",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Checksum {
    Sha256(String),
    Md5(String),
}
impl Checksum {
    pub fn parse(value: &str) -> Result<Self> {
        let (kind, hash) = value.split_once(':').unwrap_or(("sha256", value));
        let hash = hash.trim().to_ascii_lowercase();
        let expected = match kind.trim().to_ascii_lowercase().as_str() {
            "sha256" | "sha-256" => 64,
            "md5" => 32,
            _ => bail!("checksum must start with sha256: or md5:"),
        };
        if hash.len() != expected || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            bail!("invalid checksum: expected {expected} hexadecimal characters");
        }
        if expected == 64 {
            Ok(Self::Sha256(hash))
        } else {
            Ok(Self::Md5(hash))
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadSpec {
    pub url: String,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub folder: Option<PathBuf>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub cookies: Option<String>,
    #[serde(default)]
    pub checksum: Option<Checksum>,
    #[serde(default)]
    pub connections: Option<usize>,
    #[serde(default)]
    pub speed_limit: Option<u64>,
}
impl DownloadSpec {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            filename: None,
            folder: None,
            headers: BTreeMap::new(),
            cookies: None,
            checksum: None,
            connections: None,
            speed_limit: None,
        }
    }
    pub fn validate(&self) -> Result<Url> {
        let url = Url::parse(self.url.trim()).context("enter a valid HTTP or HTTPS URL")?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            bail!("only HTTP and HTTPS URLs are supported");
        }
        if let Some(n) = self.connections
            && !(1..=MAX_CONNECTIONS).contains(&n)
        {
            bail!("connections must be between 1 and {MAX_CONNECTIONS}");
        }
        if let Some(n) = self.speed_limit
            && n == 0
        {
            bail!("speed limit must be positive; omit it for unlimited");
        }
        Ok(url)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Segment {
    pub id: usize,
    pub start: u64,
    pub end: u64,
    pub next: u64,
    #[serde(skip)]
    pub owner: Option<usize>,
}
impl Segment {
    pub fn remaining(&self) -> u64 {
        self.end.saturating_sub(self.next)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadRecord {
    pub id: String,
    pub spec: DownloadSpec,
    pub filename: String,
    pub folder: PathBuf,
    pub path: PathBuf,
    pub part: PathBuf,
    pub status: Status,
    pub total: Option<u64>,
    pub downloaded: u64,
    pub speed: f64,
    pub eta: Option<u64>,
    pub range_supported: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub segments: Vec<Segment>,
    pub created_at: u64,
    pub error: Option<String>,
    pub attempts: usize,
}
impl DownloadRecord {
    pub fn progress(&self) -> f32 {
        self.total
            .filter(|n| *n > 0)
            .map(|n| (self.downloaded as f64 / n as f64).clamp(0.0, 1.0) as f32)
            .unwrap_or(0.0)
    }
    pub fn effective_connections(&self, settings: &Settings) -> usize {
        self.spec
            .connections
            .unwrap_or(settings.connections)
            .clamp(1, MAX_CONNECTIONS)
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn data_dir() -> PathBuf {
    BaseDirs::new()
        .map(|b| b.data_local_dir().join("RDM"))
        .unwrap_or_else(|| std::env::temp_dir().join("RDM"))
}
pub fn clamp_connections(value: usize) -> usize {
    value.clamp(1, MAX_CONNECTIONS)
}

pub fn sanitize_filename(name: &str) -> String {
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name).trim();
    let mut out: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '/' | '\\') {
                '_'
            } else {
                c
            }
        })
        .collect();
    out = out.trim_end_matches([' ', '.']).to_owned();
    if out.is_empty() || out == "." || out == ".." {
        return "download".into();
    }
    let stem = out.split('.').next().unwrap_or("").to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    ) {
        out.insert(0, '_');
    }
    if out.len() > 180 {
        let mut end = 180;
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        out.truncate(end);
    }
    out
}

pub fn filename_from_url(url: &Url) -> String {
    let name = url
        .path_segments()
        .and_then(|s| s.filter(|s| !s.is_empty()).last())
        .unwrap_or("download");
    let decoded = percent_encoding::percent_decode_str(name).decode_utf8_lossy();
    sanitize_filename(&decoded)
}

pub fn filename_from_disposition(value: &str) -> Option<String> {
    for part in value.split(';').skip(1) {
        let Some((key, value)) = part.trim().split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("filename*") {
            let value = value.trim().trim_matches('"');
            let encoded = value.splitn(3, '\'').nth(2).unwrap_or(value);
            let decoded = percent_encoding::percent_decode_str(encoded).decode_utf8_lossy();
            return Some(sanitize_filename(&decoded));
        }
    }
    for part in value.split(';').skip(1) {
        if let Some((key, value)) = part.trim().split_once('=')
            && key.trim().eq_ignore_ascii_case("filename")
        {
            return Some(sanitize_filename(value.trim().trim_matches('"')));
        }
    }
    None
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
pub fn format_speed(speed: f64) -> String {
    if speed < 1.0 {
        "0 B/s".into()
    } else {
        format!("{}/s", format_bytes(speed as u64))
    }
}
pub fn format_eta(seconds: Option<u64>) -> String {
    match seconds {
        None => "—".into(),
        Some(0) => "< 1s".into(),
        Some(n) if n < 60 => format!("{n}s"),
        Some(n) if n < 3600 => format!("{}m {}s", n / 60, n % 60),
        Some(n) => format!("{}h {}m", n / 3600, (n % 3600) / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filenames_are_safe() {
        assert_eq!(sanitize_filename("../a:b?.exe"), "a_b_.exe");
        assert_eq!(sanitize_filename("CON"), "_CON");
        assert_eq!(
            filename_from_url(&Url::parse("https://example.com/a%20b.zip").unwrap()),
            "a b.zip"
        );
    }
    #[test]
    fn disposition_and_checksums() {
        assert_eq!(
            filename_from_disposition("attachment; filename*=UTF-8''hello%20world.zip"),
            Some("hello world.zip".into())
        );
        assert!(Checksum::parse("md5:abc").is_err());
        assert!(Checksum::parse(&format!("sha256:{}", "a".repeat(64))).is_ok());
    }
}
