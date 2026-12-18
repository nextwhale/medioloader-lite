// SPDX-License-Identifier: GPL-3.0-only
//! The settings page's component section, through the real `App`.
//!
//! Spec §9.2 puts 媒体解析库 / 脚本引擎 / 合并工具 in 设置 → 组件, two manual
//! actions each, with every sentence from the catalogues rather than the code —
//! so this is the only place that proves the section really renders. A unit
//! test on `SettingsState` would prove it computes, not that it draws.
//!
//! It is its own test binary for the same reason `settings_flush.rs` is:
//! mounting `App` installs the queue driver, and `ui::shell`'s headless test
//! counts those installs process-wide. No check runs here either — the rows are
//! drawn from the file a previous check wrote, so nothing reaches GitHub.

use nsh_app_medioloader_lite::components::update::STATE_FILE;
use nsh_app_medioloader_lite::ui::settings::{SettingsTab, checked_at_text};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

/// The stamp the last check left behind, and a digest for its records.
const CHECKED_AT_MS: u64 = 1_700_000_000_000;
const DIGEST: &str = "91fe89916d3b0a6c01c4dc8382a99c3c1fd91ecfc214aa81ca051902bcce590d";

fn temp_dir(tag: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "medioloader-components-ui-{tag}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(path.join("bin")).unwrap();
    path
}

/// What `bin/` holds (the marker beside each installed copy) and what the last
/// checks learned, in the shape `components::update` writes.
fn seed(dir: &Path) {
    for (name, version) in [
        ("yt-dlp.version", "2026.12.10.232943"),
        ("qjs.version", "v0.17.0"),
        ("ffmpeg.version", "b6.1.1"),
    ] {
        fs::write(dir.join("bin").join(name), version).expect("marker");
    }
    let record = |tag: &str, asset: &str| {
        format!(
            r#"{{"tag":"{tag}","asset":"{asset}","sha256":"{DIGEST}","checked_at_ms":{CHECKED_AT_MS}}}"#
        )
    };
    // yt-dlp's nightly moved on, quickjs-ng has a newer tag than the installed
    // one, and ffmpeg-static is exactly what is installed: two updates and an
    // up-to-date row, all three from disk rather than from a network answer.
    let state = format!(
        r#"{{"channel":"nightly","records":{{"yt-dlp":{},"qjs":{},"ffmpeg":{}}}}}"#,
        record("2026.12.12.235104", "yt-dlp_macos"),
        record("v0.18.0", "qjs-darwin-x86_64"),
        record("b6.1.1", "ffmpeg-darwin-arm64"),
    );
    fs::write(dir.join(STATE_FILE), state).expect("state file");
}

/// The table the shipped app compiles in, read from disk so the sentences the
/// test asserts are the ones `build.rs` generated from `locales/`.
fn mount(dir: &Path) -> nsh_testing::Headless {
    seed(dir);
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(".nsh/rust/translations.json");
    let table = fs::read_to_string(path).expect("build.rs generated the translations table");
    let root =
        nsh_core::element::Root::of::<nsh_app_medioloader_lite::App>().translations_json(&table);
    let mut config = nsh_engine::EngineConfig::new(root);
    config.clock = nsh_core::time::Clock::manual(SystemTime::now());
    config.data_dir = Some(dir.to_path_buf());
    let mut app = nsh_testing::Headless::start(config).expect("headless engine starts");
    app.run_for(Duration::from_millis(16)).expect("mount");
    app.press("id:settings-gear")
        .expect("the gear opens settings");
    app.run_for(Duration::from_millis(16))
        .expect("settings page mounts");
    app.press(&format!("id:{}", SettingsTab::Components.test_id()))
        .expect("the section column reaches 组件");
    app.run_for(Duration::from_millis(16))
        .expect("the section renders");
    app
}

#[test]
fn the_section_draws_three_rows_with_both_actions_each() {
    let dir = temp_dir("rows");
    let app = mount(&dir);
    let screen = app.screen();

    for comp in ["ytdlp", "qjs", "ffmpeg"] {
        assert!(
            screen.matches(&format!("id:component-row-{comp}")).unwrap(),
            "no row for {comp}"
        );
        assert!(
            screen
                .matches(&format!("id:component-check-{comp}"))
                .unwrap(),
            "no 检查更新 for {comp}"
        );
        assert!(
            screen
                .matches(&format!("id:component-download-{comp}"))
                .unwrap(),
            "no 下载更新 for {comp}"
        );
    }

    // The names the user sees, and never an upstream tool's (spec §7.2, §9.2).
    for name in ["Media resolver", "Script engine", "Muxing tool"] {
        assert!(screen.shows(name), "no row reads {name:?}");
    }
    for forbidden in ["yt-dlp", "ffmpeg", "qjs", "quickjs", "nightly-builds"] {
        for text in screen.texts() {
            assert!(
                !text.contains(forbidden),
                "the page names {forbidden} in {text:?}"
            );
        }
    }

    drop(app);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_section_shows_the_persisted_versions_and_check_time() {
    let dir = temp_dir("check");
    let app = mount(&dir);
    let screen = app.screen();
    let texts = screen.texts();

    // 「当前版本 → 最新版本」, off the marker and the saved record.
    assert!(
        texts.contains(&"Installed 2026.12.10.232943 → latest 2026.12.12.235104"),
        "the resolver's versions are missing from {texts:?}"
    );
    // Two rows have something newer; ffmpeg-static is already where it is.
    assert_eq!(
        texts
            .iter()
            .filter(|text| **text == "A newer version is available.")
            .count(),
        2,
        "the rows read {texts:?}"
    );
    assert!(
        texts.contains(&"This one is up to date."),
        "the muxing tool's row reads {texts:?}"
    );
    // 「上次检查：…」 is the saved moment, not the wall clock of this render.
    assert!(
        screen.shows(&format!("Last checked: {}", checked_at_text(CHECKED_AT_MS))),
        "the check time is missing from {texts:?}"
    );
    // And the channel choice spec §9.2 asks for, nightly first.
    assert!(screen.matches("id:component-channel-nightly").unwrap());
    assert!(screen.matches("id:component-channel-stable").unwrap());

    drop(app);
    fs::remove_dir_all(dir).unwrap();
}
