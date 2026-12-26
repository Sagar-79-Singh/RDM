//! RDM's native, UI-independent segmented HTTP download engine.
mod http;
mod limiter;
mod model;
mod ranges;
mod state;

pub use model::*;
pub use state::token;

use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use limiter::Limiter;
use md5::{Digest as Md5Digest, Md5};
use parking_lot::{Mutex, RwLock};
use reqwest::Client;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{Notify, Semaphore},
    task::JoinSet,
    time::sleep,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Default)]
struct Speed {
    last: Option<(Instant, u64)>,
    value: f64,
}
struct Shared {
    dir: PathBuf,
    records: Mutex<Vec<DownloadRecord>>,
    settings: RwLock<Settings>,
    client: RwLock<Client>,
    running: Mutex<HashMap<String, CancellationToken>>,
    speeds: Mutex<HashMap<String, Speed>>,
    global_limit: Mutex<Limiter>,
    global_connections: RwLock<Arc<Semaphore>>,
    file_limits: Mutex<HashMap<String, Arc<Mutex<Limiter>>>>,
    notify: Notify,
    started: AtomicBool,
    dirty: AtomicBool,
}

#[derive(Clone)]
pub struct Engine {
    shared: Arc<Shared>,
}

impl Engine {
    pub fn new(dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        let settings: Settings = state::read_json(&dir.join("settings.json"))?.unwrap_or_default();
        let settings = settings.normalized();
        let mut records: Vec<DownloadRecord> =
            state::read_json(&dir.join("downloads.json"))?.unwrap_or_default();
        for record in &mut records {
            if matches!(record.status, Status::Downloading | Status::Verifying) {
                record.status = Status::Queued;
                record.speed = 0.0;
                record.eta = None;
            }
            for segment in &mut record.segments {
                segment.owner = None;
            }
            if !record.segments.is_empty() {
                record.downloaded = ranges::downloaded(&record.segments);
            }
        }
        let client = http::client(settings.proxy.as_deref())?;
        Ok(Self {
            shared: Arc::new(Shared {
                dir,
                records: Mutex::new(records),
                settings: RwLock::new(settings),
                client: RwLock::new(client),
                running: Mutex::new(HashMap::new()),
                speeds: Mutex::new(HashMap::new()),
                global_limit: Mutex::new(Limiter::default()),
                global_connections: RwLock::new(Arc::new(Semaphore::new(
                    settings.global_connections,
                ))),
                file_limits: Mutex::new(HashMap::new()),
                notify: Notify::new(),
                started: AtomicBool::new(false),
                dirty: AtomicBool::new(false),
            }),
        })
    }

    pub fn data_dir(&self) -> &Path {
        &self.shared.dir
    }
    pub fn settings(&self) -> Settings {
        self.shared.settings.read().clone()
    }
    pub fn client(&self) -> Client {
        self.shared.client.read().clone()
    }
    pub fn token(&self) -> Result<String> {
        state::token(&self.shared.dir.join("bridge-token"))
    }

    pub fn snapshot(&self) -> Vec<DownloadRecord> {
        let mut records = self.shared.records.lock().clone();
        let mut speeds = self.shared.speeds.lock();
        for record in &mut records {
            if record.status == Status::Downloading {
                if let Some(speed) = speeds.get_mut(&record.id) {
                    if speed
                        .last
                        .is_some_and(|(t, _)| t.elapsed() > Duration::from_secs(2))
                    {
                        speed.value = 0.0;
                    }
                    record.speed = speed.value;
                }
                record.eta = record.total.and_then(|total| {
                    if record.speed > 1.0 {
                        Some(
                            ((total.saturating_sub(record.downloaded) as f64) / record.speed).ceil()
                                as u64,
                        )
                    } else {
                        None
                    }
                });
            } else {
                record.speed = 0.0;
                record.eta = None;
            }
        }
        records
    }
    pub fn get(&self, id: &str) -> Option<DownloadRecord> {
        self.snapshot().into_iter().find(|r| r.id == id)
    }
    pub fn total_speed(&self) -> f64 {
        self.snapshot()
            .iter()
            .filter(|r| r.status == Status::Downloading)
            .map(|r| r.speed)
            .sum()
    }

