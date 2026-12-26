use rdm_engine::{Checksum, DownloadSpec, Engine, Status};
use sha2::{Digest, Sha256};
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
    time::{sleep, timeout},
};

struct Server {
    addr: SocketAddr,
    task: JoinHandle<()>,
    ranges: Arc<AtomicUsize>,
}
impl Server {
    async fn start(data: Vec<u8>, ranges: bool) -> Self {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let data = Arc::new(data);
        let count = Arc::new(AtomicUsize::new(0));
        let counter = count.clone();
        let task = tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let data = data.clone();
                let counter = counter.clone();
                tokio::spawn(async move {
                    serve(stream, &data, ranges, &counter).await;
                });
            }
        });
        Self {
            addr,
            task,
            ranges: count,
        }
    }
    fn url(&self) -> String {
        format!("http://{}/fixture.bin", self.addr)
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(mut stream: TcpStream, data: &[u8], ranges: bool, count: &AtomicUsize) {
    let mut request = Vec::new();
    let mut buffer = [0u8; 1024];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut buffer).await.unwrap_or(0);
        if n == 0 {
            return;
        }
        request.extend_from_slice(&buffer[..n]);
        if request.len() > 16_384 {
            return;
        }
    }
    let request = String::from_utf8_lossy(&request);
    let head = request.starts_with("HEAD ");
    let range = request.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case("range").then_some(value.trim())
    });
    let (status, start, end) =
        if ranges && let Some(value) = range.and_then(|v| v.strip_prefix("bytes=")) {
            count.fetch_add(1, Ordering::Relaxed);
            let (start, end) = value.split_once('-').unwrap();
            let start = start.parse::<usize>().unwrap_or(0);
            let end = end
                .parse::<usize>()
                .ok()
                .unwrap_or(data.len().saturating_sub(1))
                .min(data.len().saturating_sub(1));
            ("206 Partial Content", start, end + 1)
        } else {
            ("200 OK", 0, data.len())
        };
    let mut headers = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\nETag: \"fixture-v1\"\r\nContent-Disposition: attachment; filename=fixture.bin\r\n",
        end - start
    );
    if ranges {
        headers.push_str("Accept-Ranges: bytes\r\n");
    }
    if status.starts_with("206") {
        headers.push_str(&format!(
            "Content-Range: bytes {start}-{}/{}\r\n",
            end - 1,
            data.len()
        ));
    }
    headers.push_str("\r\n");
    if stream.write_all(headers.as_bytes()).await.is_err() {
        return;
    }
    if !head {
        let _ = stream.write_all(&data[start..end]).await;
    }
}

async fn wait(engine: &Engine, id: &str) -> rdm_engine::DownloadRecord {
    timeout(Duration::from_secs(15), async {
        loop {
            let record = engine.get(id).unwrap();
            if matches!(record.status, Status::Completed | Status::Failed) {
                return record;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("download timed out")
}
fn data(size: usize) -> Vec<u8> {
    (0..size).map(|i| ((i * 31 + i / 13) % 251) as u8).collect()
}

#[tokio::test]
async fn segmented_download_verifies_and_persists() {
    let data = data(2 * 1024 * 1024 + 17);
    let server = Server::start(data.clone(), true).await;
    let temp = tempfile::tempdir().unwrap();
    let engine = Engine::new(temp.path().join("state")).unwrap();
    engine.start();
    let mut spec = DownloadSpec::new(server.url());
    spec.folder = Some(temp.path().join("files"));
    spec.connections = Some(8);
    spec.checksum = Some(Checksum::Sha256(hex::encode(Sha256::digest(&data))));
    let id = engine.add(spec).unwrap();
    let record = wait(&engine, &id).await;
    assert_eq!(record.status, Status::Completed, "{:?}", record.error);
    assert!(record.range_supported);
    assert!(server.ranges.load(Ordering::Relaxed) >= 2);
    assert_eq!(std::fs::read(&record.path).unwrap(), data);
    let restored = Engine::new(temp.path().join("state")).unwrap();
    assert_eq!(restored.get(&id).unwrap().status, Status::Completed);
}

#[tokio::test]
async fn fallback_uses_single_connection() {
    let data = data(128 * 1024 + 3);
    let server = Server::start(data.clone(), false).await;
    let temp = tempfile::tempdir().unwrap();
    let engine = Engine::new(temp.path().join("state")).unwrap();
    engine.start();
    let mut spec = DownloadSpec::new(server.url());
    spec.folder = Some(temp.path().join("files"));
    spec.connections = Some(16);
    let id = engine.add(spec).unwrap();
    let record = wait(&engine, &id).await;
    assert_eq!(record.status, Status::Completed, "{:?}", record.error);
    assert!(!record.range_supported);
    assert_eq!(std::fs::read(&record.path).unwrap(), data);
}

#[tokio::test]
async fn pause_and_resume_preserves_bytes() {
    let data = data(1024 * 1024 + 7);
    let server = Server::start(data.clone(), true).await;
    let temp = tempfile::tempdir().unwrap();
    let engine = Engine::new(temp.path().join("state")).unwrap();
    engine.start();
    let mut spec = DownloadSpec::new(server.url());
    spec.folder = Some(temp.path().join("files"));
    spec.connections = Some(4);
    spec.speed_limit = Some(256 * 1024);
    let id = engine.add(spec).unwrap();
    timeout(Duration::from_secs(5), async {
        loop {
            let record = engine.get(&id).unwrap();
            if record.downloaded > 0 {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("download never started");
    engine.pause(&id);
    timeout(Duration::from_secs(3), async {
        loop {
            if engine.get(&id).unwrap().status == Status::Paused {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("download did not pause");
    assert!(engine.get(&id).unwrap().part.exists());
    engine.resume(&id);
    let record = wait(&engine, &id).await;
    assert_eq!(record.status, Status::Completed, "{:?}", record.error);
    assert_eq!(std::fs::read(&record.path).unwrap(), data);
}

#[tokio::test]
async fn checksum_failure_keeps_partial_file() {
    let data = data(64 * 1024);
    let server = Server::start(data, true).await;
    let temp = tempfile::tempdir().unwrap();
    let engine = Engine::new(temp.path().join("state")).unwrap();
    engine.start();
    let mut spec = DownloadSpec::new(server.url());
    spec.folder = Some(temp.path().join("files"));
    spec.checksum = Some(Checksum::Sha256("0".repeat(64)));
    let id = engine.add(spec).unwrap();
    let record = wait(&engine, &id).await;
    assert_eq!(record.status, Status::Failed);
    assert!(record.error.unwrap().contains("Checksum mismatch"));
    assert!(record.part.exists());
}
