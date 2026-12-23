//! The apps on macOS, and which one is in front. macOS tells every app.

use super::*;
use block2::RcBlock;
use log::{info, warn};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::AnyThread;
use objc2_app_kit::{
    NSApplicationActivationPolicy, NSBitmapImageFileType, NSBitmapImageRep, NSRunningApplication,
    NSWorkspace, NSWorkspaceApplicationKey, NSWorkspaceDidActivateApplicationNotification,
};
use objc2_foundation::{NSBundle, NSDictionary, NSNotification, NSPoint, NSRect, NSSize, NSString};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;
use tauri::{AppHandle, Manager};

const LIPI: &str = "pe.boniface.lipi";
/// The side of an app's picture, in pixels.
const ICON_SIZE: f64 = 64.0;

static ICONS: OnceLock<PathBuf> = OnceLock::new();

/// An app that runs.
#[derive(Debug, Clone, Default, PartialEq)]
struct Running {
    /// Its bundle's identifier; a bare program has none.
    bundle_id: Option<String>,
    name: String,
    bundle: Option<PathBuf>,
    program: Option<PathBuf>,
}

impl Running {
    fn new(app: &NSRunningApplication) -> Self {
        let path = |url: Option<Retained<objc2_foundation::NSURL>>| {
            url.and_then(|url| url.path())
                .map(|path| PathBuf::from(path.to_string()))
        };
        Running {
            bundle_id: app.bundleIdentifier().map(|id| id.to_string()),
            name: app
                .localizedName()
                .map(|name| name.to_string())
                .unwrap_or_default(),
            bundle: path(app.bundleURL()),
            program: path(app.executableURL()),
        }
    }

    fn id(&self) -> Option<String> {
        self.bundle_id.clone().or_else(|| {
            let program = self.program.as_ref()?;
            Some(format!("{FILE}{}", program.to_string_lossy()))
        })
    }

    /// Whether this is the app with this id: a bundle's identifier or a picked
    /// file.
    fn is_of(&self, id: &str) -> bool {
        if let Some(file) = id.strip_prefix(FILE) {
            let file = Some(Path::new(file));
            return self.program.as_deref() == file || self.bundle.as_deref() == file;
        }
        self.bundle_id
            .as_ref()
            .is_some_and(|own| own.eq_ignore_ascii_case(id))
    }
}

fn is_ignored(ignored: &[IgnoredApp], app: &Running) -> bool {
    app.bundle_id.as_deref() != Some(LIPI) && ignored.iter().any(|other| app.is_of(&other.id))
}

fn bundle_id(app: &Path) -> Option<String> {
    let bundle = NSBundle::bundleWithPath(&NSString::from_str(&app.to_string_lossy()))?;
    bundle.bundleIdentifier().map(|id| id.to_string())
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The apps in a folder, and in its folders down to `depth`.
fn apps_in(folder: &Path, depth: u8, found: &mut Vec<PathBuf>) {
    let Ok(files) = folder.read_dir() else { return };
    for path in files.flatten().map(|file| file.path()) {
        if path.extension().is_some_and(|ending| ending == "app") {
            found.push(path);
        } else if depth > 0 && path.is_dir() {
            apps_in(&path, depth - 1, found);
        }
    }
}

fn installed() -> Vec<PathBuf> {
    let mut found = Vec::new();
    apps_in(Path::new("/Applications"), 1, &mut found);
    apps_in(Path::new("/System/Applications"), 1, &mut found);
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        apps_in(&home.join("Applications"), 1, &mut found);
        apps_in(
            &home.join("Library/Application Support/Steam/steamapps/common"),
            2,
            &mut found,
        );
    }
    found
}

/// The app's picture as a PNG file, made the first time it is asked for.
fn icon(id: &str, app: &Path) -> Option<String> {
    let name: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let file = ICONS.get()?.join(format!("{name}.png"));
    if !file.exists() {
        let png = objc2::rc::autoreleasepool(|_| {
            let image = NSWorkspace::sharedWorkspace()
                .iconForFile(&NSString::from_str(&app.to_string_lossy()));
            let mut rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(ICON_SIZE, ICON_SIZE));
            // SAFETY: `rect` outlives the call, and no hints are given.
            let picture =
                unsafe { image.CGImageForProposedRect_context_hints(&mut rect, None, None) }?;
            let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &picture);
            // SAFETY: an empty dictionary has no value of a wrong type.
            unsafe {
                bitmap.representationUsingType_properties(
                    NSBitmapImageFileType::PNG,
                    &NSDictionary::new(),
                )
            }
            .map(|data| data.to_vec())
        })?;
        std::fs::write(&file, png).ok()?;
    }
    Some(file.to_string_lossy().into_owned())
}

fn running() -> Vec<Running> {
    NSWorkspace::sharedWorkspace()
        .runningApplications()
        .iter()
        .filter(|app| app.activationPolicy() == NSApplicationActivationPolicy::Regular)
        .map(|app| Running::new(&app))
        .filter(|app| app.bundle_id.as_deref() != Some(LIPI))
        .collect()
}

