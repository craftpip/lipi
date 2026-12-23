//! Lets go of Lipi's shortcuts while an app the user listed is in front, so a
//! game that uses the same key gets it.
//!
//! macOS tells every app which one is in front. Wayland doesn't, so KWin says
//! it: a small KWin script calls back over D-Bus whenever another window is
//! activated. Elsewhere the list isn't offered.

use crate::settings::IgnoredApp;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use crate::{settings::get_settings, TranscriptionCoordinator};
use serde::Serialize;
use specta::Type;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use tauri::{AppHandle, Manager};

/// Whether the desktop reports the focused app at all.
static AVAILABLE: AtomicBool = AtomicBool::new(false);
/// A listed app is in front: no shortcut may be registered now.
static LET_GO: AtomicBool = AtomicBool::new(false);

/// Before a program's path, in the id of an app picked as a file.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const FILE: &str = "file:";

/// An app to pick from: installed, open now, or both.
#[derive(Serialize, Debug, Clone, Type)]
pub struct KnownApp {
    pub id: String,
    pub name: String,
    /// The path of its picture.
    pub icon: Option<String>,
    pub open: bool,
}

/// Whether an ignored app is in front, so the shortcuts stay unregistered.
pub fn shortcuts_let_go() -> bool {
    LET_GO.load(Ordering::SeqCst)
}

/// The installed and the open apps, by name, or `None` when this desktop
/// doesn't tell which app is in front. Not async: icons are looked up on the
/// main thread.
#[tauri::command]
#[specta::specta]
pub fn get_known_apps() -> Option<Vec<KnownApp>> {
    if !AVAILABLE.load(Ordering::SeqCst) {
        return None;
    }
    #[cfg(target_os = "linux")]
    return Some(linux::known_apps());
    #[cfg(target_os = "macos")]
    return Some(macos::known_apps());
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    None
}

/// The app behind a file the user picked: a launcher, or the program itself.
#[tauri::command]
#[specta::specta]
pub fn get_app_from_file(path: String) -> IgnoredApp {
    #[cfg(target_os = "linux")]
    return linux::app_from_file(&path);
    #[cfg(target_os = "macos")]
    return macos::app_from_file(&path);
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    IgnoredApp {
        id: path.clone(),
        name: path,
    }
}

