use anyhow::{Context, Result};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rdm_engine::{DownloadSpec, Engine};
use rdm_runner::{CommandRunner, RunOptions};
use serde::{Deserialize, Serialize};
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone)]
pub struct Bridge {
    pub engine: Engine,
    pub runner: CommandRunner,
    pub token: String,
    pub show: Arc<AtomicBool>,
    pub online: Arc<AtomicBool>,
}
#[derive(Deserialize)]
struct CommandRequest {
    command: String,
    #[serde(default)]
    admin: bool,
    #[serde(default = "default_true")]
    winget_accelerator: bool,
    #[serde(default)]
    accelerate_urls: bool,
}
fn default_true() -> bool {
    true
}

#[derive(Serialize)]
struct Id {
    id: String,
}

fn auth(state: &Bridge, headers: &HeaderMap) -> bool {
    let supplied = headers
        .get("x-rdm-token")
        .or_else(|| headers.get(header::AUTHORIZATION))
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let supplied = supplied.strip_prefix("Bearer ").unwrap_or(supplied);
    supplied.len() == state.token.len()
        && supplied
            .as_bytes()
            .iter()
            .zip(state.token.as_bytes())
            .fold(0u8, |a, (x, y)| a | (x ^ y))
            == 0
}
fn cors(mut response: Response) -> Response {
    let h = response.headers_mut();
    h.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("content-type, authorization, x-rdm-token"),
    );
    h.insert(
        header::HeaderName::from_static("access-control-allow-private-network"),
        HeaderValue::from_static("true"),
    );
    response
}
async fn health() -> Response {
    cors(
        Json(serde_json::json!({"ok":true,"app":"RDM","version":env!("CARGO_PKG_VERSION")}))
            .into_response(),
    )
}
async fn options() -> Response {
    cors(StatusCode::NO_CONTENT.into_response())
}
async fn add(
    State(state): State<Bridge>,
    headers: HeaderMap,
    Json(spec): Json<DownloadSpec>,
) -> Response {
    if !auth(&state, &headers) {
        return cors(StatusCode::UNAUTHORIZED.into_response());
    }
    match state.engine.add(spec) {
        Ok(id) => {
            state.engine.start();
            cors(Json(Id { id }).into_response())
        }
        Err(e) => cors((StatusCode::BAD_REQUEST, e.to_string()).into_response()),
    }
}
async fn download(
    State(state): State<Bridge>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if !auth(&state, &headers) {
        return cors(StatusCode::UNAUTHORIZED.into_response());
    }
    match state.engine.get(&id) {
        Some(r) => cors(Json(r).into_response()),
        None => cors(StatusCode::NOT_FOUND.into_response()),
    }
}
async fn command(
    State(state): State<Bridge>,
    headers: HeaderMap,
    Json(req): Json<CommandRequest>,
) -> Response {
    if !auth(&state, &headers) {
        return cors(StatusCode::UNAUTHORIZED.into_response());
    }
    if req.command.trim().is_empty() {
        return cors(StatusCode::BAD_REQUEST.into_response());
    }
    let id = state.runner.start(
        req.command,
        RunOptions {
            admin: req.admin,
            winget_accelerator: req.winget_accelerator,
            accelerate_urls: req.accelerate_urls,
        },
    );
    cors(Json(Id { id }).into_response())
}
async fn command_get(
    State(state): State<Bridge>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if !auth(&state, &headers) {
        return cors(StatusCode::UNAUTHORIZED.into_response());
    }
    match state.runner.get(&id) {
        Some(r) => cors(Json(r).into_response()),
        None => cors(StatusCode::NOT_FOUND.into_response()),
    }
}
async fn status(State(state): State<Bridge>, headers: HeaderMap) -> Response {
    if !auth(&state, &headers) {
        return cors(StatusCode::UNAUTHORIZED.into_response());
    }
    cors(Json(serde_json::json!({"downloads":state.engine.snapshot().len(),"speed":state.engine.total_speed()})).into_response())
}
async fn show(State(state): State<Bridge>, headers: HeaderMap) -> Response {
    if !auth(&state, &headers) {
        return cors(StatusCode::UNAUTHORIZED.into_response());
    }
    state.show.store(true, Ordering::Relaxed);
    cors(StatusCode::NO_CONTENT.into_response())
}

pub async fn serve(state: Bridge, port: u16) -> Result<()> {
    let online = state.online.clone();
    let router = Router::new()
        .route("/health", get(health))
        .route("/downloads", post(add).options(options))
        .route("/downloads/:id", get(download).options(options))
        .route("/commands", post(command).options(options))
        .route("/commands/:id", get(command_get).options(options))
        .route("/status", get(status).options(options))
        .route("/show", post(show).options(options))
        .with_state(state);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("bind localhost bridge on {addr}"))?;
    online.store(true, Ordering::Relaxed);
    let result = axum::serve(listener, router)
        .await
        .context("serve localhost bridge");
    online.store(false, Ordering::Relaxed);
    result
}