    pub fn update_settings(&self, settings: Settings) -> Result<()> {
        let settings = settings.normalized();
        let old = self.shared.settings.read().clone();
        if old.proxy != settings.proxy {
            let client = http::client(settings.proxy.as_deref())?;
            *self.shared.client.write() = client;
        }
        if old.global_connections != settings.global_connections {
            *self.shared.global_connections.write() =
                Arc::new(Semaphore::new(settings.global_connections));
        }
        *self.shared.settings.write() = settings.clone();
        if old.connections != settings.connections
            || old.global_connections != settings.global_connections
        {
            let ids: Vec<_> = self
                .shared
                .records
                .lock()
                .iter()
                .filter(|r| {
                    r.status == Status::Downloading
                        && (old.global_connections != settings.global_connections
                            || r.spec.connections.is_none())
                })
                .map(|r| r.id.clone())
                .collect();
            for id in ids {
                self.restart(&id);
            }
        }
        self.shared.notify.notify_one();
        state::write_json(&self.shared.dir.join("settings.json"), &settings)
    }

    pub fn add(&self, mut spec: DownloadSpec) -> Result<String> {
        let url = spec.validate()?;
        if let Some(n) = spec.connections {
            spec.connections = Some(clamp_connections(n));
        }
        if let Some(n) = spec.speed_limit
            && n == 0
        {
            spec.speed_limit = None;
        }
        http::headers(&spec)?;
        let settings = self.settings();
        let folder = spec
            .folder
            .clone()
            .unwrap_or_else(|| settings.download_folder.clone());
        fs::create_dir_all(&folder)
            .with_context(|| format!("create download folder {}", folder.display()))?;
        let filename = spec
            .filename
            .as_deref()
            .map(sanitize_filename)
            .unwrap_or_else(|| filename_from_url(&url));
        let path = state::unique_path(&folder, &filename);
        let filename = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("download")
            .to_owned();
        let part = state::part_path(&path);
        let id = Uuid::new_v4().to_string();
        let record = DownloadRecord {
            id: id.clone(),
            spec,
            filename,
            folder,
            path,
            part,
            status: Status::Queued,
            total: None,
            downloaded: 0,
            speed: 0.0,
            eta: None,
            range_supported: false,
            etag: None,
            last_modified: None,
            segments: Vec::new(),
            created_at: now(),
            error: None,
            attempts: 0,
        };
        self.shared.records.lock().push(record);
        self.persist()?;
        self.shared.notify.notify_one();
        Ok(id)
    }

