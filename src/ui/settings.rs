// SPDX-License-Identifier: GPL-3.0-only
//! The settings page (spec §5, §6.2, §10, §11, §12.3; plan Task 17).
//!
//! # Six sections, plain words
//!
//! [`SettingsTab`] is the whole page: appearance, downloads, detection,
//! components, storage and about. Nothing here names a tool the user did not
//! install: the page talks about media, downloads and space, and the
//! components section calls the three binaries 媒体解析库 / 脚本引擎 /
//! 合并工具 — never `yt-dlp`, `qjs` or `ffmpeg` (spec §7.2, §9.2).
//!
//! # Writes are merged, but leaving is not lossy
//!
//! A control changes [`Settings`] in memory and schedules one write
//! [`SAVE_DEBOUNCE_MS`] later — the same 250 ms coalescing window the download
//! queue uses (spec §7.5). Flipping four switches costs one `settings.json`
//! write, not four fsyncs. Leaving the page is not a control change, so
//! [`SettingsState`] registers a cleanup that flushes the pending write when
//! the owner it was made in goes away, and an effect that flushes when the app
//! goes to the background. A host that swaps pages while keeping the same
//! owner must call [`SettingsState::flush`] first; that is the one rule this
//! module cannot enforce from inside.
//!
//! # What is *not* a browsing-data action
//!
//! 「释放空间」 deletes `cache/`, old `logs/` and leftover `*.part` files, and
//! nothing else: `cookies.txt`, `settings.json`, `tasks.json`,
//! `recent-visits.json`, the web view's data and the components in `bin/` stay
//! where they are (spec §12.3). There is no button that clears cookies or
//! localStorage, and the copy says only what happened — no restart (spec §9).
//!
//! # Updates are callbacks, not imports
//!
//! [`SettingsEvents`] carries the app's update actions, and the page holds
//! only the signals their callbacks write. [`crate::updater`] owns the
//! requests and the runtime; this module reads its state file to seed the
//! About page and never calls `curl`, reads a release page or writes a
//! binary. That is what keeps the page honest about spec §9.2's rule —
//! nothing downloads unless the user pressed the button.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nsh_base::theme;
use nsh_core::element::desktop::title_bar;
use nsh_core::platform::{AppInfo, Appearance, Lifecycle, Locale};
use nsh_core::prelude::*;

use crate::components::{Comp, update};
use crate::download::queue::{TaskState, TaskView};
use crate::settings::{SearchEngine, Settings, ThemeMode};
use crate::updater::{InstallBlocker, PlatformStatus, UpdateState};

// --- The page's vocabulary --------------------------------------------------

/// The page's six sections, in the order the left column shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Appearance,
    Downloads,
    Detection,
    Components,
    Storage,
    About,
}

impl SettingsTab {
    pub const ALL: [SettingsTab; 6] = [
        SettingsTab::Appearance,
        SettingsTab::Downloads,
        SettingsTab::Detection,
        SettingsTab::Components,
        SettingsTab::Storage,
        SettingsTab::About,
    ];

    /// The i18n key of the section's name.
    pub fn label_key(self) -> &'static str {
        match self {
            SettingsTab::Appearance => "settings.nav.appearance",
            SettingsTab::Downloads => "settings.nav.downloads",
            SettingsTab::Detection => "settings.nav.detection",
            SettingsTab::Components => "settings.nav.components",
            SettingsTab::Storage => "settings.nav.storage",
            SettingsTab::About => "settings.nav.about",
        }
    }

    /// A stable id for headless UI tests; not shown to users.
    pub fn test_id(self) -> &'static str {
        match self {
            SettingsTab::Appearance => "settings-tab-appearance",
            SettingsTab::Downloads => "settings-tab-downloads",
            SettingsTab::Detection => "settings-tab-detection",
            SettingsTab::Components => "settings-tab-components",
            SettingsTab::Storage => "settings-tab-storage",
            SettingsTab::About => "settings-tab-about",
        }
    }
}

/// The language choices the page offers: the system's, or one the app ships
/// translations for (spec §11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocaleChoice {
    System,
    English,
    ChineseSimplified,
    French,
    Portuguese,
    Spanish,
    Japanese,
    Korean,
    Arabic,
    Hindi,
    Vietnamese,
    Indonesian,
}

impl LocaleChoice {
    pub const ALL: [LocaleChoice; 12] = [
        LocaleChoice::System,
        LocaleChoice::English,
        LocaleChoice::ChineseSimplified,
        LocaleChoice::French,
        LocaleChoice::Portuguese,
        LocaleChoice::Spanish,
        LocaleChoice::Japanese,
        LocaleChoice::Korean,
        LocaleChoice::Arabic,
        LocaleChoice::Hindi,
        LocaleChoice::Vietnamese,
        LocaleChoice::Indonesian,
    ];

    /// What `settings.locale` means. `None` and anything this page did not
    /// write follow the system; a hand-edited unknown tag must not blank the
    /// interface.
    pub fn from_setting(locale: Option<&str>) -> Self {
        match locale {
            Some("en") => LocaleChoice::English,
            Some("zh-CN") => LocaleChoice::ChineseSimplified,
            Some("fr") => LocaleChoice::French,
            Some("pt") => LocaleChoice::Portuguese,
            Some("es") => LocaleChoice::Spanish,
            Some("ja") => LocaleChoice::Japanese,
            Some("ko") => LocaleChoice::Korean,
            Some("ar") => LocaleChoice::Arabic,
            Some("hi") => LocaleChoice::Hindi,
            Some("vi") => LocaleChoice::Vietnamese,
            Some("id") => LocaleChoice::Indonesian,
            _ => LocaleChoice::System,
        }
    }

    /// The tag written to `settings.locale`; `None` is "follow the system".
    pub fn tag(self) -> Option<&'static str> {
        match self {
            LocaleChoice::System => None,
            LocaleChoice::English => Some("en"),
            LocaleChoice::ChineseSimplified => Some("zh-CN"),
            LocaleChoice::French => Some("fr"),
            LocaleChoice::Portuguese => Some("pt"),
            LocaleChoice::Spanish => Some("es"),
            LocaleChoice::Japanese => Some("ja"),
            LocaleChoice::Korean => Some("ko"),
            LocaleChoice::Arabic => Some("ar"),
            LocaleChoice::Hindi => Some("hi"),
            LocaleChoice::Vietnamese => Some("vi"),
            LocaleChoice::Indonesian => Some("id"),
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            LocaleChoice::System => "settings.appearance.language_system",
            LocaleChoice::English => "settings.appearance.language_en",
            LocaleChoice::ChineseSimplified => "settings.appearance.language_zh",
            LocaleChoice::French => "settings.appearance.language_fr",
            LocaleChoice::Portuguese => "settings.appearance.language_pt",
            LocaleChoice::Spanish => "settings.appearance.language_es",
            LocaleChoice::Japanese => "settings.appearance.language_ja",
            LocaleChoice::Korean => "settings.appearance.language_ko",
            LocaleChoice::Arabic => "settings.appearance.language_ar",
            LocaleChoice::Hindi => "settings.appearance.language_hi",
            LocaleChoice::Vietnamese => "settings.appearance.language_vi",
            LocaleChoice::Indonesian => "settings.appearance.language_id",
        }
    }

    /// A stable id for headless UI tests; not shown to users.
    pub fn test_id(self) -> &'static str {
        match self {
            LocaleChoice::System => "language-system",
            LocaleChoice::English => "language-en",
            LocaleChoice::ChineseSimplified => "language-zh",
            LocaleChoice::French => "language-fr",
            LocaleChoice::Portuguese => "language-pt",
            LocaleChoice::Spanish => "language-es",
            LocaleChoice::Japanese => "language-ja",
            LocaleChoice::Korean => "language-ko",
            LocaleChoice::Arabic => "language-ar",
            LocaleChoice::Hindi => "language-hi",
            LocaleChoice::Vietnamese => "language-vi",
            LocaleChoice::Indonesian => "language-id",
        }
    }
}

/// The three theme modes, in the order the page shows them.
const THEMES: [ThemeMode; 3] = [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark];

fn theme_label_key(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::System => "settings.appearance.theme_system",
        ThemeMode::Light => "settings.appearance.theme_light",
        ThemeMode::Dark => "settings.appearance.theme_dark",
    }
}

fn theme_test_id(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::System => "theme-system",
        ThemeMode::Light => "theme-light",
        ThemeMode::Dark => "theme-dark",
    }
}

/// The `nsh_core` appearance a mode asks for (spec §11).
pub fn appearance_for(mode: ThemeMode) -> Appearance {
    match mode {
        ThemeMode::System => Appearance::System,
        ThemeMode::Light => Appearance::Light,
        ThemeMode::Dark => Appearance::Dark,
    }
}

// --- What the page says after an action -------------------------------------

/// An inline sentence shown under the section the user acted in. Errors are
/// sentences, not stacks (plan Task 17 Step 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Freed(u64),
    ClearFailed,
    OpenFailed,
    LicenseMissing,
    UpdateFailed,
}

impl Status {
    fn is_error(self) -> bool {
        !matches!(self, Status::Freed(_))
    }

    /// The user-facing sentence. Called while drawing, so a language switch
    /// re-renders it (spec §11).
    fn text(&self) -> String {
        match *self {
            Status::Freed(bytes) => {
                t!("settings.storage.done", size = format_bytes(bytes)).to_string()
            }
            Status::ClearFailed => t!("settings.storage.failed").to_string(),
            Status::OpenFailed => t!("settings.downloads.open_failed").to_string(),
            Status::LicenseMissing => t!("settings.about.licenses_missing").to_string(),
            Status::UpdateFailed => t!("settings.about.download_failed").to_string(),
        }
    }
}

/// What the About page says about the app's own update (spec §10).
///
/// Each variant names what actually happened, so the page never claims an
/// update a found manifest entry has not proved: the cheap probe's
/// `Published` becomes [`UpdateStatus::Checking`], and only the presenter
/// installed by [`crate::updater::start`] produces [`UpdateStatus::Available`].
#[derive(Debug, Clone, PartialEq)]
pub enum UpdateStatus {
    Checking,
    UpToDate,
    NotPublished,
    /// A signed check found a newer release.
    Available {
        version: String,
        can_install: bool,
    },
    /// The update's archive is downloading, 0.0–1.0.
    Downloading(f32),
    /// The archive is downloaded and verified; restarting installs it.
    Ready {
        version: String,
    },
}

