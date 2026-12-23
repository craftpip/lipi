//! Where the mouse is while the overlay floats beside it, on macOS.
//!
//! Any app may ask for the position, so it is looked up 60 times a second, and
//! only while the overlay shows.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::AppHandle;

const LOOK_EVERY: Duration = Duration::from_millis(16);

#[repr(C)]
struct CgPoint {
    x: f64,
    y: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreate(source: *const c_void) -> *const c_void;
    fn CGEventGetLocation(event: *const c_void) -> CgPoint;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: *const c_void);
}

/// Told to stop following; its own flag for each time it is followed.
static FOLLOWING: Mutex<Option<std::sync::Arc<AtomicBool>>> = Mutex::new(None);

/// Follows the mouse until [`stop`].
pub fn start(app: &AppHandle) {
    let mut following = FOLLOWING.lock().unwrap_or_else(|e| e.into_inner());
    if following.is_some() {
        return;
    }
    let stopped = std::sync::Arc::new(AtomicBool::new(false));
    *following = Some(stopped.clone());
    let app = app.clone();
    std::thread::spawn(move || {
        let mut last = position();
        while !stopped.load(Ordering::SeqCst) {
            std::thread::sleep(LOOK_EVERY);
            let now = position();
            if now != last {
                last = now;
                crate::overlay::follow_mouse(&app);
            }
        }
    });
}

pub fn stop() {
    let mut following = FOLLOWING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(stopped) = following.take() {
        stopped.store(true, Ordering::SeqCst);
    }
}

/// Where the mouse is on the desktop, in points from the main screen's top left.
pub fn position() -> Option<(i32, i32)> {
    // SAFETY: a null source is allowed, and the event is released once.
    unsafe {
        let event = CGEventCreate(std::ptr::null());
        if event.is_null() {
            return None;
        }
        let at = CGEventGetLocation(event);
        CFRelease(event);
        Some((at.x.round() as i32, at.y.round() as i32))
    }
}
