// SPDX-License-Identifier: GPL-3.0-only
//! The app's own updates (spec §10), delegated to NSH's updater runtime.
//!
//! Everything that could go wrong here — reading the release, trusting it,
//! downloading it, verifying it, and replacing a running app — is what
//! `nsh-updater` and the engine already implement, so this module does not
//! redo it. What it owns is the app's side of the deal: when to ask, what to
//! remember between runs, what the toolbar badge says, and where the UI gets
//! its data.
//!
//! The runtime side (nsh 0.9.0, for a Rust app):
//!
//! - `nsh_core::runtime::prompt_for_update(options)`
//!   (`runtime/updater/prompt.rs:61-76`) reads the release manifest, compares
//!   versions and offers the update. Its own docs say Rust apps use the
//!   engine's network plus the configuration `nsh package` embedded.
//! - The engine wires that host for a Rust root: `App::Rust(_) =>
//!   UpdaterOverNetwork::of(network, assets)`
//!   (`nsh-engine-0.9.0/src/lib.rs:2957-2963`); the host reads the packaged
//!   `nsh-updater.json` (`lib.rs:1001-1008`) and fetches over the platform's
//!   HTTP stack with `Range` support (`lib.rs:1044+`).
//! - The source is `nsh.json`'s `"updater": { "github": ... }`, which
//!   `nsh package` writes into `nsh-updater.json`; the manifest itself is the
//!   release asset `latest.json`, written by `nsh update-manifest` and
//!   optionally signed (`latest.json.sig`, verified against
//!   `updater.publicKey`). **No GitHub API call, so no rate limit**, and
//!   drafts and prereleases are skipped by `releases/latest` itself.
//! - Installing is the runtime's too (`nsh-updater::install::Installation`):
//!   the new app is unpacked **beside** the installed one, so the swap is two
//!   renames on macOS and Linux; Windows renames the running `.exe` aside and
//!   swaps the directory's entries one by one, undoing what fails, and a later
//!   run clears what was still in use (`install.rs:1-24`, `remove_leftovers`).
//!   An app installed where the user cannot write reports `can_install == false`
//!
//! What this module adds on top of the runtime:
//!
//! 1. A quiet, rate-limited check: [`start`] waits [`STARTUP_DELAY_SECS`]
//!    after the UI is up and asks at most once per [`CHECK_INTERVAL_MS`]
//!    (spec §10), remembering the outcome in the data directory.
//! 2. A data outlet instead of NSH's built-in prompt: [`start`] installs a
//!    presenter with `set_update_presenter`, so a found update becomes an
//!    [`UpdateInfo`] handed to the caller's callback on the engine thread and
//!    **NSH's own window never shows**
//!    (`prompt.rs:306-310`: the built-in window only opens when no
//!    presenter took the prompt; `ask_in_alert` only runs when it did not).
//!    `open_builtin_window` (`element/desktop.rs:916-925`) calls the presenter
//!    synchronously on the engine thread, so the callback may write signals
//!    directly. Real-machine confirmation of "exactly one prompt" is Task
//!    21's.
//! 3. The owner's install policy: the runtime will happily replace a bundle
//!    the user dropped in `~/Downloads`, so [`can_auto_install`] reports the
//!    copy as not self-installable there and the UI points at Applications
//!    or the DMG instead (see [`InstallBlocker`]).
//! 4. Honest wording when no package exists for this machine at all. The
//!    runtime treats "the manifest has no entry for my platform" exactly like
//!    "you are up to date" (`nsh-updater` `Config::check` returns `Ok(None)`
//!    for both, `lib.rs:429-431`), which would make the About page's button
//!    lie. [`check_now`] therefore reads a few hundred bytes of the same
//!    `latest.json` through the system `curl` — only on an explicit click,
//!    never in the automatic path — and returns [`PlatformStatus`] for the
//!    UI's sentence. That probe is **not a trust decision**: it is unsigned,
//!    and the worst a tampered answer can do is change one sentence. It can
//!    never claim an update, and nothing is downloaded from it; the update
//!    itself always comes through the signed runtime check.
//!
//! The manifest is keyed by platform, and the key is **not** the artifact
//! file name:
//!
//! ```text
//! artifact file (Task 21)                  manifest platform key
//! MedioLoaderLite-0.2.0-macos-arm64.tar.gz   macos-aarch64
//! MedioLoaderLite-0.2.0-macos-x86_64.tar.gz  macos-x86_64
//! MedioLoaderLite-0.2.0-windows-x86_64.zip   windows-x86_64
//! MedioLoaderLite-0.2.0-linux-x86_64.tar.gz  linux-x86_64
//! ```
//!
//! The key is `nsh_updater::platform()`: `<os>-<std::env::consts::ARCH>`
//! (`nsh-updater-0.9.0/src/lib.rs:754-765`), so Apple silicon reads
//! `macos-aarch64` while the file it downloads is named `...-macos-arm64...`;
//! `nsh update-manifest` performs that mapping. [`platform_key`] mirrors it,
//! and Task 21's throwaway-tag run must confirm both agree.
//!
//! HTTP: the only request this module makes itself is that one small probe,
//! through the system `curl` (macOS and Linux ship it, Windows 10 1809+ ships
//! `curl.exe`), so no HTTP or TLS crate joins the binary. The runtime's own
//! requests go over the platform's network stack. Either way the only hosts
//! are the GitHub ones named in `nsh.json`: no telemetry, no device id, no
//! other domain (spec §2, §8.4).
//!
//! Everything here runs on the engine thread, and the platform probe is
//! handed to `nsh_core::element::blocking`, so no click waits on `curl`.
//! Nothing reads `nsh_core::data_dir()`; the directory arrives as a parameter
//! (Task 5's rule), so `cargo test` can drive the state and the probe.

