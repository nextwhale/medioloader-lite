// SPDX-License-Identifier: GPL-3.0-only
//! The settings page's save contract, through the real `App`.
//!
//! This lives in its own test binary on purpose: `App` installs the download
//! queue's driver, and `ui::shell`'s headless test counts those installs in a
//! process-wide counter. Mounting `App` inside the lib test would make that
//! count two. Separate binaries are the cheap way to keep both assertions true.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

fn temp_dir(tag: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "medioloader-settings-flush-{}-{}-{}",
        tag,
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

/// The gear opens the page, one control changes, and closing the page writes it
/// **before** the 250 ms debounce can fire. The engine's clock is manual, so
/// the test advances frames, never wall time.
#[test]
fn the_real_app_flushes_a_change_when_the_settings_page_closes() {
    let dir = temp_dir("app");
    let mut config = nsh_engine::EngineConfig::new(nsh_core::element::Root::of::<
        nsh_app_medioloader_lite::App,
    >());
    config.clock = nsh_core::time::Clock::manual(SystemTime::now());
    config.data_dir = Some(dir.clone());
    let mut app = nsh_testing::Headless::start(config).expect("headless engine starts");

    app.run_for(Duration::from_millis(16)).expect("mount");
    assert!(app.shows("⚙"), "the gear is on the toolbar");
    app.press("id:settings-gear")
        .expect("the gear opens settings");
    app.run_for(Duration::from_millis(16))
        .expect("settings page mounts");
    assert!(!app.shows("⚙"), "the page covers the gear");

    app.press("id:theme-dark").expect("choose the dark theme");
    app.run_for(Duration::from_millis(16)).expect("render");
    app.press("id:settings-close")
        .expect("the ✕ closes settings");
    app.run_for(Duration::from_millis(16))
        .expect("shell returns");
    assert!(app.shows("⚙"), "the gear is back after closing");

    // No `run_for(250ms)`: only the close path can have written this.
    let saved = fs::read_to_string(dir.join("settings.json"))
        .expect("closing settings writes the pending choice");
    assert!(saved.contains("\"theme\":\"dark\""), "saved: {saved}");

    fs::remove_dir_all(&dir).unwrap();
}

/// The Downloads tab offers every engine, and pressing one stores the choice;
/// the shell reads `settings.search_engine` on the next submit, so the change
/// needs no restart (spec §5.1).
#[test]
fn the_downloads_tab_lists_the_engines_and_saves_the_pressed_one() {
    let dir = temp_dir("engines");
    let mut config = nsh_engine::EngineConfig::new(nsh_core::element::Root::of::<
        nsh_app_medioloader_lite::App,
    >());
    config.clock = nsh_core::time::Clock::manual(SystemTime::now());
    config.data_dir = Some(dir.clone());
    let mut app = nsh_testing::Headless::start(config).expect("headless engine starts");

    app.run_for(Duration::from_millis(16)).expect("mount");
    app.press("id:settings-gear")
        .expect("the gear opens settings");
    app.run_for(Duration::from_millis(16))
        .expect("settings page mounts");
    app.press("id:settings-tab-downloads")
        .expect("the downloads tab opens");
    app.run_for(Duration::from_millis(16))
        .expect("the section renders");

    for label in ["Google", "Bing", "DuckDuckGo", "Yandex", "Ecosia", "Qwant"] {
        assert!(app.shows(label), "the {label} button is not on the page");
    }

    app.press("id:engine-qwant").expect("choose Qwant");
    app.run_for(Duration::from_millis(16)).expect("render");
    app.press("id:settings-close")
        .expect("the ✕ closes settings");
    app.run_for(Duration::from_millis(16))
        .expect("shell returns");

    let saved = fs::read_to_string(dir.join("settings.json"))
        .expect("closing settings writes the pending choice");
    assert!(
        saved.contains("\"search_engine\":\"qwant\""),
        "saved: {saved}"
    );

    fs::remove_dir_all(&dir).unwrap();
}
