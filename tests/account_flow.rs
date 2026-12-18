// SPDX-License-Identifier: GPL-3.0-only
//! The account surface, mounted (spec §12): a login wall names a browser, the
//! real import argv runs against a stand-in media library, the panel reports
//! the count, and 「清除登录状态」 removes the jar. A failing read shows its one
//! reason plus the manual route and the "quit the browser" hint.
//!
//! Its own test binary because `App` installs the download queue's driver once
//! per mount (see `tests/panel_mount.rs` and `tests/first_run.rs`).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use nsh_app_medioloader_lite::components::{COMPONENTS, Comp};
use nsh_app_medioloader_lite::pageprobe::PROBE_VERSION;
use nsh_core::{EventKind, EventPayload, PayloadValue, ViewKind};
use nsh_testing::Headless;

/// The toolbar's address field (the new tab page holds a second one).
const ADDRESS: &str = "text:Search or enter address >> nth=0";

/// A whitelisted single video: the panel's login wall rather than a card.
const PAGE: &str = "https://www.youtube.com/watch?v=abc123";

/// English, and past the first-run notice (spec §14.1).
const SETTINGS: &str = r#"{"locale":"en","agreed_notice":"2","auto_sniff":false}"#;

/// The wall's sentence (spec §7.4, `error.needs_login`).
const NEEDS_LOGIN: &str = "This video needs you to sign in.";

fn temp_dir(tag: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "medioloader-account-flow-{tag}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

/// The table `build.rs` wrote from `locales/`, the bytes the app really loads.
fn translations_json() -> String {
    let path = format!("{}/.nsh/rust/translations.json", env!("CARGO_MANIFEST_DIR"));
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn mount(dir: &Path) -> Headless {
    fs::write(dir.join("settings.json"), SETTINGS).unwrap();
    let root = nsh_core::element::Root::of::<nsh_app_medioloader_lite::App>()
        .translations_json(&translations_json());
    let mut config = nsh_engine::EngineConfig::new(root);
    config.clock = nsh_core::time::Clock::manual(SystemTime::now());
    config.data_dir = Some(dir.to_path_buf());
    let mut app = Headless::start(config).expect("headless engine starts");
    app.run_for(Duration::from_millis(16)).expect("mount");
    app
}

/// Types a page into the address bar and submits it: the navigation the shell
/// gets from the web view.
fn goto(app: &mut Headless, url: &str) {
    let field = app
        .screen()
        .id(ADDRESS)
        .expect("the address field is on screen");
    let field = format!("view:{field}");
    app.type_text(&field, url)
        .expect("the address bar takes text");
    app.submit(&field).expect("the address bar submits");
    app.run_for(Duration::from_millis(16))
        .expect("the navigation lands");
}

/// Reports media through the probe's own `postMessage` payload, the message
/// `assets/probe.js` sends.
fn report_streams(app: &mut Headless, href: &str, streams: usize) {
    let candidates: Vec<String> = (0..streams)
        .map(|index| format!("\"https://cdn.example.net/v{index}.mp4\""))
        .collect();
    let payload = format!(
        r#"{{"v":{PROBE_VERSION},"href":"{href}","candidates":[{}],"hasBlob":false,"truncated":false}}"#,
        candidates.join(",")
    );
    let web = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|node| matches!(node.kind, ViewKind::WebView))
        .expect("the open page's web view is mounted");
    app.engine().control().dispatch_event(
        web.id,
        EventKind::Message,
        EventPayload::Map(vec![("data", PayloadValue::Str(payload))]),
    );
    app.run_for(Duration::from_millis(16))
        .expect("the report is taken");
}

/// A stand-in media library. Every sniff names the YouTube bot check, so the
/// panel opens on a login wall. When `import_ok`, a `--cookies-from-browser`
/// run copies the fixture into the jar path it was given; otherwise it names a
/// missing browser database, the measured `NotInstalled` shape. Every argv is
/// appended to `dir/argv.log`, so the test judges the real flag values.
fn fake_library(dir: &Path, import_ok: bool) {
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let log = dir.join("argv.log").display().to_string();
    let fixture = format!(
        "{}/tests/fixtures/cookies-youtube.txt",
        env!("CARGO_MANIFEST_DIR")
    );
    let import = if import_ok {
        format!("cat '{fixture}' > \"$target\"\nexit 0\n")
    } else {
        "echo \"ERROR: could not find chrome cookies database in '/Users/x/Library/Application Support/Google/Chrome'\" >&2\nexit 1\n".to_string()
    };
    let script = format!(
        r#"#!/bin/sh
printf '%s\n' "$*" >> '{log}'
target=""
prev=""
for arg in "$@"; do
  if [ "$prev" = "--cookies" ]; then target="$arg"; fi
  prev="$arg"
done
case " $* " in
  *" --cookies-from-browser "*)
{import}    ;;
esac
echo "ERROR: Sign in to confirm you're not a bot" >&2
exit 1
"#
    );
    let path = bin.join("yt-dlp");
    fs::write(&path, script).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    // The startup lay must leave the stand-in alone (spec §9.1).
    fs::write(
        bin.join("yt-dlp.version"),
        COMPONENTS
            .iter()
            .find(|(comp, _, _)| *comp == Comp::Ytdlp)
            .map(|(_, version, _)| *version)
            .unwrap_or_default(),
    )
    .unwrap();
}

