//! The mouse's side buttons as shortcuts on Linux.
//!
//! Wayland shows an app no mouse button pressed outside its own windows, and
//! global shortcuts are for keys only, so the buttons are read from the input
//! devices, as far as the system lets this user read them.
//!
//! A device that carries nothing but one side button (its `phys` starts with
//! [`LONE_BUTTON`]; a mouse remapper can make one) is taken over while its
//! button is a shortcut, so the app in front doesn't also go back or forward.
//! Other mice are only listened to: taking one over would stop its pointer.

use evdev::{raw_stream::RawDevice, EventSummary, KeyCode};
use log::{debug, info, warn};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};
use tauri::{AppHandle, Emitter};

use super::handler::handle_shortcut_event;

const LONE_BUTTON: &str = "lipi/side-button";
/// How soon a mouse plugged in is noticed.
const RESCAN_MS: i32 = 2000;

/// Which button does what.
#[derive(Default)]
struct Wanted {
    /// Button name to binding id.
    bindings: HashMap<&'static str, String>,
    /// A new shortcut is being chosen: buttons are only told to the window.
    choosing: bool,
}

static WANTED: Mutex<Option<Wanted>> = Mutex::new(None);
static WAKE: OnceLock<UnixStream> = OnceLock::new();

fn wanted() -> MutexGuard<'static, Option<Wanted>> {
    WANTED.lock().unwrap_or_else(|e| e.into_inner())
}

/// The button's name in a shortcut, as handy-keys writes it.
fn name_of(code: KeyCode) -> Option<&'static str> {
    match code {
        KeyCode::BTN_SIDE => Some("mousex1"),
        KeyCode::BTN_EXTRA => Some("mousex2"),
        _ => None,
    }
}

/// The side button a shortcut stands for, if it is one.
pub fn parse(raw: &str) -> Option<&'static str> {
    match raw.trim().to_lowercase().as_str() {
        "mousex1" => Some("mousex1"),
        "mousex2" => Some("mousex2"),
        _ => None,
    }
}

pub fn register(app: &AppHandle, button: &'static str, binding_id: &str) -> Result<(), String> {
    {
        let mut wanted = wanted();
        let bindings = &mut wanted.get_or_insert_default().bindings;
        if bindings.contains_key(button) {
            return Err(format!("Shortcut '{button}' is already in use"));
        }
        bindings.insert(button, binding_id.to_string());
    }
    wake(app);
    Ok(())
}

pub fn unregister(app: &AppHandle, button: &'static str) {
    if let Some(wanted) = wanted().as_mut() {
        wanted.bindings.remove(button);
    }
    wake(app);
}

/// While a new shortcut is chosen, buttons go to the window as
/// `mouse-button-chosen` events.
pub fn set_choosing(app: &AppHandle, choosing: bool) {
    wanted().get_or_insert_default().choosing = choosing;
    wake(app);
}

/// Makes the reader look at [`WANTED`] again; the first call starts it.
fn wake(app: &AppHandle) {
    let waker = WAKE.get_or_init(|| {
        let (ours, theirs) = UnixStream::pair().expect("a socket pair");
        let _ = ours.set_nonblocking(true);
        let _ = theirs.set_nonblocking(true);
        let app = app.clone();
        std::thread::spawn(move || read_buttons(&app, theirs));
        ours
    });
    let mut waker = waker;
    let _ = waker.write(&[1]);
}

struct Mouse {
    device: RawDevice,
    lone: bool,
    taken: bool,
}

impl Mouse {
    fn open(path: &PathBuf) -> Option<Self> {
        let device = RawDevice::open(path).ok()?;
        let keys = device.supported_keys()?;
        if !keys.iter().any(|key| name_of(key).is_some()) {
            return None;
        }
        // SAFETY: the descriptor is open for as long as `device` lives.
        unsafe {
            let fd = device.as_raw_fd();
            let flags = libc::fcntl(fd, libc::F_GETFL);
            if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
                return None;
            }
        }
        let lone = device
            .physical_path()
            .is_some_and(|phys| phys.starts_with(LONE_BUTTON));
        info!(
            "Mouse buttons: reading {} ({})",
            device.name().unwrap_or("a mouse"),
            path.display()
        );
        Some(Mouse {
            device,
            lone,
            taken: false,
        })
    }

    /// Takes the device over, or gives it back. Not while its button is down:
    /// the desktop would never see it come up. Tried again at the next look.
    fn take(&mut self, wanted: &Wanted) {
        if !self.lone {
            return;
        }
        let take = self.device.supported_keys().is_some_and(|keys| {
            keys.iter()
                .filter_map(name_of)
                .any(|name| wanted.choosing || wanted.bindings.contains_key(name))
        });
        if take == self.taken {
            return;
        }
        if self
            .device
            .get_key_state()
            .is_ok_and(|down| down.iter().next().is_some())
        {
            return;
        }
        let done = if take {
            self.device.grab()
        } else {
            self.device.ungrab()
        };
        match done {
            Ok(()) => self.taken = take,
            Err(e) => warn!("Mouse buttons: couldn't take the button over: {e}"),
        }
    }
}

