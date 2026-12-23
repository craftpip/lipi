//! The Linux PRIMARY selection (the text last highlighted, pasted with
//! middle-click). Shift+Insert reads it instead of the clipboard in many
//! terminals (kitty, Ghostty, Alacritty, foot, xterm, VTE/GNOME Terminal),
//! while GUI apps read the clipboard. Writing the transcript to both lets one
//! Shift+Insert paste it everywhere.
//!
//! Wayland uses wl-clipboard when it is installed (the same tool Handy uses for
//! the clipboard there); everything else goes through arboard.

use log::{debug, warn};
use std::io::Read;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::utils::is_wayland;
use arboard::{ClearExtLinux, Clipboard, GetExtLinux, LinuxClipboardKind, SetExtLinux};

/// A frozen selection owner must not hang the paste: wl-paste waits for it.
const READ_TIMEOUT: Duration = Duration::from_millis(500);

/// wl-copy waits for the compositor to give it the focus, which never comes
/// while the screen is locked. Without a limit that paste would hold up every
/// later one, also after unlocking.
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// Runs wl-copy with `args`, and ends it when it can't finish in time.
pub(crate) fn run_wl_copy(args: &[&str]) -> Result<(), String> {
    // Stdio::null: wl-copy forks a server that would keep piped fds open.
    let child = Command::new("wl-copy")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to execute wl-copy: {e}"))?;
    match wait_or_kill(child, WRITE_TIMEOUT)? {
        Some(status) if status.success() => Ok(()),
        Some(_) => Err("wl-copy failed".into()),
        None => Err("wl-copy did not finish in time (is the screen locked?)".into()),
    }
}

/// Waits for `child` to end, or kills it after `limit` and returns `None`.
fn wait_or_kill(mut child: Child, limit: Duration) -> Result<Option<ExitStatus>, String> {
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(Some(status)),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            other => {
                let _ = child.kill();
                let _ = child.wait();
                return other.map(|_| None).map_err(|e| e.to_string());
            }
        }
    }
}

/// arboard serves X11 selections from a background context that lives as
/// long as a `Clipboard` does, so keep one for the life of the process.
static ARBOARD: Mutex<Option<Clipboard>> = Mutex::new(None);

fn with_arboard<T>(
    f: impl FnOnce(&mut Clipboard) -> Result<T, arboard::Error>,
) -> Result<T, String> {
    let mut guard = ARBOARD.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        *guard = Some(Clipboard::new().map_err(|e| format!("Failed to open clipboard: {e}"))?);
    }
    f(guard.as_mut().expect("initialized above")).map_err(|e| e.to_string())
}

fn use_wl_clipboard() -> bool {
    is_wayland() && which("wl-copy") && which("wl-paste")
}

fn which(tool: &str) -> bool {
    Command::new("which")
        .arg(tool)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// The current PRIMARY text, or `None` when it is empty, not text, or unreadable.
pub fn read() -> Option<String> {
    let text = if use_wl_clipboard() {
        read_via_wl_paste()
    } else {
        with_arboard(|c| c.get().clipboard(LinuxClipboardKind::Primary).text())
            .map_err(|e| debug!("No primary selection to save: {e}"))
            .ok()
    };
    text.filter(|t| !t.is_empty())
}

fn read_via_wl_paste() -> Option<String> {
    let mut child = Command::new("wl-paste")
        .args(["--primary", "--no-newline", "--type", "text"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| warn!("Failed to run wl-paste: {e}"))
        .ok()?;
    let deadline = Instant::now() + READ_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    // Exits non-zero when nothing is selected.
                    return None;
                }
                let mut out = Vec::new();
                child.stdout.take()?.read_to_end(&mut out).ok()?;
                return String::from_utf8(out).ok();
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                warn!("wl-paste --primary did not answer in time; not saving the selection");
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Puts `text` on PRIMARY.
pub fn write(text: &str) -> Result<(), String> {
    if use_wl_clipboard() {
        return run_wl_copy(&["--primary", "--", text])
            .map_err(|e| format!("{e} (does the compositor support the primary selection?)"));
    }
    with_arboard(|c| c.set().clipboard(LinuxClipboardKind::Primary).text(text))
}

/// Puts back what [`read`] saved, or empties PRIMARY if there was nothing.
pub fn restore(saved: Option<String>) {
    let result = match saved {
        Some(text) => write(&text),
        None => clear(),
    };
    if let Err(e) = result {
        warn!("Failed to restore the primary selection: {e}");
    }
}

fn clear() -> Result<(), String> {
    if use_wl_clipboard() {
        return run_wl_copy(&["--primary", "--clear"]);
    }
    with_arboard(|c| c.clear_with().clipboard(LinuxClipboardKind::Primary))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stuck_tool_is_ended_instead_of_waited_for() {
        let child = Command::new("sleep").arg("30").spawn().expect("run sleep");
        let started = Instant::now();
        let status = wait_or_kill(child, Duration::from_millis(50)).expect("wait");
        assert!(status.is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_tool_that_ends_in_time_gives_its_status() {
        let child = Command::new("true").spawn().expect("run true");
        let status = wait_or_kill(child, Duration::from_secs(5)).expect("wait");
        assert!(status.expect("ended by itself").success());
    }
}