/// Lets the shortcuts go, or takes them back. Not on the main thread:
/// (un)registering waits for it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn let_shortcuts_go(app: &AppHandle, ignored: bool) {
    if ignored == shortcuts_let_go() {
        return;
    }
    log::info!(
        "Focused app: shortcuts {}",
        if ignored { "let go" } else { "taken back" }
    );
    LET_GO.store(ignored, Ordering::SeqCst);
    if ignored {
        crate::shortcut::suspend_all_shortcuts(app);
        // A key still held down is no longer seen going up.
        if let Some(coordinator) = app.try_state::<TranscriptionCoordinator>() {
            coordinator.release_held_keys(&get_settings(app));
        }
    } else {
        crate::shortcut::resume_all_shortcuts(app);
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn spawn(_app: tauri::AppHandle) {}

#[cfg(target_os = "linux")]
pub use linux::spawn;
#[cfg(target_os = "macos")]
pub use macos::spawn;

#[cfg(target_os = "macos")]
#[path = "focused_app_macos.rs"]
mod macos;

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use gtk::gio::{prelude::AppInfoExt, AppInfo, DesktopAppInfo};
    use gtk::prelude::IconThemeExt;
    use log::{debug, info, warn};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{channel, Sender};
    use std::sync::Mutex;
    use std::time::Duration;
    use zbus::blocking::{connection, fdo::DBusProxy, Connection};

    const PATH: &str = "/pe/boniface/lipi/FocusedApp";
    const KWIN: &str = "org.kde.KWin";
    #[cfg(debug_assertions)]
    const SCRIPT_NAME: &str = "lipi-focused-app-dev";
    #[cfg(not(debug_assertions))]
    const SCRIPT_NAME: &str = "lipi-focused-app";

    /// The windows seen since Lipi started, one for each app and process.
    static WINDOWS: Mutex<Vec<Window>> = Mutex::new(Vec::new());

    /// What KWin tells of a window, and what its process tells of itself.
    #[derive(Debug, Clone, Default, PartialEq)]
    struct Window {
        class: String,
        desktop_file: String,
        title: String,
        pid: u32,
        /// The game's number, when Steam started it.
        steam_game: Option<String>,
        /// Its AppImage, else its program.
        program: Option<PathBuf>,
        /// Its command line: for a Windows game, where the game's file is.
        command: Vec<String>,
    }

    impl Window {
        fn new(class: String, desktop_file: String, title: String, pid: u32) -> Self {
            let read = |file: &str| {
                let bytes = std::fs::read(format!("/proc/{pid}/{file}")).unwrap_or_default();
                bytes
                    .split(|byte| *byte == 0)
                    .filter(|part| !part.is_empty())
                    .map(|part| String::from_utf8_lossy(part).into_owned())
                    .collect::<Vec<_>>()
            };
            let environment = read("environ");
            let variable = |name: &str| {
                environment
                    .iter()
                    .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
                    .map(str::to_string)
            };
            Window {
                steam_game: variable("SteamAppId").filter(|id| id != "0"),
                program: variable("APPIMAGE")
                    .map(PathBuf::from)
                    .or_else(|| std::fs::read_link(format!("/proc/{pid}/exe")).ok()),
                command: read("cmdline"),
                class,
                desktop_file,
                title,
                pid,
            }
        }

        /// Windows that are no app to choose: Lipi itself and helpers of the
        /// desktop.
        fn is_choosable(&self) -> bool {
            !matches!(
                self.class.to_lowercase().as_str(),
                "" | "lipi" | "handy" | "pe.boniface.lipi" | "wl-clipboard" | "plasmashell"
            )
        }

        /// Whether this is a window of the app with this id: a launcher's name,
        /// `steam_app_<number>`, a picked file, or a window class.
        fn is_of(&self, id: &str) -> bool {
            if let Some(file) = id.strip_prefix(FILE) {
                return self.runs(Path::new(file));
            }
            let steam_id = self.steam_game.as_ref().map(|n| format!("steam_app_{n}"));
            if [
                Some(&self.class),
                Some(&self.desktop_file),
                steam_id.as_ref(),
            ]
            .into_iter()
            .flatten()
            .any(|name| !name.is_empty() && name.eq_ignore_ascii_case(id))
            {
                return true;
            }
            let Some(launcher) = DesktopAppInfo::new(&format!("{id}.desktop")) else {
                return false;
            };
            match launcher.startup_wm_class() {
                Some(class) => class.eq_ignore_ascii_case(&self.class),
                None => self.is_run_by(&launcher.executable()),
            }
        }

        /// A launcher without a window class: its program, unless that only
        /// starts others.
        fn is_run_by(&self, launcher_program: &Path) -> bool {
            const STARTERS: [&str; 9] = [
                "env", "sh", "bash", "flatpak", "steam", "snap", "java", "python3", "xdg-open",
            ];
            let name = launcher_program.file_name();
            name.is_some()
                && !STARTERS
                    .iter()
                    .any(|starter| name == Some(starter.as_ref()))
                && self.program.as_deref().and_then(Path::file_name) == name
        }

        fn runs(&self, file: &Path) -> bool {
            if self.program.as_deref() == Some(file) {
                return true;
            }
            let Some(name) = file.file_name().and_then(|name| name.to_str()) else {
                return false;
            };
            // A script by its path; a Windows program by its name, as Wine
            // writes its path in the Windows way.
            let windows = name.to_lowercase().ends_with(".exe");
            self.command.iter().any(|part| {
                Path::new(part) == file
                    || (windows
                        && part
                            .rsplit(['/', '\\'])
                            .next()
                            .is_some_and(|last| last.eq_ignore_ascii_case(name)))
            })
        }
    }

    fn is_ignored(ignored: &[IgnoredApp], window: &Window) -> bool {
        window.is_choosable() && ignored.iter().any(|app| window.is_of(&app.id))
    }

    fn remember(window: &Window) {
        if !window.is_choosable() {
            return;
        }
        let mut windows = WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
        windows.retain(|seen| {
            (seen.pid, &seen.class) != (window.pid, &window.class)
                && Path::new(&format!("/proc/{}", seen.pid)).exists()
        });
        windows.push(window.clone());
    }

    /// The games Steam has installed, as (number, name).
    fn steam_games() -> Vec<(String, String)> {
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return Vec::new();
        };
        let value = |text: &str, key: &str| {
            text.lines().find_map(|line| {
                let rest = line.trim().strip_prefix(&format!("\"{key}\""))?;
                Some(rest.trim().trim_matches('"').to_string())
            })
        };
        let mut folders: Vec<PathBuf> = Vec::new();
        for steam in [
            ".local/share/Steam",
            ".var/app/com.valvesoftware.Steam/data/Steam",
        ] {
            let apps = home.join(steam).join("steamapps");
            let list = std::fs::read_to_string(apps.join("libraryfolders.vdf")).unwrap_or_default();
            folders.push(apps);
            folders.extend(
                list.lines()
                    .filter_map(|line| value(line, "path"))
                    .map(|path| Path::new(&path).join("steamapps")),
            );
        }
        let mut games = Vec::new();
        for file in folders.iter().filter_map(|f| f.read_dir().ok()).flatten() {
            let Ok(path) = file.map(|file| file.path()) else {
                continue;
            };
            if path.extension().is_none_or(|ending| ending != "acf") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            if let (Some(id), Some(name)) = (value(&text, "appid"), value(&text, "name")) {
                let tool = ["Proton ", "Steam Linux Runtime", "Steamworks "]
                    .iter()
                    .any(|start| name.starts_with(start));
                if !tool {
                    games.push((id, name));
                }
            }
        }
        games
    }

    /// The installed apps, the installed games and the open windows, each once.
    /// On the main thread, for the icons.
    pub fn known_apps() -> Vec<KnownApp> {
        let theme = gtk::IconTheme::default();
        let picture = |icon: &str| {
            let path = if icon.starts_with('/') {
                Some(PathBuf::from(icon))
            } else {
                theme
                    .as_ref()
                    .and_then(|t| t.lookup_icon(icon, 48, gtk::IconLookupFlags::empty()))
                    .and_then(|found| found.filename())
            }?;
            let shown = path
                .extension()
                .is_some_and(|ending| ending == "png" || ending == "svg");
            (shown && path.exists()).then(|| path.to_string_lossy().into_owned())
        };

        let mut apps: Vec<KnownApp> = Vec::new();
        let mut add = |id: String, name: String, icon: Option<String>| {
            if !apps.iter().any(|app| app.id.eq_ignore_ascii_case(&id)) {
                apps.push(KnownApp {
                    id,
                    name,
                    icon,
                    open: false,
                });
            }
        };
        for (number, name) in steam_games() {
            add(
                format!("steam_app_{number}"),
                name,
                picture(&format!("steam_icon_{number}")),
            );
        }
        for app in AppInfo::all().iter().filter(|app| app.should_show()) {
            let Some(id) = app.id() else { continue };
            let id = id.trim_end_matches(".desktop").to_string();
            if id == "pe.boniface.lipi" || app.name() == "Lipi" {
                continue;
            }
            let icon = app
                .icon()
                .and_then(|icon| gtk::gio::prelude::IconExt::to_string(&icon))
                .and_then(|icon| picture(&icon));
            let command = app.commandline().unwrap_or_default();
            let game = command
                .to_string_lossy()
                .split_once("steam://rungameid/")
                .map(|(_, number)| {
                    number
                        .chars()
                        .take_while(char::is_ascii_digit)
                        .collect::<String>()
                });
            add(
                game.map_or(id, |number| format!("steam_app_{number}")),
                app.name().to_string(),
                icon,
            );
        }

        let mut windows = WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
        windows.retain(|window| Path::new(&format!("/proc/{}", window.pid)).exists());
        for window in windows.iter() {
            if let Some(app) = apps.iter_mut().find(|app| window.is_of(&app.id)) {
                app.open = true;
                continue;
            }
            let name = if window.title.is_empty() {
                &window.class
            } else {
                &window.title
            };
            apps.push(KnownApp {
                id: window.class.clone(),
                name: name.clone(),
                icon: None,
                open: true,
            });
        }
        apps.sort_by_key(|app| app.name.to_lowercase());
        apps
    }

    /// See `get_app_from_file`.
    pub fn app_from_file(path: &str) -> IgnoredApp {
        let file = Path::new(path);
        let stem = file
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string());
        if file.extension().is_some_and(|ending| ending == "desktop") {
            if let Some(launcher) = DesktopAppInfo::from_filename(file) {
                return IgnoredApp {
                    id: stem,
                    name: launcher.name().to_string(),
                };
            }
        }
        IgnoredApp {
            id: format!("{FILE}{path}"),
            name: stem,
        }
    }

    /// What the KWin script calls.
    struct Listener {
        focused: Mutex<Sender<Window>>,
    }

    #[zbus::interface(name = "pe.boniface.lipi.FocusedApp")]
    impl Listener {
        /// An open window.
        fn seen(&self, class: String, desktop_file: String, title: String, pid: String) {
            let pid = pid.parse().unwrap_or(0);
            remember(&Window::new(class, desktop_file, title, pid));
        }

        /// The window that has the focus now; an empty class when none has.
        fn focused(&self, class: String, desktop_file: String, title: String, pid: String) {
            AVAILABLE.store(true, Ordering::SeqCst);
            let window = Window::new(class, desktop_file, title, pid.parse().unwrap_or(0));
            remember(&window);
            let _ = self
                .focused
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .send(window);
        }
    }

    fn script(service: &str) -> String {
        format!(
            r#"function tell(method, w) {{
    callDBus("{service}", "{PATH}", "pe.boniface.lipi.FocusedApp", method,
        w ? String(w.resourceClass || "") : "", w ? String(w.desktopFileName || "") : "", w ? String(w.caption || "") : "", w ? String(w.pid || 0) : "0");
}}
var open = workspace.windowList ? workspace.windowList() : workspace.clientList();
for (var i = 0; i < open.length; i++) if (open[i].normalWindow) tell("Seen", open[i]);
(workspace.windowActivated || workspace.clientActivated).connect(function (w) {{ tell("Focused", w); }});
tell("Focused", workspace.activeWindow || workspace.activeClient || null);
"#
        )
    }

    /// Has KWin run the script, replacing one an earlier Lipi left there.
    fn load_script(bus: &Connection, path: &Path) -> Result<(), String> {
        let service = bus.unique_name().ok_or("no name on the bus")?.to_string();
        std::fs::write(path, script(&service)).map_err(|e| e.to_string())?;
        (|| {
            let scripting = Some("org.kde.kwin.Scripting");
            let unloaded: bool = bus
                .call_method(
                    Some(KWIN),
                    "/Scripting",
                    scripting,
                    "unloadScript",
                    &(SCRIPT_NAME,),
                )?
                .body()
                .deserialize()?;
            if unloaded {
                // KWin drops it a moment later.
                std::thread::sleep(Duration::from_millis(500));
            }
            bus.call_method(
                Some(KWIN),
                "/Scripting",
                scripting,
                "loadScript",
                &(path.to_string_lossy().as_ref(), SCRIPT_NAME),
            )?;
            // Not the script's own `run`: KWin numbers scripts by how many there
            // are, so after one is unloaded the next can share a number, and
            // its `run`, with an older one. This runs every waiting script.
            bus.call_method(Some(KWIN), "/Scripting", scripting, "start", &())?;
            Ok::<_, zbus::Error>(())
        })()
        .map_err(|e| e.to_string())
    }

    fn follow_kwin(app: AppHandle, focused: Sender<Window>) -> Result<(), zbus::Error> {
        let bus = connection::Builder::session()?
            .serve_at(
                PATH,
                Listener {
                    focused: Mutex::new(focused),
                },
            )?
            .build()?;
        let names = DBusProxy::new(&bus)?;
        // Before the first look, so a KWin that starts in between isn't missed.
        let restarts = names.receive_name_owner_changed_with_args(&[(0, KWIN)])?;
        let load = || {
            let path =
                std::env::temp_dir().join(format!("{SCRIPT_NAME}-{}.js", std::process::id()));
            for _ in 0..5 {
                AVAILABLE.store(false, Ordering::SeqCst);
                if let Err(e) = load_script(&bus, &path) {
                    warn!("Focused app: KWin doesn't report it: {e}");
                    return;
                }
                // KWin reads the file after answering, so it stays until the
                // script has called, which it does at its start.
                for _ in 0..20 {
                    std::thread::sleep(Duration::from_millis(100));
                    if AVAILABLE.load(Ordering::SeqCst) {
                        let _ = std::fs::remove_file(&path);
                        info!("Focused app: KWin reports it");
                        return;
                    }
                }
            }
            let _ = std::fs::remove_file(&path);
            warn!("Focused app: KWin ran the script, but it reports nothing");
        };
        if names.name_has_owner(KWIN.try_into()?)? {
            load();
        }
        for change in restarts {
            if change.args()?.new_owner().is_some() {
                std::thread::sleep(Duration::from_secs(2)); // its scripting comes up a little later
                load();
            }
        }
        drop(app);
        Ok(())
    }

    /// Follows the focused app for the life of Lipi. Call once the shortcuts
    /// are registered.
    pub fn spawn(app: AppHandle) {
        let (tx, rx) = channel::<Window>();
        let follower = app.clone();
        std::thread::spawn(move || {
            if let Err(e) = follow_kwin(follower, tx) {
                debug!("Focused app: not followed: {e}");
            }
        });
        // Its own thread: (un)registering waits for the main thread.
        std::thread::spawn(move || {
            for window in rx {
                let ignored = is_ignored(&get_settings(&app).ignored_apps, &window);
                let_shortcuts_go(&app, ignored);
            }
        });
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn window(class: &str) -> Window {
            Window {
                class: class.into(),
                ..Default::default()
            }
        }

        fn listed(id: &str) -> Vec<IgnoredApp> {
            vec![IgnoredApp {
                id: id.into(),
                name: "Game".into(),
            }]
        }

        #[test]
        fn only_a_listed_app_is_ignored() {
            let game = window("steam_app_42");
            assert!(is_ignored(&listed("steam_app_42"), &game));
            assert!(is_ignored(&listed("Steam_App_42"), &game));
            assert!(!is_ignored(&listed("steam_app_4"), &game));
            assert!(!is_ignored(&[], &game));
        }

        #[test]
        fn no_window_and_lipi_itself_never_let_the_shortcuts_go() {
            assert!(!is_ignored(&listed(""), &window("")));
            assert!(!is_ignored(&listed("lipi"), &window("lipi")));
        }

        #[test]
        fn a_linux_game_from_steam_is_found_by_its_number() {
            let game = Window {
                steam_game: Some("730".into()),
                ..window("cs2")
            };
            assert!(is_ignored(&listed("steam_app_730"), &game));
        }

        #[test]
        fn a_picked_file_is_found_by_its_program_or_its_windows_path() {
            let app = Window {
                program: Some("/opt/game/run".into()),
                ..window("game")
            };
            assert!(is_ignored(&listed("file:/opt/game/run"), &app));
            assert!(!is_ignored(&listed("file:/opt/other/run"), &app));
            let windows_game = Window {
                program: Some("/usr/bin/wine64-preloader".into()),
                command: vec![r"Z:\games\Fun\Fun.exe".into()],
                ..window("fun.exe")
            };
            assert!(is_ignored(
                &listed("file:/games/Fun/Fun.exe"),
                &windows_game
            ));
            assert!(!is_ignored(&listed("file:/games/Un.exe"), &windows_game));
        }

        #[test]
        fn a_picked_program_is_named_by_its_file() {
            let app = app_from_file("/games/Fun/Fun.exe");
            assert_eq!(
                (app.id.as_str(), app.name.as_str()),
                ("file:/games/Fun/Fun.exe", "Fun")
            );
        }

        #[test]
        fn the_script_calls_back_to_this_lipi() {
            let script = script(":1.42");
            assert!(script.contains(r#"callDBus(":1.42", "/pe/boniface/lipi/FocusedApp""#));
            assert!(!script.contains("{{"));
        }
    }
}