    pub fn pause(&self, id: &str) {
        let mut records = self.shared.records.lock();
        if let Some(r) = records.iter_mut().find(|r| r.id == id)
            && !r.status.terminal()
        {
            r.status = Status::Paused;
            r.speed = 0.0;
            r.eta = None;
        }
        drop(records);
        if let Some(token) = self.shared.running.lock().get(id) {
            token.cancel();
        }
        self.shared.notify.notify_one();
        let _ = self.persist();
    }
    pub fn resume(&self, id: &str) {
        let mut records = self.shared.records.lock();
        if let Some(r) = records.iter_mut().find(|r| r.id == id)
            && matches!(r.status, Status::Paused | Status::Failed)
        {
            if r.status == Status::Failed
                && r.error
                    .as_deref()
                    .is_some_and(|e| e.starts_with("Checksum"))
            {
                r.downloaded = 0;
                r.segments.clear();
                let _ = fs::remove_file(&r.part);
            }
            r.status = Status::Queued;
            r.error = None;
        }
        drop(records);
        self.shared.notify.notify_one();
        let _ = self.persist();
    }
    pub fn restart(&self, id: &str) {
        if let Some(token) = self.shared.running.lock().get(id) {
            token.cancel();
        }
        if let Some(r) = self.shared.records.lock().iter_mut().find(|r| r.id == id) {
            r.status = Status::Queued;
            r.error = None;
        }
        self.shared.notify.notify_one();
        let _ = self.persist();
    }
    pub fn remove(&self, id: &str, delete_file: bool) {
        self.pause(id);
        let mut records = self.shared.records.lock();
        if let Some(i) = records.iter().position(|r| r.id == id) {
            let r = records.remove(i);
            if delete_file {
                let _ = fs::remove_file(&r.part);
                let _ = fs::remove_file(&r.path);
            }
        }
        drop(records);
        self.shared.speeds.lock().remove(id);
        self.shared.file_limits.lock().remove(id);
        self.shared.notify.notify_one();
        let _ = self.persist();
    }
    pub fn pause_all(&self) {
        let ids: Vec<_> = self
            .shared
            .records
            .lock()
            .iter()
            .filter(|r| {
                matches!(
                    r.status,
                    Status::Downloading | Status::Queued | Status::Verifying
                )
            })
            .map(|r| r.id.clone())
            .collect();
        for id in ids {
            self.pause(&id);
        }
    }
    pub fn resume_all(&self) {
        let ids: Vec<_> = self
            .shared
            .records
            .lock()
            .iter()
            .filter(|r| r.status == Status::Paused)
            .map(|r| r.id.clone())
            .collect();
        for id in ids {
            self.resume(&id);
        }
    }
    pub fn set_download_options(
        &self,
        id: &str,
        connections: Option<usize>,
        speed: Option<u64>,
    ) -> Result<()> {
        if let Some(n) = connections
            && !(1..=64).contains(&n)
        {
            bail!("connections must be between 1 and 64");
        }
        if speed == Some(0) {
            bail!("speed limit must be positive");
        }
        let mut restart = false;
        {
            let mut records = self.shared.records.lock();
            if let Some(r) = records.iter_mut().find(|r| r.id == id) {
                r.spec.connections = connections;
                r.spec.speed_limit = speed;
                restart = r.status == Status::Downloading;
            } else {
                bail!("download not found");
            }
        }
        if restart {
            self.restart(id);
        }
        self.persist()
    }

    pub fn start(&self) {
        if self.shared.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let engine = self.clone();
        tokio::spawn(async move {
            loop {
                engine.schedule();
                tokio::select! { _=engine.shared.notify.notified()=>{}, _=sleep(Duration::from_millis(500))=>{} }
                if engine.shared.dirty.swap(false, Ordering::Relaxed) {
                    let _ = engine.persist();
                }
            }
        });
    }

    fn schedule(&self) {
        let max = self.settings().max_concurrent;
        let mut running = self.shared.running.lock();
        let available = max.saturating_sub(running.len());
        if available == 0 {
            return;
        }
        let mut records = self.shared.records.lock();
        let ids: Vec<_> = records
            .iter()
            .filter(|r| r.status == Status::Queued && !running.contains_key(&r.id))
            .take(available)
            .map(|r| r.id.clone())
            .collect();
        let scheduled = !ids.is_empty();
        for id in ids {
            if let Some(r) = records.iter_mut().find(|r| r.id == id) {
                r.status = Status::Downloading;
                r.error = None;
            }
            let token = CancellationToken::new();
            running.insert(id.clone(), token.clone());
            let engine = self.clone();
            tokio::spawn(async move {
                let result = engine.download(&id, &token).await;
                engine.finish(&id, &token, result);
            });
        }
        drop(records);
        drop(running);
        if scheduled {
            self.shared.dirty.store(true, Ordering::Relaxed);
        }
    }

    pub fn persist(&self) -> Result<()> {
        let records = self.shared.records.lock().clone();
        state::write_json(&self.shared.dir.join("downloads.json"), &records)
    }

    fn finish(&self, id: &str, token: &CancellationToken, result: Result<()>) {
        let cancelled = token.is_cancelled();
        let mut records = self.shared.records.lock();
        if let Some(r) = records.iter_mut().find(|r| r.id == id) {
            if cancelled {
                if matches!(r.status, Status::Downloading | Status::Verifying) {
                    r.status = Status::Paused;
                }
            } else if let Err(e) = result {
                r.status = Status::Failed;
                r.error = Some(format!("{e:#}"));
            } else if r.status != Status::Completed {
                r.status = Status::Completed;
                r.error = None;
                r.speed = 0.0;
            }
        }
        drop(records);
        self.shared.running.lock().remove(id);
        self.shared.speeds.lock().remove(id);
        self.shared.file_limits.lock().remove(id);
        self.shared.notify.notify_one();
        let _ = self.persist();
    }

