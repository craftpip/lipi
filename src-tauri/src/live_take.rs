//! Live takes over the network: a device sends its microphone audio while the
//! owner still talks, and sees the words come back as they are recognized.
//!
//! - `POST /v1/live/start`         starts a take; `{"id"}`
//! - `POST /v1/live/{id}/audio`    raw 16 kHz mono 16-bit little-endian PCM,
//!   the audio since the last call; answers `{"committed", "tentative"}`, the
//!   words so far (empty with a model that can't stream)
//! - `POST /v1/live/{id}/finish`   ends the take; `{"text"}`, the final text,
//!   from the live decode or a batch run of the whole take
//! - `POST /v1/live/{id}/cancel`   drops the take
//!
//! One live take runs at a time, through the same live decode Handy uses for
//! its own recordings. A take that sends nothing for [`STALE_AFTER`] is
//! dropped when another one starts.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use log::info;
use serde_json::json;
use tauri::Manager;

use crate::managers::transcription::{TranscriptionManager, LIVE_TEXT};
use crate::network_server::{error, NetworkServer};
use crate::settings;

const STALE_AFTER: Duration = Duration::from_secs(20);
/// A take longer than this is refused more audio (10 minutes at 16 kHz).
const MAX_SAMPLES: usize = 16_000 * 600;

struct LiveTake {
    id: String,
    samples: Vec<f32>,
    last: Instant,
}

static LIVE: Mutex<Option<LiveTake>> = Mutex::new(None);

pub async fn start(State(server): State<Arc<NetworkServer>>, headers: HeaderMap) -> Response {
    let Some(device) = server.authorize(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    };
    let app = server.app().clone();
    let loaded = tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let tm = app.state::<Arc<TranscriptionManager>>();
        if !tm.is_model_loaded() {
            let model = settings::get_settings(&app).selected_model;
            if model.is_empty() {
                return Err("No model is selected in Lipi".into());
            }
            tm.load_model(&model).map_err(|e| e.to_string())?;
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);
    if let Err(e) = loaded {
        return error(StatusCode::SERVICE_UNAVAILABLE, e);
    }
    let tm = server.app().state::<Arc<TranscriptionManager>>();
    {
        let mut live = LIVE.lock().unwrap();
        if let Some(take) = live.as_ref() {
            if take.last.elapsed() < STALE_AFTER {
                return error(StatusCode::CONFLICT, "Another live take is running");
            }
            tm.cancel_stream();
            *live = None;
        }
        if tm.stream_router().is_open() {
            return error(StatusCode::CONFLICT, "Lipi is recording here");
        }
        let mut id = [0u8; 8];
        let _ = getrandom::fill(&mut id);
        let id = crate::network_server::hex(&id);
        *LIVE_TEXT.lock().unwrap() = (String::new(), String::new());
        tm.start_stream();
        *live = Some(LiveTake {
            id: id.clone(),
            samples: Vec::new(),
            last: Instant::now(),
        });
        info!("Live take started for '{}'", device.name);
        Json(json!({ "id": id })).into_response()
    }
}

pub async fn audio(
    State(server): State<Arc<NetworkServer>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if server.authorize(&headers).is_none() {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    }
    let frame: Vec<f32> = body
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
        .collect();
    {
        let mut live = LIVE.lock().unwrap();
        let Some(take) = live.as_mut().filter(|t| t.id == id) else {
            return error(StatusCode::NOT_FOUND, "No such live take");
        };
        if take.samples.len() + frame.len() > MAX_SAMPLES {
            return error(StatusCode::PAYLOAD_TOO_LARGE, "The take is too long");
        }
        take.last = Instant::now();
        if !frame.is_empty() {
            server
                .app()
                .state::<Arc<TranscriptionManager>>()
                .stream_router()
                .feed(&frame);
            take.samples.extend_from_slice(&frame);
        }
    }
    let (committed, tentative) = LIVE_TEXT.lock().unwrap().clone();
    Json(json!({ "committed": committed, "tentative": tentative })).into_response()
}

pub async fn finish(
    State(server): State<Arc<NetworkServer>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if server.authorize(&headers).is_none() {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    }
    let take = {
        let mut live = LIVE.lock().unwrap();
        if live.as_ref().is_some_and(|t| t.id == id) {
            live.take()
        } else {
            None
        }
    };
    let Some(take) = take else {
        return error(StatusCode::NOT_FOUND, "No such live take");
    };
    let seconds = take.samples.len() as f64 / 16_000.0;
    let app = server.app().clone();
    let started = Instant::now();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let tm = app.state::<Arc<TranscriptionManager>>();
        tm.transcribe_recording(take.samples, tm.end_stream())
            .map(|t| t.text)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);
    match result {
        Ok(text) => {
            info!(
                "Live take of {seconds:.1}s finished {:.2}s after its end",
                started.elapsed().as_secs_f64()
            );
            server.count_served();
            Json(json!({ "text": text })).into_response()
        }
        Err(e) => {
            server.count_failed();
            error(StatusCode::INTERNAL_SERVER_ERROR, e)
        }
    }
}

pub async fn cancel(
    State(server): State<Arc<NetworkServer>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if server.authorize(&headers).is_none() {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    }
    let mut live = LIVE.lock().unwrap();
    if live.as_ref().is_some_and(|t| t.id == id) {
        *live = None;
        server
            .app()
            .state::<Arc<TranscriptionManager>>()
            .cancel_stream();
    }
    StatusCode::NO_CONTENT.into_response()
}
