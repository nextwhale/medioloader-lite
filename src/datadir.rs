// SPDX-License-Identifier: GPL-3.0-only
//! Where the app keeps its own files: the platform's apps-data folder under
//! the app's own directory name, never under the professional edition's
//! `MedioLoader` folder.
//!
//! The engine's default data directory is the platform's apps-data folder
//! under the app id (`com.medioloader.lite`) — the professional edition's
//! name with `.lite` under it. The app names its own directory
//! `Medioloader-lite` instead, and moves an existing directory there once.

use std::io;
use std::path::{Path, PathBuf};

/// The app's own directory under the platform's apps-data folder:
/// `~/Library/Application Support/Medioloader-lite` on macOS,
/// `%APPDATA%\Medioloader-lite` on Windows,
/// `$XDG_DATA_HOME/Medioloader-lite` (or `~/.local/share/Medioloader-lite`)
/// on Linux.
pub const DATA_DIR_NAME: &str = "Medioloader-lite";

/// The directory the app used before it named its own: the apps-data folder
/// under the bundle id. A first run after the rename moves it to
/// [`DATA_DIR_NAME`], so the settings, the task list and the downloaded
/// components come along.
pub const LEGACY_DATA_DIR_NAME: &str = "com.medioloader.lite";

/// The platform's folder for apps' data, where each app keeps its own
/// under its own name: `~/Library/Application Support` on Apple platforms,
/// `%APPDATA%` on Windows, `$XDG_DATA_HOME` (or `~/.local/share`) elsewhere.
/// `None` on Android, whose files directory only the platform knows, and
/// without a home directory.
///
/// The directories come in as parameters so the rule is testable without
/// touching the machine's environment.
pub fn support_dir_with(
    os: &str,
    home: Option<&Path>,
    xdg_data_home: Option<&Path>,
    appdata: Option<&Path>,
) -> Option<PathBuf> {
    match os {
        "android" => None,
        "macos" | "ios" => home.map(|home| home.join("Library/Application Support")),
        "windows" => appdata.map(Path::to_path_buf),
        _ => xdg_data_home
            .map(Path::to_path_buf)
            .or_else(|| home.map(|home| home.join(".local/share"))),
    }
}

/// The app's own data directory: [`DATA_DIR_NAME`] under the platform's
/// apps-data folder.
pub fn data_dir_with(
    os: &str,
    home: Option<&Path>,
    xdg_data_home: Option<&Path>,
    appdata: Option<&Path>,
) -> Option<PathBuf> {
    support_dir_with(os, home, xdg_data_home, appdata).map(|dir| dir.join(DATA_DIR_NAME))
}

/// The directory the app used before it named its own: [`LEGACY_DATA_DIR_NAME`]
/// under the platform's apps-data folder.
pub fn legacy_data_dir_with(
    os: &str,
    home: Option<&Path>,
    xdg_data_home: Option<&Path>,
    appdata: Option<&Path>,
) -> Option<PathBuf> {
    support_dir_with(os, home, xdg_data_home, appdata).map(|dir| dir.join(LEGACY_DATA_DIR_NAME))
}

/// The platform's apps-data folder on this machine.
pub fn support_dir() -> Option<PathBuf> {
    let (home, xdg_data_home, appdata) = current_dirs();
    support_dir_with(
        std::env::consts::OS,
        home.as_deref(),
        xdg_data_home.as_deref(),
        appdata.as_deref(),
    )
}

/// The app's own data directory on this machine: where its settings, its
/// task list, its downloaded components and its logs live.
pub fn data_dir() -> Option<PathBuf> {
    let (home, xdg_data_home, appdata) = current_dirs();
    data_dir_with(
        std::env::consts::OS,
        home.as_deref(),
        xdg_data_home.as_deref(),
        appdata.as_deref(),
    )
}

/// The directory the app used before it named its own, on this machine.
pub fn legacy_data_dir() -> Option<PathBuf> {
    let (home, xdg_data_home, appdata) = current_dirs();
    legacy_data_dir_with(
        std::env::consts::OS,
        home.as_deref(),
        xdg_data_home.as_deref(),
        appdata.as_deref(),
    )
}