impl UpdateStatus {
    /// What a cheap probe may say: `Published` only proves the manifest
    /// lists this machine, so it stays [`Checking`](Self::Checking) until the
    /// signed runtime check answers; an unreadable probe is the owner's
    /// "up to date" fallback. Never an update claim.
    pub fn from_platform(status: PlatformStatus) -> Self {
        match status {
            PlatformStatus::Published => Self::Checking,
            PlatformStatus::NotPublished => Self::NotPublished,
            PlatformStatus::Unknown => Self::UpToDate,
        }
    }

    fn message_key(&self) -> &'static str {
        match self {
            Self::Checking => "settings.about.checking",
            Self::UpToDate => "settings.about.up_to_date",
            Self::NotPublished => "settings.about.update_not_published",
            Self::Available { .. } => "settings.about.available",
            Self::Downloading(_) => "settings.about.downloading",
            Self::Ready { .. } => "settings.about.ready",
        }
    }

    fn text(&self) -> String {
        let key = self.message_key();
        match self {
            Self::Available { version, .. } => t!(key, version = version.clone()).to_string(),
            Self::Downloading(fraction) => t!(
                key,
                percent = (fraction.clamp(0.0, 1.0) * 100.0).round() as i32
            )
            .to_string(),
            Self::Ready { version } => t!(key, version = version.clone()).to_string(),
            Self::Checking | Self::UpToDate | Self::NotPublished => t!(key).to_string(),
        }
    }

    /// Whether the page can start the download.
    fn offers_download(&self) -> bool {
        matches!(
            self,
            Self::Available {
                can_install: true,
                ..
            }
        )
    }

    /// Whether the page sends the user to the release page instead.
    fn offers_release(&self) -> bool {
        matches!(
            self,
            Self::Available {
                can_install: false,
                ..
            }
        )
    }

    fn offers_install(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }
}

/// The About page's status on mount, from the checks a previous run saved.
///
/// Only a found update is worth seeding: "up to date" from a day-old check
/// would claim more than this run knows. A downloaded update becomes
/// [`UpdateStatus::Ready`] so a relaunch still offers the restart; a copy
/// that cannot install itself becomes `Available` with the release path.
pub(crate) fn initial_update_status(state: &UpdateState) -> Option<UpdateStatus> {
    let available = state.available.as_ref()?;
    Some(if !available.can_install {
        UpdateStatus::Available {
            version: available.version.clone(),
            can_install: false,
        }
    } else if available.downloaded {
        UpdateStatus::Ready {
            version: available.version.clone(),
        }
    } else {
        UpdateStatus::Available {
            version: available.version.clone(),
            can_install: true,
        }
    })
}

// --- Sizes ------------------------------------------------------------------

/// How much one scan found, and how much of it a clean-up may remove.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StorageScan {
    /// Everything under `cache/`.
    pub cache_bytes: u64,
    /// Everything under `logs/`, including what the age/size rule keeps.
    pub log_bytes: u64,
    /// Leftover `*.part` files (a task's own in-flight file excluded).
    pub part_bytes: u64,
    /// What a clean-up would remove: all of `cache/`, the old/oversized logs
    /// and the leftover parts.
    pub reclaimable: u64,
    /// What the storage section shows as "currently using".
    pub occupancy: u64,
}

/// Logs kept at most this long (spec §12.3: older than 7 days).
pub const LOG_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Logs kept at most this large in total (spec §12.3: over 5 MB).
pub const LOG_TOTAL_MAX: u64 = 5 * 1024 * 1024;

const CACHE_DIR: &str = "cache";
const LOGS_DIR: &str = "logs";

/// A human size with the unit the number needs; the unit is a symbol, the
/// sentence around it is translated.
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let value = bytes as f64;
    let (number, unit) = if bytes < 1024 {
        return format!("{bytes} B");
    } else if value < MB {
        (value / KB, "KB")
    } else if value < GB {
        (value / MB, "MB")
    } else {
        (value / GB, "GB")
    };
    if number >= 100.0 {
        format!("{number:.0} {unit}")
    } else {
        format!("{number:.1} {unit}")
    }
}

/// A size the page could not compute shows a dash, never a misleading `0`
/// (plan Task 17 Step 3).
pub fn format_optional_bytes(bytes: Option<u64>) -> String {
    bytes.map(format_bytes).unwrap_or_else(|| "—".to_string())
}

// --- The download directory -------------------------------------------------

/// The system's Downloads folder under the app's own name — the rule
/// `~/Downloads/{AppName}/`, and `%USERPROFILE%\Downloads\{AppName}\` on
/// Windows. Parameters instead of the environment so the rule is testable.
pub fn download_dir_with(xdg: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    let base = match xdg.filter(|path| path.is_absolute()) {
        Some(path) => path,
        None => home.filter(|path| path.is_absolute())?.join("Downloads"),
    };
    Some(base.join(crate::cfg::APP_NAME))
}

/// The default download directory: `$XDG_DOWNLOAD_DIR` when it is an absolute
/// path, else the home directory's `Downloads` — `$HOME/Downloads` on macOS
/// and Linux, `%USERPROFILE%\Downloads` on Windows (spec §6.2).
pub fn default_download_dir() -> Option<PathBuf> {
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    download_dir_with(
        std::env::var_os("XDG_DOWNLOAD_DIR").map(PathBuf::from),
        std::env::var_os(home).map(PathBuf::from),
    )
}

/// Where downloads go, always: the app's own folder under the system's
/// Downloads — `~/Downloads/{AppName}/` (spec §6.2). The free edition fixes
/// the folder there — the user chooses what to download, never where it
/// lands — so nothing is read from `settings.json` and there is nothing to
/// validate.
pub fn download_dir() -> Option<PathBuf> {
    default_download_dir()
}

// --- Storage: scanning and cleaning ------------------------------------------

#[derive(Debug, Clone)]
struct FileEntry {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
}

fn files_under(dir: &Path) -> io::Result<Vec<FileEntry>> {
    let mut files = Vec::new();
    collect_files(dir, &mut files)?;
    Ok(files)
}

fn collect_files(dir: &Path, out: &mut Vec<FileEntry>) -> io::Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect_files(&entry.path(), out)?;
        } else if kind.is_file() {
            let meta = entry.metadata()?;
            out.push(FileEntry {
                path: entry.path(),
                size: meta.len(),
                modified: meta.modified().unwrap_or(UNIX_EPOCH),
            });
        }
    }
    Ok(())
}

/// Which log files the age and total-size rules take; the rest stay.
fn prunable_logs(now: SystemTime, entries: &[FileEntry]) -> Vec<PathBuf> {
    let cutoff = now.checked_sub(LOG_MAX_AGE).unwrap_or(UNIX_EPOCH);
    let (old, mut recent): (Vec<_>, Vec<_>) =
        entries.iter().partition(|entry| entry.modified < cutoff);
    let mut victims: Vec<PathBuf> = old.into_iter().map(|entry| entry.path.clone()).collect();
    let mut total: u64 = recent.iter().map(|entry| entry.size).sum();
    if total > LOG_TOTAL_MAX {
        recent.sort_by_key(|entry| entry.modified);
        for entry in recent {
            if total <= LOG_TOTAL_MAX {
                break;
            }
            total -= entry.size;
            victims.push(entry.path.clone());
        }
    }
    victims
}

/// The lower-case stem a `.part` name occupies: `<stem>.<ext>.part` and
/// `<stem>.part` both give `<stem>`, which is also what a task's
/// `save_path.file_stem()` gives. The queue's `finish::occupied_stems` is the
/// same shape (spec §7.5).
fn part_stem(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    let base = lower.strip_suffix(".part")?;
    Path::new(base)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(str::to_string)
}

/// Whether the task still has work of its own: queued, running or paused.
///
/// The one place this is decided. Paused rows keep their `.part` for
/// `--continue`, so they count for both rules that ask it: a clean-up must not
/// remove the file a paused task owns (spec §7.5), and a restart must not
/// interrupt the queue the user is waiting on (spec §10).
fn unfinished(task: &TaskView) -> bool {
    matches!(
        task.state,
        TaskState::Pending | TaskState::Downloading | TaskState::Paused
    )
}

/// The stems of tasks that still own their `.part` file (spec §7.5).
pub fn active_part_stems(downloads: &[TaskView]) -> Vec<String> {
    downloads
        .iter()
        .filter(|task| unfinished(task))
        .filter_map(|task| {
            task.save_path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .map(|stem| stem.to_ascii_lowercase())
        })
        .collect()
}

/// Leftover `*.part` files in the download directory itself, excluding the
/// stems live tasks own.
fn leftover_parts(
    download_dir: Option<&Path>,
    active_stems: &[String],
) -> io::Result<Vec<FileEntry>> {
    let Some(dir) = download_dir else {
        return Ok(Vec::new());
    };
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let active: HashSet<&str> = active_stems.iter().map(String::as_str).collect();
    let mut parts = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(stem) = part_stem(&name.to_string_lossy()) else {
            continue;
        };
        if active.contains(stem.as_str()) {
            continue;
        }
        let meta = entry.metadata()?;
        parts.push(FileEntry {
            path: entry.path(),
            size: meta.len(),
            modified: meta.modified().unwrap_or(UNIX_EPOCH),
        });
    }
    Ok(parts)
}

/// What `free_space` would find now. A directory that cannot be read is an
/// error, which the page shows as `—` rather than a wrong number.
pub fn scan_storage(
    data_dir: &Path,
    download_dir: Option<&Path>,
    active_stems: &[String],
) -> io::Result<StorageScan> {
    let cache = files_under(&data_dir.join(CACHE_DIR))?;
    let logs = files_under(&data_dir.join(LOGS_DIR))?;
    let parts = leftover_parts(download_dir, active_stems)?;

    let cache_bytes: u64 = cache.iter().map(|entry| entry.size).sum();
    let log_bytes: u64 = logs.iter().map(|entry| entry.size).sum();
    let part_bytes: u64 = parts.iter().map(|entry| entry.size).sum();
    let victims: HashSet<PathBuf> = prunable_logs(SystemTime::now(), &logs)
        .into_iter()
        .collect();
    let log_reclaim: u64 = logs
        .iter()
        .filter(|entry| victims.contains(&entry.path))
        .map(|entry| entry.size)
        .sum();

    Ok(StorageScan {
        cache_bytes,
        log_bytes,
        part_bytes,
        reclaimable: cache_bytes + log_reclaim + part_bytes,
        occupancy: cache_bytes + log_bytes + part_bytes,
    })
}

