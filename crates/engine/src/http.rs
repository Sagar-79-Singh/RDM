use crate::model::{DownloadSpec, filename_from_disposition};
use anyhow::{Context, Result, bail};
use reqwest::{
    Client, StatusCode,
    header::{
        ACCEPT_ENCODING, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, COOKIE, ETAG,
        HeaderMap, HeaderName, HeaderValue, IF_RANGE, LAST_MODIFIED, RANGE, USER_AGENT,
    },
};
use std::{collections::BTreeMap, time::Duration};
use url::Url;

#[derive(Debug, Clone)]
pub struct Probe {
    pub total: Option<u64>,
    pub ranges: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub filename: Option<String>,
    pub url: Url,
}

pub fn client(proxy: Option<&str>) -> Result<Client> {
    let mut b = Client::builder()
        .user_agent("RDM/0.1 (Rusty Download Manager)")
        .redirect(reqwest::redirect::Policy::limited(10))
        .cookie_store(true)
        .pool_max_idle_per_host(64)
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(45))
        .tcp_nodelay(true);
    if let Some(proxy) = proxy {
        b = b.proxy(reqwest::Proxy::all(proxy).context("invalid proxy URL")?);
    }
    b.build().context("create HTTP client")
}

pub fn headers(spec: &DownloadSpec) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    for (key, value) in &spec.headers {
        let name = HeaderName::from_bytes(key.as_bytes())
            .with_context(|| format!("invalid header name: {key}"))?;
        if matches!(
            name.as_str(),
            "range"
                | "if-range"
                | "accept-encoding"
                | "host"
                | "content-length"
                | "transfer-encoding"
        ) {
            bail!("header {key} is managed by RDM");
        }
        headers.insert(
            name,
            HeaderValue::from_str(value).with_context(|| format!("invalid header value: {key}"))?,
        );
    }
    if let Some(cookie) = &spec.cookies {
        headers.insert(
            COOKIE,
            HeaderValue::from_str(cookie).context("invalid cookie header")?,
        );
    }
    headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    if !headers.contains_key(USER_AGENT) {
        headers.insert(
            USER_AGENT,
            HeaderValue::from_static("RDM/0.1 (Rusty Download Manager)"),
        );
    }
    Ok(headers)
}

fn header(headers: &HeaderMap, name: HeaderName) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}
fn length(headers: &HeaderMap) -> Option<u64> {
    header(headers, CONTENT_LENGTH).and_then(|s| s.parse().ok())
}
fn range_total(value: &str) -> Option<(u64, u64, u64)> {
    let value = value.trim();
    if !value
        .get(..6)
        .is_some_and(|v| v.eq_ignore_ascii_case("bytes "))
    {
        return None;
    }
    let value = &value[6..];
    let (range, total) = value.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    Some((start.parse().ok()?, end.parse().ok()?, total.parse().ok()?))
}

pub async fn probe(client: &Client, spec: &DownloadSpec) -> Result<Probe> {
    let url = spec.validate()?;
    let headers = headers(spec)?;
    let mut out = Probe {
        url: url.clone(),
        total: None,
        ranges: false,
        etag: None,
        last_modified: None,
        filename: None,
    };
    let head = client
        .head(url.clone())
        .headers(headers.clone())
        .send()
        .await;
    if let Ok(response) = head
        && response.status().is_success()
    {
        out.url = response.url().clone();
        out.total = length(response.headers());
        out.etag = header(response.headers(), ETAG);
        out.last_modified = header(response.headers(), LAST_MODIFIED);
        out.filename = header(response.headers(), CONTENT_DISPOSITION)
            .and_then(|s| filename_from_disposition(&s));
        if let Some(value) = header(response.headers(), CONTENT_RANGE)
            && let Some((_, _, total)) = range_total(&value)
        {
            out.total = Some(total);
            out.ranges = true;
        }
        if header(response.headers(), HeaderName::from_static("accept-ranges"))
            .is_some_and(|v| v.eq_ignore_ascii_case("bytes"))
        {
            out.ranges = true;
        }
        if out.total == Some(0) {
            return Ok(out);
        }
    }
    let mut request = client.get(out.url.clone()).headers(headers);
    request = request.header(RANGE, "bytes=0-0");
    let response = request.send().await.context("probe download URL")?;
    if !response.status().is_success() {
        bail!("HTTP {}", response.status());
    }
    out.url = response.url().clone();
    out.etag = header(response.headers(), ETAG).or(out.etag);
    out.last_modified = header(response.headers(), LAST_MODIFIED).or(out.last_modified);
    out.filename = header(response.headers(), CONTENT_DISPOSITION)
        .and_then(|s| filename_from_disposition(&s))
        .or(out.filename);
    if response.status() == StatusCode::PARTIAL_CONTENT {
        if let Some(value) = header(response.headers(), CONTENT_RANGE)
            && let Some((start, _, total)) = range_total(&value)
            && start == 0
        {
            out.total = Some(total);
            out.ranges = true;
        } else {
            out.ranges = false;
            out.total = length(response.headers()).or(out.total);
        }
    } else {
        out.ranges = false;
        out.total = length(response.headers()).or(out.total);
    }
    Ok(out)
}

pub fn range_request(
    client: &Client,
    spec: &DownloadSpec,
    url: &Url,
    start: u64,
    end: u64,
    etag: Option<&str>,
    modified: Option<&str>,
) -> Result<reqwest::RequestBuilder> {
    let mut request = client
        .get(url.clone())
        .headers(headers(spec)?)
        .header(RANGE, format!("bytes={start}-{}", end - 1));
    if let Some(etag) = etag {
        request = request.header(IF_RANGE, etag);
    } else if let Some(modified) = modified {
        request = request.header(IF_RANGE, modified);
    }
    Ok(request)
}

pub fn validate_range(response: &reqwest::Response, start: u64) -> Result<bool> {
    if response.status() == StatusCode::PARTIAL_CONTENT {
        let Some(value) = header(response.headers(), CONTENT_RANGE) else {
            return Ok(false);
        };
        let Some((actual, _, _)) = range_total(&value) else {
            return Ok(false);
        };
        if actual != start {
            bail!("server returned range {actual}, expected {start}");
        }
        return Ok(true);
    }
    if response.status() == StatusCode::OK {
        return Ok(false);
    }
    if response.status() == StatusCode::RANGE_NOT_SATISFIABLE {
        bail!("HTTP 416: range no longer available");
    }
    if !response.status().is_success() {
        bail!("HTTP {}", response.status());
    }
    Ok(false)
}