    async fn download(&self, id: &str, token: &CancellationToken) -> Result<()> {
        let mut record = self.get(id).context("download not found")?;
        let client = self.client();
        let mut probe = None;
        let mut last = None;
        for attempt in 0..=self.settings().retries {
            if token.is_cancelled() {
                return Ok(());
            }
            match tokio::select! { _=token.cancelled()=>return Ok(()), result=http::probe(&client,&record.spec)=>result }
            {
                Ok(value) => {
                    probe = Some(value);
                    break;
                }
                Err(e) => {
                    last = Some(e);
                    if attempt < self.settings().retries {
                        tokio::select! { _=token.cancelled()=>return Ok(()), _=sleep(Duration::from_millis((200u64<<attempt.min(6)).min(10_000)))=>{} }
                    }
                }
            }
        }
        let probe = probe.ok_or_else(|| last.unwrap_or_else(|| anyhow::anyhow!("probe failed")))?;
        if token.is_cancelled() {
            return Ok(());
        }
        {
            let mut records = self.shared.records.lock();
            let r = records
                .iter_mut()
                .find(|r| r.id == id)
                .context("download disappeared")?;
            if !r.spec.filename.is_some()
                && r.filename == filename_from_url(&record.spec.validate()?)
                && let Some(name) = probe.filename.as_deref()
            {
                let new = state::unique_path(&r.folder, name);
                if new != r.path && !r.part.exists() {
                    r.path = new;
                    r.part = state::part_path(&r.path);
                    r.filename = r
                        .path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("download")
                        .to_owned();
                }
            }
            if (r.total.is_some() && probe.total.is_some() && r.total != probe.total)
                || (r.etag.is_some() && probe.etag.is_some() && r.etag != probe.etag)
                || (r.last_modified.is_some()
                    && probe.last_modified.is_some()
                    && r.last_modified != probe.last_modified)
            {
                r.downloaded = 0;
                r.segments.clear();
                let _ = fs::remove_file(&r.part);
            }
            r.total = probe.total;
            r.range_supported = probe.ranges;
            r.etag = probe.etag.clone();
            r.last_modified = probe.last_modified.clone();
            record = r.clone();
        }
        fs::create_dir_all(&record.folder)?;
        if record.downloaded > 0
            && (!record.part.exists()
                || fs::metadata(&record.part).is_ok_and(|m| {
                    m.len() < record.downloaded
                        || (!record.segments.is_empty()
                            && record.total.is_some_and(|total| m.len() < total))
                }))
        {
            self.reset(id);
            record.downloaded = 0;
            record.segments.clear();
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&record.part)?;
        if let Some(total) = record.total {
            if file.metadata()?.len() < total {
                file.set_len(total)?;
            }
        }
        if record.total == Some(0) {
            return self.complete(id, &file, token).await;
        }
        if record.range_supported
            && let Some(total) = record.total
        {
            if record.segments.is_empty() {
                if record.downloaded > 0 {
                    file.set_len(0)?;
                    file.set_len(total)?;
                    self.reset(id);
                }
                let segments =
                    ranges::initial(total, record.effective_connections(&self.settings()));
                let mut records = self.shared.records.lock();
                if let Some(r) = records.iter_mut().find(|r| r.id == id) {
                    r.segments = segments;
                }
                drop(records);
            }
            self.segmented(id, &record, &probe.url, &file, token)
                .await?;
        } else {
            self.single(id, &record, &probe.url, &file, token).await?;
        }
        self.complete(id, &file, token).await
    }

    fn reset(&self, id: &str) {
        if let Some(r) = self.shared.records.lock().iter_mut().find(|r| r.id == id) {
            r.downloaded = 0;
            r.segments.clear();
        }
    }