/// Free space, and only space: all of `cache/`, the old or oversized logs, and
/// leftover `*.part` files. `cookies.txt`, the app's JSON files, the web
/// view's data and the components are not touched (spec §12.3). Returns the
/// bytes actually removed.
pub fn free_space(
    data_dir: &Path,
    download_dir: Option<&Path>,
    active_stems: &[String],
) -> io::Result<u64> {
    let mut freed = 0u64;

    let cache = data_dir.join(CACHE_DIR);
    if cache.exists() {
        freed += files_under(&cache)?
            .iter()
            .map(|entry| entry.size)
            .sum::<u64>();
        fs::remove_dir_all(&cache)?;
    }

    let logs = files_under(&data_dir.join(LOGS_DIR))?;
    let victims: HashSet<PathBuf> = prunable_logs(SystemTime::now(), &logs)
        .into_iter()
        .collect();
    for entry in logs {
        if !victims.contains(&entry.path) {
            continue;
        }
        match fs::remove_file(&entry.path) {
            Ok(()) => freed += entry.size,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }

    for entry in leftover_parts(download_dir, active_stems)? {
        match fs::remove_file(&entry.path) {
            Ok(()) => freed += entry.size,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }

    Ok(freed)
}

// --- About: version and licenses --------------------------------------------

/// The package files the "licenses" action shows, in order.
pub const LICENSE_FILES: [&str; 3] = ["LICENSE", "NOTICE", "THIRD_PARTY_LICENSES.md"];

/// Where a packaged copy of `LICENSE_FILES` may sit: beside the executable,
/// the macOS bundle's `Resources`, and the working directory a development run
/// uses.
pub fn license_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(exe) = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
    {
        roots.push(exe.join("..").join("Resources"));
        roots.push(exe);
    }
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd);
    }
    let mut seen = HashSet::new();
    roots.retain(|root| seen.insert(root.clone()));
    roots
}

pub fn find_license_files(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    for root in roots {
        for name in LICENSE_FILES {
            let path = root.join(name);
            if path.is_file() && seen.insert(path.clone()) {
                found.push(path);
            }
        }
    }
    found
}

/// Every readable license file, joined. `None` when none could be read, which
/// makes the page fall back to opening the app's folder.
pub fn read_licenses(roots: &[PathBuf]) -> Option<String> {
    let files = find_license_files(roots);
    let mut text = String::new();
    for file in files {
        let Ok(part) = fs::read_to_string(&file) else {
            continue;
        };
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&part);
    }
    (!text.is_empty()).then_some(text)
}

/// The version line's number: what the app reports, else the crate's.
pub fn version_from(info: Option<&AppInfo>) -> String {
    info.and_then(|info| info.version.clone())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

// --- The state ---------------------------------------------------------------

/// The page's shared state. Make one in the owner that lives exactly as long
/// as the page: [`SettingsState::new`] registers the cleanup that flushes its
/// pending write when that owner is disposed.
#[derive(Clone)]
pub struct SettingsState {
    /// The same signal the shell reads: a switch here reaches `promo::decide`,
    /// `decide_manual` and `nudge` without a second copy (spec §8.1.6).
    pub settings: Signal<Settings>,
    pub tab: Signal<SettingsTab>,
    pub status: Signal<Option<Status>>,
    pub licenses: Signal<Option<String>>,
    pub storage: Signal<Option<StorageScan>>,
    /// Whether the page is the surface the user sees. The App owns the same
    /// signal, so its gear opens this and the page's ✕ closes it.
    pub visible: Signal<bool>,
    /// The About section's update check; `None` until the user asks.
    pub update_status: Signal<Option<UpdateStatus>>,
    /// What the components section shows, and one slot per component for the
    /// in-flight download (spec §9.2). [`crate::components::update`] writes
    /// them from the app's own callbacks; nothing here starts a request.
    pub component_state: Signal<update::State>,
    pub component_rows: Signal<Vec<update::Row>>,
    pub component_progress: Signal<Vec<Option<f32>>>,
    pub component_busy: Signal<Vec<bool>>,
    pub component_install: Signal<Vec<Option<update::Installed>>>,
    downloads: ReadSignal<Vec<TaskView>>,
    saver: Saver,
}

/// One settings write waiting for its debounce window. `pump` is what the
/// timer calls; `leave` is what closing the page calls, and it writes whatever
/// the debounce has not reached yet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct PendingSave {
    dirty: bool,
    due_ms: u64,
}

impl PendingSave {
    fn changed(self, now_ms: u64) -> Self {
        Self {
            dirty: true,
            due_ms: now_ms.saturating_add(SAVE_DEBOUNCE_MS),
        }
    }

    fn pump(self, now_ms: u64) -> (Self, bool) {
        if self.dirty && now_ms >= self.due_ms {
            (Self::default(), true)
        } else {
            (self, false)
        }
    }

    fn leave(self) -> (Self, bool) {
        (Self::default(), self.dirty)
    }
}

/// The write half, kept separate so an async file-dialog answer can save
/// without holding (and cycling) the dialog handle.
#[derive(Clone)]
struct Saver {
    settings: Signal<Settings>,
    dir: Rc<PathBuf>,
    pending_save: Rc<Cell<PendingSave>>,
    timer: Rc<RefCell<Option<Spawned<()>>>>,
}

/// One control change may write this soon; the queue's coalescing window
/// (spec §7.5).
pub const SAVE_DEBOUNCE_MS: u64 = 250;

impl Saver {
    fn update(&self, change: impl FnOnce(&mut Settings)) {
        let mut next = self.settings.get();
        change(&mut next);
        if self.settings.with(|current| *current == next) {
            return;
        }
        self.settings.set(next);
        self.schedule();
    }

    fn schedule(&self) {
        self.pending_save
            .set(self.pending_save.get().changed(now_ms()));
        self.cancel_timer();
        let saver = self.clone();
        let handle = set_timeout(Duration::from_millis(SAVE_DEBOUNCE_MS), move || {
            saver.on_timer();
        });
        *self.timer.borrow_mut() = Some(handle);
    }

    fn on_timer(&self) {
        let (next, due) = self.pending_save.get().pump(now_ms());
        self.pending_save.set(next);
        if due {
            self.write_snapshot();
        } else if self.pending_save.get().dirty {
            // The wall clock stepped backwards under the debounce window. The
            // write is still owed, so try again shortly rather than lose it.
            let saver = self.clone();
            set_timeout(Duration::from_millis(50), move || saver.on_timer());
        }
    }

    fn write_snapshot(&self) {
        let snapshot = self.settings.get();
        if let Err(error) = crate::settings::save(&self.dir, &snapshot) {
            log::warn!("settings not saved: {error}");
            self.pending_save.set(PendingSave {
                dirty: true,
                due_ms: 0,
            });
        }
    }

    fn cancel_timer(&self) {
        if let Some(timer) = self.timer.borrow_mut().take() {
            timer.cancel();
        }
    }

    fn flush(&self) {
        self.cancel_timer();
        let (next, owed) = self.pending_save.get().leave();
        self.pending_save.set(next);
        if owed {
            self.write_snapshot();
        }
    }
}

fn now_ms() -> u64 {
    nsh_core::time::unix_ms() as u64
}

impl SettingsState {
    /// State for one page. `downloads` lets a clean-up tell a live `.part` from
    /// a leftover one; `data_dir` is the value of `nsh_core::data_dir()`;
    /// `visible` is the App's own open/close signal, shared so the page's ✕
    /// and the App's gear drive the same state.
    ///
    /// Registers the flush-on-dispose and flush-on-hide hooks. The saved
    /// theme and language are applied by the App before its first frame
    /// (`crate::ui::first_run::apply_startup`); this page only changes them
    /// from then on.
    pub fn new(
        settings: Signal<Settings>,
        downloads: ReadSignal<Vec<TaskView>>,
        data_dir: impl Into<PathBuf>,
        visible: Signal<bool>,
    ) -> Self {
        let dir = data_dir.into();
        // The last checks survive a restart; the rows are what they say about
        // the copies actually installed in `bin/` right now.
        let checks = update::load(&dir);
        let component_rows = signal(update::rows(&checks, &dir));
        let update_status = signal(initial_update_status(&crate::updater::load_state(&dir)));
        let slots = Comp::all().len();
        let saver = Saver {
            settings,
            dir: Rc::new(dir),
            pending_save: Rc::new(Cell::new(PendingSave::default())),
            timer: Rc::new(RefCell::new(None)),
        };
        let state = Self {
            settings: saver.settings,
            tab: signal(SettingsTab::default()),
            status: signal(None),
            licenses: signal(None),
            storage: signal(None),
            visible,
            update_status,
            component_state: signal(checks),
            component_rows,
            component_progress: signal(vec![None; slots]),
            component_busy: signal(vec![false; slots]),
            component_install: signal(vec![None; slots]),
            downloads,
            saver,
        };
        state.watch_owner();
        state
    }

    /// Open the page from the App's gear.
    pub fn open(&self) {
        self.visible.set(true);
    }

    /// Close the page: flush first, then hide, so the last control change is
    /// on disk before the shell is visible again.
    pub fn close(&self) {
        self.flush();
        self.visible.set(false);
    }

    /// Record what an explicit update check learned.
    pub fn set_update_status(&self, status: UpdateStatus) {
        self.update_status.set(Some(status));
    }

    /// Remember this build's first-run notice as agreed (spec §14.1): the
    /// card stays away until [`crate::ui::first_run::NOTICE_VERSION`]
    /// changes.
    pub fn agree_notice(&self) {
        self.update(|settings| {
            settings.agreed_notice = crate::ui::first_run::NOTICE_VERSION.to_string()
        });
    }

    /// Remember that the light update notice for `version` was dismissed
    /// (spec §10): that release's notice never returns.
    pub fn dismiss_update(&self, version: &str) {
        self.update(|settings| settings.dismissed_update = version.to_string());
    }

    /// Write any pending change now. Disposal, going to the background and the
    /// visibility effect below already call it; this is public for a host that
    /// swaps pages within one owner.
    pub fn flush(&self) {
        self.saver.flush();
    }

    fn watch_owner(&self) {
        let saver = self.saver.clone();
        cleanup(move || saver.flush());

        let saver = self.saver.clone();
        effect(move || {
            if lifecycle() != Lifecycle::Active {
                saver.flush();
            }
        });

        // Leaving the page is not a control change: the debounce timer may
        // still be counting, so hiding flushes the owed write now.
        let visible = self.visible;
        let saver = self.saver.clone();
        effect(move || {
            if !visible.get() {
                saver.flush();
            }
        });
    }

    fn update(&self, change: impl FnOnce(&mut Settings)) {
        self.saver.update(change);
    }

    /// Show `tab`; entering storage scans again and entering components
    /// re-reads what `bin/` holds, so neither number is a stale one.
    pub fn show_tab(&self, tab: SettingsTab) {
        self.tab.set(tab);
        if tab != SettingsTab::About {
            self.licenses.set(None);
        }
        if tab == SettingsTab::Storage {
            self.refresh_storage();
        }
        if tab == SettingsTab::Components {
            self.refresh_components();
        }
    }

