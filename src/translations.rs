// SPDX-License-Identifier: GPL-3.0-only
//! Locating the app's compiled translation table for a direct `cargo run`.
//!
//! nsh writes `locales/` out as `.nsh/rust/translations.json`, and `t!` reads
//! exactly that table. `build.rs` regenerates it whenever the crate compiles,
//! and `nsh test` / `nsh run` refresh it in their own pass; `nsh check` and
//! `nsh build` do not. `cargo run` never compiles the table in, so it loads the
//! file here — and says out loud when the file cannot be right, which is what a
//! stale table looks like on screen: raw keys.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The generated table, plus a warning when it is older than the sources it was
/// built from.
pub struct Table {
    pub json: String,
    pub warning: Option<String>,
}

/// The app's translation table, searched from `start` upwards (a `cargo run`
/// starts in the crate directory; the generated file sits in `.nsh/rust`).
pub fn load(start: &Path) -> Option<Table> {
    let app_dir = find_app_dir(start)?;
    let json_path = app_dir.join(".nsh/rust/translations.json");
    let json = std::fs::read_to_string(&json_path).ok()?;
    Some(Table {
        warning: stale_warning(&json_path, &app_dir.join("locales")),
        json,
    })
}

/// The nearest directory holding `nsh.json` (the app root), from `start` up.
fn find_app_dir(start: &Path) -> Option<PathBuf> {
    let mut dir = Some(start.to_path_buf());
    while let Some(current) = dir {
        if current.join("nsh.json").is_file() {
            return Some(current);
        }
        dir = current.parent().map(Path::to_path_buf);
    }
    None
}

/// `Some(..)` when `locales/` is newer than the generated table: that table
/// cannot hold the current strings. `build.rs` refreshes it on every build, so
/// this only fires for a binary that is being run without rebuilding.
fn stale_warning(json_path: &Path, locales: &Path) -> Option<String> {
    let built = file_time(json_path)?;
    let newest = newest_time(locales)?;
    (newest > built).then(|| {
        format!(
            "{} is older than the files in {}: rebuild the crate (`cargo build`, `nsh run` or \
             `nsh test`) to refresh it, or the UI shows translation keys.",
            json_path.display(),
            locales.display()
        )
    })
}

fn file_time(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// The newest modification time among `*.yml` in `dir` (`None` when the
/// directory or its files cannot be read, so a missing locale dir is never a
/// false alarm).
fn newest_time(dir: &Path) -> Option<SystemTime> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut newest: Option<SystemTime> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("yml") {
            continue;
        }
        if let Some(time) = file_time(&path) {
            newest = Some(newest.map_or(time, |cur| cur.max(time)));
        }
    }
    newest
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);
    impl Temp {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "medioloader-translations-{tag}-{}-{:x}",
                std::process::id(),
                unique()
            ));
            std::fs::create_dir_all(&path).expect("temp dir");
            Self(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
        fn write(&self, rel: &str, body: &str) {
            let path = self.0.join(rel);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
            std::fs::write(&path, body).expect("write");
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn unique() -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        SystemTime::now().hash(&mut hasher);
        std::thread::current().id().hash(&mut hasher);
        hasher.finish()
    }

    fn touch(path: &Path, then: SystemTime) {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open");
        file.set_times(std::fs::FileTimes::new().set_modified(then))
            .expect("set times");
    }

    const TABLE: &str =
        r#"{"en":{"_version":"1","app.name":"Lite"},"zh-CN":{"_version":"1","app.name":"轻量版"}}"#;

    #[test]
    fn the_table_is_found_from_a_directory_below_the_app_root() {
        let temp = Temp::new("find");
        temp.write("nsh.json", "{}");
        temp.write(".nsh/rust/translations.json", TABLE);
        let deep = temp.path().join("src/download");
        std::fs::create_dir_all(&deep).expect("deep");

        let table = load(&deep).expect("the table above the crate is used");
        assert_eq!(table.json, TABLE);
        assert!(
            table.warning.is_none(),
            "no locales dir, no alarm: {:?}",
            table.warning
        );
    }

    #[test]
    fn a_table_older_than_the_locale_files_is_reported() {
        let temp = Temp::new("stale");
        temp.write("nsh.json", "{}");
        temp.write(".nsh/rust/translations.json", TABLE);
        temp.write("locales/en.yml", "app:\n  name: Lite\n");
        let old = SystemTime::now() - std::time::Duration::from_secs(3600);
        touch(&temp.path().join(".nsh/rust/translations.json"), old);

        let table = load(temp.path()).expect("table");
        let warning = table.warning.expect("a stale table warns");
        assert!(warning.contains("nsh run"), "the fix is named: {warning}");
        assert!(
            warning.contains("nsh test"),
            "both rebuilders are named: {warning}"
        );
    }

    #[test]
    fn a_fresh_table_stays_quiet_and_a_missing_one_is_none() {
        let fresh = Temp::new("fresh");
        fresh.write("nsh.json", "{}");
        fresh.write("locales/en.yml", "app:\n  name: Lite\n");
        // Written last, and stamped now: the table is as fresh as its sources.
        fresh.write(".nsh/rust/translations.json", TABLE);
        touch(
            &fresh.path().join(".nsh/rust/translations.json"),
            SystemTime::now(),
        );
        assert!(load(fresh.path()).expect("table").warning.is_none());

        let none = Temp::new("absent");
        none.write("nsh.json", "{}");
        none.write("locales/en.yml", "app:\n  name: Lite\n");
        assert!(load(none.path()).is_none(), "no generated table: no crash");

        let stray = Temp::new("stray");
        assert!(
            load(stray.path()).is_none(),
            "not an app directory: no crash"
        );
    }
}
