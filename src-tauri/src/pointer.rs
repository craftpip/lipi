//! A phone's touchpad moves this computer's mouse, through the hub (`hub.rs`).
//!
//! On the hub:
//! - `POST /v1/devices/{name}/pointer`  a phone's open touchpad: a body that
//!   goes on for as long as it is open, one [`Act`] a line
//! - `GET  /v1/hub/pointer/{id}`        the same lines, for the computer; the
//!   answer ends when the touchpad closes
//!
//! Streams, not a request per move: over a VPN a round trip for each would make
//! the pointer stutter. The phone sends at least every two seconds, so either
//! side can tell a phone that went away, and lets go of a held button.
//!
//! On the computer it is allowed by the same setting as typing.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use log::{info, warn};
use tauri::AppHandle;
use tokio::sync::mpsc;

use crate::hub::{new_id, HubJob};
use crate::network_server::{error, NetworkServer};
use crate::settings;

/// The job that tells a computer to fetch a touchpad's stream; `text` is its id.
pub const JOB_KEY: &str = "pointer";
/// How long a computer has to fetch it.
const PICKUP_WAIT: Duration = Duration::from_secs(4);
/// A phone silent for this long is gone.
const SILENCE: Duration = Duration::from_secs(7);
/// Longer than any touchpad stays open.
const SESSION: Duration = Duration::from_secs(12 * 60 * 60);
/// No line is near this long.
const MAX_LINE: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Left,
    Right,
}

/// One line of the stream.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    /// `m 3 -2`: the pointer moves, right and down.
    Move(i32, i32),
    /// `s 0 40`: the page follows the fingers, right and down; 120 is one notch of a wheel.
    Scroll(i32, i32),
    /// `d l`, `u r`: a button goes down or up.
    Press(Button, bool),
    /// `p`: still there.
    Alive,
}

impl Act {
    fn parse(line: &str) -> Option<Act> {
        let mut words = line.split_ascii_whitespace();
        let kind = words.next()?;
        let mut number = || {
            words
                .next()?
                .parse::<i32>()
                .ok()
                .map(|n| n.clamp(-5000, 5000))
        };
        match kind {
            "m" => Some(Act::Move(number()?, number()?)),
            "s" => Some(Act::Scroll(number()?, number()?)),
            "p" => Some(Act::Alive),
            "d" | "u" => {
                let button = match words.next()? {
                    "l" => Button::Left,
                    "r" => Button::Right,
                    _ => return None,
                };
                Some(Act::Press(button, kind == "d"))
            }
            _ => None,
        }
    }
}

/// Puts lines together from the pieces a stream arrives in.
#[derive(Default)]
struct Lines(Vec<u8>);

impl Lines {
    fn feed(&mut self, bytes: &[u8]) -> Vec<Act> {
        self.0.extend_from_slice(bytes);
        let Some(end) = self.0.iter().rposition(|b| *b == b'\n') else {
            if self.0.len() > MAX_LINE {
                self.0.clear();
            }
            return Vec::new();
        };
        let whole: Vec<u8> = self.0.drain(..=end).collect();
        String::from_utf8_lossy(&whole)
            .lines()
            .filter_map(Act::parse)
            .collect()
    }
}

// ---- The hub's side -------------------------------------------------------

struct Pending {
    /// Nobody else may fetch it.
    computer: String,
    lines: mpsc::Receiver<Bytes>,
}

/// Touchpads opened and not fetched by their computer yet.
#[derive(Default)]
pub struct Pointers(Mutex<HashMap<String, Pending>>);

/// Forgets a touchpad however it ends, a phone that hangs up included.
struct Forget<'a>(&'a NetworkServer, &'a str, &'a str);

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        let hub = self.0.hub();
        hub.pointers.0.lock().unwrap().remove(self.2);
        hub.unqueue(self.1, self.2);
    }
}

pub async fn point_on(
    State(server): State<Arc<NetworkServer>>,
    Path(name): Path<String>,
    request: Request,
) -> Response {
    let Some(caller) = server.authorize(request.headers()) else {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    };
    let hub = server.hub();
    if !hub.points(&name) {
        return error(StatusCode::NOT_FOUND, format!("{name} takes no touchpad"));
    }
    let id = new_id();
    let (tx, rx) = mpsc::channel(64);
    hub.pointers.0.lock().unwrap().insert(
        id.clone(),
        Pending {
            computer: name.clone(),
            lines: rx,
        },
    );
    let _forget = Forget(&server, &name, &id);
    hub.queue(
        &name,
        HubJob {
            id: id.clone(),
            text: id.clone(),
            enter: false,
            key: Some(JOB_KEY.into()),
            relay: None,
        },
    );
    info!("Hub: '{}' opens a touchpad for '{name}'", caller.name);
    let opened = Instant::now();
    let gone = || error(StatusCode::GATEWAY_TIMEOUT, format!("{name} didn't answer"));
    let mut body = request.into_body().into_data_stream();
    while let Ok(Some(Ok(bytes))) = tokio::time::timeout(SILENCE, body.next()).await {
        if opened.elapsed() > PICKUP_WAIT && hub.pointers.0.lock().unwrap().contains_key(&id) {
            return gone();
        }
        // Fails once the computer hung up.
        if !matches!(
            tokio::time::timeout(PICKUP_WAIT, tx.send(bytes)).await,
            Ok(Ok(()))
        ) {
            return gone();
        }
    }
    StatusCode::NO_CONTENT.into_response()
}