    /// Rebuild the component rows from the persisted checks and the installed
    /// copies: the startup lay-out, the panel's「更新」or a finished download can all
    /// have changed 当前版本 since the page was opened.
    fn refresh_components(&self) {
        let checks = self.component_state.get();
        self.component_rows
            .set(update::rows(&checks, &self.saver.dir));
    }

    /// The signals [`crate::components::update`] writes. The app hands itself
    /// this in [`App`](crate::App)'s owner, so a check or a download outlives
    /// the page that started it.
    pub fn component_ui(&self, owner: Owner) -> update::Ui {
        update::Ui {
            owner,
            state: self.component_state,
            rows: self.component_rows,
            progress: self.component_progress,
            busy: self.component_busy,
            note: self.component_install,
        }
    }

    /// Theme takes effect on the next frame (spec §11: no restart).
    pub fn set_theme(&self, mode: ThemeMode) {
        set_color_scheme(appearance_for(mode));
        self.update(|settings| settings.theme = mode);
    }

    /// Language takes effect on the next frame (spec §11: no restart).
    pub fn set_locale_choice(&self, choice: LocaleChoice) {
        set_locale(choice.tag().and_then(Locale::parse));
        self.update(|settings| settings.locale = choice.tag().map(str::to_string));
    }

    /// Auto detection, or only after「媒体资源」is pressed (spec §5.2).
    pub fn set_auto_sniff(&self, on: bool) {
        self.update(|settings| settings.auto_sniff = on);
    }

    /// The address bar's engine takes effect on the next Enter, not on the
    /// next restart: `ui::shell` reads `settings.search_engine` inside the
    /// closure that handles a submit, so it sees this change immediately.
    pub fn set_search_engine(&self, engine: SearchEngine) {
        self.update(|settings| settings.search_engine = engine);
    }

    /// Open the download folder in the system's file manager, creating it on
    /// a first run so there is something to show.
    pub fn open_download_dir(&self) {
        let Some(dir) = download_dir() else {
            self.status.set(Some(Status::OpenFailed));
            return;
        };
        if fs::create_dir_all(&dir).is_err() {
            self.status.set(Some(Status::OpenFailed));
            return;
        }
        drop(open_path(dir));
    }

    fn refresh_storage(&self) {
        let active = active_part_stems(&self.downloads.get());
        let download = download_dir();
        let scan = scan_storage(&self.saver.dir, download.as_deref(), &active).ok();
        self.storage.set(scan);
    }

    /// Free space, never site data (spec §12.3).
    pub fn clear_storage(&self) {
        let active = active_part_stems(&self.downloads.get());
        let download = download_dir();
        match free_space(&self.saver.dir, download.as_deref(), &active) {
            Ok(freed) => {
                self.status.set(Some(Status::Freed(freed)));
                self.refresh_storage();
            }
            Err(error) => {
                log::warn!("free-space failed: {error}");
                self.status.set(Some(Status::ClearFailed));
                self.refresh_storage();
            }
        }
    }

    /// Show the license texts in place, or open the app's folder when they
    /// cannot be read (plan Task 17's hand-off).
    pub fn open_licenses(&self) {
        let roots = license_roots();
        match read_licenses(&roots) {
            Some(text) => {
                self.licenses.set(Some(text));
                self.status.set(None);
            }
            None => {
                self.status.set(Some(Status::LicenseMissing));
                if let Some(dir) = roots.into_iter().find(|root| root.is_dir()) {
                    drop(open_path(dir));
                }
            }
        }
    }

    pub fn close_licenses(&self) {
        self.licenses.set(None);
    }
}

/// What the page can ask of the app. The app wires these to the updater and to
/// the component update module; this module imports neither, so a page build
/// never depends on their internals.
#[derive(Clone)]
pub struct SettingsEvents {
    pub on_check_updates: Rc<dyn Fn()>,
    /// Download the update the last signed check found.
    pub on_download_update: Rc<dyn Fn()>,
    /// Install the downloaded update and restart into it.
    pub on_restart_update: Rc<dyn Fn()>,
    /// Install the downloaded update as the app quits; the action offered
    /// while a download queue is still running (spec §10).
    pub on_install_on_quit: Rc<dyn Fn()>,
    /// Open the release page: the path for a copy that cannot replace itself
    /// (spec §13.3).
    pub on_open_release: Rc<dyn Fn()>,
    /// 「检查更新」 on one component's row (spec §9.2).
    pub on_check_component: Rc<dyn Fn(Comp)>,
    /// 「下载更新」 on one component's row: the only way a component download ever
    /// starts, which is the product rule, not an optimization.
    pub on_download_component: Rc<dyn Fn(Comp)>,
    /// The yt-dlp channel choice: nightly or stable.
    pub on_component_channel: Rc<dyn Fn(update::Channel)>,
}

impl Default for SettingsEvents {
    fn default() -> Self {
        Self {
            on_check_updates: Rc::new(|| {}),
            on_download_update: Rc::new(|| {}),
            on_restart_update: Rc::new(|| {}),
            on_install_on_quit: Rc::new(|| {}),
            on_open_release: Rc::new(|| {}),
            on_check_component: Rc::new(|_| {}),
            on_download_component: Rc::new(|_| {}),
            on_component_channel: Rc::new(|_| {}),
        }
    }
}

/// The mode the toolbar switch moves to (spec §11). Light and dark trade
/// places, and "follow the system" is pinned to dark: pressing the switch means
/// the user wants a mode of the app's own, not the system's. The engine has no
/// read of the system's scheme, so nothing here could resolve `System` anyway.
pub fn next_theme(mode: ThemeMode) -> ThemeMode {
    match mode {
        ThemeMode::Dark => ThemeMode::Light,
        ThemeMode::Light | ThemeMode::System => ThemeMode::Dark,
    }
}

/// The toolbar's light/dark switch, left of the gear (spec §11). Its glyph is
/// the mode the press brings, so it never has to know what the screen looks
/// like right now.
fn theme_toggle(state: &SettingsState) -> AnyElement {
    let state = state.clone();
    let settings = state.settings;
    view()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(move || theme().radius)
        .bg(move || theme().muted)
        .window_drag(false)
        .label(move || {
            let key = match settings.with(|settings| settings.theme) {
                ThemeMode::Dark => "shell.theme.to_light",
                ThemeMode::Light | ThemeMode::System => "shell.theme.to_dark",
            };
            t!(key).to_string()
        })
        .test_id("theme-toggle")
        .on_press(move || {
            let next = next_theme(settings.with(|settings| settings.theme));
            state.set_theme(next);
        })
        .child(
            text(move || match settings.with(|settings| settings.theme) {
                ThemeMode::Dark => "☀",
                ThemeMode::Light | ThemeMode::System => "🌙",
            })
            .text_size(px(14.0))
            .text_color(move || theme().foreground),
        )
        .into_element()
}

/// The gear that opens the settings page, with the scheduled check's dot.
fn gear_button(state: &SettingsState) -> AnyElement {
    let state = state.clone();
    let rows = state.component_rows;
    view()
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .px(px(6.0))
        .py(px(2.0))
        .rounded(move || theme().radius)
        .bg(move || theme().muted)
        .window_drag(false)
        .label(move || t!("settings.title").to_string())
        .test_id("settings-gear")
        .on_press(move || state.open())
        .child(
            text("⚙")
                .text_size(px(14.0))
                .text_color(move || theme().foreground),
        )
        // The background sweep's only visible output outside the settings page
        // (spec §9.2's 角标): a dot, never a dialog, and it lights only when 组件
        // has a release that can actually be downloaded (`update_available`).
        .child(
            view()
                .w(px(4.0))
                .h(px(4.0))
                .rounded_full()
                .bg(AdaptiveColor::rgb(0xd13438, 0xff6b6b))
                .opacity(move || {
                    if update::update_available(&rows.get()) {
                        1.0_f32
                    } else {
                        0.0_f32
                    }
                }),
        )
        .into_element()
}

/// What the system group occupies at the tab strip's right end: two glyph
/// buttons (each 6+14+6) plus their gap and the gear's dot. `shell`'s tab strip
/// pads its right side by this much, because its own trailing「+」is the row's
/// last child and the group is mounted absolutely over exactly that spot.
pub const SYSTEM_GROUP_WIDTH: f32 = 76.0;

/// The App's toolbar system group: the theme switch, then the gear. It lives in
/// the tab strip's right side, which is where spec §5.1 puts the system group,
/// and keeps clear of the window controls by the width the platform reserves
/// for them.
pub fn settings_gear(state: &SettingsState) -> AnyElement {
    let toggle = theme_toggle(state);
    let gear = gear_button(state);
    view()
        .absolute()
        .top(px(8.0))
        .right(move || title_bar().right + px(8.0))
        .z_index(20)
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .window_drag(false)
        .child(toggle)
        .child(gear)
        .into_element()
}

/// The page above the shell. The shell stays mounted behind it, so opening
/// settings never unloads a tab's web view or stops the queue.
pub fn settings_overlay(state: &SettingsState, events: &SettingsEvents) -> AnyElement {
    view()
        .absolute()
        .inset(px(0.0))
        .z_index(30)
        .bg(move || theme().background)
        .child(settings_page(state, events))
        .into_element()
}

// --- The view ----------------------------------------------------------------

/// The whole page: the section column and the scrolling section body.
pub fn settings_page(state: &SettingsState, events: &SettingsEvents) -> AnyElement {
    let state = state.clone();
    let nav_state = state.clone();
    let mut nav = view().flex_col().gap(px(4.0)).p(px(8.0));
    for tab in SettingsTab::ALL {
        let state = nav_state.clone();
        let selected = state.tab;
        nav = nav.child(
            view()
                .px(px(8.0))
                .py(px(6.0))
                .rounded(move || theme().radius)
                .test_id(tab.test_id())
                .bg(move || {
                    if selected.with(|current| *current == tab) {
                        theme().muted
                    } else {
                        theme().background
                    }
                })
                .on_press(move || state.show_tab(tab))
                .child(
                    text(move || t!(tab.label_key()).to_string())
                        .text_size(px(12.0))
                        .text_color(move || {
                            if selected.with(|current| *current == tab) {
                                theme().foreground
                            } else {
                                theme().muted_foreground
                            }
                        }),
                ),
        );
    }

    let content = scroll().flex_1().min_h(px(0.0)).child(
        view()
            .flex_col()
            .gap(px(16.0))
            .p(px(20.0))
            .child(section_for(&state, events))
            .child(status_line(&state)),
    );

    view()
        .flex_col()
        .size_full()
        .bg(move || theme().background)
        .text_color(move || theme().foreground)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .px(px(16.0))
                .py(px(12.0))
                .child(
                    text(move || t!("settings.title").to_string())
                        .flex_1()
                        .text_size(px(16.0))
                        .text_color(move || theme().foreground),
                )
                .child(
                    text("✕")
                        .px(px(6.0))
                        .text_size(px(14.0))
                        .text_color(move || theme().muted_foreground)
                        .label(move || t!("settings.close").to_string())
                        .test_id("settings-close")
                        .on_press(move || state.close()),
                ),
        )
        .child(
            view()
                .flex_1()
                .flex_row()
                .overflow_hidden()
                .child(
                    view()
                        .w(px(160.0))
                        .h_full()
                        .bg(move || theme().muted)
                        .child(nav),
                )
                .child(content),
        )
        .into_element()
}

