//! Hub: lets a phone type on the owner's computers through one always-on
//! Lipi server (e.g. a home server), without reaching each computer itself.
//!
//! On the hub (the server the phone talks to):
//! - `GET  /v1/hub/listen`             a computer waits here (long poll, up to
//!   [`LISTEN_WAIT`]) for text to type; it counts as online while it does
//! - `POST /v1/hub/done`               `{"id", "ok", "error"}`: the computer
//!   says whether it typed a job
//! - `GET  /v1/devices`                the computers online now, by key name
//!   (and under `runs` those that let others transcribe on them: `relay.rs`;
//!   under `points` those whose mouse a phone may move: `pointer.rs`)
//! - `POST /v1/devices/{name}/type`    `{"text", "enter"}`: hands the text to
//!   that computer and waits for it to type it
//!
//! On a computer: when settings → Server → Connect to a hub is set, a loop
//! keeps a `listen` request open and types each job (only while "Let devices
//! type here" is on). The computer connects out, so it works from any network
//! that reaches the hub, and the hub never needs to reach the computer.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use log::{info, warn};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, Manager};
use tokio::sync::{oneshot, Notify};

use crate::network_server::{error, NetworkServer};
use crate::settings;

/// How long a computer's `listen` waits before answering "nothing to do".
const LISTEN_WAIT: Duration = Duration::from_secs(25);
/// A computer that hasn't listened for this long is offline.
const ONLINE_FOR: Duration = Duration::from_secs(40);
/// How long a phone waits for a computer to type its text.
const TYPE_WAIT: Duration = Duration::from_secs(15);

#[derive(Clone, Serialize, Deserialize)]
pub struct HubJob {
    pub id: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub enter: bool,
    /// A key to press in place of typing: "delete_word".
    #[serde(default)]
    pub key: Option<String>,
    /// A request to answer in place of typing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<crate::relay::RelayedRequest>,
}

/// A computer sends this with `listen` while it lets others transcribe on it.
const RUNS_HEADER: &str = "x-lipi-runs";
/// And this while a phone's touchpad can move its mouse.
const POINTS_HEADER: &str = "x-lipi-points";

#[derive(Default)]
struct Slot {
    last_seen: Option<Instant>,
    runs: bool,
    points: bool,
    queue: VecDeque<HubJob>,
    notify: Arc<Notify>,
}

/// The hub's state: who is online, their waiting jobs, and the phones waiting
/// for an answer.
#[derive(Default)]
pub struct Hub {
    slots: Mutex<HashMap<String, Slot>>,
    waiting: Mutex<HashMap<String, oneshot::Sender<Result<(), String>>>>,
    pub(crate) relays: crate::relay::Relays,
    pub(crate) pointers: crate::pointer::Pointers,
}

impl Hub {
    pub fn online_names(&self) -> Vec<String> {
        self.online()
    }

    fn online(&self) -> Vec<String> {
        let slots = self.slots.lock().unwrap();
        let mut names: Vec<String> = slots
            .iter()
            .filter(|(_, s)| s.last_seen.is_some_and(|t| t.elapsed() < ONLINE_FOR))
            .map(|(n, _)| n.clone())
            .collect();
        names.sort();
        names
    }

    /// Whether [name] is online and lets others transcribe on it.
    pub(crate) fn runs(&self, name: &str) -> bool {
        let slots = self.slots.lock().unwrap();
        slots
            .get(name)
            .is_some_and(|s| s.runs && s.last_seen.is_some_and(|t| t.elapsed() < ONLINE_FOR))
    }

    /// Whether [name] is online and lets a phone move its mouse.
    pub(crate) fn points(&self, name: &str) -> bool {
        let slots = self.slots.lock().unwrap();
        slots
            .get(name)
            .is_some_and(|s| s.points && s.last_seen.is_some_and(|t| t.elapsed() < ONLINE_FOR))
    }