pub async fn fetch(
    State(server): State<Arc<NetworkServer>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(device) = server.authorize(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "Missing or unknown device key");
    };
    let pending = {
        let mut all = server.hub().pointers.0.lock().unwrap();
        match all.get(&id) {
            Some(p) if p.computer == device.name => all.remove(&id),
            _ => None,
        }
    };
    let Some(pending) = pending else {
        return error(StatusCode::NOT_FOUND, "That touchpad is closed");
    };
    let lines = futures_util::stream::unfold(pending.lines, |mut lines| async move {
        let bytes = lines.recv().await?;
        Some((Ok::<_, std::convert::Infallible>(bytes), lines))
    });
    Body::from_stream(lines).into_response()
}

// ---- The computer's side --------------------------------------------------

/// Whether a phone may, and can, move the mouse here.
pub fn offered(app: &AppHandle) -> bool {
    settings::get_settings(app).server_allow_typing && mouse::available()
}

/// Follows touchpad [id] until it closes.
pub fn spawn_follow(http: reqwest::Client, app: AppHandle, hub: &str, key: &str, id: String) {
    if !offered(&app) {
        return;
    }
    let request = http
        .get(format!("{hub}/v1/hub/pointer/{id}"))
        .bearer_auth(key)
        .timeout(SESSION);
    tauri::async_runtime::spawn(async move {
        let reply = match request.send().await {
            Ok(reply) if reply.status().is_success() => reply,
            Ok(reply) => return warn!("Touchpad: the hub answered {}", reply.status()),
            Err(e) => return warn!("Touchpad: {e}"),
        };
        info!("Touchpad opened");
        let mut stream = reply.bytes_stream();
        let mut lines = Lines::default();
        let mut held: Vec<Button> = Vec::new();
        while let Ok(Some(Ok(bytes))) = tokio::time::timeout(SILENCE, stream.next()).await {
            let acts = lines.feed(&bytes);
            // Turned off meanwhile: seen with the next sign of life.
            if acts.contains(&Act::Alive) && !offered(&app) {
                break;
            }
            for act in &acts {
                if let Act::Press(button, down) = act {
                    held.retain(|b| b != button);
                    if *down {
                        held.push(*button);
                    }
                }
            }
            if let Err(e) = act_all(&app, acts).await {
                warn!("Touchpad: {e}");
                break;
            }
        }
        let release = held.into_iter().map(|b| Act::Press(b, false)).collect();
        let _ = act_all(&app, release).await;
        info!("Touchpad closed");
    });
}

async fn act_all(app: &AppHandle, acts: Vec<Act>) -> Result<(), String> {
    if acts.is_empty() {
        return Ok(());
    }
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || mouse::act(&app, acts))
        .await
        .map_err(|e| e.to_string())?
}

/// Whole notches out of [left] plus [more]; the rest stays in [left].
fn notches(left: &mut i32, more: i32) -> i32 {
    *left += more;
    let whole = *left / 120;
    *left -= whole * 120;
    whole
}

/// A virtual mouse of the kernel's: Wayland lets no app move the pointer itself.
#[cfg(target_os = "linux")]
mod mouse {
    use super::{notches, Act, Button};
    use evdev::{
        uinput::VirtualDevice, AttributeSet, EventType, InputEvent, KeyCode, RelativeAxisCode,
    };
    use std::sync::Mutex;
    use std::time::Duration;
    use tauri::AppHandle;

    struct Mouse {
        device: VirtualDevice,
        /// Of a notch, across and down.
        left: (i32, i32),
    }

    /// Kept once made: the desktop needs a moment to notice a new mouse.
    static MOUSE: Mutex<Option<Mouse>> = Mutex::new(None);

    pub fn available() -> bool {
        std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/uinput")
            .is_ok()
    }

    fn make() -> std::io::Result<Mouse> {
        let device = VirtualDevice::builder()?
            .name("Lipi touchpad")
            .with_keys(&AttributeSet::from_iter([
                KeyCode::BTN_LEFT,
                KeyCode::BTN_RIGHT,
                KeyCode::BTN_MIDDLE,
            ]))?
            .with_relative_axes(&AttributeSet::from_iter([
                RelativeAxisCode::REL_X,
                RelativeAxisCode::REL_Y,
                RelativeAxisCode::REL_WHEEL,
                RelativeAxisCode::REL_HWHEEL,
                RelativeAxisCode::REL_WHEEL_HI_RES,
                RelativeAxisCode::REL_HWHEEL_HI_RES,
            ]))?
            .build()?;
        std::thread::sleep(Duration::from_millis(400));
        Ok(Mouse {
            device,
            left: (0, 0),
        })
    }