fn section_for(state: &SettingsState, events: &SettingsEvents) -> AnyElement {
    let s1 = state.clone();
    let s2 = state.clone();
    let s3 = state.clone();
    let s4 = state.clone();
    let s5 = state.clone();
    let s6 = state.clone();
    let e4 = events.clone();
    let e6 = events.clone();
    view()
        .flex_col()
        .child(when(
            move || s1.tab.with(|tab| *tab == SettingsTab::Appearance),
            move || appearance_section(&s1),
        ))
        .child(when(
            move || s2.tab.with(|tab| *tab == SettingsTab::Downloads),
            move || downloads_section(&s2),
        ))
        .child(when(
            move || s3.tab.with(|tab| *tab == SettingsTab::Detection),
            move || detection_section(&s3),
        ))
        .child(when(
            move || s4.tab.with(|tab| *tab == SettingsTab::Components),
            move || components_section(&s4, &e4),
        ))
        .child(when(
            move || s5.tab.with(|tab| *tab == SettingsTab::Storage),
            move || storage_section(&s5),
        ))
        .child(when(
            move || s6.tab.with(|tab| *tab == SettingsTab::About),
            move || about_section(&s6, &e6),
        ))
        .into_element()
}

fn appearance_section(state: &SettingsState) -> AnyElement {
    let mut theme_row = view().flex_row().gap(px(8.0));
    for mode in THEMES {
        let state = state.clone();
        let settings = state.settings;
        theme_row = theme_row.child(choice_button(
            theme_test_id(mode),
            Rc::new(move || t!(theme_label_key(mode)).to_string()),
            Rc::new(move || settings.with(|settings| settings.theme == mode)),
            Rc::new(move || state.set_theme(mode)),
        ));
    }

    let mut language_row = view().flex_row().gap(px(8.0)).flex_wrap();
    for choice in LocaleChoice::ALL {
        let state = state.clone();
        let settings = state.settings;
        language_row = language_row.child(choice_button(
            choice.test_id(),
            Rc::new(move || t!(choice.label_key()).to_string()),
            Rc::new(move || {
                let locale = settings.with(|settings| settings.locale.clone());
                LocaleChoice::from_setting(locale.as_deref()) == choice
            }),
            Rc::new(move || state.set_locale_choice(choice)),
        ));
    }

    view()
        .flex_col()
        .gap(px(12.0))
        .child(heading("settings.appearance.theme"))
        .child(theme_row)
        .child(heading("settings.appearance.language"))
        .child(language_row)
        .into_element()
}

fn downloads_section(state: &SettingsState) -> AnyElement {
    let open = {
        let state = state.clone();
        Rc::new(move || state.open_download_dir())
    };
    // Fixed for the life of the process: the free edition has no folder
    // chooser and no setting to read (spec §6.2).
    let path = download_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|| "—".to_string());

    let mut engine_row = view().flex_row().flex_wrap().gap(px(8.0));
    for engine in SearchEngine::all() {
        let state = state.clone();
        let settings = state.settings;
        engine_row = engine_row.child(choice_button(
            engine.test_id(),
            Rc::new(move || engine.as_label().to_string()),
            Rc::new(move || settings.with(|settings| settings.search_engine == engine)),
            Rc::new(move || state.set_search_engine(engine)),
        ));
    }

    view()
        .flex_col()
        .gap(px(8.0))
        .child(heading("settings.downloads.folder"))
        .child(
            text(path)
                .text_size(px(12.0))
                .number_of_lines(2)
                .text_color(move || theme().foreground),
        )
        .child(note("settings.downloads.fixed_note"))
        .child(row(action("settings.downloads.open", open)))
        .child(heading("settings.downloads.engine"))
        .child(engine_row)
        .into_element()
}

fn detection_section(state: &SettingsState) -> AnyElement {
    let settings = state.settings;
    let toggler = {
        let state = state.clone();
        Rc::new(move || {
            let on = !state.settings.with(|settings| settings.auto_sniff);
            state.set_auto_sniff(on);
        })
    };
    toggle_row(
        "settings.detection.auto",
        "settings.detection.auto_note",
        Rc::new(move || settings.with(|settings| settings.auto_sniff)),
        toggler,
    )
}

/// The component rows (spec §9.2): what is installed, what the chosen channel
/// publishes, and the two manual actions. Nothing here talks to GitHub; the
/// callbacks and the signals belong to [`crate::components::update`].
fn components_section(state: &SettingsState, events: &SettingsEvents) -> AnyElement {
    let checks = state.component_state;
    let mut channel_row = view().flex_row().gap(px(8.0));
    for channel in [update::Channel::Nightly, update::Channel::Stable] {
        let events = events.clone();
        channel_row = channel_row.child(choice_button(
            channel.test_id(),
            Rc::new(move || t!(channel.label_key()).to_string()),
            Rc::new(move || checks.with(|checks| checks.channel == channel)),
            Rc::new(move || (events.on_component_channel)(channel)),
        ));
    }

    let mut list = view().flex_col().gap(px(12.0));
    for comp in Comp::all() {
        list = list.child(component_row(state, events, comp));
    }

    view()
        .flex_col()
        .gap(px(12.0))
        .child(heading("settings.nav.components"))
        .child(note("settings.components.channel"))
        .child(channel_row)
        .child(list)
        .child(note("settings.components.note"))
        .into_element()
}

/// One component: name, `当前版本 → 最新版本`, the two buttons, and whatever the
/// last check or download has to say under them.
fn component_row(state: &SettingsState, events: &SettingsEvents, comp: Comp) -> AnyElement {
    let index = update::index_of(comp);
    let rows = state.component_rows;
    let progress = state.component_progress;
    let busy = state.component_busy;
    let notes = state.component_install;

    let idle = { Rc::new(move || !busy.with(|busy| busy[index])) as Rc<dyn Fn() -> bool> };
    let downloadable = {
        let idle = Rc::clone(&idle);
        Rc::new(move || {
            rows.with(|rows| rows.get(index).is_some_and(update::Row::downloadable)) && idle()
        }) as Rc<dyn Fn() -> bool>
    };
    let check = {
        let events = events.clone();
        Rc::new(move || (events.on_check_component)(comp))
    };
    let download = {
        let events = events.clone();
        Rc::new(move || (events.on_download_component)(comp))
    };
    let unverifiable = {
        move || {
            rows.with(|rows| {
                rows.get(index).is_some_and(|row| {
                    row.status == update::RowStatus::Update && row.sha256.is_none()
                })
            })
        }
    };
    let checked =
        { move || rows.with(|rows| rows.get(index).is_some_and(|row| row.checked_at_ms > 0)) };

    view()
        .flex_col()
        .gap(px(4.0))
        .test_id(row_test_id(comp))
        .child(
            text(move || t!(comp.ui_key()).to_string())
                .text_size(px(13.0))
                .text_color(move || theme().foreground),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    text(move || {
                        rows.with(|rows| {
                            rows.get(index)
                                .map(|row| {
                                    t!(
                                        "settings.components.versions",
                                        local = row.local.clone(),
                                        latest =
                                            row.latest.clone().unwrap_or_else(|| "—".to_string())
                                    )
                                    .to_string()
                                })
                                .unwrap_or_default()
                        })
                    })
                    .text_size(px(12.0))
                    .text_color(move || theme().muted_foreground),
                )
                .child(action_test(
                    check_test_id(comp),
                    "settings.components.check",
                    idle,
                    check,
                ))
                .child(action_test(
                    download_test_id(comp),
                    "settings.components.download",
                    downloadable,
                    download,
                )),
        )
        .child(when(
            move || rows.with(|rows| rows.get(index).is_some()),
            move || {
                text(move || {
                    rows.with(|rows| rows.get(index).map(component_status).unwrap_or_default())
                })
                .text_size(px(11.0))
                .text_color(move || theme().muted_foreground)
                .into_element()
            },
        ))
        .child(when(unverifiable, || {
            text(move || t!("settings.components.hash_missing").to_string())
                .text_size(px(11.0))
                .text_color(move || theme().destructive)
                .into_element()
        }))
        .child(when(checked, move || {
            text(move || {
                rows.with(|rows| {
                    rows.get(index)
                        .map(|row| {
                            t!(
                                "settings.components.last_checked",
                                time = checked_at_text(row.checked_at_ms)
                            )
                            .to_string()
                        })
                        .unwrap_or_default()
                })
            })
            .text_size(px(11.0))
            .text_color(move || theme().muted_foreground)
            .into_element()
        }))
        .child(when(
            move || busy.with(|busy| busy[index]),
            move || progress_bar(progress, index),
        ))
        .child(when(
            move || notes.with(|notes| notes[index].is_some()),
            move || install_note(notes, index),
        ))
        .into_element()
}

/// The row's one-line verdict. A check that could not reach GitHub says so and
/// still shows the version it last learned (plan Task 17, Review Focus 4).
fn component_status(row: &update::Row) -> String {
    let key = if row.failed {
        "settings.components.check_failed"
    } else {
        match row.status {
            update::RowStatus::Never => "settings.components.never_checked",
            update::RowStatus::UpToDate => "settings.components.up_to_date",
            update::RowStatus::Update => "settings.components.update_available",
            update::RowStatus::NoAsset => "settings.components.no_asset",
        }
    };
    t!(key).to_string()
}

/// The bar under a downloading row, filled by the bytes that reached disk.
fn progress_bar(progress: Signal<Vec<Option<f32>>>, index: usize) -> AnyElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            view()
                .w(px(160.0))
                .h(px(4.0))
                .rounded_full()
                .bg(move || theme().muted)
                .child(
                    view()
                        .h(px(4.0))
                        .rounded_full()
                        .bg(move || theme().primary)
                        .w(move || {
                            let fraction = progress
                                .with(|progress| progress[index].unwrap_or(0.0))
                                .clamp(0.0, 1.0);
                            px(160.0 * fraction)
                        }),
                ),
        )
        .child(
            text(move || t!("settings.components.downloading").to_string())
                .text_size(px(11.0))
                .text_color(move || theme().muted_foreground),
        )
        .into_element()
}

