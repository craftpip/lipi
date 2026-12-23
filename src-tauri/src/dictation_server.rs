//! This computer's own dictation on the owner's Lipi server ("Transcribe on"):
//! a recording goes to the server, which runs whatever model it has chosen, so
//! this computer follows a switch made on any device. When the server can't be
//! reached, the caller transcribes here with this computer's own model.

use std::io::Cursor;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use log::{info, warn};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::AppHandle;

use crate::settings::{self, AppSettings, ServerUpstream};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(120);

static HTTP: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(TOTAL_TIMEOUT)
        .no_proxy()
        .build()
        .unwrap_or_default()
});

/// The server set in Settings > Server: the hub, or else the stronger computer.
fn configured(s: &AppSettings) -> Option<&ServerUpstream> {
    [&s.server_hub, &s.server_upstream]
        .into_iter()
        .find(|server| !server.url.trim().is_empty())
}

/// Where this computer's recordings go, when not to its own model: the server,
/// or another computer through it.
pub fn chosen(s: &AppSettings) -> Option<ServerUpstream> {
    configured(s)
        .filter(|_| s.transcribe_on_server)
        .map(|server| on_device(server, &s.transcribe_on_device))
}

/// The address of computer [device] behind the server (`relay.rs`); the
/// server's own when empty.
fn on_device(server: &ServerUpstream, device: &str) -> ServerUpstream {
    let mut url = base(server).to_string();
    if !device.is_empty() {
        url.push_str("/v1/on/");
        for b in device.bytes() {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                url.push(b as char);
            } else {
                url.push_str(&format!("%{b:02X}"));
            }
        }
    }
    ServerUpstream {
        url,
        key: server.key.clone(),
    }
}

fn wav(samples: &[f32]) -> Result<Vec<u8>> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut bytes = Cursor::new(Vec::with_capacity(44 + samples.len() * 2));
    let mut writer = hound::WavWriter::new(&mut bytes, spec)?;
    for sample in samples {
        writer.write_sample((sample * i16::MAX as f32) as i16)?;
    }
    writer.finalize()?;
    Ok(bytes.into_inner())
}

/// The server's text for a recording, or `None` when it has to be transcribed here.
pub async fn transcribe(server: &ServerUpstream, samples: &[f32]) -> Option<String> {
    let started = Instant::now();
    match post(server, samples).await {
        Ok(text) => {
            info!(
                "The server transcribed {:.1}s in {:.2}s",
                samples.len() as f64 / 16_000.0,
                started.elapsed().as_secs_f64()
            );
            Some(text)
        }
        Err(e) => {
            warn!("The server couldn't transcribe ({e:#}); transcribing here");
            None
        }
    }
}

async fn post(server: &ServerUpstream, samples: &[f32]) -> Result<String> {
    let part = reqwest::multipart::Part::bytes(wav(samples)?).file_name("recording.wav");
    let reply = HTTP
        .post(format!("{}/v1/audio/transcriptions", base(server)))
        .bearer_auth(server.key.trim())
        .multipart(reqwest::multipart::Form::new().part("file", part))
        .send()
        .await?;
    if !reply.status().is_success() {
        return Err(anyhow!("status {}", reply.status()));
    }
    let body: serde_json::Value = serde_json::from_slice(&reply.bytes().await?)?;
    body["text"]
        .as_str()
        .map(str::to_string)
        .context("no text in the reply")
}

fn base(server: &ServerUpstream) -> &str {
    server.url.trim().trim_end_matches('/')
}

#[tauri::command]
#[specta::specta]
pub fn change_transcribe_on(app: AppHandle, on: bool, device: String) -> Result<(), String> {
    let mut s = settings::get_settings(&app);
    if on && configured(&s).is_none() {
        return Err("No server is set in Settings > Server".to_string());
    }
    s.transcribe_on_server = on;
    s.transcribe_on_device = device;
    settings::write_settings(&app, s);
    Ok(())
}

