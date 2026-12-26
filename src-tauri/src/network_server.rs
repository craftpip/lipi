//! Network server: lets other devices (phones, other PCs) transcribe with this
//! Lipi over an OpenAI-compatible HTTP API.
//!
//! - `GET  /health`                    no key; status and the loaded model
//! - `GET  /v1/models`                 the model this Lipi transcribes with
//! - `POST /v1/audio/transcriptions`   multipart `file` (any format Lipi can
//!   decode), optional `response_format` = `json` (default) | `text` |
//!   `verbose_json`; answers `{"text": "..."}`
//! - `POST /v1/type`                   JSON `{"text": "...", "enter": false}`: types the text
//!   into this computer's focused window, as Lipi's own shortcut does. Only
//!   when "Let devices type here" is on.
//!
//! Every request but `/health` needs `Authorization: Bearer <key>`, one key per
//! device (settings → Server). When an upstream server is set (e.g. a PC with
//! a strong GPU), jobs go there first and fall back to this Lipi when it
//! can't be reached.

use std::net::{SocketAddr, TcpListener as StdTcpListener};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Multipart, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use log::{info, warn};
use serde::Serialize;
use serde_json::json;
use specta::Type;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::oneshot;

use crate::audio_toolkit::decode_audio_file;
use crate::managers::transcription::TranscriptionManager;
use crate::settings::{self, ServerApiKey, ServerUpstream};

/// Largest upload accepted (about two hours of compressed speech).
const MAX_UPLOAD_BYTES: usize = 200 * 1024 * 1024;
/// A forwarded job that sends this header is never forwarded again, so two
/// servers that point at each other can't loop.
const FORWARDED_HEADER: &str = "x-lipi-forwarded";
const SERVED_BY_HEADER: &str = "x-lipi-served-by";
const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const UPSTREAM_TOTAL_TIMEOUT: Duration = Duration::from_secs(300);

/// What the settings page shows about the server.
#[derive(Clone, Debug, Serialize, Type)]
pub struct ServerStatus {
    pub enabled: bool,
    pub running: bool,
    /// `address:port` it listens on, when running.
    pub listening_on: Option<String>,
    /// What other devices enter to reach it, e.g. `http://192.168.1.10:8350`.
    pub address: Option<String>,
    /// Why it isn't running, e.g. the port is taken.
    pub error: Option<String>,
    pub requests_served: u64,
    pub requests_forwarded: u64,
    pub requests_failed: u64,
    /// Per device key: when it was last used (Unix seconds).
    pub last_used: Vec<KeyLastUsed>,
    /// The link to a hub, when one is set: "connected" or what went wrong.
    pub hub_link: Option<String>,
    /// Computers connected to this server as their hub.
    pub hub_devices: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Type)]
pub struct KeyLastUsed {
    pub id: String,
    pub at: i64,
}

/// A device key, shown once in full when created.
#[derive(Clone, Debug, Serialize, Type)]
pub struct NewServerApiKey {
    pub id: String,
    pub name: String,
    pub key: String,
}

struct Running {
    addr: SocketAddr,
    shutdown: oneshot::Sender<()>,
}

pub struct NetworkServer {
    app: AppHandle,
    running: Mutex<Option<Running>>,
    error: Mutex<Option<String>>,
    /// One transcription at a time; the engine holds one model.
    job_lock: tokio::sync::Mutex<()>,
    served: AtomicU64,
    forwarded: AtomicU64,
    failed: AtomicU64,
    last_used: Mutex<Vec<KeyLastUsed>>,
    http: reqwest::Client,
    /// Lets [`NetworkServer::answer`] through; new on every start.
    own_key: String,
    hub: crate::hub::Hub,
}