/// What the last download ended with, in the row's own space.
fn install_note(notes: Signal<Vec<Option<update::Installed>>>, index: usize) -> AnyElement {
    text(move || {
        notes
            .with(|notes| notes[index].map(|note| t!(note.label_key()).to_string()))
            .unwrap_or_default()
    })
    .text_size(px(11.0))
    .text_color(move || {
        if notes.with(|notes| notes[index] == Some(update::Installed::Done)) {
            theme().foreground
        } else {
            theme().destructive
        }
    })
    .into_element()
}

/// The row's「上次检查」stamp: the UTC day [`crate::ui::shell::today_utc`]
/// formats, plus the hour and minute. The engine gives Rust no locale-aware
/// date formatter, and a check time is an absolute fact rather than a
/// relative one (spec §11).
pub fn checked_at_text(at_ms: u64) -> String {
    let day = crate::ui::shell::today_utc(at_ms);
    let secs = (at_ms / 1000) % 86_400;
    format!("{day} {:02}:{:02}", secs / 3600, (secs % 3600) / 60)
}

fn row_test_id(comp: Comp) -> &'static str {
    match comp {
        Comp::Ytdlp => "component-row-ytdlp",
        Comp::Qjs => "component-row-qjs",
        Comp::Ffmpeg => "component-row-ffmpeg",
    }
}

fn check_test_id(comp: Comp) -> &'static str {
    match comp {
        Comp::Ytdlp => "component-check-ytdlp",
        Comp::Qjs => "component-check-qjs",
        Comp::Ffmpeg => "component-check-ffmpeg",
    }
}

fn download_test_id(comp: Comp) -> &'static str {
    match comp {
        Comp::Ytdlp => "component-download-ytdlp",
        Comp::Qjs => "component-download-qjs",
        Comp::Ffmpeg => "component-download-ffmpeg",
    }
}

fn storage_section(state: &SettingsState) -> AnyElement {
    let scan = state.storage;
    let clear = {
        let state = state.clone();
        Rc::new(move || state.clear_storage())
    };
    view()
        .flex_col()
        .gap(px(8.0))
        .child(heading("settings.nav.storage"))
        .child(
            text(move || {
                t!(
                    "settings.storage.usage",
                    size = format_optional_bytes(
                        scan.with(|scan| scan.as_ref().map(|scan| scan.occupancy))
                    )
                )
                .to_string()
            })
            .text_size(px(13.0))
            .text_color(move || theme().foreground),
        )
        .child(row(action("settings.storage.clear", clear)))
        .child(note("settings.storage.note"))
        .into_element()
}

fn about_section(state: &SettingsState, events: &SettingsEvents) -> AnyElement {
    let licenses = state.licenses;
    let showing = state.clone();
    let home = state.clone();
    let events = events.clone();
    view()
        .flex_col()
        .gap(px(8.0))
        .child(when(
            move || licenses.with(Option::is_some),
            move || licenses_view(&showing),
        ))
        .child(when(
            move || licenses.with(Option::is_none),
            move || about_home(&home, &events),
        ))
        .into_element()
}

fn about_home(state: &SettingsState, events: &SettingsEvents) -> AnyElement {
    let version = version_from(app_info().as_ref());
    let update = state.update_status;
    let check = {
        let state = state.clone();
        let check = Rc::clone(&events.on_check_updates);
        Rc::new(move || {
            state.set_update_status(UpdateStatus::Checking);
            check();
        })
    };
    let download: Rc<dyn Fn()> = Rc::clone(&events.on_download_update);
    let restart: Rc<dyn Fn()> = Rc::clone(&events.on_restart_update);
    let install: Rc<dyn Fn()> = Rc::clone(&events.on_install_on_quit);
    let open_release: Rc<dyn Fn()> = Rc::clone(&events.on_open_release);
    let licenses = {
        let state = state.clone();
        Rc::new(move || state.open_licenses())
    };
    // Why this copy cannot replace itself is fixed for the process: read it
    // once here, not on every frame (it touches the file system).
    let blocker = crate::updater::install_blocker();
    let blocker_key = blocker.map(InstallBlocker::label_key);
    let downloads = state.downloads;
    // Spec §10: a queue with work in it is never interrupted by a restart.
    let busy = move || downloads.with(|tasks| tasks.iter().any(unfinished));
    let can_download =
        move || update.with(|status| status.as_ref().is_some_and(UpdateStatus::offers_download));
    let needs_release =
        move || update.with(|status| status.as_ref().is_some_and(UpdateStatus::offers_release));
    let ready =
        move || update.with(|status| status.as_ref().is_some_and(UpdateStatus::offers_install));
    let download_action = {
        let download = Rc::clone(&download);
        move || {
            row(action_test(
                "about-download",
                "settings.about.download",
                Rc::new(|| true),
                Rc::clone(&download),
            ))
        }
    };
    let release_action = {
        let open_release = Rc::clone(&open_release);
        move || {
            row(action_test(
                "about-open-release",
                "settings.about.open_release",
                Rc::new(|| true),
                Rc::clone(&open_release),
            ))
        }
    };
    let restart_action = {
        let restart = Rc::clone(&restart);
        move || {
            row(action_test(
                "about-restart",
                "settings.about.restart",
                Rc::new(|| true),
                Rc::clone(&restart),
            ))
        }
    };
    let quit_action = {
        let install = Rc::clone(&install);
        move || {
            row(action_test(
                "about-install-on-quit",
                "settings.about.install_on_quit",
                Rc::new(|| true),
                Rc::clone(&install),
            ))
        }
    };
    let pro_url = format!(
        "{}/?utm_medium=about&utm_source=oss-lite&utm_version={}",
        crate::cfg::PRO_SITE_URL,
        env!("CARGO_PKG_VERSION")
    );
    view()
        .flex_col()
        .gap(px(8.0))
        .child(
            text(crate::cfg::APP_NAME)
                .text_size(px(16.0))
                .text_color(move || theme().foreground),
        )
        .child(
            text(move || t!("settings.about.version", version = version.clone()).to_string())
                .text_size(px(12.0))
                .text_color(move || theme().muted_foreground),
        )
        .child(
            view()
                .flex_row()
                .gap(px(8.0))
                .child(action_test(
                    "about-check",
                    "settings.about.check",
                    Rc::new(|| true),
                    check,
                ))
                .child(action("settings.about.licenses", licenses)),
        )
        .child(when(
            move || update.with(Option::is_some),
            move || {
                text(move || {
                    update
                        .with(|status| status.as_ref().map(UpdateStatus::text))
                        .unwrap_or_default()
                })
                .text_size(px(12.0))
                .text_color(move || theme().muted_foreground)
                .into_element()
            },
        ))
        .child(when(can_download, download_action))
        .child(when(needs_release, release_action))
        .child(when(
            move || needs_release() && blocker_key.is_some(),
            move || {
                text(move || {
                    blocker_key
                        .map(|key| t!(key).to_string())
                        .unwrap_or_default()
                })
                .text_size(px(11.0))
                .text_color(move || theme().muted_foreground)
                .into_element()
            },
        ))
        .child(when(move || ready() && !busy(), restart_action))
        .child(when(ready, quit_action))
        .child(
            text(move || t!("settings.about.pro").to_string())
                .text_size(px(11.0))
                .text_color(move || theme().muted_foreground)
                .on_press(move || {
                    // The system browser, never the app's own web view
                    // (spec §8.3).
                    drop(open_url(pro_url.clone()));
                }),
        )
        .into_element()
}

fn licenses_view(state: &SettingsState) -> AnyElement {
    let licenses = state.licenses;
    let back = {
        let state = state.clone();
        Rc::new(move || state.close_licenses())
    };
    view()
        .flex_col()
        .gap(px(8.0))
        .child(row(action("settings.about.licenses_back", back)))
        .child(
            text(move || licenses.with(|text| text.clone().unwrap_or_default()))
                .text_size(px(10.0))
                .text_color(move || theme().muted_foreground),
        )
        .into_element()
}

// --- Small drawing helpers ---------------------------------------------------

fn heading(key: &'static str) -> AnyElement {
    text(move || t!(key).to_string())
        .text_size(px(15.0))
        .text_color(move || theme().foreground)
        .into_element()
}

fn note(key: &'static str) -> AnyElement {
    text(move || t!(key).to_string())
        .text_size(px(11.0))
        .text_color(move || theme().muted_foreground)
        .into_element()
}

/// A single control keeps its own width instead of filling the column.
fn row(child: AnyElement) -> AnyElement {
    view().flex_row().child(child).into_element()
}

