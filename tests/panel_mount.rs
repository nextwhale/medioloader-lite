// SPDX-License-Identifier: GPL-3.0-only
//! Task 15's panel, mounted: what a 「媒体」 press actually puts on screen.
//!
//! The panel's own unit tests judge its state machine; these judge the app. A
//! headless `App` is navigated to a page, the page reports its media through the
//! probe's own `postMessage` payload (the message `assets/probe.js` sends, so the
//! app cannot tell the difference), and 「媒体」 is pressed like a user pressing
//! it. Every mount of `App` here is a mount of the real root component, with the
//! real `locales/` table attached.
//!
//! This is its own test binary because `App` installs the download queue's
//! driver once per mount, and `ui::shell`'s headless test counts those installs
//! in a process-wide counter (see `tests/first_run.rs`).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use nsh_app_medioloader_lite::components::{COMPONENTS, Comp};
use nsh_app_medioloader_lite::pageprobe::PROBE_VERSION;
use nsh_core::{EventKind, EventPayload, PayloadValue, ViewKind};
use nsh_testing::Headless;

/// The toolbar's address field, named the way the user reads it: the new tab
/// page holds a second input with the same placeholder, and the toolbar is the
/// first of the two in tree order.
const ADDRESS: &str = "text:Search or enter address >> nth=0";

/// A page outside the whitelist that holds one media address: below the
/// automatic card's gate, and enough the moment the user asks (spec §8.1.2).
const OTHER_PAGE: &str = "https://example.com/watch/one";

/// The frame the media panel opens with (spec §7.2 step 1).
const DETECTING: &str = "Detecting…";

/// The B-type card's sentence (spec §8.2, `promo.line`).
const CARD_LINE: &str = "Videos on this site download free with MedioLoader Pro.";

/// The free tier's question for a row above 720p (`pro.prompt.resolution`).
const RESOLUTION_PROMPT: &str =
    "Downloads at this resolution need MedioLoader Pro. Download it now?";

/// The free tier's question for a locked site (`pro.prompt.site`).
const SITE_PROMPT: &str = "Downloads from this site need MedioLoader Pro. Download it now?";