impl NetworkServer {
    pub fn new(app: &AppHandle) -> Arc<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(UPSTREAM_CONNECT_TIMEOUT)
            .timeout(UPSTREAM_TOTAL_TIMEOUT)
            .no_proxy()
            .build()
            .unwrap_or_default();
        Arc::new(Self {
            app: app.clone(),
            running: Mutex::new(None),
            error: Mutex::new(None),
            job_lock: tokio::sync::Mutex::new(()),
            served: AtomicU64::new(0),
            forwarded: AtomicU64::new(0),
            failed: AtomicU64::new(0),
            last_used: Mutex::new(Vec::new()),
            http,
            own_key: new_own_key(),
            hub: crate::hub::Hub::default(),
        })
    }

    /// Starts, restarts or stops the server to match the settings.
    pub fn apply_settings(self: &Arc<Self>, force_enabled: bool) {
        let settings = settings::get_settings(&self.app);
        let enabled = settings.server_enabled || force_enabled;
        self.stop();
        *self.error.lock().unwrap() = None;
        if !enabled {
            self.emit_status();
            return;
        }
        let bind = format!(
            "{}:{}",
            settings.server_bind_address.trim(),
            settings.server_port
        );
        match self.start(&bind) {
            Ok(addr) => info!("Network server listening on {addr}"),
            Err(e) => {
                warn!("Network server failed to start on {bind}: {e:#}");
                *self.error.lock().unwrap() = Some(format!("{e:#}"));
            }
        }
        self.emit_status();
    }

    fn start(self: &Arc<Self>, bind: &str) -> Result<SocketAddr> {
        // Bind synchronously so a taken port is reported right away.
        let listener =
            StdTcpListener::bind(bind).with_context(|| format!("Can't listen on {bind}"))?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let (shutdown, shutdown_rx) = oneshot::channel::<()>();

        let router = self.router();
        let server = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let listener = match tokio::net::TcpListener::from_std(listener) {
                Ok(l) => l,
                Err(e) => {
                    server.set_failed(format!("Can't listen: {e}"));
                    return;
                }
            };
            // A touchpad's small pieces go out as they come, not gathered.
            let listener = axum::serve::ListenerExt::tap_io(listener, |stream| {
                let _ = stream.set_nodelay(true);
            });
            let result = axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = shutdown_rx.await;
                })
                .await;
            if let Err(e) = result {
                server.set_failed(format!("Server stopped: {e}"));
            }
        });

        *self.running.lock().unwrap() = Some(Running { addr, shutdown });
        Ok(addr)
    }

    fn router(self: &Arc<Self>) -> Router {
        Router::new()
            .route("/health", get(health))
            .route("/v1/models", get(models))
            .route("/v1/models/select", post(select_model))
            .route("/v1/models/all", get(crate::server_models::all))
            .route("/v1/models/download", post(crate::server_models::download))
            .route("/v1/models/cancel", post(crate::server_models::cancel))
            .route("/v1/models/delete", post(crate::server_models::delete))
            .route("/v1/audio/transcriptions", post(transcriptions))
            .route("/v1/type", post(type_text))
            .route("/v1/hub/listen", get(crate::hub::listen))
            .route("/v1/hub/done", post(crate::hub::done))
            .route("/v1/devices", get(crate::hub::devices))
            .route("/v1/devices/{name}/type", post(crate::hub::type_on))
            .route("/v1/devices/{name}/key", post(crate::hub::key_on))
            .route("/v1/devices/{name}/pointer", post(crate::pointer::point_on))
            .route("/v1/hub/pointer/{id}", get(crate::pointer::fetch))
            .route("/v1/on/{name}/{*path}", any(crate::relay::run_on))
            .route("/v1/hub/ack/{id}", post(crate::relay::ack))
            .route("/v1/hub/reply/{id}", post(crate::relay::reply))
            .route("/v1/live/start", post(crate::live_take::start))
            .route("/v1/live/{id}/audio", post(crate::live_take::audio))
            .route("/v1/live/{id}/finish", post(crate::live_take::finish))
            .route("/v1/live/{id}/cancel", post(crate::live_take::cancel))
            .layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES))
            .with_state(Arc::clone(self))
    }

    /// Answers a request without the network, whether or not this server
    /// listens: one its hub handed to this computer, already authorized there.
    pub(crate) async fn answer(self: &Arc<Self>, mut request: Request) -> Response {
        use tower::ServiceExt;
        let headers = request.headers_mut();
        if let Ok(key) = HeaderValue::from_str(&format!("Bearer {}", self.own_key)) {
            headers.insert(header::AUTHORIZATION, key);
        }
        headers.insert(FORWARDED_HEADER, HeaderValue::from_static("1"));
        match self.router().oneshot(request).await {
            Ok(response) => response,
            Err(never) => match never {},
        }
    }

    fn set_failed(&self, error: String) {
        warn!("Network server: {error}");
        *self.running.lock().unwrap() = None;
        *self.error.lock().unwrap() = Some(error);
        self.emit_status();
    }

    pub fn stop(&self) {
        if let Some(running) = self.running.lock().unwrap().take() {
            let _ = running.shutdown.send(());
            info!("Network server on {} stopped", running.addr);
        }
    }

    pub fn status(&self) -> ServerStatus {
        let settings = settings::get_settings(&self.app);
        let running = self.running.lock().unwrap();
        ServerStatus {
            enabled: settings.server_enabled,
            running: running.is_some(),
            listening_on: running.as_ref().map(|r| r.addr.to_string()),
            address: running.as_ref().and_then(|r| reachable_at(r.addr)),
            error: self.error.lock().unwrap().clone(),
            requests_served: self.served.load(Ordering::Relaxed),
            requests_forwarded: self.forwarded.load(Ordering::Relaxed),
            requests_failed: self.failed.load(Ordering::Relaxed),
            last_used: self.last_used.lock().unwrap().clone(),
            hub_link: crate::hub::LINK_STATE.lock().unwrap().clone(),
            hub_devices: self.hub.online_names(),
        }
    }

    pub(crate) fn emit_status(&self) {
        let _ = self.app.emit("server-status-changed", self.status());
    }

    pub(crate) fn app(&self) -> &AppHandle {
        &self.app
    }

    pub(crate) fn count_served(&self) {
        self.served.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn count_failed(&self) {
        self.failed.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn hub(&self) -> &crate::hub::Hub {
        &self.hub
    }

    /// The device a request's key belongs to.
    pub(crate) fn authorize(&self, headers: &HeaderMap) -> Option<ServerApiKey> {
        let token = headers
            .get(header::AUTHORIZATION)?
            .to_str()
            .ok()?
            .strip_prefix("Bearer ")?
            .trim();
        if token.is_empty() {
            return None;
        }
        if constant_time_eq(self.own_key.as_bytes(), token.as_bytes()) {
            return Some(ServerApiKey {
                id: "hub".into(),
                name: "the hub".into(),
                key: String::new(),
                created_at: 0,
            });
        }
        let device = settings::get_settings(&self.app)
            .server_api_keys
            .into_iter()
            .find(|k| constant_time_eq(k.key.as_bytes(), token.as_bytes()))?;
        let now = chrono::Utc::now().timestamp();
        let mut last_used = self.last_used.lock().unwrap();
        match last_used.iter_mut().find(|k| k.id == device.id) {
            Some(k) => k.at = now,
            None => last_used.push(KeyLastUsed {
                id: device.id.clone(),
                at: now,
            }),
        }
        Some(device)
    }

    /// Sends the job to the upstream server. `None` when there is no upstream
    /// or it can't take the job, so this Lipi should do it.
    async fn forward(
        &self,
        upstream: &ServerUpstream,
        audio: &Bytes,
        file_name: &str,
        response_format: &str,
    ) -> Option<Response> {
        let base = upstream.url.trim().trim_end_matches('/');
        if base.is_empty() {
            return None;
        }
        let part = reqwest::multipart::Part::bytes(audio.to_vec()).file_name(file_name.to_string());
        let form = reqwest::multipart::Form::new()
            .part("file", part)
            .text("response_format", response_format.to_string());
        let started = Instant::now();
        let result = self
            .http
            .post(format!("{base}/v1/audio/transcriptions"))
            .bearer_auth(upstream.key.trim())
            .header(FORWARDED_HEADER, "1")
            .multipart(form)
            .send()
            .await;
        let response = match result {
            Ok(r) => r,
            Err(e) => {
                info!("Upstream {base} unavailable ({e}); transcribing here");
                return None;
            }
        };
        let status = response.status();
        if !status.is_success() {
            warn!("Upstream {base} answered {status}; transcribing here");
            return None;
        }
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/json")
            .to_string();
        let body = match response.bytes().await {
            Ok(b) => b,
            Err(e) => {
                warn!("Upstream {base} reply failed ({e}); transcribing here");
                return None;
            }
        };
        info!(
            "Upstream {base} transcribed the job in {:.2}s",
            started.elapsed().as_secs_f64()
        );
        let mut reply = (StatusCode::OK, body).into_response();
        if let Ok(v) = HeaderValue::from_str(&content_type) {
            reply.headers_mut().insert(header::CONTENT_TYPE, v);
        }
        reply
            .headers_mut()
            .insert(SERVED_BY_HEADER, HeaderValue::from_static("upstream"));
        Some(reply)
    }

    /// Transcribes an uploaded file with this Lipi's model.
    async fn transcribe_here(&self, audio: Bytes, file_name: &str) -> Result<(String, f64)> {
        let _turn = self.job_lock.lock().await;
        let extension = std::path::Path::new(file_name)
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric()) && e.len() <= 8)
            .unwrap_or("bin")
            .to_string();
        let path = temp_upload_path(&extension);
        tokio::fs::write(&path, &audio)
            .await
            .context("Can't store the upload")?;
        drop(audio);

        let app = self.app.clone();
        let job_path = path.clone();
        let result = tauri::async_runtime::spawn_blocking(move || -> Result<(String, f64)> {
            let samples = decode_audio_file(&job_path)?;
            if samples.is_empty() {
                return Err(anyhow!("The file has no audio"));
            }
            let seconds = samples.len() as f64 / 16_000.0;
            let tm = app.state::<Arc<TranscriptionManager>>();
            if !tm.is_model_loaded() {
                let model = settings::get_settings(&app).selected_model;
                if model.is_empty() {
                    return Err(anyhow!("No model is selected in Lipi"));
                }
                tm.load_model(&model)?;
            }
            Ok((tm.transcribe(samples)?, seconds))
        })
        .await
        .map_err(|e| anyhow!("Transcription crashed: {e}"));
        let _ = tokio::fs::remove_file(&path).await;
        result?
    }
}