use std::cell::{Cell, RefCell};
use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nsh_core::prelude::{blocking, spawn, timer};
use nsh_core::runtime::{
    UpdatePrompt, UpdatePromptOptions, prompt_for_update, set_update_presenter,
};
use serde::{Deserialize, Serialize};

use crate::cfg::UPDATER_REPO;
use crate::proc;
use crate::store;

/// The version this binary was built as (`Cargo.toml`, which `nsh.json`'s
/// `version` must match). The runtime compares against its own packaged
/// config; this is only what the About page shows.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The file the last check's outcome sits in, under the data directory.
pub const STATE_FILE: &str = "update.json";

/// How long an answer is reused (spec §10: once a day).
pub const CHECK_INTERVAL_MS: u64 = 24 * 60 * 60 * 1000;

/// The pause before the startup check, so it never competes with the first
/// paint or with the component check (spec §10).
pub const STARTUP_DELAY_SECS: u64 = 10;

/// The automatic check's master switch. `Settings` has no update switch yet
/// (spec §6.2, §10), so this constant is the one place to turn it off.
pub const CHECK_UPDATES: bool = true;

/// The probe's deadline. It is a wording aid, so it is short.
const PROBE_TIMEOUT: Duration = Duration::from_secs(8);

/// The release page, which is what the UI offers when this copy cannot
/// replace itself. `UpdatePrompt` keeps its own URL private, and for a
/// `updater.github` app the release page is the same place either way.
pub fn release_page() -> String {
    format!("https://github.com/{UPDATER_REPO}/releases/latest")
}

/// The `latest.json` this app's updates come from, next to the archives: the
/// asset `nsh update-manifest` writes and the runtime reads.
pub fn manifest_url() -> String {
    format!("https://github.com/{UPDATER_REPO}/releases/latest/download/latest.json")
}

/// What the UI shows about a newer version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub version: String,
    /// The release notes in the language the check asked for, Markdown.
    pub notes: String,
    /// The release page, for "get it yourself".
    pub url: String,
    /// Whether this copy can replace itself: the runtime's answer, narrowed
    /// by [`can_auto_install`] (see the module doc).
    pub can_install: bool,
}

/// What the toolbar badge shows (spec §10's three states, plus none).
#[derive(Debug, Clone, PartialEq)]
pub enum UpdateBadge {
    None,
    /// A newer version exists; the string is the version to show.
    Available(String),
    /// A download is in flight, 0.0–1.0.
    Downloading(f32),
    /// Downloaded; restarting installs it.
    ReadyToRestart,
}

/// What an explicit "check updates" click learned about this machine.
///
/// This is the cheap probe's answer, not the runtime's: `Published` only
/// means the manifest lists an archive for this machine, never that a newer
/// release exists. The About page turns it into "checking" and lets the
/// signed runtime check answer for real; nothing here can claim an update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformStatus {
    /// The release publishes an archive for this OS and architecture. A
    /// newer version still has to come from the runtime's signed check.
    Published,
    /// It does not: say "not published for this machine yet", never
    /// "download failed", and never offer a download.
    NotPublished,
    /// Offline, rate limited, or unreadable. The UI falls back to the
    /// up-to-date sentence (owner's call) and keeps its button; the reason is
    /// logged, not shown.
    Unknown,
}

/// The last check's outcome, as it survives a restart.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateState {
    /// When the last check ran, successfully or not (`unix_ms`).
    pub checked_at_ms: u64,
    /// The update the presenter last reported, if any.
    pub available: Option<Available>,
    /// Runtime only: download progress, never written to disk.
    #[serde(skip)]
    pub downloading: Option<f32>,
}

/// A newer version the app knows about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Available {
    pub version: String,
    pub notes: String,
    /// Whether this copy can replace itself.
    pub can_install: bool,
    /// Whether the archive is downloaded and verified.
    pub downloaded: bool,
}

/// Why this copy is treated as not self-installable, even where the runtime
/// would allow it (the UI maps each to `t!`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallBlocker {
    /// The executable is not inside a `.app` (a development build).
    NotPackaged,
    /// Running from `~/Downloads` or the Desktop: move it to Applications or
    /// use the DMG (owner's rule).
    Downloads,
    /// Running from a mounted disk image: read-only.
    MountedDiskImage,
    /// Somewhere else that is not an Applications folder.
    OutsideApplications,
    /// In Applications but not writable by this user.
    ReadOnly,
    /// The runtime reports no installation to replace.
    NoInstallation,
}

