//! Transcribing on, and managing the models of, any of the owner's computers
//! through the hub: a phone uses `{hub}/v1/on/{computer}` as if it were that
//! computer's own server address.
//!
//! On the hub:
//! - `ANY  /v1/on/{computer}/{path}`  hands the request to that computer over
//!   the `listen` it keeps open (`hub.rs`) and passes its answer on. Only
//!   speech and models; when the computer is away the hub transcribes itself.
//! - `POST /v1/hub/ack/{id}`          the computer has the request
//! - `POST /v1/hub/reply/{id}`        its answer: the body, with its status in
//!   the `x-lipi-status` header
//!
//! On the computer: while "Let devices use this computer's models" is on, it
//! answers such a request itself (`NetworkServer::answer`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use log::{info, warn};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tokio::sync::oneshot;

use crate::hub::{new_id, HubJob};
use crate::network_server::{error, NetworkServer};
use crate::settings;

/// How long a computer has to say it got a request; after that it is away.
const ACK_WAIT: Duration = Duration::from_secs(4);
/// How long it may work on one: a long recording, or a model's first load.
const REPLY_WAIT: Duration = Duration::from_secs(300);
const STATUS_HEADER: &str = "x-lipi-status";
const MAX_REPLY_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
pub struct RelayedRequest {
    method: String,
    /// With its leading slash.
    path: String,
    #[serde(default)]
    content_type: String,
    /// Base64.
    #[serde(default)]
    body: String,
}

struct Answer {
    status: StatusCode,
    content_type: String,
    body: Bytes,
}

struct Waiting {
    /// The computer it was handed to: nobody else may answer.
    computer: String,
    ack: Option<oneshot::Sender<()>>,
    reply: Option<oneshot::Sender<Answer>>,
}

/// Requests handed to computers and not answered yet.
#[derive(Default)]
pub struct Relays(Mutex<HashMap<String, Waiting>>);

/// Forgets a request however its wait ends, a phone that hangs up included.
struct Forget<'a>(&'a NetworkServer, &'a str, &'a str);

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        let hub = self.0.hub();
        hub.relays.0.lock().unwrap().remove(self.2);
        hub.unqueue(self.1, self.2);
    }
}

/// Transcribing: what the hub can do itself when the computer is away.
fn is_speech(path: &str) -> bool {
    path == "/v1/audio/transcriptions" || path.starts_with("/v1/live/")
}

fn cannot(status: StatusCode) -> bool {
    status.is_server_error() || status == StatusCode::NOT_FOUND
}

/// What may be asked of a computer: never typing, nor its own hub.
fn allowed(path: &str) -> bool {
    is_speech(path) || path == "/v1/models" || path.starts_with("/v1/models/")
}

pub async fn run_on(
    State(server): State<Arc<NetworkServer>>,
    Path((name, path)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(caller) = server.authorize(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    };
    let path = format!("/{path}");
    if !allowed(&path) {
        return error(StatusCode::NOT_FOUND, "Not something to ask a computer");
    }
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    if server.hub().runs(&name) {
        let request = RelayedRequest {
            method: method.to_string(),
            path: path.clone(),
            content_type: content_type.clone(),
            body: BASE64.encode(&body),
        };
        match relay(&server, &name, request).await {
            // It can't (no model there, say), or this live take began here.
            Some(answer) if is_speech(&path) && cannot(answer.status) => {}
            Some(answer) => {
                return (
                    answer.status,
                    [(header::CONTENT_TYPE, answer.content_type)],
                    answer.body,
                )
                    .into_response();
            }
            // Not waited for again until it listens again.
            None => server.hub().away(&name),
        }
    }
    if !is_speech(&path) {
        // Not 404: that is how a device tells an older server.
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("{name} is not connected"),
        );
    }
    info!("Hub: {name} can't; transcribing here for '{}'", caller.name);
    match request(&method, &path, &content_type, Body::from(body)) {
        Some(request) => server.answer(request).await,
        None => error(StatusCode::BAD_REQUEST, "Bad request"),
    }
}

fn request(method: &Method, path: &str, content_type: &str, body: Body) -> Option<Request> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_TYPE, content_type)
        .body(body)
        .ok()
}

/// The computer's answer; `None` when it is away.
async fn relay(server: &NetworkServer, name: &str, relayed: RelayedRequest) -> Option<Answer> {
    let id = new_id();
    let (ack, acked) = oneshot::channel();
    let (reply, replied) = oneshot::channel();
    let hub = server.hub();
    hub.relays.0.lock().unwrap().insert(
        id.clone(),
        Waiting {
            computer: name.to_string(),
            ack: Some(ack),
            reply: Some(reply),
        },
    );
    let _forget = Forget(server, name, &id);
    hub.queue(
        name,
        HubJob {
            id: id.clone(),
            text: String::new(),
            enter: false,
            key: None,
            relay: Some(relayed),
        },
    );
    tokio::time::timeout(ACK_WAIT, acked).await.ok()?.ok()?;
    tokio::time::timeout(REPLY_WAIT, replied).await.ok()?.ok()
}