fn temp_upload_path(extension: &str) -> PathBuf {
    let mut id = [0u8; 8];
    let _ = getrandom::fill(&mut id);
    std::env::temp_dir().join(format!("lipi-upload-{}.{}", hex(&id), extension))
}

/// Empty, which no request gets through with, when there is no randomness.
fn new_own_key() -> String {
    let mut secret = [0u8; 24];
    getrandom::fill(&mut secret)
        .map(|()| hex(&secret))
        .unwrap_or_default()
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The address other devices on the network enter for a server listening on
/// [`addr`]; none when only this computer can reach it.
fn reachable_at(addr: SocketAddr) -> Option<String> {
    let ip = if addr.ip().is_unspecified() {
        // Which of this computer's addresses leads out. Connecting a UDP socket
        // only looks up the route; nothing is sent.
        let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
        socket.connect("192.0.2.1:9").ok()?;
        socket.local_addr().ok()?.ip()
    } else {
        addr.ip()
    };
    (!ip.is_loopback() && !ip.is_unspecified())
        .then(|| format!("http://{}", SocketAddr::new(ip, addr.port())))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub(crate) fn error(status: StatusCode, message: impl Into<String>) -> Response {
    let message = message.into();
    (
        status,
        Json(json!({ "error": { "message": message, "type": "lipi_error" } })),
    )
        .into_response()
}

fn current_model(app: &AppHandle) -> String {
    let tm = app.state::<Arc<TranscriptionManager>>();
    tm.get_current_model()
        .unwrap_or_else(|| settings::get_settings(app).selected_model)
}

async fn health(State(server): State<Arc<NetworkServer>>) -> Response {
    let tm = server.app.state::<Arc<TranscriptionManager>>();
    Json(json!({
        "status": "ok",
        "app": "lipi",
        "version": env!("CARGO_PKG_VERSION"),
        "model": current_model(&server.app),
        "model_loaded": tm.is_model_loaded(),
        "upstream": !settings::get_settings(&server.app).server_upstream.url.trim().is_empty(),
        "typing": settings::get_settings(&server.app).server_allow_typing,
    }))
    .into_response()
}

async fn models(State(server): State<Arc<NetworkServer>>, headers: HeaderMap) -> Response {
    if server.authorize(&headers).is_none() {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    }
    // The model in use first (clients that read only the first entry keep working), then every other model downloaded
    // here, so a device can pick the one this server runs.
    let model = current_model(&server.app);
    let manager = server
        .app
        .state::<Arc<crate::managers::model::ModelManager>>();
    let mut data = vec![];
    let all = manager.get_available_models();
    let name_of = |id: &str| {
        all.iter()
            .find(|m| m.id == id)
            .map(|m| m.name.clone())
            .unwrap_or_else(|| id.to_string())
    };
    data.push(json!({ "id": model, "object": "model", "owned_by": "lipi", "name": name_of(&model), "selected": true,
        "streaming": all.iter().any(|m| m.id == model && m.supports_streaming) }));
    for m in all.iter().filter(|m| m.is_downloaded && m.id != model) {
        data.push(json!({ "id": m.id, "object": "model", "owned_by": "lipi", "name": m.name, "selected": false,
            "streaming": m.supports_streaming }));
    }
    Json(json!({ "object": "list", "data": data })).into_response()
}

/// `POST /v1/models/select {"id": ...}`: this server runs that downloaded model from now on, for every device.
async fn select_model(
    State(server): State<Arc<NetworkServer>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(device) = server.authorize(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    };
    let Some(id) = serde_json::from_slice::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v.get("id").and_then(|i| i.as_str()).map(str::to_string))
    else {
        return error(StatusCode::BAD_REQUEST, "Send {\"id\": \"<model id>\"}");
    };
    let app = server.app.clone();
    let wanted = id.clone();
    match tokio::task::spawn_blocking(move || {
        crate::commands::models::switch_active_model(&app, &wanted)
    })
    .await
    {
        Ok(Ok(())) => {
            info!("Server: {} switched the model to {}", device.name, id);
            Json(json!({ "id": id })).into_response()
        }
        Ok(Err(e)) => error(StatusCode::CONFLICT, e),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "The switch failed"),
    }
}