fn read_buttons(app: &AppHandle, mut woken: UnixStream) {
    let mut mice: HashMap<PathBuf, Mouse> = HashMap::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    loop {
        let idle = {
            let mut wanted = wanted();
            let wanted = wanted.get_or_insert_default();
            let idle = wanted.bindings.is_empty() && !wanted.choosing;
            if !idle {
                find_mice(&mut mice, &mut seen);
            }
            for mouse in mice.values_mut() {
                mouse.take(wanted);
            }
            idle
        };
        if idle && mice.values().all(|mouse| !mouse.taken) {
            mice.clear();
            seen.clear();
        }

        let paths: Vec<PathBuf> = mice.keys().cloned().collect();
        let mut fds: Vec<libc::pollfd> = std::iter::once(woken.as_raw_fd())
            .chain(paths.iter().map(|path| mice[path].device.as_raw_fd()))
            .map(|fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        let timeout = if mice.is_empty() && idle {
            -1
        } else {
            RESCAN_MS
        };
        // SAFETY: `fds` is a live array of its own length.
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };

        if fds[0].revents != 0 {
            let _ = woken.read(&mut [0; 64]);
        }
        for (path, fd) in paths.iter().zip(&fds[1..]) {
            if fd.revents == 0 {
                continue;
            }
            let Some(mouse) = mice.get_mut(path) else {
                continue;
            };
            let presses = mouse.device.fetch_events().map(|events| {
                events
                    .filter_map(|event| match event.destructure() {
                        EventSummary::Key(_, code, value @ (0 | 1)) => {
                            Some((name_of(code)?, value == 1))
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            });
            let presses = match presses {
                Ok(presses) => presses,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
                Err(e) => {
                    debug!("Mouse buttons: {} is gone: {e}", path.display());
                    mice.remove(path);
                    seen.retain(|known| known != path);
                    // Its button can't come up any more.
                    for name in ["mousex1", "mousex2"] {
                        tell(app, name, false);
                    }
                    continue;
                }
            };
            for (button, is_pressed) in presses {
                tell(app, button, is_pressed);
            }
        }
    }
}

fn find_mice(mice: &mut HashMap<PathBuf, Mouse>, seen: &mut Vec<PathBuf>) {
    let Ok(files) = std::fs::read_dir("/dev/input") else {
        return;
    };
    let paths: Vec<PathBuf> = files
        .flatten()
        .map(|file| file.path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("event"))
        })
        .collect();
    seen.retain(|path| paths.contains(path));
    for path in paths {
        if seen.contains(&path) {
            continue;
        }
        // A new device is made readable a moment after it appears.
        if std::fs::File::open(&path).is_err() {
            continue;
        }
        if let Some(mouse) = Mouse::open(&path) {
            mice.insert(path.clone(), mouse);
        }
        seen.push(path);
    }
}

fn tell(app: &AppHandle, button: &'static str, is_pressed: bool) {
    let binding = {
        let wanted = wanted();
        let Some(wanted) = wanted.as_ref() else {
            return;
        };
        if wanted.choosing {
            let _ = app.emit("mouse-button-chosen", (button, is_pressed));
            return;
        }
        wanted.bindings.get(button).cloned()
    };
    if let Some(binding_id) = binding {
        debug!("mouse button: binding={binding_id}, button={button}, pressed={is_pressed}");
        handle_shortcut_event(app, &binding_id, button, is_pressed);
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn only_the_side_buttons_are_mouse_shortcuts() {
        assert_eq!(parse("MouseX1"), Some("mousex1"));
        assert_eq!(parse("mousex2"), Some("mousex2"));
        for raw in ["", "pause", "ctrl+mousex1", "mouseleft"] {
            assert_eq!(parse(raw), None, "{raw}");
        }
    }
}