    /// Computer [name] didn't pick up a job: offline until it listens again.
    pub(crate) fn away(&self, name: &str) {
        if let Some(slot) = self.slots.lock().unwrap().get_mut(name) {
            slot.last_seen = None;
        }
    }

    /// Hands a job to computer [name], which picks it up with `listen`.
    pub(crate) fn queue(&self, name: &str, job: HubJob) {
        let mut slots = self.slots.lock().unwrap();
        let slot = slots.entry(name.to_string()).or_default();
        slot.queue.push_back(job);
        slot.notify.notify_one();
    }

    /// Takes back a job nobody picked up.
    pub(crate) fn unqueue(&self, name: &str, id: &str) {
        if let Some(slot) = self.slots.lock().unwrap().get_mut(name) {
            slot.queue.retain(|job| job.id != id);
        }
    }
}

#[derive(Deserialize)]
struct TypeBody {
    #[serde(default)]
    text: String,
    #[serde(default)]
    enter: bool,
}

#[derive(Deserialize)]
struct KeyBody {
    key: String,
}

#[derive(Deserialize)]
struct DoneBody {
    id: String,
    ok: bool,
    #[serde(default)]
    error: Option<String>,
}

pub async fn listen(State(server): State<Arc<NetworkServer>>, headers: HeaderMap) -> Response {
    let Some(device) = server.authorize(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    };
    let hub = server.hub();
    let notify = {
        let mut slots = hub.slots.lock().unwrap();
        let slot = slots.entry(device.name.clone()).or_default();
        slot.last_seen = Some(Instant::now());
        slot.runs = headers.contains_key(RUNS_HEADER);
        slot.points = headers.contains_key(POINTS_HEADER);
        if !slot.queue.is_empty() {
            let jobs: Vec<HubJob> = slot.queue.drain(..).collect();
            return Json(json!({ "jobs": jobs })).into_response();
        }
        Arc::clone(&slot.notify)
    };
    let _ = tokio::time::timeout(LISTEN_WAIT, notify.notified()).await;
    let mut slots = hub.slots.lock().unwrap();
    let slot = slots.entry(device.name.clone()).or_default();
    slot.last_seen = Some(Instant::now());
    let jobs: Vec<HubJob> = slot.queue.drain(..).collect();
    Json(json!({ "jobs": jobs })).into_response()
}

pub async fn done(
    State(server): State<Arc<NetworkServer>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if server.authorize(&headers).is_none() {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    }
    let Ok(done) = serde_json::from_slice::<DoneBody>(&body) else {
        return error(StatusCode::BAD_REQUEST, "Expected {\"id\", \"ok\"}");
    };
    if let Some(tx) = server.hub().waiting.lock().unwrap().remove(&done.id) {
        let _ = tx.send(if done.ok {
            Ok(())
        } else {
            Err(done
                .error
                .unwrap_or_else(|| "The computer couldn't type it".into()))
        });
    }
    StatusCode::NO_CONTENT.into_response()
}

pub async fn devices(State(server): State<Arc<NetworkServer>>, headers: HeaderMap) -> Response {
    let Some(caller) = server.authorize(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    };
    let names: Vec<String> = server
        .hub()
        .online()
        .into_iter()
        .filter(|n| *n != caller.name)
        .collect();
    let runs: Vec<&String> = names.iter().filter(|n| server.hub().runs(n)).collect();
    let points: Vec<&String> = names.iter().filter(|n| server.hub().points(n)).collect();
    Json(json!({ "devices": names, "runs": runs, "points": points })).into_response()
}

pub async fn type_on(
    State(server): State<Arc<NetworkServer>>,
    Path(name): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Ok(req) = serde_json::from_slice::<TypeBody>(&body) else {
        return error(StatusCode::BAD_REQUEST, "Expected {\"text\": ...}");
    };
    send(&server, &name, &headers, req.text, req.enter, None).await
}