async fn transcriptions(
    State(server): State<Arc<NetworkServer>>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Response {
    let Some(device) = server.authorize(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    };

    let mut audio: Option<(Bytes, String)> = None;
    let mut response_format = "json".to_string();
    loop {
        let field = match multipart.next_field().await {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(e) => return error(StatusCode::BAD_REQUEST, format!("Bad upload: {e}")),
        };
        match field.name().unwrap_or("") {
            "file" => {
                let name = field.file_name().unwrap_or("audio.wav").to_string();
                match field.bytes().await {
                    Ok(b) => audio = Some((b, name)),
                    Err(e) => return error(StatusCode::BAD_REQUEST, format!("Bad upload: {e}")),
                }
            }
            "response_format" => {
                if let Ok(v) = field.text().await {
                    response_format = v.trim().to_string();
                }
            }
            // model, language, prompt, temperature: Lipi uses its own settings.
            _ => {}
        }
    }
    let Some((audio, file_name)) = audio else {
        return error(StatusCode::BAD_REQUEST, "No `file` field in the upload");
    };
    if !matches!(response_format.as_str(), "json" | "text" | "verbose_json") {
        return error(
            StatusCode::BAD_REQUEST,
            "response_format must be json, text or verbose_json",
        );
    }
    info!(
        "Network job from '{}': {} ({} KB)",
        device.name,
        file_name,
        audio.len() / 1024
    );

    // The second is what a Lipi before 0.12 sends.
    if !headers.contains_key(FORWARDED_HEADER) && !headers.contains_key("x-handy-forwarded") {
        let upstream = settings::get_settings(&server.app).server_upstream;
        if let Some(reply) = server
            .forward(&upstream, &audio, &file_name, &response_format)
            .await
        {
            server.forwarded.fetch_add(1, Ordering::Relaxed);
            server.emit_status();
            return reply;
        }
    }

    let started = Instant::now();
    match server.transcribe_here(audio, &file_name).await {
        Ok((text, seconds)) => {
            server.served.fetch_add(1, Ordering::Relaxed);
            server.emit_status();
            let mut reply = match response_format.as_str() {
                "text" => text.into_response(),
                "verbose_json" => Json(json!({
                    "text": text,
                    "duration": seconds,
                    "model": current_model(&server.app),
                    "processing_seconds": started.elapsed().as_secs_f64(),
                }))
                .into_response(),
                _ => Json(json!({ "text": text })).into_response(),
            };
            reply
                .headers_mut()
                .insert(SERVED_BY_HEADER, HeaderValue::from_static("local"));
            reply
        }
        Err(e) => {
            server.failed.fetch_add(1, Ordering::Relaxed);
            server.emit_status();
            warn!("Network job from '{}' failed: {e:#}", device.name);
            error(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"))
        }
    }
}

#[derive(serde::Deserialize)]
struct TypeRequest {
    text: String,
    /// Press Enter after typing, e.g. to send a chat message.
    #[serde(default)]
    enter: bool,
}

/// Types a device's text into this computer's focused window. The text is never
/// logged, only its length.
async fn type_text(
    State(server): State<Arc<NetworkServer>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(device) = server.authorize(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    };
    if !settings::get_settings(&server.app).server_allow_typing {
        return error(
            StatusCode::FORBIDDEN,
            "Typing from other devices is off on this computer (Settings > Server)",
        );
    }
    let (text, enter) = match serde_json::from_slice::<TypeRequest>(&body) {
        Ok(r) => (r.text.trim().to_string(), r.enter),
        Err(e) => {
            return error(
                StatusCode::BAD_REQUEST,
                format!("Expected {{\"text\": ...}}: {e}"),
            )
        }
    };
    if text.is_empty() && !enter {
        return error(StatusCode::BAD_REQUEST, "No text to type");
    }
    let chars = text.chars().count();
    let app = server.app.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        crate::utils::paste_and_maybe_submit(text, app, enter)
    })
    .await;
    match outcome {
        Ok(Ok(crate::utils::PasteOutcome::Pasted)) => {
            server.served.fetch_add(1, Ordering::Relaxed);
            server.emit_status();
            info!("Typed {chars} characters from '{}'", device.name);
            Json(json!({ "typed": true })).into_response()
        }
        Ok(Ok(crate::utils::PasteOutcome::Blocked)) => {
            server.failed.fetch_add(1, Ordering::Relaxed);
            server.emit_status();
            error(
                StatusCode::CONFLICT,
                "The focused window takes no input from Lipi",
            )
        }
        Ok(Err(e)) => {
            server.failed.fetch_add(1, Ordering::Relaxed);
            server.emit_status();
            warn!("Typing for '{}' failed: {e}", device.name);
            error(StatusCode::INTERNAL_SERVER_ERROR, e)
        }
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")),
    }
}

