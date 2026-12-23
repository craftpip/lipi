//! Where the mouse is while the overlay floats beside it.
//!
//! Wayland tells no app where the mouse is, but a KWin script can ask. It runs
//! only while the overlay shows, and stops by itself should Lipi be gone.

use log::{debug, warn};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::AppHandle;
use zbus::blocking::{connection, Connection};

const PATH: &str = "/pe/boniface/lipi/Mouse";
/// How long the overlay waits for the first position. It usually takes 10 ms.
const FIRST_POSITION: Duration = Duration::from_millis(80);

struct Mouse {
    /// Where it is on the desktop, while followed.
    at: Option<(i32, i32)>,
    /// The name of the script running in KWin.
    script: Option<String>,
}

static MOUSE: Mutex<Mouse> = Mutex::new(Mouse {
    at: None,
    script: None,
});
static MOVED: Condvar = Condvar::new();
static BUS: OnceLock<Option<Connection>> = OnceLock::new();
static SCRIPTS: AtomicU64 = AtomicU64::new(0);

fn mouse() -> std::sync::MutexGuard<'static, Mouse> {
    MOUSE.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the KWin script calls.
struct Listener {
    app: AppHandle,
}

#[zbus::interface(name = "pe.boniface.lipi.Mouse")]
impl Listener {
    fn at(&self, x: i32, y: i32) {
        {
            let mut mouse = mouse();
            if mouse.script.is_none() || mouse.at == Some((x, y)) {
                return;
            }
            mouse.at = Some((x, y));
        }
        MOVED.notify_all();
        crate::overlay::follow_mouse(&self.app);
    }
}

fn script(service: &str) -> String {
    // It asks 60 times a second, and calls when the mouse has moved, or once a
    // second to hear whether anyone still listens.
    format!(
        r#"var x, y, quiet = 0, unanswered = 0, timer = new QTimer();
function look() {{
    var at = workspace.cursorPos, newX = Math.round(at.x), newY = Math.round(at.y);
    if (newX === x && newY === y && ++quiet < 60) return;
    x = newX; y = newY; quiet = 0;
    if (++unanswered > 180) {{ timer.stop(); return; }}
    callDBus("{service}", "{PATH}", "pe.boniface.lipi.Mouse", "At", x, y, function () {{ unanswered = 0; }});
}}
timer.interval = 16;
timer.timeout.connect(look);
timer.start();
look();
"#
    )
}

fn bus(app: &AppHandle) -> Option<&'static Connection> {
    BUS.get_or_init(|| {
        connection::Builder::session()
            .and_then(|b| b.serve_at(PATH, Listener { app: app.clone() }))
            .and_then(|b| b.build())
            .inspect_err(|e| warn!("Mouse: no session bus: {e}"))
            .ok()
    })
    .as_ref()
}

fn kwin<B: serde::Serialize + zbus::zvariant::DynamicType>(
    bus: &Connection,
    method: &str,
    body: &B,
) -> zbus::Result<()> {
    let scripting = Some("org.kde.kwin.Scripting");
    bus.call_method(Some("org.kde.KWin"), "/Scripting", scripting, method, body)
        .map(|_| ())
}

fn file_of(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("{name}.js"))
}

/// Follows the mouse until [`stop`]. Returns once the first position is known,
/// or soon after if KWin gives none.
pub fn start(app: &AppHandle) {
    let mut held = mouse();
    if held.script.is_some() {
        return;
    }
    let Some(bus) = bus(app) else { return };
    // A name of its own each time: KWin drops a script a little after it was
    // told to, and wouldn't load one of the same name until then.
    let name = format!(
        "lipi-mouse-{}-{}",
        std::process::id(),
        SCRIPTS.fetch_add(1, Ordering::SeqCst)
    );
    held.at = None;
    held.script = Some(name.clone());
    drop(held);

    let file = file_of(&name);
    let service = bus.unique_name().map(|n| n.to_string()).unwrap_or_default();
    let loaded = std::fs::write(&file, script(&service))
        .map_err(zbus::Error::from)
        .and_then(|()| {
            let path = file.to_string_lossy().into_owned();
            kwin(bus, "loadScript", &(path.as_str(), name.as_str()))
        })
        // Runs every script that waits; see `focused_app.rs`.
        .and_then(|()| kwin(bus, "start", &()));
    if let Err(e) = loaded {
        debug!("Mouse: KWin doesn't report it: {e}");
        stop();
        return;
    }
    if mouse().script.as_ref() != Some(&name) {
        // Stopped while KWin was loading it, so nobody told KWin to drop it.
        let _ = kwin(bus, "unloadScript", &(name.as_str(),));
        let _ = std::fs::remove_file(file);
        return;
    }

    let until = Instant::now() + FIRST_POSITION;
    let mut held = mouse();
    while held.at.is_none() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            debug!("Mouse: no position from KWin yet");
            break;
        }
        held = MOVED
            .wait_timeout(held, left)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    if held.at.is_some() {
        // It runs, so KWin has read it.
        let _ = std::fs::remove_file(file);
    }
}

pub fn stop() {
    let Some(name) = ({
        let mut mouse = mouse();
        mouse.at = None;
        mouse.script.take()
    }) else {
        return;
    };
    if let Some(Some(bus)) = BUS.get() {
        if let Err(e) = kwin(bus, "unloadScript", &(name.as_str(),)) {
            debug!("Mouse: couldn't stop following it: {e}");
        }
    }
    let _ = std::fs::remove_file(file_of(&name));
}

/// Where the mouse is on the desktop; `None` when it isn't followed.
pub fn position() -> Option<(i32, i32)> {
    mouse().at
}