#[test]
fn a_login_wall_imports_with_the_picked_browser_and_clears_the_sign_in() {
    let dir = temp_dir("import");
    fake_library(&dir, true);
    let mut app = mount(&dir);
    goto(&mut app, PAGE);
    report_streams(&mut app, PAGE, 3);
    app.press("text:Download")
        .expect("the media button opens the page's read");

    // The wall, the five browser names, and the manual route are one block.
    app.wait_for_within("id:panel-import", Duration::from_secs(20))
        .expect("the login wall offers the import");
    let screen = app.screen();
    assert!(screen.shows(NEEDS_LOGIN), "the wall's sentence is missing");
    for label in ["Browser", "Chrome", "Edge", "Brave", "Chromium", "Safari"] {
        assert!(
            screen.shows(label),
            "{label} is missing: {:?}",
            screen.texts()
        );
    }
    assert!(
        screen.shows("Import a cookies.txt file…"),
        "the manual fallback is not offered: {:?}",
        screen.texts()
    );
    assert!(
        screen.matches("id:panel-import-file").unwrap(),
        "the manual fallback has no action"
    );
    assert!(
        screen.matches("id:panel-open-login").unwrap(),
        "the system-browser sign-in link is missing"
    );

    // Chrome is the default; Safari is a real choice the user can make.
    app.press("id:panel-browser-safari")
        .expect("a browser chip is selectable");
    app.run_for(Duration::from_millis(16))
        .expect("the choice lands");
    app.press("id:panel-import")
        .expect("the import action answers");
    app.wait_for_within("id:panel-account-status", Duration::from_secs(20))
        .expect("the import answers");
    let texts = app.screen().texts();
    assert!(
        texts
            .iter()
            .any(|text| text.starts_with("Imported 5 cookies at ")),
        "the panel did not report the imported rows: {texts:?}"
    );

    // The real argv carried the picked browser, not the default.
    let argv = fs::read_to_string(dir.join("argv.log")).unwrap();
    assert!(
        argv.lines()
            .any(|line| line.contains("--cookies-from-browser safari")),
        "the chosen browser never reached the import run: {argv}"
    );
    assert!(
        dir.join("cookies.txt").is_file(),
        "a successful import left no jar"
    );

    // The privacy action: the jar goes, and the row says so.
    app.press("id:panel-clear-account")
        .expect("clear is offered after an import");
    app.run_for(Duration::from_millis(32))
        .expect("the removal lands");
    assert!(
        !dir.join("cookies.txt").exists(),
        "clear left the cookie file behind"
    );
    assert!(
        app.screen().shows("Sign-in cleared"),
        "the panel did not say the sign-in was cleared: {:?}",
        app.screen().texts()
    );
    assert!(
        !app.screen().matches("id:panel-clear-account").unwrap(),
        "clear is still offered after the jar is gone"
    );
}

#[test]
fn a_failed_browser_read_names_the_reason_and_offers_the_manual_route() {
    let dir = temp_dir("failed");
    fake_library(&dir, false);
    let mut app = mount(&dir);
    goto(&mut app, PAGE);
    report_streams(&mut app, PAGE, 3);
    app.press("text:Download")
        .expect("the media button opens the page's read");

    app.wait_for_within("id:panel-import", Duration::from_secs(20))
        .expect("the login wall offers the import");
    app.press("id:panel-import")
        .expect("the import action answers");
    app.wait_for_within("id:panel-account-status", Duration::from_secs(20))
        .expect("the import answers");
    let screen = app.screen();
    assert!(
        screen.shows(
            "Couldn't find a sign-in for this browser. Check that it is installed and signed in to YouTube."
        ),
        "the closed reason is missing: {:?}",
        screen.texts()
    );
    assert!(
        screen.shows("The browser must be fully quit before its sign-in can be read."),
        "the quit hint is missing: {:?}",
        screen.texts()
    );
    assert!(
        screen.shows("Import a cookies.txt file…"),
        "the manual route is missing after a failed read"
    );
    assert!(
        screen.matches("id:panel-import-file").unwrap(),
        "the manual route has no action after a failed read"
    );
    assert!(
        !screen.shows("Importing…"),
        "the panel is still stuck on the running row"
    );
    assert!(
        !dir.join("cookies.txt").exists(),
        "a failed read installed a jar"
    );
}