// ---- Settings commands -------------------------------------------------

fn server(app: &AppHandle) -> Arc<NetworkServer> {
    Arc::clone(&app.state::<Arc<NetworkServer>>())
}

#[tauri::command]
#[specta::specta]
pub fn get_server_status(app: AppHandle) -> ServerStatus {
    server(&app).status()
}

#[tauri::command]
#[specta::specta]
pub fn change_server_settings(
    app: AppHandle,
    enabled: bool,
    bind_address: String,
    port: u16,
) -> Result<ServerStatus, String> {
    let bind_address = bind_address.trim().to_string();
    if bind_address.parse::<std::net::IpAddr>().is_err() {
        return Err(format!("'{bind_address}' is not an IP address"));
    }
    if port == 0 {
        return Err("Pick a port from 1 to 65535".to_string());
    }
    let mut s = settings::get_settings(&app);
    s.server_enabled = enabled;
    s.server_bind_address = bind_address;
    s.server_port = port;
    settings::write_settings(&app, s);
    let server = server(&app);
    server.apply_settings(false);
    Ok(server.status())
}

#[tauri::command]
#[specta::specta]
pub fn change_server_upstream(app: AppHandle, url: String, key: String) -> Result<(), String> {
    let url = url.trim().trim_end_matches('/').to_string();
    if !url.is_empty() && !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("The address must start with http:// or https://".to_string());
    }
    let mut s = settings::get_settings(&app);
    s.server_upstream = ServerUpstream {
        url,
        key: key.trim().to_string(),
    };
    settings::write_settings(&app, s);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_server_hub(app: AppHandle, url: String, key: String) -> Result<(), String> {
    let url = url.trim().trim_end_matches('/').to_string();
    if !url.is_empty() && !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("The address must start with http:// or https://".to_string());
    }
    let mut s = settings::get_settings(&app);
    s.server_hub = ServerUpstream {
        url,
        key: key.trim().to_string(),
    };
    settings::write_settings(&app, s);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_server_share_models(app: AppHandle, share: bool) -> Result<(), String> {
    let mut s = settings::get_settings(&app);
    s.server_share_models = share;
    settings::write_settings(&app, s);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_server_allow_typing(app: AppHandle, allow: bool) -> Result<(), String> {
    let mut s = settings::get_settings(&app);
    s.server_allow_typing = allow;
    settings::write_settings(&app, s);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn add_server_api_key(app: AppHandle, name: String) -> Result<NewServerApiKey, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("Give the device a name".to_string());
    }
    let mut secret = [0u8; 24];
    getrandom::fill(&mut secret).map_err(|e| format!("No randomness available: {e}"))?;
    let mut id = [0u8; 6];
    getrandom::fill(&mut id).map_err(|e| format!("No randomness available: {e}"))?;
    let entry = ServerApiKey {
        id: hex(&id),
        name: name.clone(),
        key: format!("hdy_{}", hex(&secret)),
        created_at: chrono::Utc::now().timestamp(),
    };
    let mut s = settings::get_settings(&app);
    s.server_api_keys.push(entry.clone());
    settings::write_settings(&app, s);
    Ok(NewServerApiKey {
        id: entry.id,
        name,
        key: entry.key,
    })
}