pub async fn key_on(
    State(server): State<Arc<NetworkServer>>,
    Path(name): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Ok(req) = serde_json::from_slice::<KeyBody>(&body) else {
        return error(
            StatusCode::BAD_REQUEST,
            "Expected {\"key\": \"delete_word\" or \"shift_enter\"}",
        );
    };
    if req.key != "delete_word" && req.key != "shift_enter" {
        return error(StatusCode::BAD_REQUEST, "Unknown key");
    }
    send(
        &server,
        &name,
        &headers,
        String::new(),
        false,
        Some(req.key),
    )
    .await
}

pub(crate) fn new_id() -> String {
    let mut id = [0u8; 8];
    let _ = getrandom::fill(&mut id);
    crate::network_server::hex(&id)
}

/// Hands one job to computer [name] and waits for it to say it was done.
async fn send(
    server: &NetworkServer,
    name: &str,
    headers: &HeaderMap,
    text: String,
    enter: bool,
    key: Option<String>,
) -> Response {
    let Some(caller) = server.authorize(headers) else {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    };
    let hub = server.hub();
    if !hub.online().iter().any(|n| n == name) {
        return error(StatusCode::NOT_FOUND, format!("{name} is not connected"));
    }
    let id = new_id();
    let (tx, rx) = oneshot::channel();
    hub.waiting.lock().unwrap().insert(id.clone(), tx);
    hub.queue(
        name,
        HubJob {
            id: id.clone(),
            text,
            enter,
            key,
            relay: None,
        },
    );
    info!("Hub: '{}' sends a job to '{name}'", caller.name);
    match tokio::time::timeout(TYPE_WAIT, rx).await {
        Ok(Ok(Ok(()))) => Json(json!({ "typed": true })).into_response(),
        Ok(Ok(Err(e))) => error(StatusCode::CONFLICT, e),
        _ => {
            hub.waiting.lock().unwrap().remove(&id);
            // Or a computer that wakes later would type it wherever it is then.
            hub.unqueue(name, &id);
            error(StatusCode::GATEWAY_TIMEOUT, format!("{name} didn't answer"))
        }
    }
}

// ---- The computer's side --------------------------------------------------

/// What the settings page shows about the hub link.
pub static LINK_STATE: Mutex<Option<String>> = Mutex::new(None);

fn set_state(app: &AppHandle, state: Option<String>) {
    let changed = std::mem::replace(&mut *LINK_STATE.lock().unwrap(), state.clone()) != state;
    if changed {
        app.state::<Arc<NetworkServer>>().emit_status();
    }
}

/// Whether what arrives now was meant for an earlier moment: a computer that
/// slept through its `listen` gets the answer when it wakes, long after the
/// phone was told that nothing was typed. By the wall clock, which goes on
/// during sleep.
fn slept_through(asked: SystemTime, now: SystemTime) -> bool {
    now.duration_since(asked)
        .is_ok_and(|waited| waited > LISTEN_WAIT + TYPE_WAIT)
}