fn temp_dir(tag: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("medioloader-panel-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

/// The table `build.rs` wrote from `locales/`, the bytes the app really loads.
fn translations_json() -> String {
    let path = format!("{}/.nsh/rust/translations.json", env!("CARGO_MANIFEST_DIR"));
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// What the tests start the app with: English, and past the first-run notice,
/// which sits over the shell until it is agreed (spec §14.1).
const SETTINGS: &str = r#"{"locale":"en","agreed_notice":"2"}"#;

/// The same with automatic sniffing switched off: the panel then opens only on a
/// press, which is what the format-grid test wants to be the cause (spec §5.2's
/// manual mode, `settings.auto_sniff`).
const SETTINGS_MANUAL: &str = r#"{"locale":"en","agreed_notice":"2","auto_sniff":false}"#;

/// Mounts `App` on `dir` with `settings` on disk before the first frame.
fn mount(dir: &Path, settings: &str) -> Headless {
    fs::write(dir.join("settings.json"), settings).unwrap();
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
/// would get from the web view, with the tab's URL as the only input. The field
/// is resolved to its view id first, because its placeholder — the selector that
/// found it — is gone as soon as it holds the typed URL.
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

/// Reports `streams` media addresses for the open page, in the probe's own wire
/// format (`pageprobe::on_message` parses it): this is the only way a headless
/// run can give the app a measured page, and it is the message a real page sends.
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

/// A stand-in for the media library: `bin/yt-dlp` answers any read with one
/// canned dump, so the panel's second phase runs its real path (spawn, argv,
/// parse, fill) against a child process the test owns (spec §7.2 step 2).
fn fake_library(dir: &Path) {
    let dump = r#"{"id":"abc123","title":"A title from the library","uploader":"A channel","duration":62,"extractor":"youtube","formats":[{"format_id":"137","ext":"webm","height":1080,"fps":30,"vcodec":"vp09.00.10.08","acodec":"none","filesize_approx":182536704},{"format_id":"18","ext":"mp4","height":360,"fps":30,"vcodec":"avc1.42001E","acodec":"mp4a.40.2","filesize":9582781},{"format_id":"251","ext":"webm","vcodec":"none","acodec":"opus","abr":160}]}"#;
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let script = bin.join("yt-dlp");
    fs::write(&script, format!("#!/bin/sh\ncat <<'DUMP'\n{dump}\nDUMP\n")).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    // The startup lay (`App` → `install_bundled`, spec §9.1) must leave this
    // stand-in alone: `ensure_installed` skips a binary whose `.version` marker
    // already names the shipped version, so the fake outlives its own mount.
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
fn pressing_the_media_button_on_a_page_with_streams_opens_the_card() {
    let dir = temp_dir("card");
    let mut app = mount(&dir, SETTINGS);
    goto(&mut app, OTHER_PAGE);
    report_streams(&mut app, OTHER_PAGE, 1);

    // One address is under the automatic gate, so nothing has opened by itself:
    // the card these assertions are about can only come from the press.
    assert!(
        !app.screen().shows(CARD_LINE),
        "a page below the card's gate opened a card on its own"
    );

    app.press("text:Media")
        .expect("the「媒体」button answers while the page has media");
    app.run_for(Duration::from_millis(16))
        .expect("the panel mounts");

    let screen = app.screen();
    assert!(
        screen.matches("id:panel-root").unwrap(),
        "the press mounted no panel; the screen reads {:?}",
        screen.texts()
    );
    assert!(screen.shows(CARD_LINE), "the card's sentence is missing");
    assert!(
        screen.shows("Found 1 media addresses on this page"),
        "the card does not say what the page was measured to hold"
    );
    assert!(
        screen.matches("id:panel-pro").unwrap(),
        "the card offers no way to the Pro build"
    );
    // The card is the whole panel: a page this app cannot download from shows
    // no clarity grid and no download button (spec §8.2).
    assert!(
        !screen.matches("id:panel-download").unwrap(),
        "a promo card painted a download button"
    );
}

#[test]
fn pressing_the_media_button_on_a_single_video_page_shows_its_formats() {
    let dir = temp_dir("grid");
    fake_library(&dir);
    let mut app = mount(&dir, SETTINGS_MANUAL);
    let page = "https://www.youtube.com/watch?v=abc123";
    goto(&mut app, page);
    report_streams(&mut app, page, 3);
    assert!(
        !app.screen().shows(DETECTING),
        "auto sniff is off, so nothing may open before the press"
    );

    // The measured single video turns the button itself into 「下载」 (plan
    // Task 14's label table): the whitelist owns this page, not the card gate.
    app.press("text:Download")
        .expect("the「媒体」button answers on a whitelisted single video");
    app.run_for(Duration::from_millis(16))
        .expect("the panel mounts");
    assert!(
        app.screen().shows("YouTube"),
        "the panel opened without naming the site (spec §7.2 step 1)"
    );

    // The library's answer is the second phase: the grid, with one button per
    // row it parsed (spec §5.2).
    app.wait_for_within("id:panel-format-137", Duration::from_secs(20))
        .expect("the media library's dump reached the panel");
    let screen = app.screen();
    assert!(screen.matches("id:panel-format-18").unwrap());
    // 1080p is above the free ceiling: grey, locked, and pro's to answer.
    assert!(
        screen.shows("1080p 🔒"),
        "the 1080p row does not wear its lock: {:?}",
        screen.texts()
    );
    assert!(
        !screen.shows(CARD_LINE),
        "a whitelisted single video was answered with a promo card"
    );
    assert!(
        !screen.shows(DETECTING),
        "the grid is on screen and the waiting frame is still shown with it"
    );

    // Picking a row enables「下载」, and pressing it hands the task to the queue
    // the sidebar reads (spec §7.3, §5.3).
    assert!(
        !screen.shows("Downloads: 1"),
        "a task existed before the panel was used"
    );
    app.press("id:panel-format-18")
        .expect("a format row is selectable");
    app.run_for(Duration::from_millis(16))
        .expect("the row selects");
    app.press("id:panel-download")
        .expect("the download button answers a picked row");
    app.wait_for_within("id:sidebar-bubble", Duration::from_secs(5))
        .expect("the sidebar is there to take the task");
    app.press("id:sidebar-bubble")
        .expect("the bubble opens the download column");
    app.run_for(Duration::from_millis(16))
        .expect("the column opens");
    assert!(
        app.screen().shows("A title from the library"),
        "the picked row never reached the download list; the screen reads {:?}",
        app.screen().texts()
    );
}

#[test]
fn media_resources_opens_the_panel_and_detects_with_auto_off() {
    let dir = temp_dir("hub");
    fake_library(&dir);
    let mut app = mount(&dir, SETTINGS_MANUAL);
    let page = "https://www.youtube.com/watch?v=abc123";
    goto(&mut app, page);
    report_streams(&mut app, page, 3);
    assert!(
        !app.screen().matches("id:panel-root").unwrap(),
        "with Auto off, something opened before the press"
    );

    app.press("text:Media resources")
        .expect("the「媒体资源」button answers on every page");
    app.run_for(Duration::from_millis(16))
        .expect("the panel mounts");
    assert!(
        app.screen().matches("id:panel-root").unwrap(),
        "the press opened no panel; the screen reads {:?}",
        app.screen().texts()
    );

    // The press is the detection (spec §5.2): the library runs now, and the
    // grid answers with the locked 1080p row and the free 360p one.
    app.wait_for_within("id:panel-format-137", Duration::from_secs(20))
        .expect("the hub press started no read");
    assert!(app.screen().shows("1080p 🔒"));

    // The locked row's press asks the pro question instead of selecting.
    app.press("id:panel-format-137")
        .expect("a locked row answers");
    app.run_for(Duration::from_millis(16))
        .expect("the prompt mounts");
    assert!(app.screen().shows(RESOLUTION_PROMPT));
    app.press("id:pro-prompt-cancel")
        .expect("取消 is offered beside 确定");
    app.run_for(Duration::from_millis(16))
        .expect("the prompt closes");
    assert!(
        !app.screen().matches("id:pro-prompt").unwrap(),
        "the prompt stayed after 取消"
    );
    assert!(
        app.screen().matches("id:panel-root").unwrap(),
        "refusing the pro question closed the panel with it"
    );
}

#[test]
fn a_pro_gated_site_opens_the_b_card_like_any_other_site() {
    // Instagram used to download here; now every page outside the free three
    // answers with the same "pro version only" card (spec §7.1, §8.1).
    let dir = temp_dir("gated");
    let mut app = mount(&dir, SETTINGS);
    let page = "https://www.instagram.com/reel/CabcDEF/";
    goto(&mut app, page);
    report_streams(&mut app, page, 4);
    app.run_for(Duration::from_millis(16))
        .expect("the probe answer is judged");
    let screen = app.screen();
    assert!(
        screen.matches("id:panel-root").unwrap(),
        "a gated site's measured page opened no card; the screen reads {:?}",
        screen.texts()
    );
    assert!(
        screen.shows(CARD_LINE),
        "the gated site did not get the pro-version card"
    );
    assert!(
        screen.shows("Found 4 media addresses on this page"),
        "the card does not name the measured page"
    );
}

#[test]
fn the_plus_button_opens_a_new_tab_pill() {
    let dir = temp_dir("plus");
    let mut app = mount(&dir, SETTINGS);
    let before = app
        .screen()
        .texts()
        .iter()
        .filter(|text| text.to_string() == "New Tab")
        .count();
    app.press("id:tab-new").expect("the + answers as a button");
    app.run_for(Duration::from_millis(16))
        .expect("the tab opens");
    let after = app
        .screen()
        .texts()
        .iter()
        .filter(|text| text.to_string() == "New Tab")
        .count();
    assert_eq!(after, before + 1, "the shaped + added no tab pill");
}

#[test]
fn a_locked_tile_asks_the_pro_question_and_navigates_nothing() {
    let dir = temp_dir("tile-lock");
    let mut app = mount(&dir, SETTINGS);
    // The new tab page is showing: the grid is on it, and 「更多网站」 is locked.
    app.press("id:site-tile-more")
        .expect("the「更多网站 2000+」tile answers");
    app.run_for(Duration::from_millis(16))
        .expect("the prompt mounts");
    let screen = app.screen();
    assert!(
        screen.shows(SITE_PROMPT),
        "the locked tile raised no pro question: {:?}",
        screen.texts()
    );
    app.press("id:pro-prompt-cancel")
        .expect("取消 is offered beside 确定");
    app.run_for(Duration::from_millis(16))
        .expect("the prompt closes");
    assert!(!app.screen().matches("id:pro-prompt").unwrap());
    assert!(
        app.screen().matches("id:site-tile-youtube.com").unwrap(),
        "the locked tile's press navigated away from the new tab page"
    );
}

/// The same stand-in as [`fake_library`], with a download branch: asked for
/// metadata it answers with the dump, asked to download it honours `-o`, writes a
/// file and prints the lines `progress.rs` reads (spec §7.4's shapes).
fn fake_library_downloading(dir: &Path) {
    let dump = r#"{"id":"abc123","title":"A title from the library","uploader":"A channel","duration":62,"extractor":"youtube","formats":[{"format_id":"137","ext":"webm","height":1080,"fps":30,"vcodec":"vp09.00.10.08","acodec":"none","filesize_approx":182536704},{"format_id":"18","ext":"mp4","height":360,"fps":30,"vcodec":"avc1.42001E","acodec":"mp4a.40.2","filesize":9582781},{"format_id":"251","ext":"webm","vcodec":"none","acodec":"opus","abr":160}]}"#;
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let script = bin.join("yt-dlp");
    fs::write(
        &script,
        format!(
            r#"#!/bin/sh
# -J: the metadata read; otherwise a download that honours -o and exits 0.
for a in "$@"; do
  [ "$a" = "-J" ] && JSON=1
done
if [ -n "$JSON" ]; then
  cat <<'DUMP'
{dump}
DUMP
  exit 0
fi
prev=""
for a in "$@"; do
  [ "$prev" = "-o" ] && OUT="$a"
  prev="$a"
done
FILE=$(printf '%s' "$OUT" | sed 's/%(ext)s/mp4/')
mkdir -p "$(dirname "$FILE")"
printf '0123456789' > "$FILE"
echo "[download] Destination: $FILE"
echo "[download] 100% of    10.00B"
exit 0
"#,
            dump = dump
        ),
    )
    .unwrap();
    #[cfg(unix)]
    fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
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

/// The plain files in a directory (the download folder's finished output). A
/// folder the app has not created yet is empty, not a test failure.
fn files_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.is_file())
        .collect()
}

/// DoD 2's untested half, closed: the picked row really runs, the file really
/// lands in the app's fixed folder, and the row reports it as finished rather
/// than as "exit 0 with nothing to show" (spec §6.2, §7.4).
#[test]
fn the_picked_format_lands_on_disk_and_the_row_finishes() {
    let dir = temp_dir("download");
    let out = dir.join("MedioLoader Lite");
    fake_library_downloading(&dir);
    // The free edition fixes the download folder (spec §6.2): there is no
    // setting to seed, so the resolver is steered with the variable it reads.
    // `set_var` is unsafe in edition 2024 because another thread may read the
    // environment at the same time; here the only reader is the app's download
    // action, which runs later on the engine thread.
    unsafe { std::env::set_var("XDG_DOWNLOAD_DIR", &dir) };
    let mut app = mount(&dir, SETTINGS_MANUAL);
    let page = "https://www.youtube.com/watch?v=abc123";
    goto(&mut app, page);
    report_streams(&mut app, page, 3);
    app.press("text:Download")
        .expect("the whitelisted single video offers its formats");
    app.wait_for_within("id:panel-format-18", Duration::from_secs(20))
        .expect("the media library's dump reached the panel");
    app.press("id:panel-format-18")
        .expect("the mp4 row is selectable");
    app.run_for(Duration::from_millis(16))
        .expect("the row selects");
    app.press("id:panel-download")
        .expect("the download button takes the picked row");

    // The child runs for real on the queue's own driver, so wall time has to
    // pass between engine pumps: `run_for` only moves the virtual clock.
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut landed = Vec::new();
    while Instant::now() < deadline {
        app.run_for(Duration::from_millis(100))
            .expect("the queue advances");
        landed = files_in(&out);
        if !landed.is_empty() {
            break;
        }
    }
    assert!(
        !landed.is_empty(),
        "nothing landed in the app's download folder"
    );
    app.press("id:sidebar-bubble")
        .expect("the bubble opens the download column");
    app.run_for(Duration::from_millis(16))
        .expect("the column opens");
    let screen = app.screen();
    assert!(
        screen.shows("A title from the library"),
        "the finished task is not in the list; the screen reads {:?}",
        screen.texts()
    );
    assert!(
        !screen.shows("Downloading") && !screen.shows("下载中"),
        "the row never left the running state; the screen reads {:?}",
        screen.texts()
    );
}
