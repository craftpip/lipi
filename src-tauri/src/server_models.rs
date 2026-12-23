//! The server's models, managed from another device: the list its own Models
//! page shows, with grades, and download, cancel, delete. Switching the model in
//! use is `POST /v1/models/select`.
//!
//! - `GET  /v1/models/all`       every model, the one in use first
//! - `POST /v1/models/download`  `{"id", "use"}`: starts a download and answers
//!   at once; with `use` the model is used when it is done
//! - `POST /v1/models/cancel`    `{"id"}`
//! - `POST /v1/models/delete`    `{"id"}`

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use log::{info, warn};
use serde::Deserialize;
use serde_json::json;
use tauri::{AppHandle, Listener, Manager};

use crate::managers::model::{ModelInfo, ModelManager, ModelSource};
use crate::managers::transcription::{get_available_accelerators, TranscriptionManager};
use crate::network_server::{error, NetworkServer};
use crate::settings;

/// Downloads as the list reports them, by model id.
#[derive(Default)]
struct Downloads {
    percent: HashMap<String, f64>,
    failed: HashMap<String, String>,
    /// The download that becomes the model in use when it is done: the last one asked for.
    target: Option<String>,
}

static DOWNLOADS: std::sync::LazyLock<Mutex<Downloads>> =
    std::sync::LazyLock::new(Default::default);

/// Follows every download's progress, whichever window or device started it.
pub fn follow_downloads(app: &AppHandle) {
    app.listen_any("model-download-progress", |event| {
        #[derive(Deserialize)]
        struct Progress {
            model_id: String,
            percentage: f64,
        }
        if let Ok(p) = serde_json::from_str::<Progress>(event.payload()) {
            DOWNLOADS
                .lock()
                .unwrap()
                .percent
                .insert(p.model_id, p.percentage);
        }
    });
}

#[derive(Deserialize)]
struct ModelRequest {
    id: String,
    #[serde(default, rename = "use")]
    use_it: bool,
}

#[allow(clippy::result_large_err)] // the answer itself, sent at once
fn read(body: &Bytes) -> Result<ModelRequest, Response> {
    serde_json::from_slice(body)
        .map_err(|_| error(StatusCode::BAD_REQUEST, "Send {\"id\": \"<model id>\"}"))
}

pub async fn all(State(server): State<Arc<NetworkServer>>, headers: HeaderMap) -> Response {
    if server.authorize(&headers).is_none() {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    }
    let app = server.app();
    let s = settings::get_settings(app);
    let languages = if s.spoken_languages.is_empty() {
        vec!["en".to_string()]
    } else {
        s.spoken_languages.clone()
    };
    let tm = app.state::<Arc<TranscriptionManager>>().inner().clone();
    let loaded = tm.get_current_model();
    // The first look at the GPUs can take a while.
    let has_gpu = tauri::async_runtime::spawn_blocking(move || {
        !get_available_accelerators(&tm).gpu_devices.is_empty()
    })
    .await
    .unwrap_or(false);
    let accelerated =
        has_gpu && s.transcribe_accelerator != settings::TranscribeAcceleratorSetting::Cpu;
    let models = app.state::<Arc<ModelManager>>().get_available_models();
    let downloads = DOWNLOADS.lock().unwrap();
    let mut data: Vec<_> = models
        .iter()
        // Old downloads only while they are still on disk, as on the Models page.
        .filter(|m| m.is_downloaded || !matches!(m.source, ModelSource::Url { .. }))
        .map(|m| {
            entry(
                m,
                &s.selected_model,
                loaded.as_deref(),
                &languages,
                accelerated,
                &downloads,
            )
        })
        .collect();
    // Stable: within a group the manager's own order stays.
    data.sort_by_key(|m| match m["state"].as_str() {
        Some("active") => 0,
        Some("ready") => 1,
        _ => 2,
    });
    Json(json!({ "languages": languages, "accelerated": accelerated, "data": data }))
        .into_response()
}