/// One of the server's models, as its own Models page shows it.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct ServerModel {
    pub id: String,
    pub name: String,
    pub size_mb: f64,
    /// `active`, `ready`, `downloading` or `remote`.
    pub state: String,
    pub percent: Option<f64>,
    pub failed: Option<String>,
    /// The server switches to it when its download is done.
    pub then_use: bool,
    pub streaming: bool,
    pub translate: bool,
    /// Only in the answer of an older server, which lists what it has downloaded.
    #[serde(skip_serializing)]
    #[specta(skip)]
    selected: bool,
}

impl Default for ServerModel {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            size_mb: 0.0,
            state: "ready".into(),
            percent: None,
            failed: None,
            then_use: false,
            streaming: false,
            translate: false,
            selected: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Type)]
pub struct ServerModelList {
    pub models: Vec<ServerModel>,
    /// It can download and delete models too; an older server only switches.
    pub manageable: bool,
}

/// What a device can do with one of the server's models.
#[derive(Clone, Copy, Debug, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ServerModelAction {
    Select,
    /// Download it, then use it.
    Download,
    Cancel,
    Delete,
}

fn set_server(app: &AppHandle, device: &str) -> Result<ServerUpstream, String> {
    configured(&settings::get_settings(app))
        .map(|server| on_device(server, device))
        .ok_or_else(|| "No server is set in Settings > Server".to_string())
}

/// The other computers that transcribe for this one: online now, by name.
#[tauri::command]
#[specta::specta]
pub async fn get_model_devices(app: AppHandle) -> Result<Vec<String>, String> {
    let server = set_server(&app, "")?;
    let ask = async {
        let reply = HTTP
            .get(format!("{}/v1/devices", base(&server)))
            .timeout(Duration::from_secs(5))
            .bearer_auth(server.key.trim())
            .send()
            .await?;
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Devices {
            runs: Vec<String>,
        }
        Ok(serde_json::from_slice::<Devices>(&reply.bytes().await?)?.runs)
    };
    ask.await.map_err(|e: anyhow::Error| e.to_string())
}

/// The models of the server, or of computer [device] through it.
#[tauri::command]
#[specta::specta]
pub async fn get_server_models(app: AppHandle, device: String) -> Result<ServerModelList, String> {
    let server = set_server(&app, &device)?;
    list_models(&server).await.map_err(|e| e.to_string())
}

async fn list_models(server: &ServerUpstream) -> Result<ServerModelList> {
    #[derive(Deserialize)]
    struct Answer {
        data: Vec<ServerModel>,
    }
    let get = |path: &str| {
        HTTP.get(format!("{}{path}", base(server)))
            .timeout(Duration::from_secs(15))
            .bearer_auth(server.key.trim())
            .send()
    };
    let mut reply = get("/v1/models/all").await?;
    let manageable = reply.status() != reqwest::StatusCode::NOT_FOUND;
    if !manageable {
        reply = get("/v1/models").await?;
    }
    if !reply.status().is_success() {
        return Err(refusal(reply).await);
    }
    let Answer { mut data } = serde_json::from_slice(&reply.bytes().await?)?;
    if !manageable {
        for m in &mut data {
            m.state = if m.selected { "active" } else { "ready" }.into();
        }
    }
    Ok(ServerModelList {
        models: data,
        manageable,
    })
}

/// Switches, downloads, stops or deletes a model on the server, or on computer
/// [device] through it, for every device that uses it.
#[tauri::command]
#[specta::specta]
pub async fn change_server_model(
    app: AppHandle,
    device: String,
    action: ServerModelAction,
    id: String,
) -> Result<(), String> {
    act(&set_server(&app, &device)?, action, &id)
        .await
        .map_err(|e| e.to_string())
}

async fn act(server: &ServerUpstream, action: ServerModelAction, id: &str) -> Result<()> {
    let (path, body) = match action {
        ServerModelAction::Select => ("select", serde_json::json!({ "id": id })),
        ServerModelAction::Download => ("download", serde_json::json!({ "id": id, "use": true })),
        ServerModelAction::Cancel => ("cancel", serde_json::json!({ "id": id })),
        ServerModelAction::Delete => ("delete", serde_json::json!({ "id": id })),
    };
    let reply = HTTP
        .post(format!("{}/v1/models/{path}", base(server)))
        .bearer_auth(server.key.trim())
        .json(&body)
        .send()
        .await?;
    if reply.status().is_success() {
        return Ok(());
    }
    Err(refusal(reply).await)
}