    async fn segmented(
        &self,
        id: &str,
        record: &DownloadRecord,
        url: &url::Url,
        file: &File,
        token: &CancellationToken,
    ) -> Result<()> {
        let settings = self.settings();
        let count = record
            .effective_connections(&settings)
            .min(settings.global_connections);
        let mut workers = JoinSet::new();
        let retries = settings.retries;
        let stop = token.child_token();
        for worker in 0..count {
            let engine = self.clone();
            let id = id.to_owned();
            let record = record.clone();
            let url = url.clone();
            let file = file.try_clone()?;
            let token = stop.clone();
            workers.spawn(async move {
                engine
                    .worker(&id, worker, &record, &url, &file, &token, retries)
                    .await
            });
        }
        let mut failure = None;
        while let Some(worker) = workers.join_next().await {
            match worker {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    if failure.is_none() {
                        failure = Some(e);
                    }
                    stop.cancel();
                }
                Err(e) => {
                    if failure.is_none() {
                        failure = Some(anyhow::anyhow!(e));
                    }
                    stop.cancel();
                }
            }
        }
        if let Some(error) = failure {
            if token.is_cancelled() {
                return Ok(());
            }
            if error.to_string() == "RANGES_IGNORED" {
                self.reset(id);
                file.set_len(0)?;
                if let Some(r) = self.shared.records.lock().iter_mut().find(|r| r.id == id) {
                    r.range_supported = false;
                }
                let mut single = record.clone();
                single.downloaded = 0;
                single.segments.clear();
                single.range_supported = false;
                return self.single(id, &single, url, file, token).await;
            }
            return Err(error);
        }
        if token.is_cancelled() {
            return Ok(());
        }
        if !self
            .shared
            .records
            .lock()
            .iter()
            .find(|r| r.id == id)
            .is_some_and(|r| ranges::complete(&r.segments))
        {
            bail!("download interrupted");
        }
        Ok(())
    }

    async fn worker(
        &self,
        id: &str,
        worker: usize,
        record: &DownloadRecord,
        url: &url::Url,
        file: &File,
        token: &CancellationToken,
        retries: usize,
    ) -> Result<()> {
        loop {
            if token.is_cancelled() {
                return Ok(());
            }
            let (index, start, end) = {
                let mut records = self.shared.records.lock();
                let r = records
                    .iter_mut()
                    .find(|r| r.id == id)
                    .context("download disappeared")?;
                let index = ranges::claim(&mut r.segments, worker)
                    .or_else(|| ranges::steal(&mut r.segments, worker));
                if let Some(i) = index {
                    let s = &r.segments[i];
                    (i, s.next, s.end)
                } else {
                    drop(records);
                    return Ok(());
                }
            };
            if start >= end {
                continue;
            }
            let mut attempt = 0;
            loop {
                if token.is_cancelled() {
                    return Ok(());
                }
                let current = {
                    let records = self.shared.records.lock();
                    let r = records
                        .iter()
                        .find(|r| r.id == id)
                        .context("download disappeared")?;
                    r.segments.get(index).map(|s| s.next).unwrap_or(start)
                };
                let result = self
                    .range(id, worker, index, current, end, record, url, file, token)
                    .await;
                match result {
                    Ok(()) => break,
                    Err(e) => {
                        if token.is_cancelled() {
                            return Ok(());
                        }
                        if e.to_string() == "RANGES_IGNORED" {
                            return Err(e);
                        }
                        attempt += 1;
                        if attempt > retries {
                            return Err(e);
                        }
                        let delay = Duration::from_millis((200u64 << attempt.min(6)).min(10_000));
                        tokio::select! { _=token.cancelled()=>return Ok(()), _=sleep(delay)=>{} }
                    }
                }
            }
        }
    }

    async fn range(
        &self,
        id: &str,
        worker: usize,
        index: usize,
        mut offset: u64,
        end: u64,
        record: &DownloadRecord,
        url: &url::Url,
        file: &File,
        token: &CancellationToken,
    ) -> Result<()> {
        let semaphore = self.shared.global_connections.read().clone();
        let _permit = tokio::select! { _=token.cancelled()=>return Ok(()), permit=semaphore.acquire()=>permit.context("connection pool closed")? };
        let response = http::range_request(
            &self.client(),
            &record.spec,
            url,
            offset,
            end,
            record.etag.as_deref(),
            record.last_modified.as_deref(),
        )?
        .send()
        .await
        .context("range request")?;
        if !http::validate_range(&response, offset)? {
            bail!("RANGES_IGNORED");
        }
        let mut stream = response.bytes_stream();
        let mut received = 0u64;
        while let Some(chunk) =
            tokio::select! { _=token.cancelled()=>return Ok(()), chunk=stream.next()=>chunk }
        {
            let chunk = chunk.context("read range")?;
            let mut data = &chunk[..];
            while !data.is_empty() {
                if token.is_cancelled() {
                    return Ok(());
                }
                let (limit, position) = {
                    let records = self.shared.records.lock();
                    let r = records
                        .iter()
                        .find(|r| r.id == id)
                        .context("download disappeared")?;
                    let s = r.segments.get(index).context("segment disappeared")?;
                    (s.end, s.next)
                };
                if position >= limit {
                    return Ok(());
                }
                let n = data.len().min((limit - position) as usize);
                let n = self.chunk_size(id, n);
                if !self.throttle(id, n, token).await {
                    return Ok(());
                }
                let written = self.commit(id, index, position, &data[..n], file, worker)?;
                if written == 0 {
                    return Ok(());
                }
                offset = position + written as u64;
                received += written as u64;
                data = &data[written..];
                if offset >= end {
                    return Ok(());
                }
            }
        }
        let (current, limit) = {
            let records = self.shared.records.lock();
            let r = records
                .iter()
                .find(|r| r.id == id)
                .context("download disappeared")?;
            let s = r.segments.get(index).context("segment disappeared")?;
            (s.next, s.end)
        };
        if current >= limit {
            return Ok(());
        }
        if offset < end {
            let mut records = self.shared.records.lock();
            let r = records
                .iter_mut()
                .find(|r| r.id == id)
                .context("download disappeared")?;
            if let Some(s) = r.segments.get_mut(index)
                && s.next < s.end
            {
                s.owner = None;
            }
            drop(records);
            bail!("range ended early ({received} bytes)");
        }
        Ok(())
    }

    async fn single(
        &self,
        id: &str,
        record: &DownloadRecord,
        url: &url::Url,
        file: &File,
        token: &CancellationToken,
    ) -> Result<()> {
        let mut offset = record.downloaded;
        if record.total.is_some_and(|total| offset >= total) {
            return Ok(());
        }
        let mut attempt = 0;
        let retries = self.settings().retries;
        loop {
            if token.is_cancelled() {
                return Ok(());
            }
            let semaphore = self.shared.global_connections.read().clone();
            let permit = tokio::select! { _=token.cancelled()=>return Ok(()), permit=semaphore.acquire()=>permit.context("connection pool closed")? };
            let mut request = self
                .client()
                .get(url.clone())
                .headers(http::headers(&record.spec)?);
            if offset > 0 {
                request = request.header(reqwest::header::RANGE, format!("bytes={offset}-"));
            }
            let response = request.send().await;
            let result = match response {
                Ok(response) => 'response: {
                    if response.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && offset > 0
                    {
                        file.set_len(0)?;
                        if let Some(total) = record.total {
                            file.set_len(total)?;
                        }
                        offset = 0;
                        self.reset(id);
                        Err(anyhow::anyhow!("server rejected resume; restarting"))
                    } else if !response.status().is_success() {
                        Err(anyhow::anyhow!("HTTP {}", response.status()))
                    } else {
                        if offset > 0 && response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
                            file.set_len(0)?;
                            if let Some(total) = record.total {
                                file.set_len(total)?;
                            }
                            offset = 0;
                            self.reset(id);
                        }
                        if offset > 0 && response.status() == reqwest::StatusCode::PARTIAL_CONTENT {
                            match http::validate_range(&response, offset) {
                                Ok(true) => {}
                                Ok(false) => {
                                    file.set_len(0)?;
                                    if let Some(total) = record.total {
                                        file.set_len(total)?;
                                    }
                                    offset = 0;
                                    self.reset(id);
                                }
                                Err(_) => {
                                    file.set_len(0)?;
                                    if let Some(total) = record.total {
                                        file.set_len(total)?;
                                    }
                                    offset = 0;
                                    self.reset(id);
                                    break 'response Err(anyhow::anyhow!(
                                        "range start mismatch; restarting"
                                    ));
                                }
                            }
                        }
                        let mut stream = response.bytes_stream();
                        let mut failure = None;
                        while let Some(chunk) = tokio::select! { _=token.cancelled()=>return Ok(()), chunk=stream.next()=>chunk }
                        {
                            match chunk {
                                Ok(chunk) => {
                                    let mut data = &chunk[..];
                                    while !data.is_empty() {
                                        let n = self.chunk_size(id, data.len());
                                        if !self.throttle(id, n, token).await {
                                            return Ok(());
                                        }
                                        write_at(file, offset, &data[..n])?;
                                        offset += n as u64;
                                        self.progress(id, n as u64);
                                        data = &data[n..];
                                    }
                                }
                                Err(e) => {
                                    failure = Some(e);
                                    break;
                                }
                            }
                        }
                        if let Some(e) = failure {
                            Err(e.into())
                        } else {
                            Ok(())
                        }
                    }
                }
                Err(e) => Err(e.into()),
            };
            drop(permit);
            match result {
                Ok(()) => {
                    if let Some(total) = record.total
                        && offset < total
                    {
                        attempt += 1;
                        if attempt > retries {
                            bail!("server ended early: {offset} of {total} bytes");
                        }
                    } else {
                        if record.total.is_some_and(|total| offset > total) {
                            bail!("server returned more bytes than advertised");
                        }
                        if let Some(r) = self.shared.records.lock().iter_mut().find(|r| r.id == id)
                        {
                            r.total = Some(offset);
                        }
                        return Ok(());
                    }
                }
                Err(e) => {
                    if e.to_string() == "server rejected resume; restarting"
                        || e.to_string() == "range start mismatch; restarting"
                    {
                        continue;
                    }
                    attempt += 1;
                    if attempt > retries {
                        return Err(e);
                    }
                }
            }
            let delay = Duration::from_millis((200u64 << attempt.min(6)).min(10_000));
            tokio::select! { _=token.cancelled()=>return Ok(()), _=sleep(delay)=>{} }
        }
    }

    fn chunk_size(&self, id: &str, n: usize) -> usize {
        let global = self.settings().global_speed_limit;
        let per = self
            .shared
            .records
            .lock()
            .iter()
            .find(|r| r.id == id)
            .and_then(|r| r.spec.speed_limit);
        let rate = global.into_iter().chain(per).min();
        n.min(ranges::CHUNK).min(
            rate.map(|r| ((r / 10).max(1)).min(ranges::CHUNK as u64) as usize)
                .unwrap_or(ranges::CHUNK),
        )
    }

    async fn throttle(&self, id: &str, n: usize, token: &CancellationToken) -> bool {
        let global = self.settings().global_speed_limit;
        let per = self
            .shared
            .records
            .lock()
            .iter()
            .find(|r| r.id == id)
            .and_then(|r| r.spec.speed_limit);
        if !limiter::wait(&self.shared.global_limit, n, global, token).await {
            return false;
        }
        if let Some(rate) = per {
            let limiter = {
                let mut map = self.shared.file_limits.lock();
                map.entry(id.to_owned())
                    .or_insert_with(|| Arc::new(Mutex::new(Limiter::default())))
                    .clone()
            };
            return limiter::wait(&limiter, n, Some(rate), token).await;
        }
        true
    }

    fn commit(
        &self,
        id: &str,
        index: usize,
        position: u64,
        data: &[u8],
        file: &File,
        worker: usize,
    ) -> Result<usize> {
        let mut records = self.shared.records.lock();
        let r = records
            .iter_mut()
            .find(|r| r.id == id)
            .context("download disappeared")?;
        let s = r.segments.get_mut(index).context("segment disappeared")?;
        if s.owner != Some(worker) {
            return Ok(0);
        }
        if position != s.next {
            return Ok(0);
        }
        let n = data.len().min((s.end - s.next) as usize);
        if n == 0 {
            return Ok(0);
        }
        write_at(file, position, &data[..n])?;
        s.next += n as u64;
        r.downloaded += n as u64;
        if s.next == s.end {
            s.owner = None;
        }
        drop(records);
        self.speed(id, n as u64);
        self.shared.dirty.store(true, Ordering::Relaxed);
        Ok(n)
    }

    fn progress(&self, id: &str, n: u64) {
        if let Some(r) = self.shared.records.lock().iter_mut().find(|r| r.id == id) {
            r.downloaded += n;
        }
        self.speed(id, n);
        self.shared.dirty.store(true, Ordering::Relaxed);
    }
    fn speed(&self, id: &str, _n: u64) {
        let downloaded = self
            .shared
            .records
            .lock()
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.downloaded)
            .unwrap_or(0);
        let mut speeds = self.shared.speeds.lock();
        let speed = speeds.entry(id.to_owned()).or_default();
        let now = Instant::now();
        if let Some((last, bytes)) = speed.last {
            let elapsed = now.duration_since(last).as_secs_f64();
            if elapsed >= 0.35 {
                let sample = downloaded.saturating_sub(bytes) as f64 / elapsed;
                speed.value = if speed.value == 0.0 {
                    sample
                } else {
                    speed.value * 0.65 + sample * 0.35
                };
                speed.last = Some((now, downloaded));
            }
        } else {
            speed.last = Some((now, downloaded));
        }
    }

    async fn complete(&self, id: &str, file: &File, token: &CancellationToken) -> Result<()> {
        if token.is_cancelled() {
            return Ok(());
        }
        let record = self.get(id).context("download disappeared")?;
        if let Some(checksum) = &record.spec.checksum {
            if let Some(r) = self.shared.records.lock().iter_mut().find(|r| r.id == id) {
                r.status = Status::Verifying;
            }
            self.shared.dirty.store(true, Ordering::Relaxed);
            verify(file, checksum, token).await?;
        }
        if token.is_cancelled() {
            return Ok(());
        }
        file.sync_all()?;
        let mut target = record.path.clone();
        if target.exists() {
            target = state::unique_path(&record.folder, &record.filename);
        }
        fs::rename(&record.part, &target)
            .with_context(|| format!("rename {} to {}", record.part.display(), target.display()))?;
        if let Some(r) = self.shared.records.lock().iter_mut().find(|r| r.id == id) {
            r.path = target;
            r.part = state::part_path(&r.path);
            r.status = Status::Completed;
            r.downloaded = r.total.unwrap_or(r.downloaded);
            r.error = None;
        }
        Ok(())
    }
}