/// Keeps a `listen` request open to the hub set in settings, and types what
/// arrives. Runs for the life of the app; reads the settings on every round,
/// so a change applies within one wait.
pub fn spawn_client(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(LISTEN_WAIT + Duration::from_secs(15))
            .no_proxy()
            .build()
            .unwrap_or_default();
        loop {
            let s = settings::get_settings(&app);
            let url = s.server_hub.url.trim().trim_end_matches('/').to_string();
            if url.is_empty() {
                set_state(&app, None);
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
            let key = s.server_hub.key.trim().to_string();
            match round(&http, &app, &url, &key).await {
                Ok(()) => set_state(&app, Some("connected".into())),
                Err(e) => {
                    set_state(&app, Some(e.clone()));
                    warn!("Hub link: {e}");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    });
}

async fn round(
    http: &reqwest::Client,
    app: &AppHandle,
    url: &str,
    key: &str,
) -> Result<(), String> {
    let mut listen = http.get(format!("{url}/v1/hub/listen")).bearer_auth(key);
    if settings::get_settings(app).server_share_models {
        listen = listen.header(RUNS_HEADER, "1");
    }
    if crate::pointer::offered(app) {
        listen = listen.header(POINTS_HEADER, "1");
    }
    let asked = SystemTime::now();
    let reply = listen
        .send()
        .await
        .map_err(|e| format!("Can't reach the hub: {e}"))?;
    if reply.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err("The hub doesn't know this computer's key".into());
    }
    if !reply.status().is_success() {
        return Err(format!("The hub answered {}", reply.status()));
    }
    set_state(app, Some("connected".into()));
    let body: serde_json::Value = reply.json().await.map_err(|e| format!("Bad answer: {e}"))?;
    let jobs: Vec<HubJob> = serde_json::from_value(body["jobs"].clone()).unwrap_or_default();
    let late = slept_through(asked, SystemTime::now());
    for job in jobs {
        if let Some(request) = job.relay {
            // Beside this loop, which goes on listening: a long recording must
            // not hold up typing.
            crate::relay::spawn_answer(http.clone(), app.clone(), url, key, job.id, request);
            continue;
        }
        if job.key.as_deref() == Some(crate::pointer::JOB_KEY) {
            crate::pointer::spawn_follow(http.clone(), app.clone(), url, key, job.text);
            continue;
        }
        let allowed = settings::get_settings(app).server_allow_typing;
        let result = if late {
            Err("The computer was asleep".to_string())
        } else if !allowed {
            Err("Typing from other devices is off on this computer".to_string())
        } else {
            let app = app.clone();
            let chars = job.text.chars().count();
            let (text, enter) = (job.text.clone(), job.enter);
            let key = job.key.clone();
            let r =
                tauri::async_runtime::spawn_blocking(move || match key.as_deref() {
                    Some("delete_word") => crate::clipboard::delete_word(app)
                        .map(|_| crate::utils::PasteOutcome::Pasted),
                    // The Enter button held: a new line without sending.
                    Some("shift_enter") => crate::clipboard::press_shift_enter(app)
                        .map(|_| crate::utils::PasteOutcome::Pasted),
                    Some(_) => Err("Unknown key".to_string()),
                    // The Enter button with nothing said: only the key.
                    None if text.is_empty() && enter => crate::clipboard::press_enter(app)
                        .map(|_| crate::utils::PasteOutcome::Pasted),
                    None => crate::clipboard::paste_from_device(text, app, enter),
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
            match r {
                Ok(crate::utils::PasteOutcome::Pasted) => {
                    info!("Hub: typed {chars} characters");
                    Ok(())
                }
                Ok(crate::utils::PasteOutcome::Blocked) => {
                    Err("The focused window takes no input from Lipi".into())
                }
                Err(e) => Err(e),
            }
        };
        let (ok, error) = match result {
            Ok(()) => (true, None),
            Err(e) => (false, Some(e)),
        };
        let _ = http
            .post(format!("{url}/v1/hub/done"))
            .bearer_auth(key)
            .json(&json!({ "id": job.id, "ok": ok, "error": error }))
            .send()
            .await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_that_waited_out_a_sleep_is_late() {
        let asked = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        assert!(!slept_through(asked, asked + Duration::from_secs(26)));
        assert!(slept_through(asked, asked + Duration::from_secs(600)));
        // A clock set back is not a sleep.
        assert!(!slept_through(asked, asked - Duration::from_secs(5)));
    }

    #[test]
    fn a_job_taken_back_is_not_handed_out() {
        let hub = Hub::default();
        for id in ["a", "b"] {
            hub.queue(
                "PC",
                HubJob {
                    id: id.into(),
                    text: String::new(),
                    enter: true,
                    key: None,
                    relay: None,
                },
            );
        }
        hub.unqueue("PC", "a");
        let slots = hub.slots.lock().unwrap();
        let ids: Vec<&str> = slots["PC"].queue.iter().map(|j| j.id.as_str()).collect();
        assert_eq!(ids, ["b"]);
    }
}