/// The request [id] waits for, when [headers] are of the computer it went to.
fn with_waiting<T>(
    server: &NetworkServer,
    headers: &HeaderMap,
    id: &str,
    take: impl FnOnce(&mut Waiting) -> Option<T>,
) -> Option<T> {
    let device = server.authorize(headers)?;
    let mut relays = server.hub().relays.0.lock().unwrap();
    let waiting = relays.get_mut(id).filter(|w| w.computer == device.name)?;
    take(waiting)
}

pub async fn ack(
    State(server): State<Arc<NetworkServer>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> StatusCode {
    let waits = with_waiting(&server, &headers, &id, |w| w.ack.take())
        .is_some_and(|ack| ack.send(()).is_ok());
    // Gone: nobody waits for it any more, and the computer drops it.
    if waits {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::GONE
    }
}

pub async fn reply(
    State(server): State<Arc<NetworkServer>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    let status = headers
        .get(STATUS_HEADER)
        .and_then(|v| StatusCode::from_bytes(v.as_bytes()).ok())
        .unwrap_or(StatusCode::OK);
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    match with_waiting(&server, &headers, &id, |w| w.reply.take()) {
        Some(reply) => {
            let _ = reply.send(Answer {
                status,
                content_type,
                body,
            });
            StatusCode::NO_CONTENT
        }
        None => StatusCode::GONE,
    }
}

// ---- The computer's side --------------------------------------------------

/// Answers a request the hub handed to this computer.
pub fn spawn_answer(
    http: reqwest::Client,
    app: AppHandle,
    hub: &str,
    key: &str,
    id: String,
    relayed: RelayedRequest,
) {
    if !settings::get_settings(&app).server_share_models || !allowed(&relayed.path) {
        return; // no ack: the hub takes over
    }
    let (hub, key) = (hub.to_string(), key.to_string());
    tauri::async_runtime::spawn(async move {
        let acked = http
            .post(format!("{hub}/v1/hub/ack/{id}"))
            .bearer_auth(&key)
            .send()
            .await;
        if !acked.is_ok_and(|r| r.status().is_success()) {
            return;
        }
        let (status, content_type, body) = answer(&app, relayed).await;
        let sent = http
            .post(format!("{hub}/v1/hub/reply/{id}"))
            .bearer_auth(&key)
            .header(STATUS_HEADER, status.as_str())
            .header(header::CONTENT_TYPE, content_type)
            .body(body)
            .send()
            .await;
        if let Err(e) = sent {
            warn!("Hub: couldn't send an answer: {e}");
        }
    });
}

async fn answer(app: &AppHandle, relayed: RelayedRequest) -> (StatusCode, String, Bytes) {
    let bad = || {
        (
            StatusCode::BAD_REQUEST,
            "application/json".to_string(),
            Bytes::from_static(b"{}"),
        )
    };
    let Ok(body) = BASE64.decode(&relayed.body) else {
        return bad();
    };
    let Ok(method) = Method::from_bytes(relayed.method.as_bytes()) else {
        return bad();
    };
    let Some(request) = request(
        &method,
        &relayed.path,
        &relayed.content_type,
        Body::from(body),
    ) else {
        return bad();
    };
    let server = app.state::<Arc<NetworkServer>>().inner().clone();
    let response = server.answer(request).await;
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    match axum::body::to_bytes(response.into_body(), MAX_REPLY_BYTES).await {
        Ok(body) => (status, content_type, body),
        Err(_) => bad(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_computer_is_only_asked_for_speech_and_models() {
        for path in [
            "/v1/audio/transcriptions",
            "/v1/live/start",
            "/v1/live/a1/audio",
            "/v1/models",
            "/v1/models/delete",
        ] {
            assert!(allowed(path), "{path}");
        }
        for path in [
            "/v1/type",
            "/v1/hub/listen",
            "/v1/devices",
            "/v1/on/b/v1/models",
            "/health",
        ] {
            assert!(!allowed(path), "{path}");
        }
        assert!(!is_speech("/v1/models/all"));
    }

    #[test]
    fn a_job_without_a_request_reads_as_before() {
        let job: HubJob = serde_json::from_str(r#"{"id":"a","text":"hi"}"#).unwrap();
        assert!(job.relay.is_none());
        assert!(!serde_json::to_string(&job).unwrap().contains("relay"));
    }
}