/// Why the server refused, in its own words.
async fn refusal(reply: reqwest::Response) -> anyhow::Error {
    let status = reply.status();
    let body = reply.bytes().await.unwrap_or_default();
    let answer: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    match answer["error"]["message"].as_str() {
        Some(message) => anyhow!("{message}"),
        None => anyhow!("status {status}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(url: &str) -> ServerUpstream {
        ServerUpstream {
            url: url.into(),
            key: "key".into(),
        }
    }

    #[test]
    fn recordings_go_to_a_server_only_when_chosen_and_set() {
        let mut s = settings::get_default_settings();
        assert!(chosen(&s).is_none());
        s.transcribe_on_server = true;
        assert!(chosen(&s).is_none());
        s.server_upstream = server("http://strong:8350");
        assert_eq!(chosen(&s).unwrap().url, "http://strong:8350");
        s.server_hub = server("http://hub:8350/");
        assert_eq!(chosen(&s).unwrap().url, "http://hub:8350");
        s.transcribe_on_device = "My PC".into();
        assert_eq!(chosen(&s).unwrap().url, "http://hub:8350/v1/on/My%20PC");
        s.transcribe_on_server = false;
        assert!(chosen(&s).is_none());
    }

    #[tokio::test]
    async fn the_servers_text_is_used_and_a_missing_server_leaves_it_to_this_computer() {
        use axum::{extract::Multipart, http::HeaderMap, routing::post, Json, Router};
        let app = Router::new().route(
            "/v1/audio/transcriptions",
            post(|headers: HeaderMap, mut form: Multipart| async move {
                assert_eq!(headers["authorization"], "Bearer key");
                let bytes = form
                    .next_field()
                    .await
                    .unwrap()
                    .unwrap()
                    .bytes()
                    .await
                    .unwrap();
                Json(serde_json::json!({ "text": format!("{} bytes", bytes.len()) }))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await });
        let text = transcribe(&server(&url), &[0.0; 1_600]).await;
        assert_eq!(text.as_deref(), Some("3244 bytes")); // the WAV header and 1,600 samples
        task.abort();
        let _ = task.await;
        assert_eq!(
            transcribe(&server("http://127.0.0.1:9"), &[0.0; 1_600]).await,
            None
        );
    }

    async fn serve(app: axum::Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        url
    }

    #[tokio::test]
    async fn an_older_server_still_lists_what_it_has() {
        use axum::{routing::get, Json, Router};
        let app = Router::new().route(
            "/v1/models",
            get(|| async {
                Json(serde_json::json!({ "data": [
                    { "id": "a", "object": "model", "name": "A", "selected": true, "streaming": true },
                    { "id": "b", "object": "model", "name": "B", "selected": false },
                ]}))
            }),
        );
        let list = list_models(&server(&serve(app).await)).await.unwrap();
        assert!(!list.manageable);
        let states: Vec<_> = list.models.iter().map(|m| m.state.as_str()).collect();
        assert_eq!(states, ["active", "ready"]);
    }

    #[tokio::test]
    async fn a_refused_action_gives_the_servers_reason() {
        use axum::{http::StatusCode, routing::post, Json, Router};
        let app = Router::new()
            .route(
                "/v1/models/download",
                post(|Json(body): Json<serde_json::Value>| async move {
                    assert_eq!(body, serde_json::json!({ "id": "a", "use": true }));
                }),
            )
            .route(
                "/v1/models/delete",
                post(|| async {
                    let error = serde_json::json!({ "error": { "message": "In use" } });
                    (StatusCode::CONFLICT, Json(error))
                }),
            );
        let server = server(&serve(app).await);
        act(&server, ServerModelAction::Download, "a")
            .await
            .unwrap();
        let refused = act(&server, ServerModelAction::Delete, "a").await;
        assert_eq!(refused.unwrap_err().to_string(), "In use");
    }
}