impl InstallBlocker {
    /// The catalogue key that says, in the user's language, why this copy
    /// cannot replace itself and what to do instead (spec §13.3).
    pub fn label_key(self) -> &'static str {
        match self {
            Self::NotPackaged => "settings.about.blocked.not_packaged",
            Self::Downloads => "settings.about.blocked.downloads",
            Self::MountedDiskImage => "settings.about.blocked.disk_image",
            Self::OutsideApplications => "settings.about.blocked.outside",
            Self::ReadOnly => "settings.about.blocked.read_only",
            Self::NoInstallation => "settings.about.blocked.no_installation",
        }
    }
}

/// Where this `.app` sits, as far as a self-replace is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spot {
    NotBundle,
    Applications,
    Downloads,
    MountedDiskImage,
    Outside,
}

/// The state file's contents; missing or unreadable is a first run.
pub fn load_state(dir: &Path) -> UpdateState {
    store::read_json(dir, STATE_FILE).unwrap_or_default()
}

/// Writes [`UpdateState`] atomically (owner-only, fsynced; see `store`).
pub fn save_state(dir: &Path, state: &UpdateState) {
    if let Err(error) = store::write_json_atomic(dir, STATE_FILE, state) {
        log::warn!("update: could not cache the check result: {error}");
    }
}

/// Whether `now_ms` is far enough past the last check to run another.
///
/// A clock that moved backwards counts as "not due": a laptop waking with a
/// reset clock must not ask GitHub on every launch.
pub fn is_due(state: &UpdateState, now_ms: u64) -> bool {
    state.checked_at_ms == 0 || now_ms.saturating_sub(state.checked_at_ms) >= CHECK_INTERVAL_MS
}

impl UpdateState {
    /// The update the UI can show from the cached state.
    pub fn info(&self) -> Option<UpdateInfo> {
        let available = self.available.as_ref()?;
        Some(UpdateInfo {
            version: available.version.clone(),
            notes: available.notes.clone(),
            url: release_page(),
            can_install: available.can_install,
        })
    }
}

/// What to show for `state`, suppressed entirely while downloads run (spec
/// §10: a running queue is never interrupted by a restart prompt).
pub fn badge(tasks_active: bool, state: &UpdateState) -> UpdateBadge {
    if tasks_active {
        return UpdateBadge::None;
    }
    if let Some(fraction) = state.downloading {
        return UpdateBadge::Downloading(fraction);
    }
    if let Some(available) = state.available.as_ref() {
        if available.downloaded {
            return UpdateBadge::ReadyToRestart;
        }
        return UpdateBadge::Available(available.version.clone());
    }
    UpdateBadge::None
}

/// This machine's key in the release manifest, as `nsh_updater::platform()`
/// builds it: `<os>-<arch>` on the desktop, the bare OS where a store page is
/// the only update path.
///
/// `None` for an OS NSH does not update as an app (the web, a TUI).
pub fn platform_key(os: &str, arch: &str) -> Option<String> {
    match os {
        "android" | "ios" | "harmonyos" => Some(os.to_string()),
        "macos" | "windows" | "linux" => Some(format!("{os}-{arch}")),
        _ => None,
    }
}

/// Whether the manifest text offers an archive for `key`.
///
/// Only the shape is read: `platforms` present and keyed, or present and not
/// keyed, or nothing readable. See [`PlatformStatus`] for what each means and
/// why an unreadable answer is not an error the user hears about.
fn manifest_lists_platform(text: &str, key: &str) -> PlatformStatus {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return PlatformStatus::Unknown;
    };
    let Some(platforms) = value.get("platforms") else {
        return PlatformStatus::Unknown;
    };
    if platforms.get(key).is_some() {
        PlatformStatus::Published
    } else {
        PlatformStatus::NotPublished
    }
}

/// Reads `latest.json` far enough to answer [`PlatformStatus`].
///
/// A wording aid, not a trust decision: no signature is checked here, and the
/// answer never starts a download. A host that can forge this answer can at
/// worst change one sentence in the About page; the update itself still goes
/// through the runtime's signed check.
fn probe_platform(url: &str, key: &str) -> PlatformStatus {
    let mut args: Vec<String> = vec![
        "-fsSL".to_string(),
        "--max-time".to_string(),
        PROBE_TIMEOUT.as_secs().to_string(),
        "-H".to_string(),
        format!("User-Agent: MedioLoader-Lite/{APP_VERSION}"),
    ];
    // Tests read a loopback server; production never leaves HTTPS.
    let local = url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:");
    if !local {
        args.push("--proto".to_string());
        args.push("=https".to_string());
    }
    args.push(url.to_string());
    let output = match proc::run(Path::new("curl"), &args, PROBE_TIMEOUT * 2) {
        Ok(output) if output.code == 0 => output,
        Ok(output) => {
            log::debug!(
                "update: the platform probe got nothing from {url}: {}",
                output.stderr.trim()
            );
            return PlatformStatus::Unknown;
        }
        Err(error) => {
            log::debug!("update: the platform probe could not run: {error}");
            return PlatformStatus::Unknown;
        }
    };
    manifest_lists_platform(&output.stdout, key)
}

/// Whether this copy is in a place the app may replace.
///
/// macOS is the strict one: the bundle must sit directly in an Applications
/// folder, and that folder must be writable. The runtime answers
/// `can_install` from writability alone, which would approve replacing a
/// bundle the user is running out of `~/Downloads`; the owner's rule is to
/// send that user to Applications or the DMG instead (spec §13.3). Windows
/// and Linux installs have no such spot to enforce, so there the runtime's
/// answer stands.
pub fn can_auto_install() -> bool {
    install_blocker().is_none()
}