fn entry(
    m: &ModelInfo,
    selected: &str,
    loaded: Option<&str>,
    languages: &[String],
    accelerated: bool,
    downloads: &Downloads,
) -> serde_json::Value {
    let measured = crate::catalog::measured(&m.id, languages, accelerated);
    let state = if m.is_downloading {
        "downloading"
    } else if !m.is_downloaded {
        "remote"
    } else if m.id == selected {
        "active"
    } else {
        "ready"
    };
    json!({
        "id": m.id,
        "name": m.name,
        "description": m.description,
        "size_mb": m.size_mb,
        "state": state,
        "loaded": loaded == Some(m.id.as_str()),
        "percent": downloads.percent.get(&m.id).copied().filter(|_| m.is_downloading),
        "failed": downloads.failed.get(&m.id),
        "then_use": m.is_downloading && downloads.target.as_deref() == Some(m.id.as_str()),
        "recommended": m.is_recommended,
        "curated": measured.curated,
        "custom": m.is_custom,
        "streaming": m.supports_streaming,
        "translate": m.supports_translation,
        "languages": m.supported_languages,
        "missing": measured.missing,
        "error": measured.error,
        "wait": measured.wait,
    })
}

pub async fn download(
    State(server): State<Arc<NetworkServer>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(device) = server.authorize(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    };
    let wanted = match read(&body) {
        Ok(w) => w,
        Err(e) => return e,
    };
    let app = server.app().clone();
    let manager = app.state::<Arc<ModelManager>>().inner().clone();
    let Some(model) = manager.get_model_info(&wanted.id) else {
        return error(StatusCode::NOT_FOUND, "No such model");
    };
    {
        let mut downloads = DOWNLOADS.lock().unwrap();
        downloads.failed.remove(&wanted.id);
        if wanted.use_it {
            downloads.target = Some(wanted.id.clone());
        }
        if model.is_downloading {
            return Json(json!({ "id": wanted.id })).into_response();
        }
        downloads.percent.remove(&wanted.id);
    }
    info!("Server: {} downloads the model {}", device.name, wanted.id);
    tauri::async_runtime::spawn(async move {
        let result = crate::commands::models::run_download(&app, &manager, &wanted.id).await;
        let on_disk = manager
            .get_model_info(&wanted.id)
            .is_some_and(|m| m.is_downloaded);
        let use_it = {
            let mut downloads = DOWNLOADS.lock().unwrap();
            downloads.percent.remove(&wanted.id);
            if let Err(e) = result {
                downloads.failed.insert(wanted.id.clone(), e);
            }
            let target = downloads.target.as_deref() == Some(wanted.id.as_str());
            if target {
                downloads.target = None;
            }
            target && on_disk
        };
        if use_it {
            let id = wanted.id.clone();
            let switched = tauri::async_runtime::spawn_blocking(move || {
                crate::commands::models::switch_active_model(&app, &id)
            })
            .await;
            if !matches!(switched, Ok(Ok(()))) {
                warn!(
                    "Server: {} is downloaded but could not be switched to",
                    wanted.id
                );
            }
        }
    });
    Json(json!({ "ok": true })).into_response()
}

pub async fn cancel(
    State(server): State<Arc<NetworkServer>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if server.authorize(&headers).is_none() {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    }
    let id = match read(&body) {
        Ok(w) => w.id,
        Err(e) => return e,
    };
    {
        let mut downloads = DOWNLOADS.lock().unwrap();
        if downloads.target.as_deref() == Some(id.as_str()) {
            downloads.target = None;
        }
    }
    match server
        .app()
        .state::<Arc<ModelManager>>()
        .cancel_download(&id)
    {
        Ok(()) => Json(json!({ "id": id })).into_response(),
        Err(e) => error(StatusCode::CONFLICT, e.to_string()),
    }
}

pub async fn delete(
    State(server): State<Arc<NetworkServer>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(device) = server.authorize(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    };
    let id = match read(&body) {
        Ok(w) => w.id,
        Err(e) => return e,
    };
    info!("Server: {} deletes the model {}", device.name, id);
    match crate::commands::models::remove_model(server.app(), &id).await {
        Ok(()) => Json(json!({ "id": id })).into_response(),
        Err(e) => error(StatusCode::CONFLICT, e),
    }
}