    fn rel(axis: RelativeAxisCode, by: i32) -> InputEvent {
        InputEvent::new(EventType::RELATIVE.0, axis.0, by)
    }

    pub fn act(_app: &AppHandle, acts: Vec<Act>) -> Result<(), String> {
        let mut slot = MOUSE.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(make().map_err(|e| format!("can't make a mouse: {e}"))?);
        }
        let Some(mouse) = slot.as_mut() else {
            return Ok(());
        };
        for act in acts {
            let events = match act {
                Act::Alive => continue,
                Act::Move(x, y) => vec![
                    rel(RelativeAxisCode::REL_X, x),
                    rel(RelativeAxisCode::REL_Y, y),
                ],
                Act::Scroll(x, y) => {
                    // The page follows the fingers: down is the wheel turned up, right is a scroll to the left.
                    let (x, y) = (-x, y);
                    let mut events = vec![
                        rel(RelativeAxisCode::REL_HWHEEL_HI_RES, x),
                        rel(RelativeAxisCode::REL_WHEEL_HI_RES, y),
                    ];
                    let whole = (notches(&mut mouse.left.0, x), notches(&mut mouse.left.1, y));
                    if whole.0 != 0 {
                        events.push(rel(RelativeAxisCode::REL_HWHEEL, whole.0));
                    }
                    if whole.1 != 0 {
                        events.push(rel(RelativeAxisCode::REL_WHEEL, whole.1));
                    }
                    events
                }
                Act::Press(button, down) => {
                    let code = match button {
                        Button::Left => KeyCode::BTN_LEFT,
                        Button::Right => KeyCode::BTN_RIGHT,
                    };
                    vec![InputEvent::new(EventType::KEY.0, code.0, i32::from(down))]
                }
            };
            if let Err(e) = mouse.device.emit(&events) {
                *slot = None; // a new one next time
                return Err(e.to_string());
            }
        }
        Ok(())
    }
}

#[cfg(not(target_os = "linux"))]
mod mouse {
    use super::{notches, Act, Button};
    use enigo::{Axis, Coordinate, Direction, Mouse};
    use std::sync::Mutex;
    use tauri::AppHandle;

    /// Of a notch, across and down.
    static LEFT: Mutex<(i32, i32)> = Mutex::new((0, 0));
    /// Parts of a notch to a line scrolled.
    const LINES: i32 = 3;

    pub fn available() -> bool {
        true
    }

    pub fn act(app: &AppHandle, acts: Vec<Act>) -> Result<(), String> {
        crate::clipboard::with_enigo(app, move |enigo| {
            for act in acts {
                match act {
                    Act::Alive => {}
                    Act::Move(x, y) => enigo
                        .move_mouse(x, y, Coordinate::Rel)
                        .map_err(|e| e.to_string())?,
                    Act::Scroll(x, y) => {
                        let (across, down) = {
                            let mut left = LEFT.lock().unwrap_or_else(|e| e.into_inner());
                            // The page follows the fingers, so the scroll goes the other way.
                            (
                                notches(&mut left.0, -x * LINES),
                                notches(&mut left.1, -y * LINES),
                            )
                        };
                        if across != 0 {
                            enigo
                                .scroll(across, Axis::Horizontal)
                                .map_err(|e| e.to_string())?;
                        }
                        if down != 0 {
                            enigo
                                .scroll(down, Axis::Vertical)
                                .map_err(|e| e.to_string())?;
                        }
                    }
                    Act::Press(button, down) => {
                        let button = match button {
                            Button::Left => enigo::Button::Left,
                            Button::Right => enigo::Button::Right,
                        };
                        let direction = if down {
                            Direction::Press
                        } else {
                            Direction::Release
                        };
                        enigo.button(button, direction).map_err(|e| e.to_string())?;
                    }
                }
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_come_together_from_pieces() {
        let mut lines = Lines::default();
        assert_eq!(
            lines.feed(b"m 3 -2\nd l\ns 0"),
            [Act::Move(3, -2), Act::Press(Button::Left, true)]
        );
        assert_eq!(
            lines.feed(b" 40\nu r\np\n"),
            [
                Act::Scroll(0, 40),
                Act::Press(Button::Right, false),
                Act::Alive
            ]
        );
    }

    #[test]
    fn what_is_not_an_act_is_skipped() {
        let mut lines = Lines::default();
        assert_eq!(
            lines.feed(b"x 1 2\nm 1\nd q\n\nm 99999 0\n"),
            [Act::Move(5000, 0)]
        );
        assert!(lines.feed(&[b'm'; 1000]).is_empty());
        assert!(lines.0.is_empty());
    }

    #[test]
    fn small_scrolls_add_up_to_a_notch_either_way() {
        let mut left = 0;
        assert_eq!(notches(&mut left, 70), 0);
        assert_eq!(notches(&mut left, 70), 1);
        assert_eq!(left, 20);
        assert_eq!(notches(&mut left, -150), -1);
        assert_eq!(left, -10);
    }
}