#[tauri::command]
#[specta::specta]
pub fn remove_server_api_key(app: AppHandle, id: String) -> Result<(), String> {
    let mut s = settings::get_settings(&app);
    let before = s.server_api_keys.len();
    s.server_api_keys.retain(|k| k.id != id);
    if s.server_api_keys.len() == before {
        return Err("No such device key".to_string());
    }
    settings::write_settings(&app, s);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_for_other_devices_is_one_they_can_reach() {
        let at = |addr: &str| reachable_at(addr.parse().unwrap());
        assert_eq!(
            at("192.168.1.10:8350").as_deref(),
            Some("http://192.168.1.10:8350")
        );
        assert_eq!(at("127.0.0.1:8350"), None);
        // Listening everywhere is shown as an address of this computer, if it has one.
        assert!(at("0.0.0.0:8350").is_none_or(|a| !a.contains("0.0.0.0")));
    }

    #[test]
    fn constant_time_eq_matches_only_equal() {
        assert!(constant_time_eq(b"hdy_abc", b"hdy_abc"));
        assert!(!constant_time_eq(b"hdy_abc", b"hdy_abd"));
        assert!(!constant_time_eq(b"hdy_abc", b"hdy_ab"));
    }

    #[test]
    fn upload_path_keeps_extension() {
        let p = temp_upload_path("m4a");
        assert_eq!(p.extension().and_then(|e| e.to_str()), Some("m4a"));
    }
}