/// The directories the rule reads from the environment: the home directory,
/// the XDG data home and the Windows application-data folder.
fn current_dirs() -> (Option<PathBuf>, Option<PathBuf>, Option<PathBuf>) {
    let home = env_dir(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    let xdg_data_home = if cfg!(windows) {
        None
    } else {
        env_dir("XDG_DATA_HOME")
    };
    let appdata = if cfg!(windows) {
        env_dir("APPDATA")
    } else {
        None
    };
    (home, xdg_data_home, appdata)
}

/// Moves the legacy directory to the app's own one, once.
///
/// A directory that already sits at `new_dir` is kept as it is and the
/// legacy one is left alone — the app never merges or deletes what it finds
/// there. `Ok(true)` when the legacy directory was moved.
pub fn migrate_legacy_data_dir(new_dir: &Path, legacy_dir: &Path) -> io::Result<bool> {
    if new_dir.exists() || !legacy_dir.exists() {
        return Ok(false);
    }
    std::fs::rename(legacy_dir, new_dir)?;
    Ok(true)
}

/// An environment variable's path: absolute, and not empty.
fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn home() -> PathBuf {
        PathBuf::from("/home/a")
    }

    #[test]
    fn the_macos_data_dir_is_the_application_support_folder_named_medioloader_lite() {
        let dir = data_dir_with("macos", Some(home().as_path()), None, None).expect("a data dir");
        assert_eq!(
            dir,
            PathBuf::from("/home/a/Library/Application Support/Medioloader-lite")
        );
    }

    #[test]
    fn the_windows_data_dir_is_under_appdata() {
        let appdata = PathBuf::from("C:/Users/a/AppData/Roaming");
        let dir =
            data_dir_with("windows", None, None, Some(appdata.as_path())).expect("a data dir");
        assert_eq!(dir, appdata.join("Medioloader-lite"));
    }

    #[test]
    fn the_linux_data_dir_follows_xdg_data_home() {
        let xdg = PathBuf::from("/var/data");
        let dir = data_dir_with("linux", Some(home().as_path()), Some(xdg.as_path()), None)
            .expect("a data dir");
        assert_eq!(dir, PathBuf::from("/var/data/Medioloader-lite"));
    }

    #[test]
    fn the_linux_data_dir_falls_back_to_local_share() {
        let dir = data_dir_with("linux", Some(home().as_path()), None, None).expect("a data dir");
        assert_eq!(dir, PathBuf::from("/home/a/.local/share/Medioloader-lite"));
    }

    #[test]
    fn a_missing_home_leaves_no_data_dir() {
        assert!(data_dir_with("macos", None, None, None).is_none());
        assert!(data_dir_with("linux", None, None, None).is_none());
        assert!(data_dir_with("windows", None, None, None).is_none());
    }

    #[test]
    fn the_legacy_dir_is_the_bundle_id_folder() {
        let dir = legacy_data_dir_with("macos", Some(home().as_path()), None, None)
            .expect("a legacy dir");
        assert_eq!(
            dir,
            PathBuf::from("/home/a/Library/Application Support/com.medioloader.lite")
        );
    }

    #[test]
    fn the_data_dir_is_not_a_child_of_a_medio_loader_folder() {
        let dir = data_dir_with("macos", Some(home().as_path()), None, None).expect("a data dir");
        let parent = dir.parent().expect("a parent").file_name().expect("a name");
        assert_ne!(parent, "MedioLoader");
        assert_eq!(dir.file_name().expect("a name"), "Medioloader-lite");
    }

    #[test]
    fn migration_moves_the_legacy_dir_to_the_new_one() {
        let root = temp_dir("moves");
        let legacy = root.join("com.medioloader.lite");
        let new = root.join("Medioloader-lite");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("settings.json"), "{}").unwrap();

        assert!(migrate_legacy_data_dir(&new, &legacy).expect("a migration"));

        assert!(!legacy.exists(), "the legacy dir is gone");
        assert_eq!(
            std::fs::read_to_string(new.join("settings.json")).unwrap(),
            "{}",
            "the files came along"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn migration_keeps_the_new_dir_when_it_already_exists() {
        let root = temp_dir("keeps");
        let legacy = root.join("com.medioloader.lite");
        let new = root.join("Medioloader-lite");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(legacy.join("settings.json"), "old").unwrap();
        std::fs::write(new.join("settings.json"), "new").unwrap();

        assert!(!migrate_legacy_data_dir(&new, &legacy).expect("a migration"));

        assert!(legacy.exists(), "the legacy dir is left alone");
        assert_eq!(
            std::fs::read_to_string(new.join("settings.json")).unwrap(),
            "new",
            "the new dir is untouched"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn migration_does_nothing_without_a_legacy_dir() {
        let root = temp_dir("empty");
        let legacy = root.join("com.medioloader.lite");
        let new = root.join("Medioloader-lite");

        assert!(!migrate_legacy_data_dir(&new, &legacy).expect("a migration"));

        assert!(!new.exists(), "no dir is created out of nothing");
        std::fs::remove_dir_all(&root).ok();
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("medioloader-datadir-{tag}-{}", std::process::id()));
        std::fs::remove_dir_all(&path).ok();
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn the_paths_do_not_depend_on_the_process_environment() {
        // The helpers take the directories as parameters, so the assertions
        // above hold whatever the machine running them has set.
        assert_eq!(
            Path::new(DATA_DIR_NAME),
            Path::new("Medioloader-lite"),
            "the directory name is fixed"
        );
    }
}