/// The installed and the open apps, each once.
pub fn known_apps() -> Vec<KnownApp> {
    let mut apps: Vec<KnownApp> = Vec::new();
    for path in installed() {
        let Some(id) = bundle_id(&path) else { continue };
        if id == LIPI || apps.iter().any(|app| app.id.eq_ignore_ascii_case(&id)) {
            continue;
        }
        apps.push(KnownApp {
            icon: icon(&id, &path),
            name: stem(&path),
            id,
            open: false,
        });
    }
    for open in running() {
        if let Some(app) = apps.iter_mut().find(|app| open.is_of(&app.id)) {
            app.open = true;
        } else if let Some(id) = open.id() {
            let path = open.bundle.as_ref().or(open.program.as_ref());
            apps.push(KnownApp {
                icon: path.and_then(|path| icon(&id, path)),
                name: open.name,
                id,
                open: true,
            });
        }
    }
    apps.sort_by_key(|app| app.name.to_lowercase());
    apps
}

/// See `get_app_from_file`.
pub fn app_from_file(path: &str) -> IgnoredApp {
    let file = Path::new(path);
    IgnoredApp {
        id: bundle_id(file).unwrap_or_else(|| format!("{FILE}{path}")),
        name: stem(file),
    }
}

/// Follows the app in front for the life of Lipi. Call once the shortcuts are
/// registered.
pub fn spawn(app: AppHandle) {
    let (tx, rx) = channel::<Running>();
    let follower = app.clone();
    let followed = app.run_on_main_thread(move || follow(tx));
    if let Err(e) = followed {
        warn!("Focused app: not followed: {e}");
        return;
    }
    std::thread::spawn(move || {
        // Drawing every app's picture takes a while the first time.
        if let Ok(cache) = follower.path().app_cache_dir() {
            let icons = cache.join("app-icons");
            if std::fs::create_dir_all(&icons).is_ok() && ICONS.set(icons).is_ok() {
                std::thread::spawn(known_apps);
            }
        }
        // Its own thread: (un)registering waits for the main thread.
        for front in rx {
            let ignored = is_ignored(&get_settings(&follower).ignored_apps, &front);
            let_shortcuts_go(&follower, ignored);
        }
    });
}

fn follow(tell: Sender<Running>) {
    let workspace = NSWorkspace::sharedWorkspace();
    if let Some(front) = workspace.frontmostApplication() {
        let _ = tell.send(Running::new(&front));
    }
    let activated = RcBlock::new(move |notification: NonNull<NSNotification>| {
        // SAFETY: the notification is alive while its observer runs.
        let info = unsafe { notification.as_ref() }.userInfo();
        let front: Option<Retained<AnyObject>> =
            info.and_then(|info| info.objectForKey(unsafe { NSWorkspaceApplicationKey }));
        if let Some(front) = front.and_then(|app| app.downcast::<NSRunningApplication>().ok()) {
            let _ = tell.send(Running::new(&front));
        }
    });
    // SAFETY: the block only sends to a channel; it runs on this, the main thread.
    let observer = unsafe {
        workspace
            .notificationCenter()
            .addObserverForName_object_queue_usingBlock(
                Some(NSWorkspaceDidActivateApplicationNotification),
                None,
                None,
                &activated,
            )
    };
    // For the life of Lipi.
    std::mem::forget(observer);
    AVAILABLE.store(true, Ordering::SeqCst);
    info!("Focused app: macOS reports it");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(id: &str) -> Vec<IgnoredApp> {
        vec![IgnoredApp {
            id: id.into(),
            name: "Game".into(),
        }]
    }

    #[test]
    fn only_a_listed_app_is_ignored() {
        let game = Running {
            bundle_id: Some("com.example.Game".into()),
            ..Default::default()
        };
        assert!(is_ignored(&listed("com.example.game"), &game));
        assert!(!is_ignored(&listed("com.example.other"), &game));
        assert!(!is_ignored(&[], &game));
    }

    #[test]
    fn lipi_itself_never_lets_the_shortcuts_go() {
        let lipi = Running {
            bundle_id: Some(LIPI.into()),
            ..Default::default()
        };
        assert!(!is_ignored(&listed(LIPI), &lipi));
    }

    #[test]
    fn a_program_without_a_bundle_is_found_by_its_file() {
        let game = Running {
            program: Some("/games/fun/run".into()),
            ..Default::default()
        };
        assert_eq!(game.id().as_deref(), Some("file:/games/fun/run"));
        assert!(is_ignored(&listed("file:/games/fun/run"), &game));
        assert!(!is_ignored(&listed("file:/games/other/run"), &game));
    }

    #[test]
    fn the_calendar_is_installed_and_picked_by_its_bundle() {
        let calendar = "/System/Applications/Calendar.app";
        assert!(installed().iter().any(|app| app == Path::new(calendar)));
        let app = app_from_file(calendar);
        assert_eq!(
            (app.id.as_str(), app.name.as_str()),
            ("com.apple.iCal", "Calendar")
        );
    }
}