fn write_at(file: &File, offset: u64, data: &[u8]) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut written = 0;
        while written < data.len() {
            let n = file.seek_write(&data[written..], offset + written as u64)?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            written += n;
        }
        Ok(())
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        let mut written = 0;
        while written < data.len() {
            let n = file.write_at(&data[written..], offset + written as u64)?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            written += n;
        }
        Ok(())
    }
}

async fn verify(file: &File, checksum: &Checksum, token: &CancellationToken) -> Result<()> {
    let mut file = tokio::fs::File::from_std(file.try_clone()?);
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    file.seek(io::SeekFrom::Start(0)).await?;
    let mut buffer = vec![0u8; 256 * 1024];
    let actual = match checksum {
        Checksum::Sha256(_) => {
            let mut hash = Sha256::new();
            loop {
                if token.is_cancelled() {
                    return Ok(());
                }
                let n = file.read(&mut buffer).await?;
                if n == 0 {
                    break;
                }
                hash.update(&buffer[..n]);
            }
            hex::encode(hash.finalize())
        }
        Checksum::Md5(_) => {
            let mut hash = Md5::new();
            loop {
                if token.is_cancelled() {
                    return Ok(());
                }
                let n = file.read(&mut buffer).await?;
                if n == 0 {
                    break;
                }
                Md5Digest::update(&mut hash, &buffer[..n]);
            }
            hex::encode(hash.finalize())
        }
    };
    let expected = match checksum {
        Checksum::Sha256(s) | Checksum::Md5(s) => s,
    };
    if &actual != expected {
        bail!("Checksum mismatch: expected {expected}, got {actual}");
    }
    Ok(())
}
