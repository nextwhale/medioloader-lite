// SPDX-License-Identifier: GPL-3.0-only
//! The About page's own-update states, through the real `App` (spec §10).
//!
//! The only input is a seeded `update.json`: a previous signed check's result
//! is what a relaunch reads, and that is the state a user needs to act on
//! (ready to restart, or a copy that has to use the release page). Nothing
//! here reaches the network or calls the runtime's prompt directly.
//!
//! Its own test binary for the same reason `settings_flush.rs` is: mounting
//! `App` installs the queue driver, and `ui::shell`'s headless test counts
//! those installs process-wide.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use nsh_app_medioloader_lite::ui::settings::SettingsTab;
use nsh_testing::Headless;

fn temp_dir(tag: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "medioloader-update-flow-{tag}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

/// What a previous signed check left in `update.json`.
fn seed_update(dir: &Path, downloaded: bool, can_install: bool) {
    fs::write(
        dir.join("update.json"),
        format!(
            r#"{{"checked_at_ms":1700000000000,"available":{{"version":"0.2.0","notes":"changes","can_install":{can_install},"downloaded":{downloaded}}}}}"#
        ),
    )
    .expect("update.json");
}

/// The table `build.rs` generated from `locales/`, the same bytes the app
/// loads (see `tests/first_run.rs`).
fn translations_json() -> String {
    let path = format!("{}/.nsh/rust/translations.json", env!("CARGO_MANIFEST_DIR"));
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path} was not generated: {error}"))
}

fn mount(dir: &Path) -> Headless {
    // No first-run card and English sentences, so the assertions name the
    // shipped wording rather than a key.
    fs::write(
        dir.join("settings.json"),
        r#"{"locale":"en","agreed_notice":"2"}"#,
    )
    .expect("settings.json");
    let root = nsh_core::element::Root::of::<nsh_app_medioloader_lite::App>()
        .translations_json(&translations_json());
    let mut config = nsh_engine::EngineConfig::new(root);
    config.clock = nsh_core::time::Clock::manual(SystemTime::now());
    config.data_dir = Some(dir.to_path_buf());
    let mut app = nsh_testing::Headless::start(config).expect("headless engine starts");
    app.run_for(Duration::from_millis(16)).expect("mount");
    app.press("id:settings-gear")
        .expect("the gear opens settings");
    app.run_for(Duration::from_millis(16))
        .expect("settings page mounts");
    app.press(&format!("id:{}", SettingsTab::About.test_id()))
        .expect("the section column reaches 关于");
    app.run_for(Duration::from_millis(16))
        .expect("the section renders");
    app
}

#[test]
fn a_downloaded_update_offers_restart_after_a_relaunch() {
    let dir = temp_dir("ready");
    seed_update(&dir, true, true);
    let app = mount(&dir);
    let screen = app.screen();

    assert!(
        screen.matches("id:about-restart").unwrap(),
        "a downloaded update has no restart action after a relaunch"
    );
    assert!(
        screen.matches("id:about-install-on-quit").unwrap(),
        "「退出时安装」 is offered together with the restart (spec §10)"
    );
    assert!(
        !screen.matches("id:about-download").unwrap(),
        "nothing is left to download"
    );
    assert!(
        screen.shows("Version 0.2.0 is downloaded. Restart to install it."),
        "the status line is missing: {:?}",
        screen.texts()
    );

    drop(app);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_update_that_cannot_be_installed_offers_the_release_page() {
    let dir = temp_dir("blocked");
    seed_update(&dir, false, false);
    let app = mount(&dir);
    let screen = app.screen();

    assert!(
        screen.matches("id:about-open-release").unwrap(),
        "a copy that cannot replace itself has no release-page action"
    );
    assert!(
        !screen.matches("id:about-restart").unwrap(),
        "no restart for a copy that cannot install itself"
    );
    assert!(
        !screen.matches("id:about-download").unwrap(),
        "no in-app download when the result could not be installed"
    );
    // The development-build sentence is macOS's rule: only there is an
    // unpackaged copy unable to replace itself (`updater::install_blocker`). On
    // Windows and Linux the same copy installs over the directory the runtime
    // owns, so the page has nothing to explain - and the release action above
    // comes from the stored `can_install`, not from this gate.
    if cfg!(target_os = "macos") {
        assert!(
            screen.shows("This copy is a development build, so it can't update itself."),
            "the blocker reason is missing: {:?}",
            screen.texts()
        );
    } else {
        assert!(
            !screen.shows("This copy is a development build, so it can't update itself."),
            "an unpackaged Linux or Windows copy is not blocked: {:?}",
            screen.texts()
        );
    }

    drop(app);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_available_update_offers_the_download_action() {
    let dir = temp_dir("download");
    seed_update(&dir, false, true);
    let app = mount(&dir);
    let screen = app.screen();

    assert!(
        screen.matches("id:about-download").unwrap(),
        "a found update has no download action"
    );
    assert!(
        screen.shows("A newer version 0.2.0 is available."),
        "the status line names no version: {:?}",
        screen.texts()
    );
    assert!(
        !screen.matches("id:about-restart").unwrap(),
        "nothing is installed yet, so there is nothing to restart into"
    );
    assert!(
        !screen.matches("id:about-install-on-quit").unwrap(),
        "an undownloaded update has no install action"
    );

    drop(app);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn pressing_check_says_checking() {
    let dir = temp_dir("check");
    let mut app = mount(&dir);
    app.press("id:about-check").expect("check button");
    assert!(
        app.screen().shows("Checking…"),
        "the check did not paint its provisional sentence: {:?}",
        app.screen().texts()
    );
    drop(app);
    fs::remove_dir_all(dir).unwrap();
}