/// Why this running copy must not replace itself, if it must not.
///
/// `None` means the runtime's own `can_install` is the whole answer. The
/// Applications rule is macOS's: a moved `.app` is a different bundle to
/// Gatekeeper, while Windows and Linux installs replace a directory the
/// runtime owns. Showing the macOS rule there would call every packaged copy
/// a development build and send it to the release page for no reason.
///
/// The About page shows the [`InstallBlocker::label_key`] sentence beside the
/// release-page action.
pub fn install_blocker() -> Option<InstallBlocker> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let Ok(executable) = env::current_exe() else {
        return Some(InstallBlocker::NoInstallation);
    };
    match app_bundle(&executable) {
        Some(bundle) => blocker_for(&bundle),
        None => Some(InstallBlocker::NotPackaged),
    }
}

/// The bundle `executable` is inside, if any.
fn app_bundle(executable: &Path) -> Option<PathBuf> {
    executable
        .ancestors()
        .find(|path| path.extension() == Some(OsStr::new("app")))
        .map(Path::to_path_buf)
}

/// Where the bundle sits, by path alone (no file system access).
fn classify_bundle(bundle: &Path) -> Spot {
    if bundle.extension() != Some(OsStr::new("app")) {
        return Spot::NotBundle;
    }
    let Some(parent) = bundle.parent() else {
        return Spot::Outside;
    };
    let parts: Vec<String> = bundle
        .components()
        .map(|part| part.as_os_str().to_string_lossy().to_ascii_lowercase())
        .collect();
    if parts.get(1).is_some_and(|part| part == "volumes") {
        return Spot::MountedDiskImage;
    }
    let parent_name = parent
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if parent_name == "applications" {
        return Spot::Applications;
    }
    if parts
        .iter()
        .any(|part| part == "downloads" || part == "desktop")
    {
        return Spot::Downloads;
    }
    Spot::Outside
}

/// Why this bundle must not replace itself, if it must not.
fn blocker_for(bundle: &Path) -> Option<InstallBlocker> {
    match classify_bundle(bundle) {
        Spot::NotBundle => Some(InstallBlocker::NotPackaged),
        Spot::Downloads => Some(InstallBlocker::Downloads),
        Spot::MountedDiskImage => Some(InstallBlocker::MountedDiskImage),
        Spot::Outside => Some(InstallBlocker::OutsideApplications),
        Spot::Applications if !bundle.parent().is_some_and(writable_dir) => {
            Some(InstallBlocker::ReadOnly)
        }
        Spot::Applications => None,
    }
}