fn choice_button(
    test_id: &'static str,
    label: Rc<dyn Fn() -> String>,
    selected: Rc<dyn Fn() -> bool>,
    on_press: Rc<dyn Fn()>,
) -> AnyElement {
    let border = Rc::clone(&selected);
    let background = Rc::clone(&selected);
    let foreground = Rc::clone(&selected);
    let reader = Rc::clone(&label);
    view()
        .px(px(10.0))
        .py(px(6.0))
        .rounded(move || theme().radius)
        .label(move || reader())
        .test_id(test_id)
        .border(px(1.0))
        .border_color(move || {
            if border() {
                theme().primary
            } else {
                theme().border
            }
        })
        .bg(move || {
            if background() {
                theme().muted
            } else {
                theme().background
            }
        })
        .on_press(move || on_press())
        .child(
            text(move || label())
                .text_size(px(12.0))
                .text_color(move || {
                    if foreground() {
                        theme().foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
        .into_element()
}

fn action(key: &'static str, on_press: Rc<dyn Fn()>) -> AnyElement {
    action_view(None, key, Rc::new(|| true), on_press)
}

/// A button with a test id and a condition. A disabled action keeps its name
/// on screen and swallows the press: 「下载更新」 must be visible while there is
/// nothing verified to download, but it must not start one (spec §9.2).
fn action_test(
    test_id: &'static str,
    key: &'static str,
    enabled: Rc<dyn Fn() -> bool>,
    on_press: Rc<dyn Fn()>,
) -> AnyElement {
    action_view(Some(test_id), key, enabled, on_press)
}

fn action_view(
    test_id: Option<&'static str>,
    key: &'static str,
    enabled: Rc<dyn Fn() -> bool>,
    on_press: Rc<dyn Fn()>,
) -> AnyElement {
    let background = Rc::clone(&enabled);
    let foreground = Rc::clone(&enabled);
    let guard = enabled;
    let mut button = view()
        .px(px(10.0))
        .py(px(6.0))
        .rounded(move || theme().radius)
        .label(move || t!(key).to_string())
        .bg(move || {
            if background() {
                theme().muted
            } else {
                theme().background
            }
        });
    if let Some(test_id) = test_id {
        button = button.test_id(test_id);
    }
    button
        .on_press(move || {
            if guard() {
                on_press();
            }
        })
        .child(
            text(move || t!(key).to_string())
                .text_size(px(12.0))
                .text_color(move || {
                    if foreground() {
                        theme().foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
        .into_element()
}

fn toggle_row(
    label: &'static str,
    note_key: &'static str,
    on: Rc<dyn Fn() -> bool>,
    toggle: Rc<dyn Fn()>,
) -> AnyElement {
    let switch_on = Rc::clone(&on);
    view()
        .flex_col()
        .gap(px(4.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .on_press(move || toggle())
                .child(
                    text(move || t!(label).to_string())
                        .flex_1()
                        .text_size(px(13.0))
                        .text_color(move || theme().foreground),
                )
                .child(toggle_switch(switch_on)),
        )
        .child(note(note_key))
        .into_element()
}

fn toggle_switch(on: Rc<dyn Fn() -> bool>) -> AnyElement {
    let track = Rc::clone(&on);
    let knob = Rc::clone(&on);
    view()
        .w(px(34.0))
        .h(px(18.0))
        .rounded_full()
        .bg(move || {
            if track() {
                theme().primary
            } else {
                theme().muted
            }
        })
        .child(
            view()
                .w(px(14.0))
                .h(px(14.0))
                .mt(px(2.0))
                .ml(move || if knob() { px(18.0) } else { px(2.0) })
                .rounded_full()
                .bg(move || theme().background),
        )
        .into_element()
}

fn status_line(state: &SettingsState) -> AnyElement {
    let status = state.status;
    when(
        move || status.with(Option::is_some),
        move || {
            text(move || {
                status
                    .with(|status| status.as_ref().map(Status::text))
                    .unwrap_or_default()
            })
            .text_size(px(11.0))
            .text_color(move || {
                if status.with(|status| status.is_some_and(Status::is_error)) {
                    theme().destructive
                } else {
                    theme().muted_foreground
                }
            })
            .into_element()
        },
    )
    .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "medioloader-ui-settings-{}-{}-{}",
            tag,
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write_file(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn age_file(path: &Path, age: Duration) {
        let file = fs::OpenOptions::new().write(true).open(path).unwrap();
        let modified = SystemTime::now().checked_sub(age).unwrap();
        file.set_modified(modified).unwrap();
    }

    fn log_entry(path: &str, size: u64, age: Duration) -> FileEntry {
        FileEntry {
            path: PathBuf::from(path),
            size,
            modified: SystemTime::now().checked_sub(age).unwrap(),
        }
    }

    #[test]
    fn sizes_use_the_unit_the_number_needs() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1024), "1.0 KB");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2.0 GB");
    }

    #[test]
    fn an_unknown_size_is_a_dash_not_a_zero() {
        assert_eq!(format_optional_bytes(None), "—");
        assert_eq!(format_optional_bytes(Some(0)), "0 B");
    }

    #[test]
    fn the_default_download_folder_follows_xdg_then_home() {
        let home = PathBuf::from("/home/someone");
        let xdg = PathBuf::from("/mnt/big/downloads");
        assert_eq!(
            download_dir_with(Some(xdg.clone()), Some(home.clone())),
            Some(xdg.join(crate::cfg::APP_NAME))
        );
        assert_eq!(
            download_dir_with(Some(PathBuf::from("relative")), Some(home.clone())),
            Some(home.join("Downloads").join(crate::cfg::APP_NAME))
        );
        assert_eq!(download_dir_with(None, None), None);
    }

    #[test]
    fn a_download_folder_left_in_an_old_file_is_ignored() {
        // The free edition fixes the folder (spec §6.2): `download_dir` is an
        // unknown key now, so an old value must change nothing, and the
        // resolver still names the app's own folder under Downloads.
        let dir = temp_dir("stale-download-dir");
        fs::write(
            dir.join(crate::settings::SETTINGS_FILE),
            br#"{"download_dir": "/somewhere/else"}"#,
        )
        .unwrap();
        let settings = crate::settings::load(&dir, "2026-12-13");
        assert_eq!(
            settings,
            Settings {
                promo_day: crate::settings::DayCount::new("2026-12-13"),
                ..Settings::default()
            },
            "the stale key is ignored, not read"
        );
        let home = PathBuf::from("/home/someone");
        let xdg = PathBuf::from("/mnt/big/downloads");
        assert_eq!(
            download_dir_with(Some(xdg.clone()), Some(home.clone())),
            Some(xdg.join(crate::cfg::APP_NAME))
        );
        assert_eq!(
            download_dir_with(None, Some(home.clone())),
            Some(home.join("Downloads").join(crate::cfg::APP_NAME))
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn logs_older_than_seven_days_are_pruned() {
        let entries = [
            log_entry("old.log", 10, Duration::from_secs(8 * 24 * 60 * 60)),
            log_entry("new.log", 10, Duration::from_secs(60)),
        ];
        assert_eq!(
            prunable_logs(SystemTime::now(), &entries),
            vec![PathBuf::from("old.log")]
        );
    }

    #[test]
    fn the_oldest_logs_go_until_five_megabytes_remain() {
        let mb = 1024 * 1024;
        let entries = [
            log_entry("oldest.log", 3 * mb, Duration::from_secs(3 * 60 * 60)),
            log_entry("middle.log", 3 * mb, Duration::from_secs(2 * 60 * 60)),
            log_entry("newest.log", 3 * mb, Duration::from_secs(60)),
        ];
        assert_eq!(
            prunable_logs(SystemTime::now(), &entries),
            vec![PathBuf::from("oldest.log"), PathBuf::from("middle.log")]
        );
    }

    #[test]
    fn exactly_five_megabytes_of_logs_stay() {
        let mb = 1024 * 1024;
        let entries = [
            log_entry("a.log", 3 * mb, Duration::from_secs(2 * 60 * 60)),
            log_entry("b.log", 2 * mb, Duration::from_secs(60)),
        ];
        assert!(prunable_logs(SystemTime::now(), &entries).is_empty());
    }

    #[test]
    fn a_part_name_and_a_task_stem_use_the_same_key() {
        assert_eq!(part_stem("Movie.2024.mp4.part"), Some("movie.2024".into()));
        assert_eq!(part_stem("Clip.part"), Some("clip".into()));
        assert_eq!(part_stem("Clip.mp4"), None);
        assert_eq!(
            Path::new("Movie.2024.mp4")
                .file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::to_ascii_lowercase),
            Some("movie.2024".into())
        );
    }

    #[test]
    fn free_space_keeps_a_live_tasks_part() {
        let data = temp_dir("free-data");
        let downloads = temp_dir("free-downloads");
        write_file(&data.join("cache/one.bin"), &[0u8; 100]);
        write_file(&data.join("logs/old.log"), &[0u8; 50]);
        write_file(&data.join("logs/new.log"), &[0u8; 40]);
        age_file(
            &data.join("logs/old.log"),
            Duration::from_secs(8 * 24 * 60 * 60),
        );
        write_file(&downloads.join("Active.mp4.part"), &[0u8; 10]);
        write_file(&downloads.join("Leftover.webm.part"), &[0u8; 20]);
        write_file(&downloads.join("Done.mp4"), &[0u8; 30]);

        let freed = free_space(&data, Some(&downloads), &["active".to_string()]).unwrap();
        assert_eq!(freed, 170, "cache 100 + old log 50 + leftover 20");
        assert!(downloads.join("Active.mp4.part").exists(), "live part kept");
        assert!(!downloads.join("Leftover.webm.part").exists());
        assert!(downloads.join("Done.mp4").exists());
        assert!(!data.join("cache").exists());
        assert!(!data.join("logs/old.log").exists());
        assert!(data.join("logs/new.log").exists());

        fs::remove_dir_all(&data).unwrap();
        fs::remove_dir_all(&downloads).unwrap();
    }

    #[test]
    fn free_space_never_touches_sign_in_or_web_data() {
        let data = temp_dir("keep-data");
        let downloads = temp_dir("keep-downloads");
        write_file(&data.join("cookies.txt"), b"cookie");
        write_file(&data.join("settings.json"), b"{}");
        write_file(&data.join("tasks.json"), b"[]");
        write_file(&data.join("recent-visits.json"), b"[]");
        write_file(&data.join("webview/localstorage.db"), b"state");
        write_file(&data.join("bin/media-library"), b"binary");
        write_file(&data.join("cache/one.bin"), b"cache");

        free_space(&data, Some(&downloads), &[]).unwrap();

        for kept in [
            "cookies.txt",
            "settings.json",
            "tasks.json",
            "recent-visits.json",
            "webview/localstorage.db",
            "bin/media-library",
        ] {
            assert!(data.join(kept).exists(), "{kept} must survive");
        }
        assert!(!data.join("cache").exists(), "cache was the only casualty");

        fs::remove_dir_all(&data).unwrap();
        fs::remove_dir_all(&downloads).unwrap();
    }

    #[test]
    fn a_scan_counts_only_leftover_parts() {
        let data = temp_dir("scan-data");
        let downloads = temp_dir("scan-downloads");
        write_file(&data.join("cache/one.bin"), &[0u8; 100]);
        write_file(&data.join("logs/old.log"), &[0u8; 50]);
        write_file(&data.join("logs/new.log"), &[0u8; 40]);
        age_file(
            &data.join("logs/old.log"),
            Duration::from_secs(8 * 24 * 60 * 60),
        );
        write_file(&downloads.join("Active.mp4.part"), &[0u8; 10]);
        write_file(&downloads.join("Leftover.mp4.part"), &[0u8; 20]);

        let scan = scan_storage(&data, Some(&downloads), &["active".to_string()]).unwrap();
        assert_eq!(scan.cache_bytes, 100);
        assert_eq!(scan.log_bytes, 90);
        assert_eq!(scan.part_bytes, 20, "the live task's part is not counted");
        assert_eq!(scan.occupancy, 210);
        assert_eq!(scan.reclaimable, 170);

        fs::remove_dir_all(&data).unwrap();
        fs::remove_dir_all(&downloads).unwrap();
    }

    #[test]
    fn a_scan_that_cannot_read_a_directory_is_an_error_so_the_page_shows_a_dash() {
        let data = temp_dir("scan-error");
        write_file(&data.join("cache"), b"a file where a directory should be");
        assert!(scan_storage(&data, None, &[]).is_err());
        fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn the_page_sections_are_the_six_the_assignment_names() {
        assert_eq!(
            SettingsTab::ALL,
            [
                SettingsTab::Appearance,
                SettingsTab::Downloads,
                SettingsTab::Detection,
                SettingsTab::Components,
                SettingsTab::Storage,
                SettingsTab::About,
            ]
        );
        assert_eq!(SettingsTab::default(), SettingsTab::Appearance);
    }

    #[test]
    fn a_check_time_shows_the_utc_day_and_hour() {
        // 2023-11-14T22:13:20Z. The row prints a check as an absolute moment,
        // because "5 minutes ago" would need a timer to stay true.
        assert_eq!(checked_at_text(1_700_000_000_000), "2023-11-14 22:13");
        assert_eq!(checked_at_text(0), "1970-01-01 00:00");
    }

    #[test]
    fn the_toolbar_switch_cycles_light_and_dark() {
        assert_eq!(next_theme(ThemeMode::Light), ThemeMode::Dark);
        assert_eq!(next_theme(ThemeMode::Dark), ThemeMode::Light);
        assert_eq!(next_theme(ThemeMode::System), ThemeMode::Dark);
        // Light and dark trade places, so two presses from either return there.
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            assert_eq!(next_theme(next_theme(mode)), mode, "{mode:?}");
        }
        // "Follow the system" is a one-way exit: the switch pins a mode, and
        // only the next press moves it to the other one.
        assert_eq!(next_theme(next_theme(ThemeMode::System)), ThemeMode::Light);
    }

    #[test]
    fn each_theme_mode_maps_to_the_matching_appearance() {
        assert_eq!(appearance_for(ThemeMode::System), Appearance::System);
        assert_eq!(appearance_for(ThemeMode::Light), Appearance::Light);
        assert_eq!(appearance_for(ThemeMode::Dark), Appearance::Dark);
    }

    #[test]
    fn the_language_choices_round_trip_and_unknown_tags_follow_the_system() {
        assert_eq!(
            LocaleChoice::from_setting(Some("en")),
            LocaleChoice::English
        );
        assert_eq!(
            LocaleChoice::from_setting(Some("zh-CN")),
            LocaleChoice::ChineseSimplified
        );
        for choice in LocaleChoice::ALL {
            assert_eq!(LocaleChoice::from_setting(choice.tag()), choice);
        }
        assert_eq!(LocaleChoice::from_setting(Some("fr")), LocaleChoice::French);
        assert_eq!(
            LocaleChoice::from_setting(Some("vi")),
            LocaleChoice::Vietnamese
        );
        assert_eq!(LocaleChoice::from_setting(Some("xx")), LocaleChoice::System);
        assert_eq!(LocaleChoice::from_setting(None), LocaleChoice::System);
    }

    #[test]
    fn the_page_fields_survive_a_write_and_read() {
        let dir = temp_dir("roundtrip");
        let settings = Settings {
            theme: ThemeMode::Dark,
            locale: Some("zh-CN".into()),
            auto_sniff: false,
            ..Settings::default()
        };
        crate::settings::save(&dir, &settings).unwrap();
        let again = crate::settings::load(&dir, "2026-12-13");
        assert_eq!(again.theme, ThemeMode::Dark);
        assert_eq!(again.locale.as_deref(), Some("zh-CN"));
        assert!(!again.auto_sniff);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_old_file_without_the_page_fields_keeps_the_page_defaults() {
        let dir = temp_dir("old-file");
        fs::write(dir.join(crate::settings::SETTINGS_FILE), br#"{}"#).unwrap();
        let settings = crate::settings::load(&dir, "2026-12-13");
        assert_eq!(settings.theme, ThemeMode::Light);
        assert_eq!(settings.locale, None);
        assert!(settings.auto_sniff);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn license_files_are_found_and_joined() {
        let root = temp_dir("licenses");
        fs::write(root.join("THIRD_PARTY_LICENSES.md"), "third party").unwrap();
        fs::write(root.join("NOTICE"), "notice").unwrap();
        fs::write(root.join("LICENSE"), "gpl").unwrap();
        let roots = vec![root.clone()];
        assert_eq!(
            find_license_files(&roots),
            vec![
                root.join("LICENSE"),
                root.join("NOTICE"),
                root.join("THIRD_PARTY_LICENSES.md")
            ]
        );
        let text = read_licenses(&roots).unwrap();
        assert!(text.contains("third party"));
        assert!(text.contains("notice"));
        assert!(text.contains("gpl"));

        let empty = temp_dir("licenses-empty");
        assert!(read_licenses(std::slice::from_ref(&empty)).is_none());
        fs::remove_dir_all(&root).unwrap();
        fs::remove_dir_all(&empty).unwrap();
    }

    #[test]
    fn a_missing_version_falls_back_to_the_crate_version() {
        assert_eq!(version_from(None), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn leaving_the_settings_page_flushes_the_pending_write() {
        // Open the page (nothing owed), change one control, then switch away
        // before the debounce timer fires. No sleep: the clock is a parameter
        // and the pump is manual.
        let mut pending = PendingSave::default();
        pending = pending.changed(1_000);
        let (next, due) = pending.pump(1_000 + SAVE_DEBOUNCE_MS - 1);
        pending = next;
        assert!(!due, "the debounce has not elapsed yet");

        let (next, flushed_on_leave) = pending.leave();
        assert!(flushed_on_leave, "leaving the page flushes the owed write");
        assert_eq!(next, PendingSave::default(), "the write is consumed once");
        assert!(
            !PendingSave::default().leave().1,
            "a clean page writes nothing when it closes"
        );

        let (_, due) = PendingSave::default()
            .changed(1_000)
            .pump(1_000 + SAVE_DEBOUNCE_MS);
        assert!(due, "a page that stays open still writes on its debounce");
    }

    fn catalogue() -> std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>
    {
        rust_i18n_support::try_load_locales(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("locales")
                .to_string_lossy(),
            |_| false,
            true,
        )
        .expect("the catalogues parse")
    }

    #[test]
    fn each_update_state_has_its_own_translated_sentence() {
        let catalogues = catalogue();
        let statuses = [
            UpdateStatus::Checking,
            UpdateStatus::UpToDate,
            UpdateStatus::NotPublished,
            UpdateStatus::Available {
                version: "0.2.0".into(),
                can_install: true,
            },
            UpdateStatus::Downloading(0.5),
            UpdateStatus::Ready {
                version: "0.2.0".into(),
            },
        ];
        let mut english = Vec::new();
        for status in &statuses {
            let key = status.message_key();
            let en = &catalogues["en"][key];
            let zh = &catalogues["zh-CN"][key];
            assert!(!en.trim().is_empty(), "{key} is empty in en");
            assert!(!zh.trim().is_empty(), "{key} is empty in zh-CN");
            assert_ne!(en, zh, "{key} is not translated");
            match status {
                UpdateStatus::Available { .. } | UpdateStatus::Ready { .. } => {
                    assert!(en.contains("%{version}"), "{key} shows no version");
                }
                UpdateStatus::Downloading(_) => {
                    assert!(en.contains("%{percent}"), "{key} shows no progress");
                }
                _ => assert!(!en.contains("%{"), "{key} interpolates nothing"),
            }
            english.push(en.clone());
        }
        english.sort();
        english.dedup();
        assert_eq!(
            english.len(),
            statuses.len(),
            "two update states share one sentence"
        );
    }

    #[test]
    fn a_cheap_probe_never_claims_an_update() {
        assert_eq!(
            UpdateStatus::from_platform(PlatformStatus::Published),
            UpdateStatus::Checking,
            "a listed platform is not a newer release"
        );
        assert_eq!(
            UpdateStatus::from_platform(PlatformStatus::NotPublished),
            UpdateStatus::NotPublished
        );
        assert_eq!(
            UpdateStatus::from_platform(PlatformStatus::Unknown),
            UpdateStatus::UpToDate
        );
        for status in [
            PlatformStatus::Published,
            PlatformStatus::NotPublished,
            PlatformStatus::Unknown,
        ]
        .map(UpdateStatus::from_platform)
        {
            assert!(!status.offers_download());
            assert!(!status.offers_release());
            assert!(!status.offers_install());
        }
    }

    #[test]
    fn a_saved_download_seeds_ready_but_an_uninstallable_copy_seeds_the_release_action() {
        let saved = |downloaded, can_install| UpdateState {
            checked_at_ms: 1,
            available: Some(crate::updater::Available {
                version: "0.2.0".to_string(),
                notes: "changes".to_string(),
                can_install,
                downloaded,
            }),
            downloading: None,
        };
        assert_eq!(initial_update_status(&UpdateState::default()), None);
        assert_eq!(
            initial_update_status(&saved(false, true)),
            Some(UpdateStatus::Available {
                version: "0.2.0".to_string(),
                can_install: true,
            })
        );
        assert_eq!(
            initial_update_status(&saved(true, true)),
            Some(UpdateStatus::Ready {
                version: "0.2.0".to_string(),
            })
        );
        let blocked = initial_update_status(&saved(true, false)).unwrap();
        assert!(blocked.offers_release());
        assert!(
            !blocked.offers_install(),
            "a copy that cannot replace itself gets the release action, not a restart"
        );
    }

    fn task(state: TaskState) -> TaskView {
        TaskView {
            id: "abc".to_string(),
            page_url: "https://www.youtube.com/watch?v=abc".to_string(),
            media_title: "A title".to_string(),
            format_label: "1080p".to_string(),
            save_path: PathBuf::from("/tmp/Downloads/video-abc.mp4"),
            total_size: Some(100),
            done_size: 40,
            speed: None,
            state,
            error: None,
            error_raw: None,
            source_host: "youtube.com".to_string(),
            created_at_ms: 0,
            retries: 0,
            hint: None,
            pct: Some(40.0),
            approx: false,
            fragments: None,
        }
    }

    #[test]
    fn a_queued_running_or_paused_row_is_the_restart_gate_and_the_part_owner() {
        for state in [
            TaskState::Pending,
            TaskState::Downloading,
            TaskState::Paused,
        ] {
            assert!(unfinished(&task(state)), "{state:?} still has work");
        }
        for state in [TaskState::Done, TaskState::Failed, TaskState::Cancelled] {
            assert!(!unfinished(&task(state)), "{state:?} is finished");
        }
        let rows = vec![
            task(TaskState::Paused),
            task(TaskState::Done),
            task(TaskState::Downloading),
        ];
        assert_eq!(
            active_part_stems(&rows),
            vec!["video-abc".to_string(), "video-abc".to_string()],
            "only the finished row's part is free to delete"
        );
    }
}
