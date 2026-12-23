//! Updates a Linux copy of Lipi that was unpacked into a folder of the user's
//! instead of installed as a package.
//!
//! The updater plugin hands a deb to dpkg, which would install a second Lipi
//! under `/usr` and leave the running one old. This unpacks the same signed deb
//! over the copy itself, so it needs no password either.

use serde::Serialize;
use specta::Type;
use tauri::AppHandle;

/// How far the download is, in bytes.
#[derive(Serialize, Debug, Clone, Type, tauri_specta::Event)]
pub struct UpdateProgress {
    pub downloaded: f64,
    pub total: Option<f64>,
}

/// Installs the newest version here; false when this Lipi was installed as a
/// package and the updater plugin has to do it.
#[tauri::command]
#[specta::specta]
pub async fn update_in_place(app: AppHandle) -> Result<bool, String> {
    #[cfg(target_os = "linux")]
    return linux::update(app).await;
    #[cfg(not(target_os = "linux"))]
    {
        let _ = app;
        Ok(false)
    }
}

/// Whether this is a copy unpacked into a folder, which updates itself.
#[cfg(target_os = "linux")]
pub fn is_unpacked_copy() -> bool {
    linux::unpacked_root().is_some()
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use log::info;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use tauri::utils::{config::BundleType, platform::bundle_type};
    use tauri_plugin_updater::UpdaterExt;
    use tauri_specta::Event;

    /// The folder that holds the `usr` this Lipi runs from.
    pub fn unpacked_root() -> Option<PathBuf> {
        if !matches!(bundle_type(), Some(BundleType::Deb)) {
            return None;
        }
        // As it was at the start: an update moves the running program.
        let program = tauri::utils::platform::current_exe().ok()?;
        root_of(&program)
    }

    fn root_of(program: &Path) -> Option<PathBuf> {
        let usr = program.parent()?.parent()?;
        let root = usr.parent()?;
        (program.parent()?.ends_with("usr/bin") && root != Path::new("/"))
            .then(|| root.to_path_buf())
    }

    pub async fn update(app: AppHandle) -> Result<bool, String> {
        let Some(root) = unpacked_root() else {
            return Ok(false);
        };
        let update = app
            .updater()
            .map_err(|e| e.to_string())?
            .check()
            .await
            .map_err(|e| e.to_string())?
            .ok_or("There is no newer version")?;

        let mut downloaded = 0.0;
        // Checks the signature too.
        let deb = update
            .download(
                |chunk, total| {
                    downloaded += chunk as f64;
                    let _ = UpdateProgress {
                        downloaded,
                        total: total.map(|total| total as f64),
                    }
                    .emit(&app);
                },
                || {},
            )
            .await
            .map_err(|e| e.to_string())?;

        let version = update.version.clone();
        tauri::async_runtime::spawn_blocking(move || replace(&root, &deb))
            .await
            .map_err(|e| e.to_string())??;
        info!("Updated to {version} in place");
        Ok(true)
    }

    /// Unpacks the deb next to the running copy, then swaps the two.
    fn replace(root: &Path, deb: &[u8]) -> Result<(), String> {
        let failed = |what: &str, e: std::io::Error| format!("{what}: {e}");
        let new = root.join(".update");
        let file = root.join(".update.deb");
        let _ = std::fs::remove_dir_all(&new);
        std::fs::write(&file, deb).map_err(|e| failed("Couldn't save the update", e))?;
        let unpacked = Command::new("dpkg-deb")
            .arg("-x")
            .args([&file, &new])
            .status();
        let _ = std::fs::remove_file(&file);
        let complete = unpacked
            .map_err(|e| failed("Couldn't unpack the update", e))?
            .success()
            && new.join("usr/bin/lipi").is_file();
        let swapped = if complete {
            swap(root, &new)
        } else {
            Err("The update couldn't be unpacked".to_string())
        };
        let _ = std::fs::remove_dir_all(&new);
        swapped
    }

    fn swap(root: &Path, new: &Path) -> Result<(), String> {
        let (usr, old) = (root.join("usr"), root.join(".previous"));
        let _ = std::fs::remove_dir_all(&old);
        std::fs::rename(&usr, &old)
            .map_err(|e| format!("Couldn't replace the old version: {e}"))?;
        std::fs::rename(new.join("usr"), &usr).map_err(|e| {
            let _ = std::fs::rename(&old, &usr);
            format!("Couldn't put the new version in place: {e}")
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_a_copy_outside_the_system_has_a_root() {
            assert_eq!(
                root_of(Path::new("/home/me/lipi/usr/bin/lipi")),
                Some("/home/me/lipi".into())
            );
            assert_eq!(root_of(Path::new("/usr/bin/lipi")), None);
            assert_eq!(root_of(Path::new("/home/me/target/debug/lipi")), None);
        }

        #[test]
        fn a_deb_replaces_the_copy_and_a_broken_one_leaves_it() {
            let folder = tempfile::tempdir().unwrap();
            let root = folder.path().join("lipi");
            std::fs::create_dir_all(root.join("usr/bin")).unwrap();
            let program = root.join("usr/bin/lipi");
            std::fs::write(&program, "old").unwrap();

            assert!(replace(&root, b"not a deb").is_err());
            assert_eq!(std::fs::read_to_string(&program).unwrap(), "old");

            let package = folder.path().join("package");
            std::fs::create_dir_all(package.join("DEBIAN")).unwrap();
            std::fs::create_dir_all(package.join("usr/bin")).unwrap();
            std::fs::write(package.join("usr/bin/lipi"), "new").unwrap();
            std::fs::write(
                package.join("DEBIAN/control"),
                "Package: lipi\nVersion: 1\nArchitecture: all\nMaintainer: me\nDescription: test\n",
            )
            .unwrap();
            let deb = folder.path().join("lipi.deb");
            let built = Command::new("dpkg-deb")
                .arg("-b")
                .args([&package, &deb])
                .output();
            if !built.is_ok_and(|built| built.status.success()) {
                return; // a system without dpkg
            }
            replace(&root, &std::fs::read(&deb).unwrap()).unwrap();
            assert_eq!(std::fs::read_to_string(&program).unwrap(), "new");
            assert!(!root.join(".update").exists());
        }
    }
}