#[cfg(unix)]
fn writable_dir(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `c_path` is a valid NUL-terminated string, and access() only
    // asks the kernel about the real uid; it writes nothing.
    unsafe { libc::access(c_path.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(not(unix))]
fn writable_dir(_path: &Path) -> bool {
    false
}

// --- the prompt the runtime handed us ---------------------------------------

thread_local! {
    /// The last prompt the presenter was given, which is what the download
    /// and install actions below act on. It is `!Send` (the engine's), and it
    /// dies with the process: a check after a restart is what arms it again.
    static PROMPT: RefCell<Option<UpdatePrompt>> = const { RefCell::new(None) };
    /// How many prompts the presenter has handled. A manual check compares
    /// this before and after the signed runtime check: an unchanged count
    /// means the runtime found nothing, so the provisional "checking" line
    /// has to become "up to date".
    static PRESENTED: Cell<u64> = const { Cell::new(0) };
}

fn current_prompt() -> Option<UpdatePrompt> {
    PROMPT.with(|prompt| prompt.borrow().clone())
}

/// The prompt a download or install acts on, arming one with a quiet check
/// when this process has none yet.
///
/// A relaunch seeds the About page from `update.json`, but the runtime's
/// prompt object does not survive the process. Checking again is what makes
/// "restart to install" (and "download update" after a relaunch) real rather
/// than a sentence.
async fn armed_prompt() -> Option<UpdatePrompt> {
    if let Some(prompt) = current_prompt() {
        return Some(prompt);
    }
    prompt_for_update(UpdatePromptOptions::default().quiet(true)).await;
    current_prompt()
}

fn record(info: &UpdateInfo, downloaded: bool, dir: &Path) {
    let mut state = load_state(dir);
    // A check that finds the same version again must not forget an archive
    // an earlier run had already downloaded and verified: that is what makes
    // "ready to restart" survive a relaunch.
    let downloaded = downloaded
        || state
            .available
            .as_ref()
            .is_some_and(|old| old.version == info.version && old.downloaded);
    state.checked_at_ms = unix_ms();
    state.available = Some(Available {
        version: info.version.clone(),
        notes: info.notes.clone(),
        can_install: info.can_install,
        downloaded,
    });
    save_state(dir, &state);
}

/// Starts the app's update check: install the presenter, and ask once per
/// [`CHECK_INTERVAL_MS`], [`STARTUP_DELAY_SECS`] after the UI came up.
///
/// `notify` runs on the engine thread with what the runtime found; the UI
/// writes its signals from it directly. It is called only when a newer,
/// signed release exists for this machine — a quiet check stays silent when
/// the app is up to date, when the network fails, and when the user skipped
/// that version, which is exactly the "no dialogs at startup" rule (spec
/// §10, Review Focus #4).
///
/// Engine thread only, and call it from the root component's body: `spawn`
/// attaches the task to `Owner::current()` (`element/ambient.rs:1506-1512`,
/// "ends with the current owner"), so calling it from window content would
/// cancel the check when that window closes — the trap the download ticker
/// already fell into once.
pub fn start<F>(dir: PathBuf, notify: F)
where
    F: Fn(UpdateInfo) + 'static,
{
    if !CHECK_UPDATES {
        return;
    }
    let presenter_dir = dir.clone();
    set_update_presenter(move |prompt: &UpdatePrompt| {
        let info = UpdateInfo {
            version: prompt.version.clone(),
            notes: prompt.notes.clone().unwrap_or_default(),
            url: release_page(),
            can_install: prompt.can_install && can_auto_install(),
        };
        PRESENTED.with(|count| count.set(count.get() + 1));
        PROMPT.with(|slot| *slot.borrow_mut() = Some(prompt.clone()));
        record(&info, false, &presenter_dir);
        notify(info);
        true
    });
    if !is_due(&load_state(&dir), unix_ms()) {
        return;
    }
    let scheduled = dir;
    spawn(async move {
        timer(Duration::from_secs(STARTUP_DELAY_SECS)).await;
        let mut state = load_state(&scheduled);
        state.checked_at_ms = unix_ms();
        save_state(&scheduled, &state);
        prompt_for_update(UpdatePromptOptions::default().quiet(true)).await;
    });
}

/// The About page's "check updates" button.
///
/// Runs the cheap platform probe on a blocking thread (it shells out to
/// `curl`, and the UI must not wait on it), calls `done` on the engine thread
/// with the sentence that answer supports, then starts the signed runtime
/// check, whose outcome arrives through the callback [`start`] installed. A
/// found update therefore supersedes whatever `done` wrote. When the signed
/// check finds nothing, `done` is called once more with [`Unknown`] — the
/// up-to-date fallback — so a provisional "checking" line never stays.
///
/// Engine thread only: it spawns, and `done` runs there.
pub fn check_now<F>(dir: PathBuf, locale: Option<String>, done: F)
where
    F: Fn(PlatformStatus) + 'static,
{
    let probe = {
        let key = platform_key(env::consts::OS, env::consts::ARCH);
        let url = manifest_url();
        move || match key {
            Some(key) => probe_platform(&url, &key),
            None => PlatformStatus::Unknown,
        }
    };
    spawn(async move {
        let status = blocking(probe).await.unwrap_or(PlatformStatus::Unknown);
        let mut state = load_state(&dir);
        state.checked_at_ms = unix_ms();
        save_state(&dir, &state);
        done(status);
        let presented = PRESENTED.with(Cell::get);
        let mut options = UpdatePromptOptions::default().quiet(true);
        if let Some(locale) = locale {
            options = options.locale(locale);
        }
        prompt_for_update(options).await;
        if status == PlatformStatus::Published && PRESENTED.with(Cell::get) == presented {
            // The manifest lists this machine but the signed check found
            // nothing newer: "checking" was only the probe's answer.
            done(PlatformStatus::Unknown);
        }
    });
}

/// Downloads the update the last check found, reporting 0.0–1.0 to
/// `progress`. `done` receives the outcome on the engine thread: the UI moves
/// `Downloading` to `Ready` only on `Ok`, and may show an honest failure
/// sentence on `Err` (spec §10).
///
/// A process that has not armed a prompt yet (the About page can be seeded
/// from `update.json` after a relaunch) checks quietly once, then downloads.
///
/// Engine thread only.
pub fn download<F, D>(dir: &Path, progress: F, done: D)
where
    F: Fn(f32) + 'static,
    D: Fn(Result<(), String>) + 'static,
{
    let dir = dir.to_path_buf();
    let reporting = Rc::new(RefCell::new(progress));
    spawn(async move {
        let Some(prompt) = armed_prompt().await else {
            done(Err("no update is armed to download".to_string()));
            return;
        };
        let sink = Rc::clone(&reporting);
        let result = prompt
            .download(move |received, total| {
                let fraction = match total {
                    Some(total) if total > 0 => {
                        (received as f64 / total as f64).clamp(0.0, 1.0) as f32
                    }
                    _ => 0.0,
                };
                (*sink.borrow_mut())(fraction);
            })
            .await;
        match result {
            Ok(()) => {
                (*reporting.borrow_mut())(1.0);
                if let Some(info) = load_state(&dir).info() {
                    record(&info, true, &dir);
                }
                done(Ok(()));
            }
            Err(error) => {
                log::warn!("update: the download failed: {error}");
                done(Err(error));
            }
        }
    });
}

/// Installs the downloaded update and restarts the app into it.
///
/// Engine thread only. The caller owns the queue question: spec §10 says a
/// running download must not be interrupted, so the UI asks first (or uses
/// [`install_on_quit`]).
pub fn install_and_restart() {
    spawn(async move {
        let Some(prompt) = armed_prompt().await else {
            log::warn!("update: nothing downloaded to install");
            return;
        };
        if let Err(error) = prompt.install_and_restart().await {
            log::warn!("update: the install failed: {error}");
        }
    });
}

/// Installs the downloaded update as the app quits, without restarting now
/// (the runtime's own path, `prompt.rs:148-152`): what the UI uses when
/// downloads are still running.
///
/// Engine thread only.
pub fn install_on_quit() {
    spawn(async move {
        let Some(prompt) = armed_prompt().await else {
            log::warn!("update: nothing downloaded to install");
            return;
        };
        if let Err(error) = prompt.install_on_quit().await {
            log::warn!("update: could not queue the install: {error}");
        }
    });
}

/// Stops offering this version to the quiet checks (`prompt.rs:115-124`).
///
/// Engine thread only.
pub fn skip_version(dir: &Path) {
    let Some(prompt) = current_prompt() else {
        return;
    };
    prompt.skip();
    PROMPT.with(|slot| *slot.borrow_mut() = None);
    let mut state = load_state(dir);
    state.available = None;
    save_state(dir, &state);
}

/// Opens the release page: the runtime's own URL when a check armed one, and
/// the repository's releases otherwise.
///
/// Engine thread only.
pub fn open_release_page() {
    match current_prompt() {
        Some(prompt) => {
            spawn(async move {
                prompt.open_url().await;
            });
        }
        None => {
            if let Err(error) = open_external(&release_page()) {
                log::warn!("update: could not open the release page: {error}");
            }
        }
    }
}

/// `SystemTime` now as milliseconds, 0 when the clock is before the epoch.
pub fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn open_external(url: &str) -> Result<(), std::io::Error> {
    let (program, args): (&str, Vec<&str>) = if cfg!(target_os = "macos") {
        ("/usr/bin/open", vec![url])
    } else if cfg!(target_os = "windows") {
        ("cmd", vec!["/C", "start", "", url])
    } else {
        ("xdg-open", vec![url])
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let _ = child.wait();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    // --- fixtures ----------------------------------------------------------

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(1);
            let path = env::temp_dir().join(format!(
                "ml-updater-test-{}-{}-{}",
                std::process::id(),
                tag,
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs_create(&path);
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    fn fs_create(path: &Path) {
        std::fs::create_dir_all(path).unwrap();
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct Reply {
        status: u16,
        body: Vec<u8>,
    }

    impl Reply {
        fn ok(body: impl Into<Vec<u8>>) -> Self {
            Self {
                status: 200,
                body: body.into(),
            }
        }

        fn status(status: u16) -> Self {
            Self {
                status,
                body: Vec::new(),
            }
        }
    }

    struct TestServer {
        addr: SocketAddr,
        hits: Arc<AtomicU64>,
        stop: Arc<AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl TestServer {
        fn new(routes: Vec<(String, Reply)>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let addr = listener.local_addr().unwrap();
            let routes: HashMap<String, Reply> = routes.into_iter().collect();
            let hits = Arc::new(AtomicU64::new(0));
            let stop = Arc::new(AtomicBool::new(false));
            let counted = Arc::clone(&hits);
            let stopped = Arc::clone(&stop);
            let handle = std::thread::spawn(move || {
                while !stopped.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            counted.fetch_add(1, Ordering::Relaxed);
                            serve_one(stream, &routes);
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                addr,
                hits,
                stop,
                handle: Some(handle),
            }
        }

        fn url(&self, path: &str) -> String {
            format!("http://{}{path}", self.addr)
        }

        fn hits(&self) -> u64 {
            self.hits.load(Ordering::Relaxed)
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn serve_one(mut stream: TcpStream, routes: &HashMap<String, Reply>) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut request_line = String::new();
        if reader.read_line(&mut request_line).is_err() {
            return;
        }
        loop {
            let mut header = String::new();
            if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
                break;
            }
        }
        let path = request_line
            .split_whitespace()
            .nth(1)
            .unwrap_or("/")
            .to_string();
        let not_found = Reply::status(404);
        let reply = routes.get(&path).unwrap_or(&not_found);
        let reason = match reply.status {
            200 => "OK",
            403 => "Forbidden",
            404 => "Not Found",
            _ => "Reply",
        };
        let head = format!(
            "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            reply.status,
            reason,
            reply.body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&reply.body);
        let _ = stream.flush();
    }

    fn manifest() -> String {
        r#"{"id":"com.medioloader.lite","version":"0.2.0","notes":"changes",
           "platforms":{"macos-aarch64":{"url":"MedioLoaderLite-0.2.0-macos-arm64.tar.gz","sha256":"ab","size":2},
                        "macos-x86_64":{"url":"MedioLoaderLite-0.2.0-macos-x86_64.tar.gz","sha256":"cd","size":3},
                        "windows-x86_64":{"url":"MedioLoaderLite-0.2.0-windows-x86_64.zip","sha256":"ef","size":4},
                        "linux-x86_64":{"url":"MedioLoaderLite-0.2.0-linux-x86_64.tar.gz","sha256":"01","size":5}}}"#
            .to_string()
    }

    // --- the platform key, and the file-name pitfall -----------------------

    #[test]
    fn platform_keys_use_the_rust_arch_not_the_file_name() {
        // The manifest's keys are `std::env::consts::ARCH` values, while Task
        // 21 names the archives `...-macos-arm64.tar.gz`: Apple silicon must
        // look for `macos-aarch64`, never for `macos-arm64`.
        assert_eq!(
            platform_key("macos", "aarch64").as_deref(),
            Some("macos-aarch64")
        );
        assert_eq!(
            platform_key("macos", "x86_64").as_deref(),
            Some("macos-x86_64")
        );
        assert_eq!(
            platform_key("windows", "x86_64").as_deref(),
            Some("windows-x86_64")
        );
        assert_eq!(
            platform_key("linux", "x86_64").as_deref(),
            Some("linux-x86_64")
        );
        assert_eq!(
            platform_key("android", "aarch64").as_deref(),
            Some("android")
        );
        assert_eq!(platform_key("ios", "aarch64").as_deref(), Some("ios"));
        assert_eq!(platform_key("freebsd", "x86_64"), None);
    }

    #[test]
    fn manifest_entries_are_read_by_platform_key() {
        let text = manifest();
        assert_eq!(
            manifest_lists_platform(&text, "macos-aarch64"),
            PlatformStatus::Published
        );
        assert_eq!(
            manifest_lists_platform(&text, "macos-arm64"),
            PlatformStatus::NotPublished,
            "the file-name spelling is not a platform key"
        );
        assert_eq!(
            manifest_lists_platform(&text, "linux-aarch64"),
            PlatformStatus::NotPublished
        );
        assert_eq!(
            manifest_lists_platform("not json at all", "macos-aarch64"),
            PlatformStatus::Unknown
        );
        assert_eq!(
            manifest_lists_platform(r#"{"version":"0.2.0"}"#, "macos-aarch64"),
            PlatformStatus::Unknown,
            "a manifest without a platforms map says nothing"
        );
    }

    #[test]
    fn probe_reads_the_published_manifest() {
        let served = manifest();
        let server = TestServer::new(vec![
            (
                "/release/latest.json".to_string(),
                Reply::ok(served.clone()),
            ),
            ("/missing/latest.json".to_string(), Reply::status(403)),
        ]);
        assert_eq!(
            probe_platform(&server.url("/release/latest.json"), "macos-x86_64"),
            PlatformStatus::Published
        );
        assert_eq!(
            probe_platform(&server.url("/release/latest.json"), "linux-aarch64"),
            PlatformStatus::NotPublished
        );
        assert_eq!(
            probe_platform(&server.url("/missing/latest.json"), "macos-x86_64"),
            PlatformStatus::Unknown,
            "a rate limit must not become a claim about the release"
        );
        assert_eq!(
            probe_platform(&server.url("/nowhere/latest.json"), "macos-x86_64"),
            PlatformStatus::Unknown
        );
        assert_eq!(server.hits(), 4);
    }

    #[test]
    fn the_probe_and_the_release_page_come_from_the_configured_repo() {
        assert_eq!(
            manifest_url(),
            format!("https://github.com/{UPDATER_REPO}/releases/latest/download/latest.json")
        );
        assert_eq!(
            release_page(),
            format!("https://github.com/{UPDATER_REPO}/releases/latest")
        );
    }

    // --- state, cache and badge -------------------------------------------

    fn available(version: &str, downloaded: bool) -> UpdateState {
        UpdateState {
            checked_at_ms: 1_000_000,
            available: Some(Available {
                version: version.to_string(),
                notes: "changes".to_string(),
                can_install: true,
                downloaded,
            }),
            downloading: None,
        }
    }

    #[test]
    fn check_is_due_only_after_a_day_and_not_when_clock_moved_back() {
        let mut state = UpdateState::default();
        assert!(is_due(&state, 1_000));
        state.checked_at_ms = 1_000_000;
        assert!(!is_due(&state, 1_000_000 + CHECK_INTERVAL_MS - 1));
        assert!(is_due(&state, 1_000_000 + CHECK_INTERVAL_MS));
        assert!(
            !is_due(&state, 500_000),
            "a backwards clock must not hammer"
        );
    }

    #[test]
    fn the_state_file_round_trips_and_survives_a_dirty_disk() {
        let dir = TempDir::new("state");
        assert_eq!(load_state(dir.path()), UpdateState::default());
        let state = available("0.2.0", true);
        save_state(dir.path(), &state);
        assert_eq!(load_state(dir.path()), state);
        std::fs::write(dir.path().join(STATE_FILE), b"{ half a file").unwrap();
        assert_eq!(load_state(dir.path()), UpdateState::default());
    }

    #[test]
    fn badge_suppressed_while_tasks_active() {
        let state = available("0.2.0", false);
        assert_eq!(badge(true, &state), UpdateBadge::None);
        assert_eq!(
            badge(false, &state),
            UpdateBadge::Available("0.2.0".to_string())
        );
    }

    #[test]
    fn badge_tracks_download_and_ready_states() {
        let mut state = available("0.2.0", false);
        state.downloading = Some(0.4);
        assert_eq!(badge(false, &state), UpdateBadge::Downloading(0.4));
        state.downloading = None;
        state.available.as_mut().unwrap().downloaded = true;
        assert_eq!(badge(false, &state), UpdateBadge::ReadyToRestart);
        assert_eq!(badge(false, &UpdateState::default()), UpdateBadge::None);
    }

    #[test]
    fn info_carries_the_stored_install_policy() {
        let mut state = available("0.2.0", false);
        state.available.as_mut().unwrap().can_install = false;
        let info = state.info().unwrap();
        assert_eq!(info.version, "0.2.0");
        assert_eq!(info.url, release_page());
        assert!(
            !info.can_install,
            "a stored false stays false; the UI offers the page instead"
        );
    }

    // --- the install policy on top of the runtime --------------------------

    #[test]
    fn install_spot_classification_covers_downloads_and_applications() {
        assert_eq!(
            classify_bundle(Path::new("/Applications/MedioLoader Lite.app")),
            Spot::Applications
        );
        assert_eq!(
            classify_bundle(Path::new(
                "/Users/someone/Applications/MedioLoader Lite.app"
            )),
            Spot::Applications
        );
        assert_eq!(
            classify_bundle(Path::new("/Users/someone/Downloads/MedioLoader Lite.app")),
            Spot::Downloads
        );
        assert_eq!(
            classify_bundle(Path::new("/Users/someone/Desktop/MedioLoader Lite.app")),
            Spot::Downloads
        );
        assert_eq!(
            classify_bundle(Path::new("/Volumes/MedioLoader Lite/MedioLoader Lite.app")),
            Spot::MountedDiskImage
        );
        assert_eq!(
            classify_bundle(Path::new("/tmp/build/MedioLoader Lite.app")),
            Spot::Outside
        );
        assert_eq!(
            classify_bundle(Path::new("/tmp/build/MedioLoaderLite")),
            Spot::NotBundle
        );
    }

    #[test]
    fn blockers_name_the_reason_the_ui_has_to_word() {
        assert_eq!(
            blocker_for(Path::new("/Users/x/Downloads/MedioLoader Lite.app")),
            Some(InstallBlocker::Downloads)
        );
        assert_eq!(
            blocker_for(Path::new("/Volumes/MedioLoader/MedioLoader Lite.app")),
            Some(InstallBlocker::MountedDiskImage)
        );
        assert_eq!(
            blocker_for(Path::new("/tmp/build/MedioLoaderLite")),
            Some(InstallBlocker::NotPackaged)
        );
        assert_eq!(
            blocker_for(Path::new("/tmp/build/MedioLoader Lite.app")),
            Some(InstallBlocker::OutsideApplications)
        );
        let apps = TempDir::new("applications");
        let bundle = apps
            .path()
            .join("Applications")
            .join("MedioLoader Lite.app");
        fs_create(&bundle);
        assert_eq!(
            blocker_for(&bundle),
            None,
            "a writable Applications folder is the one place self-replace is allowed"
        );
    }

    #[test]
    fn app_bundle_walks_to_the_app_root() {
        assert_eq!(
            app_bundle(Path::new(
                "/Applications/MedioLoader Lite.app/Contents/MacOS/MedioLoaderLite"
            )),
            Some(PathBuf::from("/Applications/MedioLoader Lite.app"))
        );
        assert!(app_bundle(Path::new("/tmp/target/debug/app")).is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_running_test_binary_is_not_self_installable() {
        assert_eq!(
            install_blocker(),
            Some(InstallBlocker::NotPackaged),
            "a cargo test binary is not inside a .app"
        );
    }

    #[test]
    fn a_later_check_does_not_forget_a_downloaded_archive() {
        let dir = TempDir::new("record");
        let info = UpdateInfo {
            version: "0.2.0".to_string(),
            notes: "changes".to_string(),
            url: release_page(),
            can_install: true,
        };
        record(&info, true, dir.path());
        record(&info, false, dir.path());
        assert!(
            load_state(dir.path()).available.unwrap().downloaded,
            "the same version is still downloaded"
        );
        let newer = UpdateInfo {
            version: "0.3.0".to_string(),
            ..info
        };
        record(&newer, false, dir.path());
        assert!(
            !load_state(dir.path()).available.unwrap().downloaded,
            "a different version needs its own download"
        );
    }

    /// The self-replace gate is macOS's own rule, and the test binary is an
    /// unpackaged copy on every platform: on macOS that must block the update
    /// install, on Windows and Linux it must not, because there the runtime
    /// replaces the directory it was installed into (see [`install_blocker`]).
    /// Asserting the macOS answer unconditionally is what made the Linux CI
    /// build fail this test while the shipped Linux build was fine.
    #[test]
    fn the_self_replace_gate_only_blocks_an_unpackaged_macos_copy() {
        let executable = env::current_exe().unwrap();
        assert!(
            app_bundle(&executable).is_none(),
            "the test binary is not inside a .app: {}",
            executable.display()
        );
        if cfg!(target_os = "macos") {
            assert_eq!(install_blocker(), Some(InstallBlocker::NotPackaged));
            assert!(!can_auto_install(), "a dev build must not replace itself");
        } else {
            assert_eq!(install_blocker(), None);
            assert!(
                can_auto_install(),
                "the packaged Windows and Linux builds replace their own directory"
            );
        }
    }
}
