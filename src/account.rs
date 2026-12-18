// SPDX-License-Identifier: GPL-3.0-only
//! Importing the sign-in a browser already holds (spec §12.1) plus the
//! `cookies.txt` fallback that can save any platform (spec §12.2).
//!
//! # Why the browser is not parsed here
//!
//! Every browser family encrypts its cookie jar differently — macOS Keychain
//! keys, Windows DPAPI and app-bound keys, Linux keyrings — and those formats
//! change with browser releases. So the read is delegated to the bundled media
//! library, which already knows all of them; this module keeps two jobs: build
//! the import command, then keep only the rows YouTube and Google need.
//!
//! # Clock
//!
//! Nothing here reads `now()`. The timestamp in [`ImportStatus::Loaded`] is the
//! file's own mtime, which the operating system stamped when the import wrote
//! it, so callers and tests never have to freeze time (same discipline as the
//! store and the queue).
//!
//! # What may reach the UI
//!
//! [`ImportError`] and [`FileImportError`] are the only failure values that
//! leave this module, and both are closed enums: the library's raw stderr is
//! never passed on (it can name the tool, spec §7.2) and the cookie file's
//! contents are never logged (spec §12.2). The three browser-read reasons are
//! spec §12.1's list; [`ImportError::Network`] and [`ImportError::Unknown`]
//! reuse the downloader's own sentences for the two failures that are not
//! about the browser at all.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::components::BinPaths;
use crate::proc::{self, ProcError, RunOut};

/// The file every media call passes as `--cookies` when it exists
/// (spec §12.2). Lives in `data_dir()` next to the app's JSON files.
pub const COOKIES_FILE: &str = "cookies.txt";

/// What the import run opens. Only its cookie jar matters: `--simulate
/// --skip-download` means nothing is downloaded (spec §12.1).
pub const IMPORT_URL: &str = "https://www.youtube.com/";

/// How long one browser read may take.
///
/// The read itself is fast (a few seconds measured); the time is for the
/// system's own consent prompt, which on macOS can park the child in the
/// Keychain dialog until the user answers it.
pub const IMPORT_TIMEOUT: Duration = Duration::from_secs(120);

/// A Netscape cookie line may carry this prefix on its domain field to mark
/// the cookie `HttpOnly` (curl's extension; browsers' exports use it).
pub const HTTP_ONLY_PREFIX: &str = "#HttpOnly_";

/// The largest cookie file this module will hold in memory. A browser keeps a
/// few dozen rows for these two sites; the manual path is pointed at whatever
/// file the user picked.
const MAX_COOKIE_BYTES: usize = 1 << 20;

/// More YouTube/Google rows than a browser can hold means it is not an export.
const MAX_COOKIE_ROWS: usize = 2_000;

/// The browsers the account tab offers, in the order spec §12.1 lists them.
///
/// Firefox is deliberately absent (owner decision, 2026-12-13), and Chrome is
/// the default. A Chrome-family store can be unreadable on Windows 127+
/// because of app-bound encryption; the manual `cookies.txt` import
/// (spec §12.2) is therefore required, not optional.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum BrowserChoice {
    /// The default: the sign-in most users have (spec §12.1).
    #[default]
    Chrome,
    Edge,
    Brave,
    Chromium,
    Safari,
}

impl BrowserChoice {
    /// Every choice, in display order.
    pub const fn all() -> [Self; 5] {
        [
            Self::Chrome,
            Self::Edge,
            Self::Brave,
            Self::Chromium,
            Self::Safari,
        ]
    }

    /// The value `--cookies-from-browser` takes.
    pub const fn as_arg(self) -> &'static str {
        match self {
            Self::Chrome => "chrome",
            Self::Edge => "edge",
            Self::Brave => "brave",
            Self::Chromium => "chromium",
            Self::Safari => "safari",
        }
    }

    /// The dropdown label. Browser names are proper nouns, so they are not
    /// translated (and therefore not `t!` keys).
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::Chrome => "Chrome",
            Self::Edge => "Edge",
            Self::Brave => "Brave",
            Self::Chromium => "Chromium",
            Self::Safari => "Safari",
        }
    }
}

/// One accepted Netscape cookie line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookieRow {
    /// As written in the file, leading dot included; never carries the
    /// `#HttpOnly_` prefix (that lives in [`Self::http_only`]).
    pub domain: String,
    /// The format's "include subdomains" flag (the `TRUE` in field 2).
    pub include_subdomains: bool,
    pub path: String,
    pub secure: bool,
    /// Unix seconds; `0` means "session cookie". Expired rows are kept: they
    /// are inert for the library, and dropping them would need a clock.
    pub expires: i64,
    pub name: String,
    pub value: String,
    /// The line had the `#HttpOnly_` domain prefix.
    pub http_only: bool,
}

/// Why a Netscape file could not be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CookieError {
    /// A data line did not have exactly seven tab-separated fields (or had a
    /// field the format does not allow). The number is the 1-based line.
    BadRow(usize),
    /// The file was well-formed but held nothing for YouTube or Google.
    NoCookies,
    /// Well-formed, but bigger than any browser's own jar (see the caps).
    TooLarge,
}

impl fmt::Display for CookieError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRow(row) => write!(f, "line {row} is not a Netscape cookie line"),
            Self::NoCookies => f.write_str("no YouTube or Google cookies in the file"),
            Self::TooLarge => f.write_str("that cookies file is larger than any export"),
        }
    }
}

/// What the account panel shows about the installed cookie file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportStatus {
    /// No usable file: never imported, cleared, or only a header on disk.
    None,
    /// `rows` cookies are installed; `at_ms` is the file's own mtime in Unix
    /// milliseconds (`0` if the system would not report it).
    Loaded { rows: usize, at_ms: i64 },
}

/// Why a browser import did not produce a usable cookie file.
///
/// The first three are spec §12.1's sentences. `Network` reuses the downloader's
/// own sentence ([`crate::error::ErrorKind`]) because the import does open a page,
/// so being offline is the same failure; `Unknown` has its own account copy so the
/// panel never talks about a download that did not happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportError {
    /// The browser has no cookie database where the library looks: not
    /// installed, or never signed in.
    NotInstalled,
    /// The browser keeps the database open, so it could not be copied.
    BrowserRunning,
    /// The system would not hand over the root of trust: macOS Keychain
    /// consent, Safari's Full Disk Access, Windows DPAPI.
    Refused,
    /// The page the import opens could not be reached (the jar may still
    /// have been read first; a readable file wins over this).
    Network,
    /// Anything else.
    Unknown,
}

impl ImportError {
    /// The `t!` key of the sentence to show. Task 19's parity test keeps both
    /// catalogues complete.
    pub fn t_key(self) -> &'static str {
        match self {
            Self::NotInstalled => "account.failed.not_installed",
            Self::BrowserRunning => "account.failed.browser_running",
            Self::Refused => "account.failed.refused",
            Self::Network => "error.network",
            Self::Unknown => "account.failed.unknown",
        }
    }
}

impl fmt::Display for ImportError {
    /// English fallback for logs; the UI uses `t!(self.t_key())` (spec §11).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotInstalled => {
                "Couldn't find a sign-in for this browser. Check that it is installed and signed in to YouTube."
            }
            Self::BrowserRunning => {
                "This browser is still running. Quit it completely, then import again."
            }
            Self::Refused => {
                "The system refused to read the sign-in. Allow it in System Settings under Privacy & Security (Safari also needs Full Disk Access), then try again."
            }
            Self::Network => "Network problem, check your connection and try again.",
            Self::Unknown => "The import did not finish. Please try again in a moment.",
        })
    }
}

/// Why a chosen `cookies.txt` file could not become the app's cookie file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileImportError {
    /// Not a Netscape export: the 1-based line is malformed.
    BadRow(usize),
    /// Netscape format, but nothing for YouTube or Google.
    NoCookies,
    /// Larger than any browser's cookie export can be.
    TooLarge,
    /// The picked file could not be opened or read (permissions, or it is not
    /// UTF-8 text). The OS's own errno text never reaches the panel.
    Read,
    /// The app could not write its own file; the text is the OS reason.
    Write(String),
}

impl FileImportError {
    pub fn t_key(&self) -> &'static str {
        match self {
            Self::BadRow(_) => "account.bad_row",
            Self::NoCookies => "account.empty",
            Self::TooLarge => "account.too_large",
            Self::Read => "account.file_unreadable",
            Self::Write(_) => "account.write_failed",
        }
    }

    /// The line number for the `%{row}` placeholder, when there is one.
    pub fn row(&self) -> Option<usize> {
        match self {
            Self::BadRow(row) => Some(*row),
            _ => None,
        }
    }
}

impl fmt::Display for FileImportError {
    /// English fallback for logs; the UI uses `t!(self.t_key())` (spec §11).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRow(row) => {
                write!(f, "line {row} is not a Netscape cookie line")
            }
            Self::NoCookies => f.write_str("no YouTube or Google cookies in the file"),
            Self::TooLarge => f.write_str("that cookies file is larger than any export"),
            Self::Read => f.write_str("that cookies file could not be opened or read"),
            Self::Write(reason) => write!(f, "could not save the cookie file: {reason}"),
        }
    }
}

/// Where the app's cookie file lives.
pub fn cookies_path(dir: &Path) -> PathBuf {
    dir.join(COOKIES_FILE)
}

/// The argv for one import run: read the chosen browser's jar, write it to
/// `out`, and stop after the page's first response (spec §12.1).
///
/// Deliberately absent: `--playlist-items`, `--yes-playlist`, `--flat-playlist`
/// and the dump flags. This run must never fan out into a channel or a feed;
/// `--no-playlist` is the same hard boundary every other call carries.
pub fn import_args(browser: BrowserChoice, out: &Path) -> Vec<String> {
    let mut args: Vec<String> = Vec::with_capacity(10);
    // The same three guards every other call carries, and nothing else that
    // could turn one page into a list (Global Constraints).
    for flag in [
        "--ignore-config",
        "--simulate",
        "--skip-download",
        "--no-playlist",
    ] {
        args.push((*flag).to_string());
    }
    args.push("--cookies-from-browser".to_string());
    args.push(browser.as_arg().to_string());
    args.push("--cookies".to_string());
    // The path is the scratch file next to `cookies.txt`, never the real one:
    // a run that dies part-way must not cost the user the sign-in they have.
    args.push(out.display().to_string());
    args.push(IMPORT_URL.to_string());
    args
}

/// Parses a Netscape cookie file, keeping only YouTube and Google rows.
///
/// Every non-comment line must have exactly seven tab-separated fields
/// (domain, include-subdomains, path, secure, expiry, name, value), whether
/// or not its domain is one we keep: a file that is not this format is
/// rejected whole (spec §12.2) rather than half-imported. Line numbers are
/// 1-based over `text`.
///
/// A UTF-8 BOM (Notepad's re-save) is skipped, an empty or fractional expiry is
/// read the way the library reads it, and a file larger than any browser's own
/// jar is refused before it is parsed.
pub fn parse_netscape(text: &str) -> Result<Vec<CookieRow>, CookieError> {
    // Windows Notepad writes a BOM when a user re-saves the export, and §12.2's
    // fallback exists for exactly those users.
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    if text.len() > MAX_COOKIE_BYTES {
        return Err(CookieError::TooLarge);
    }
    let mut rows = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.is_empty() {
            continue;
        }
        let (line, http_only) = match line.strip_prefix(HTTP_ONLY_PREFIX) {
            Some(rest) => (rest, true),
            // Any other `#` line is a header or a comment (curl writes two).
            None if line.starts_with('#') => continue,
            None => (line, false),
        };
        let row = parse_row(line, index + 1)?;
        if keep_domain(&row.domain) {
            rows.push(CookieRow { http_only, ..row });
        }
    }
    if rows.is_empty() {
        return Err(CookieError::NoCookies);
    }
    if rows.len() > MAX_COOKIE_ROWS {
        return Err(CookieError::TooLarge);
    }
    Ok(rows)
}

/// Renders rows back into the format every browser and the library read.
pub fn to_netscape(rows: &[CookieRow]) -> String {
    let mut text = String::with_capacity(128 + rows.len() * 72);
    text.push_str("# Netscape HTTP Cookie File\n");
    text.push_str("# Filtered to YouTube and Google by MedioLoader Lite.  Do not edit.\n\n");
    for row in rows {
        if row.http_only {
            text.push_str(HTTP_ONLY_PREFIX);
        }
        for field in [
            row.domain.as_str(),
            bool_field(row.include_subdomains),
            row.path.as_str(),
            bool_field(row.secure),
        ] {
            text.push_str(field);
            text.push('\t');
        }
        text.push_str(&row.expires.to_string());
        text.push('\t');
        text.push_str(&row.name);
        text.push('\t');
        text.push_str(&row.value);
        text.push('\n');
    }
    text
}

/// How many cookie rows the file holds, or `0` when it is missing or not
/// UTF-8 text. Comments, blanks and the header are not rows.
pub fn cookie_count(path: &Path) -> usize {
    match fs::read_to_string(path) {
        Ok(text) => text.lines().filter(|line| is_data_line(line)).count(),
        // No file, an unreadable file, or not text: there is no sign-in.
        Err(_) => 0,
    }
}

/// Removes the installed file, so the next import starts clean and nothing is
/// sent to a site any more (spec §12.2). A missing file is not an error: the
/// button is idempotent. An interrupted run's scratch is `.tmp` and is
/// reclaimed by `store::sweep_stale`, so it is deliberately not chased here.
pub fn clear(dir: &Path) -> io::Result<()> {
    match fs::remove_file(cookies_path(dir)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// What the account panel shows. A file that holds zero rows counts as
/// [`ImportStatus::None`]: it is not a sign-in.
pub fn import_status(dir: &Path) -> ImportStatus {
    let path = cookies_path(dir);
    let rows = cookie_count(&path);
    if rows == 0 {
        return ImportStatus::None;
    }
    ImportStatus::Loaded {
        rows,
        at_ms: mtime_ms(&path),
    }
}

/// Reads one import run's output and names what went wrong, if anything.
///
/// `stderr` is the child's own text. A clean exit with a clean output is
/// `None`; a clean exit that says the key was unavailable is [`ImportError::Refused`]
/// (macOS Chrome does exactly that: measured 2026-12-13, exit 0 with
/// `no key found`).
pub fn classify(stderr: &str, exit_code: i32) -> Option<ImportError> {
    let text = stderr.to_ascii_lowercase();
    if exit_code == 0 {
        // Measured 2026-12-13: Chrome with the Keychain answer withheld exits
        // 0 and writes only its few unencrypted rows. That is a refusal, not
        // an import, or the panel would claim a sign-in that is not there.
        return refused(&text).then_some(ImportError::Refused);
    }
    // Upstream's two phrasings: `<browser> cookies database in <roots>` for the
    // Chromium family, and a bare one for Safari.
    if (text.contains("could not find") && text.contains("cookies database"))
        || text.contains("cookies database not found")
    {
        return Some(ImportError::NotInstalled);
    }
    if LOCKED.iter().any(|needle| text.contains(needle)) {
        return Some(ImportError::BrowserRunning);
    }
    if refused(&text) {
        return Some(ImportError::Refused);
    }
    if NETWORK.iter().any(|needle| text.contains(needle)) {
        return Some(ImportError::Network);
    }
    Some(ImportError::Unknown)
}

/// Runs the import command and installs the filtered jar.
///
/// Returns the number of cookies now installed. Any existing file is left
/// untouched unless a new one was fully written: a failed import must never
/// cost the user the sign-in that already worked.
pub fn import_from_browser(
    browser: BrowserChoice,
    bins: &BinPaths,
    dir: &Path,
    timeout: Duration,
) -> Result<usize, ImportError> {
    // Scratch names carry this process' pid and a counter, the shape
    // `store::sweep_stale` reclaims if the app is killed between here and the
    // rename below.
    let staging = scratch(dir, "cookies.import");
    // The library writes this name with `open(file, 'w')`, which keeps the mode
    // of a file that already exists: claim it `0600` first. Otherwise the whole
    // unfiltered browser jar sits next to `cookies.txt` at `0644` for as long as
    // the run takes — on Linux a home directory at `0755` does not hide it.
    if let Err(error) = reserve_private(&staging) {
        log::debug!("account: could not reserve the import scratch: {error}");
        return Err(ImportError::Unknown);
    }
    let run = proc::run(&bins.ytdlp, &import_args(browser, &staging), timeout);
    let result = match run {
        Ok(output) => install_imported(dir, &staging, &output),
        Err(ProcError::Timeout) => {
            // The child is parked in the system's own consent dialog: the
            // macOS Keychain prompt for a Chromium-family browser can wait
            // there indefinitely (measured: past 120 s with Chrome running).
            Err(ImportError::Refused)
        }
        Err(error) => {
            log::debug!("account: the import run failed: {error}");
            Err(ImportError::Unknown)
        }
    };
    let _ = fs::remove_file(&staging);
    result
}

/// The manual path: validate and filter a picked `cookies.txt`, then install
/// it with owner-only permissions (spec §12.2).
pub fn import_file(dir: &Path, text: &str) -> Result<usize, FileImportError> {
    let rows = parse_netscape(text).map_err(|error| match error {
        CookieError::BadRow(row) => FileImportError::BadRow(row),
        CookieError::NoCookies => FileImportError::NoCookies,
        CookieError::TooLarge => FileImportError::TooLarge,
    })?;
    write_cookies(dir, &rows).map_err(|error| FileImportError::Write(error.to_string()))?;
    Ok(rows.len())
}

/// The manual path's file half: refuse an oversized file from its metadata,
/// read it, then hand the text to [`import_file`].
///
/// The size is checked before reading so a multi-gigabyte pick is never held
/// in memory. A file that cannot be opened, or is not UTF-8 text, is
/// [`FileImportError::Read`]; the OS's own errno text never reaches the panel
/// (spec §7.2's rule for tool and system details).
pub fn import_path(dir: &Path, path: &Path) -> Result<usize, FileImportError> {
    let meta = fs::metadata(path).map_err(|_| FileImportError::Read)?;
    if meta.len() > MAX_COOKIE_BYTES as u64 {
        return Err(FileImportError::TooLarge);
    }
    let text = fs::read_to_string(path).map_err(|_| FileImportError::Read)?;
    import_file(dir, &text)
}

/// Upstream's words for "the system would not hand over what I need"
/// (`yt_dlp/cookies.py`, 2026.12.10).
const REFUSAL: &[&str] = &[
    "operation not permitted",
    "permission denied",
    "no key found",
    "find-generic-password failed",
    "failed to decrypt",
    "unknown cookie version",
    "failed to load cookies",
];

/// Upstream's words for "the database is still held by the browser": the copy
/// step (Windows, where Chrome locks its own file) and SQLite's own answers.
const LOCKED: &[&str] = &[
    "could not copy chrome cookie database",
    "database is locked",
    "database table is locked",
    "unable to open database file",
    "readonly database",
];

/// Failures of the page the import opens, not of the browser.
const NETWORK: &[&str] = &[
    "unable to download",
    "unable to connect",
    "connection refused",
    "connection reset",
    "network is unreachable",
    "nodename nor servname",
    "name or service not known",
    "temporary failure in name resolution",
    "getaddrinfo",
    "urlopen error",
    "timed out",
    "certificate verify failed",
    "http error 4",
    "http error 5",
];

fn refused(text: &str) -> bool {
    REFUSAL.iter().any(|needle| text.contains(needle))
}

/// One non-comment line into a row, or the line's number.
fn parse_row(line: &str, number: usize) -> Result<CookieRow, CookieError> {
    let fields: Vec<&str> = line.split('\t').collect();
    // Seven fields, and the two that identify the cookie are not empty. The
    // value may be empty: browsers do store one.
    if fields.len() != 7 || fields[0].is_empty() || fields[5].is_empty() {
        return Err(CookieError::BadRow(number));
    }
    let bad = || CookieError::BadRow(number);
    Ok(CookieRow {
        domain: fields[0].to_string(),
        include_subdomains: flag(fields[1]).ok_or_else(bad)?,
        path: fields[2].to_string(),
        secure: flag(fields[3]).ok_or_else(bad)?,
        expires: expiry(fields[4]).ok_or_else(bad)?,
        name: fields[5].to_string(),
        value: fields[6].to_string(),
        http_only: false,
    })
}

fn flag(field: &str) -> Option<bool> {
    let field = field.trim();
    if field.eq_ignore_ascii_case("true") {
        Some(true)
    } else if field.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

/// Field 5. An empty value is a session cookie (curl and several extensions
/// write it that way) and a fractional one is truncated, because the library
/// itself reads the field as `[0-9]+(?:\.[0-9]+)?`: refusing either would turn
/// a usable export into "not a cookies file". Signs and exponents stay rejected.
fn expiry(field: &str) -> Option<i64> {
    let field = field.trim();
    if field.is_empty() {
        return Some(0);
    }
    let (seconds, fraction) = match field.split_once('.') {
        Some((head, tail)) => (head, Some(tail)),
        None => (field, None),
    };
    if seconds.is_empty() || !seconds.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if fraction.is_some_and(|tail| !tail.bytes().all(|byte| byte.is_ascii_digit())) {
        return None;
    }
    seconds.parse().ok()
}

fn bool_field(value: bool) -> &'static str {
    if value { "TRUE" } else { "FALSE" }
}

/// Only the two roots the owner signed up for are kept (spec §12.2). Safari
/// measured 2026-12-13 carried 27 cookies for 7 other sites alongside its 8
/// YouTube ones: an imported jar is filtered, or the app quietly collects a
/// cookie jar it has no business holding.
fn keep_domain(domain: &str) -> bool {
    let host = domain.trim_start_matches('.').to_ascii_lowercase();
    host == "youtube.com"
        || host == "google.com"
        || host.ends_with(".youtube.com")
        || host.ends_with(".google.com")
}

fn is_data_line(line: &str) -> bool {
    let line = line.strip_suffix('\r').unwrap_or(line);
    !line.is_empty() && (!line.starts_with('#') || line.starts_with(HTTP_ONLY_PREFIX))
}

/// The file's own timestamp in Unix milliseconds, `0` when the system will not
/// say. Not a clock read: this is when the import wrote the file.
fn mtime_ms(path: &Path) -> i64 {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|written| written.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|since| i64::try_from(since.as_millis()).ok())
        .unwrap_or(0)
}

/// A scratch path in `dir`, unique within this process.
fn scratch(dir: &Path, base: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    dir.join(format!(
        "{base}.{}.{}.tmp",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Open a file that will hold cookies: created `0600` where the platform has
/// the notion (spec §12.2's hard requirement).
#[cfg(unix)]
fn create_private(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn create_private(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
}

/// Pin `0600`: creating with a mode leaves an already-existing file's mode
/// alone, and a scratch file can survive from a previous run.
#[cfg(unix)]
fn set_private(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn set_private(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// Claim `path` as an empty, private jar before the child opens it. The order
/// matters twice over: the library reads `--cookies` before it writes it, so the
/// placeholder has to be something it accepts (a zero-byte file fails the whole
/// run with "does not look like a Netscape format cookies file"), and a created
/// `0600` survives the child's `open(file, 'w')`. Measured 2026-12-13 with the
/// shipped binary: reserved first, Safari's import wrote 30 lines and the file
/// stayed `-rw-------`; not reserved, the same jar landed at `-rw-r--r--`.
fn reserve_private(path: &Path) -> io::Result<()> {
    let mut file = create_private(path)?;
    file.write_all(to_netscape(&[]).as_bytes())?;
    file.flush()
}

/// Install `rows` as the app's cookie file: scratch write, `0600`, rename.
fn write_cookies(dir: &Path, rows: &[CookieRow]) -> io::Result<()> {
    install_netscape(&scratch(dir, "cookies.write"), &cookies_path(dir), rows)
}

/// Write `rows` to `staging`, tighten it, then move it onto `dest`. Split out
/// from [`write_cookies`] so a test can hand it a name that already exists with
/// a looser mode, which the per-process scratch counter never does on its own.
fn install_netscape(staging: &Path, dest: &Path, rows: &[CookieRow]) -> io::Result<()> {
    let result = (|| -> io::Result<()> {
        let mut file = create_private(staging)?;
        // Pin `0600` before a byte of cookie lands: `OpenOptions::mode` only
        // applies to a file this call creates, and a scratch name can come back
        // from an earlier process (or a reused pid) with a looser mode. That the
        // call exists is pinned by the reused-name test below; that it sits
        // *before* the write is a window property — the mode while bytes are
        // landing — that nothing in this process can observe, so moving it after
        // `write_all` stays green. Keep it here anyway.
        set_private(staging)?;
        file.write_all(to_netscape(rows).as_bytes())?;
        // The rename below is atomic for the name, not for the bytes: without this
        // a power cut can leave `cookies.txt` present and truncated, the same
        // argument `store::write_json_atomic` makes for its own scratch. Also
        // unanchored, for the same reason as above: no test loses power.
        file.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(staging);
        return result;
    }
    if let Err(error) = fs::rename(staging, dest) {
        let _ = fs::remove_file(staging);
        return Err(error);
    }
    Ok(())
}

/// Turn one finished import run into an installed jar.
///
/// The cookie file is written before the page is fetched, so a readable jar
/// wins over a run that then failed on the network (measured 2026-12-13: exit 1,
/// `Unable to download webpage`, 25 cookies). One failure does not: a refused
/// key read leaves the browser's unencrypted leftovers behind (measured: 8
/// `PREF`-class rows out of 227 cookies for Chrome), and installing those would
/// trade a sign-in that works for one that does not while the panel says the
/// import succeeded.
fn install_imported(dir: &Path, staging: &Path, output: &RunOut) -> Result<usize, ImportError> {
    let failure = classify(&output.stderr, output.code);
    let rows = match read_jar(staging) {
        Ok(rows) => rows,
        // Nothing usable, and no complaint of its own: the browser is there but
        // was not signed in, which is the same next step for the user as never
        // having installed it (spec §12.1).
        Err(CookieError::NoCookies) => return Err(failure.unwrap_or(ImportError::NotInstalled)),
        Err(CookieError::BadRow(_)) | Err(CookieError::TooLarge) => {
            return Err(failure.unwrap_or(ImportError::Unknown));
        }
    };
    if failure == Some(ImportError::Refused) {
        return Err(ImportError::Refused);
    }
    write_cookies(dir, &rows)
        .map(|()| rows.len())
        .map_err(|error| {
            log::debug!("account: could not install the imported cookies: {error}");
            ImportError::Unknown
        })
}

/// The jar one import run left behind, under the same caps as the manual path.
/// `NoCookies` also covers "there was no file at all".
fn read_jar(staging: &Path) -> Result<Vec<CookieRow>, CookieError> {
    let meta = fs::metadata(staging).map_err(|_| CookieError::NoCookies)?;
    if meta.len() > MAX_COOKIE_BYTES as u64 {
        return Err(CookieError::TooLarge);
    }
    let text = fs::read_to_string(staging).map_err(|_| CookieError::NoCookies)?;
    parse_netscape(&text)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    const VALID: &str = include_str!("../tests/fixtures/cookies-youtube.txt");
    const MALFORMED: &str = include_str!("../tests/fixtures/cookies-malformed.txt");

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "medioloader-account-{}-{}-{}",
            tag,
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn set_modified(path: &Path, at_ms: u64) {
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_times(
            fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH + Duration::from_millis(at_ms)),
        )
        .unwrap();
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// A stand-in for the bundled binary: a shell script that answers like the
    /// real one does for one measured shape.
    #[cfg(unix)]
    fn fake_engine(dir: &Path, script: &str) -> BinPaths {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let ytdlp = bin.join("yt-dlp");
        fs::write(&ytdlp, script).unwrap();
        fs::set_permissions(&ytdlp, fs::Permissions::from_mode(0o755)).unwrap();
        BinPaths {
            dir: bin.clone(),
            ytdlp,
            qjs: bin.join("qjs"),
            ffmpeg: bin.join("ffmpeg"),
        }
    }

    #[test]
    fn chrome_is_the_default_and_every_choice_has_its_cli_arg() {
        assert_eq!(BrowserChoice::default(), BrowserChoice::Chrome);
        let expected = [
            (BrowserChoice::Chrome, "chrome", "Chrome"),
            (BrowserChoice::Edge, "edge", "Edge"),
            (BrowserChoice::Brave, "brave", "Brave"),
            (BrowserChoice::Chromium, "chromium", "Chromium"),
            (BrowserChoice::Safari, "safari", "Safari"),
        ];
        assert_eq!(
            BrowserChoice::all(),
            expected.map(|(browser, _, _)| browser)
        );
        for (browser, arg, label) in expected {
            assert_eq!(browser.as_arg(), arg);
            assert_eq!(browser.as_label(), label);
        }
    }

    #[test]
    fn firefox_is_not_a_choice_any_more() {
        for browser in BrowserChoice::all() {
            assert_ne!(browser.as_arg(), "firefox");
            assert!(!browser.as_label().eq_ignore_ascii_case("firefox"));
            assert!(!format!("{browser:?}").eq_ignore_ascii_case("firefox"));
        }
    }

    #[test]
    fn import_args_has_no_playlist_and_writes_file() {
        let out = Path::new("/data/cookies.txt");
        let args = import_args(BrowserChoice::Chrome, out);

        for flag in [
            "--ignore-config",
            "--no-playlist",
            "--simulate",
            "--skip-download",
        ] {
            assert!(
                args.iter().any(|arg| arg == flag),
                "{flag} missing: {args:?}"
            );
        }
        let browser = args
            .iter()
            .position(|arg| arg == "--cookies-from-browser")
            .expect("--cookies-from-browser");
        assert_eq!(args[browser + 1], "chrome");

        let cookies: Vec<&String> = args
            .iter()
            .enumerate()
            .filter(|(index, arg)| {
                *arg == "--cookies" || (*index > 0 && args[index - 1] == "--cookies")
            })
            .map(|(_, arg)| arg)
            .collect();
        assert_eq!(cookies.len(), 2, "{args:?}");
        assert_eq!(cookies[1], "/data/cookies.txt");

        assert_eq!(args.last().unwrap(), IMPORT_URL);
    }

    #[test]
    fn import_args_carries_no_batch_flags() {
        for browser in BrowserChoice::all() {
            let args = import_args(browser, Path::new("/tmp/c.txt"));
            for banned in [
                "--playlist-items",
                "--yes-playlist",
                "--flat-playlist",
                "--download-archive",
                "--batch-file",
                "--write-info-json",
                "--dump-json",
                "-J",
                "-a",
            ] {
                assert!(
                    !args.iter().any(|arg| arg == banned),
                    "{banned} in {args:?}"
                );
            }
            assert_eq!(
                args.iter().filter(|arg| *arg == "--cookies").count(),
                1,
                "{args:?}"
            );
        }
    }

    #[test]
    fn parse_netscape_accepts_valid_and_drops_other_domains() {
        let rows = parse_netscape(VALID).unwrap();
        assert_eq!(rows.len(), 5, "{rows:?}");

        let domains: Vec<&str> = rows.iter().map(|row| row.domain.as_str()).collect();
        assert_eq!(
            domains,
            [
                ".youtube.com",
                ".youtube.com",
                ".youtube.com",
                ".google.com",
                "youtube.com",
            ]
        );

        assert_eq!(rows[0].name, "CONSENT");
        assert_eq!(rows[0].value, "WAQIAQgCEAEiAwgC");
        assert_eq!(rows[0].path, "/");
        assert_eq!(rows[0].expires, 1_893_456_000);
        assert!(rows[0].include_subdomains);
        assert!(!rows[0].secure);
        assert!(!rows[0].http_only);

        assert!(rows[1].http_only, "the #HttpOnly_ prefix must be split off");
        assert!(rows[1].secure);

        assert_eq!(rows[3].domain, ".google.com");
        assert_eq!(rows[4].path, "/watch");
        assert!(!rows[4].include_subdomains);

        let text = to_netscape(&rows);
        let again = parse_netscape(&text).unwrap();
        assert_eq!(again, rows);
        for row in &rows {
            for dropped in ["example.com", "localhost", "gitee.com", "notyoutube"] {
                assert!(!row.domain.contains(dropped), "{row:?}");
            }
        }
    }

    #[test]
    fn parse_netscape_rejects_malformed_line_counts() {
        assert_eq!(parse_netscape(MALFORMED), Err(CookieError::BadRow(4)));

        let eight = ".youtube.com\tTRUE\t/\tFALSE\t0\tA\tb\tc\n";
        assert_eq!(parse_netscape(eight), Err(CookieError::BadRow(1)));

        let bad_flag = ".youtube.com\tMAYBE\t/\tFALSE\t0\tA\tb\n";
        assert_eq!(parse_netscape(bad_flag), Err(CookieError::BadRow(1)));

        let bad_expiry = ".youtube.com\tTRUE\t/\tFALSE\tyesterday\tA\tb\n";
        assert_eq!(parse_netscape(bad_expiry), Err(CookieError::BadRow(1)));

        let empty_domain = "\tTRUE\t/\tFALSE\t0\tA\tb\n";
        assert_eq!(parse_netscape(empty_domain), Err(CookieError::BadRow(1)));

        let empty_name = ".youtube.com\tTRUE\t/\tFALSE\t0\t\tb\n";
        assert_eq!(parse_netscape(empty_name), Err(CookieError::BadRow(1)));

        let all_tabs = "\t\t\t\t\t\t\n";
        assert_eq!(parse_netscape(all_tabs), Err(CookieError::BadRow(1)));
    }

    #[test]
    fn parse_netscape_never_panics_on_noise() {
        let cases = [
            "",
            "\r\n\r\n",
            "\u{0}\u{1}\u{2}",
            "only-one-line-no-tabs",
            ".youtube.com\tTRUE\t/\tTRUE\t0\tA\tb",
            "\t\t\t\t\t\t\t",
        ];
        for case in cases {
            let _ = parse_netscape(case);
        }
        let long = "a".repeat(10_000);
        assert_eq!(parse_netscape(&long), Err(CookieError::BadRow(1)));
        assert_eq!(parse_netscape("\r\n\r\n"), Err(CookieError::NoCookies));
        assert_eq!(parse_netscape(cases[4]).unwrap().len(), 1);
    }

    #[test]
    fn parse_netscape_handles_crlf_http_only_and_the_domain_boundary() {
        let text = "# a comment\r\n\r\n\
                    .youtube.com\tTRUE\t/\tTRUE\t0\tA\tb\r\n\
                    #HttpOnly_.google.com\tTRUE\t/\tTRUE\t0\tC\td\r\n\
                    www.youtube.co.uk\tFALSE\t/\tFALSE\t0\tE\tf\r\n\
                    .google.com.cn\tFALSE\t/\tFALSE\t0\tG\th\r\n";
        let rows = parse_netscape(text).unwrap();
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0].domain, ".youtube.com");
        assert!(rows[1].http_only);
        assert_eq!(rows[1].domain, ".google.com");
    }

    #[test]
    fn cookie_count_counts_only_data_rows() {
        let dir = temp_dir("count");
        assert_eq!(cookie_count(&dir.join(COOKIES_FILE)), 0);

        let path = dir.join("export.txt");
        fs::write(&path, VALID).unwrap();
        // Nine data rows: the five kept and the four dropped still count as
        // rows of the file.
        assert_eq!(cookie_count(&path), 9);

        let headers = dir.join("headers.txt");
        fs::write(&headers, "# Netscape HTTP Cookie File\n\n").unwrap();
        assert_eq!(cookie_count(&headers), 0);
    }

    #[test]
    fn import_status_reports_rows_and_the_files_own_time() {
        let dir = temp_dir("status");
        assert_eq!(import_status(&dir), ImportStatus::None);

        assert_eq!(import_file(&dir, VALID).unwrap(), 5);
        let path = cookies_path(&dir);
        set_modified(&path, 1_700_000_000_123);
        assert_eq!(
            import_status(&dir),
            ImportStatus::Loaded {
                rows: 5,
                at_ms: 1_700_000_000_123,
            }
        );

        fs::write(&path, "# Netscape HTTP Cookie File\n\n").unwrap();
        assert_eq!(import_status(&dir), ImportStatus::None);
    }

    #[test]
    fn clear_removes_the_file_and_reports_none() {
        let dir = temp_dir("clear");
        import_file(&dir, VALID).unwrap();
        assert!(matches!(import_status(&dir), ImportStatus::Loaded { .. }));

        clear(&dir).unwrap();
        assert_eq!(import_status(&dir), ImportStatus::None);
        assert!(!cookies_path(&dir).exists());

        // Clearing twice is not an error (spec §12.2's button is idempotent).
        clear(&dir).unwrap();
        assert!(names_in(&dir).is_empty(), "{:?}", names_in(&dir));
    }

    #[cfg(unix)]
    #[test]
    fn cookie_file_mode_is_0600_on_unix() {
        let dir = temp_dir("mode");
        import_file(&dir, VALID).unwrap();
        let path = cookies_path(&dir);
        assert_eq!(mode(&path), 0o600);
        assert_eq!(names_in(&dir), vec![COOKIES_FILE.to_string()]);
    }

    #[test]
    fn manual_import_rejects_a_malformed_file_without_touching_the_old_one() {
        let dir = temp_dir("malformed");
        assert_eq!(import_file(&dir, VALID).unwrap(), 5);
        let before = fs::read(cookies_path(&dir)).unwrap();

        assert_eq!(
            import_file(&dir, MALFORMED),
            Err(FileImportError::BadRow(4))
        );
        assert_eq!(fs::read(cookies_path(&dir)).unwrap(), before);

        let other_sites = ".example.com\tTRUE\t/\tFALSE\t0\tsid\tx\n";
        assert_eq!(
            import_file(&dir, other_sites),
            Err(FileImportError::NoCookies)
        );
        assert_eq!(fs::read(cookies_path(&dir)).unwrap(), before);
    }

    #[test]
    fn a_picked_file_is_size_checked_and_read_before_parsing() {
        let dir = temp_dir("picked");
        let picked = dir.join("export.txt");
        fs::write(&picked, VALID).unwrap();
        assert_eq!(import_path(&dir, &picked), Ok(5));

        let missing = dir.join("not-there.txt");
        assert_eq!(import_path(&dir, &missing), Err(FileImportError::Read));

        // One byte past the module's cap: refused from metadata, never read.
        let big = dir.join("huge.txt");
        fs::File::create(&big)
            .unwrap()
            .set_len((MAX_COOKIE_BYTES + 1) as u64)
            .unwrap();
        assert_eq!(import_path(&dir, &big), Err(FileImportError::TooLarge));

        // Neither rejected pick touched the jar the first one installed.
        assert_eq!(
            import_status(&dir),
            ImportStatus::Loaded {
                rows: 5,
                at_ms: mtime_ms(&cookies_path(&dir)),
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn failed_browser_import_keeps_the_previous_file_and_names_the_reason() {
        let dir = temp_dir("failed");
        import_file(&dir, VALID).unwrap();
        let before = fs::read(cookies_path(&dir)).unwrap();

        // The measured 2026-12-13 shape for a browser that is not installed.
        let script = "#!/bin/sh\n\
                      echo \"ERROR: could not find chrome cookies database in '/Users/x/Library/Application Support/Google/Chrome'\" >&2\n\
                      exit 1\n";
        let bins = fake_engine(&dir, script);
        assert_eq!(
            import_from_browser(
                BrowserChoice::Chrome,
                &bins,
                &dir,
                std::time::Duration::from_secs(20)
            ),
            Err(ImportError::NotInstalled)
        );
        assert_eq!(fs::read(cookies_path(&dir)).unwrap(), before);
        assert_eq!(
            names_in(&dir),
            vec!["bin".to_string(), COOKIES_FILE.to_string()]
        );
    }

    #[cfg(unix)]
    #[test]
    fn successful_browser_import_filters_domains_and_installs_the_file() {
        let dir = temp_dir("success");
        let fixture = format!(
            "{}/tests/fixtures/cookies-youtube.txt",
            env!("CARGO_MANIFEST_DIR")
        );
        let script = format!(
            "#!/bin/sh\n\
             prev=\"\"\n\
             target=\"\"\n\
             for arg in \"$@\"; do\n\
               if [ \"$prev\" = \"--cookies\" ]; then target=\"$arg\"; fi\n\
               prev=\"$arg\"\n\
             done\n\
             cat '{fixture}' > \"$target\"\n\
             echo 'Extracted 9 cookies from chrome' >&2\n\
             echo 'ERROR: [youtube:tab] Unable to download webpage' >&2\n\
             exit 1\n"
        );
        let bins = fake_engine(&dir, &script);
        let rows = import_from_browser(
            BrowserChoice::Chrome,
            &bins,
            &dir,
            std::time::Duration::from_secs(20),
        )
        .unwrap();

        // The page fetch failed, but the jar was read first: the file wins.
        assert_eq!(rows, 5);
        assert_eq!(
            import_status(&dir),
            ImportStatus::Loaded {
                rows: 5,
                at_ms: file_mtime_ms(&cookies_path(&dir)),
            }
        );
        let text = fs::read_to_string(cookies_path(&dir)).unwrap();
        assert!(!text.contains("example.com"), "{text}");
        assert!(!text.contains("localhost"), "{text}");
        assert!(text.contains(".youtube.com"));
        assert_eq!(mode(&cookies_path(&dir)), 0o600);
        assert_eq!(
            names_in(&dir),
            vec!["bin".to_string(), COOKIES_FILE.to_string()]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_browser_read_that_hangs_is_refused() {
        let dir = temp_dir("hang");
        let bins = fake_engine(&dir, "#!/bin/sh\nexec sleep 30\n");
        let started = std::time::Instant::now();
        assert_eq!(
            import_from_browser(
                BrowserChoice::Safari,
                &bins,
                &dir,
                std::time::Duration::from_millis(150)
            ),
            Err(ImportError::Refused)
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the run must not wait for the sleeping child"
        );
        assert_eq!(import_status(&dir), ImportStatus::None);
        assert_eq!(names_in(&dir), vec!["bin".to_string()]);
    }

    #[test]
    fn classify_maps_every_measured_shape() {
        // Measured 2026-12-13 on this machine (yt-dlp 2026.12.10, macOS 14).
        let not_installed = [
            "ERROR: could not find chromium cookies database in '/Users/snack/Library/Application Support/Chromium'",
            "ERROR: could not find edge cookies database in \"/Users/snack/Library/Application Support/Microsoft Edge\"",
            "ERROR: could not find brave cookies database in \"/Users/snack/Library/Application Support/BraveSoftware/Brave-Browser\"",
            "ERROR: could not find safari cookies database",
            "ERROR: custom safari cookies database not found",
        ];
        for text in not_installed {
            assert_eq!(classify(text, 1), Some(ImportError::NotInstalled), "{text}");
        }

        let refused = [
            "ERROR: [Errno 13] Permission denied: '/tmp/ml-t18/safari-noread'",
            "ERROR: [Errno 1] Operation not permitted: '/Users/x/Library/Containers/com.apple.Safari/Data/Library/Cookies/Cookies.binarycookies'",
            "WARNING: find-generic-password failed",
            "ERROR: Failed to decrypt with DPAPI. See  https://github.com/yt-dlp/yt-dlp/issues/10927  for more info",
        ];
        for text in refused {
            assert_eq!(classify(text, 1), Some(ImportError::Refused), "{text}");
        }

        // Measured: exit 0, the keychain key was unavailable, 219 of 227
        // cookies could not be decrypted.
        let keyless = "WARNING: cannot decrypt v10 cookies: no key found\n\
                       Extracted 0 cookies from chrome (219 could not be decrypted)";
        assert_eq!(classify(keyless, 0), Some(ImportError::Refused));

        let running = [
            "ERROR: Could not copy Chrome cookie database. See  https://github.com/yt-dlp/yt-dlp/issues/7271  for more info",
            "ERROR: database is locked",
            "ERROR: unable to open database file",
        ];
        for text in running {
            assert_eq!(
                classify(text, 1),
                Some(ImportError::BrowserRunning),
                "{text}"
            );
        }

        // Measured: --proxy to a closed port after the jar was written.
        let network = "WARNING: [youtube:tab] recommended: Unable to download webpage: \
                       ('Unable to connect to proxy', NewConnectionError('[Errno 61] Connection refused'))\n\
                       ERROR: [youtube:tab] recommended: Unable to download API page: [Errno 61] Connection refused\n\
                       please report this issue on  https://github.com/yt-dlp/yt-dlp/issues?q= ; \
                       Confirm you are on the latest version using yt-dlp -U";
        assert_eq!(classify(network, 1), Some(ImportError::Network));

        // Measured success tails.
        assert_eq!(
            classify(
                "[youtube:tab] Playlist recommended: Downloading 0 items\n[download] Finished downloading playlist: recommended",
                0
            ),
            None
        );
        assert_eq!(classify("Extracted 8 cookies from chromium", 0), None);

        assert_eq!(
            classify("Segmentation fault", 139),
            Some(ImportError::Unknown)
        );
    }

    #[test]
    fn browser_failure_sentences_are_three_distinct_keys_that_name_no_tool() {
        let three = [
            ImportError::NotInstalled,
            ImportError::BrowserRunning,
            ImportError::Refused,
        ];
        let keys: HashSet<&str> = three.iter().map(|error| error.t_key()).collect();
        assert_eq!(keys.len(), 3);
        for key in &keys {
            assert!(key.starts_with("account.failed."), "{key}");
        }
        for error in [
            ImportError::NotInstalled,
            ImportError::BrowserRunning,
            ImportError::Refused,
            ImportError::Network,
            ImportError::Unknown,
        ] {
            let text = error.to_string();
            assert!(!text.is_empty());
            for tool in ["yt-dlp", "ffmpeg", "qjs", "deno", "python"] {
                assert!(!text.to_lowercase().contains(tool), "{text}");
            }
        }
        for error in [
            FileImportError::BadRow(7),
            FileImportError::NoCookies,
            FileImportError::Read,
            FileImportError::Write("disk is full".to_string()),
        ] {
            let text = error.to_string();
            for tool in ["yt-dlp", "ffmpeg", "qjs", "deno"] {
                assert!(!text.to_lowercase().contains(tool), "{text}");
            }
        }
    }

    #[test]
    fn every_key_used_here_exists_in_both_catalogues() {
        fn catalogue_keys(yaml: &str) -> HashSet<String> {
            let mut keys = HashSet::new();
            let mut path: Vec<(usize, String)> = Vec::new();
            for line in yaml.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                let indent = line.len() - line.trim_start().len();
                let Some((name, value)) = trimmed.split_once(':') else {
                    continue;
                };
                while path.last().is_some_and(|(top, _)| *top >= indent) {
                    path.pop();
                }
                if value.trim().is_empty() {
                    path.push((indent, name.trim().to_string()));
                } else {
                    let mut key = String::new();
                    for (_, part) in &path {
                        key.push_str(part);
                        key.push('.');
                    }
                    key.push_str(name.trim());
                    keys.insert(key);
                }
            }
            keys
        }

        let used = [
            ImportError::NotInstalled.t_key(),
            ImportError::BrowserRunning.t_key(),
            ImportError::Refused.t_key(),
            FileImportError::BadRow(1).t_key(),
            FileImportError::NoCookies.t_key(),
            FileImportError::TooLarge.t_key(),
            FileImportError::Read.t_key(),
            FileImportError::Write(String::new()).t_key(),
        ];
        for yaml in [
            include_str!("../locales/en.yml"),
            include_str!("../locales/zh-CN.yml"),
        ] {
            let keys = catalogue_keys(yaml);
            for key in used {
                assert!(keys.contains(key), "{key} is missing");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_refused_run_never_replaces_a_working_cookie_file() {
        let dir = temp_dir("refused");
        assert_eq!(import_file(&dir, VALID).unwrap(), 5);
        let before = fs::read(cookies_path(&dir)).unwrap();

        // R18's repro of the measured 2026-12-13 Chrome shape: exit 0, the
        // Keychain key withheld, and one unencrypted row that parses fine.
        let script = "#!/bin/sh\n\
                      prev=\"\"\n\
                      target=\"\"\n\
                      for arg in \"$@\"; do\n\
                        if [ \"$prev\" = \"--cookies\" ]; then target=\"$arg\"; fi\n\
                        prev=\"$arg\"\n\
                      done\n\
                      cat > \"$target\" <<'MLJAR'\n\
                      # Netscape HTTP Cookie File\n\
                      \n\
                      .youtube.com\tTRUE\t/\tFALSE\t1893456000\tPREF\tsession-only\n\
                      MLJAR\n\
                      echo 'WARNING: cannot decrypt v10 cookies: no key found' >&2\n\
                      echo 'Extracted 1 cookies from chrome (219 could not be decrypted)' >&2\n";
        let bins = fake_engine(&dir, script);
        assert_eq!(
            import_from_browser(BrowserChoice::Chrome, &bins, &dir, Duration::from_secs(20)),
            Err(ImportError::Refused)
        );
        // The sign-in that worked is still the installed one.
        assert_eq!(fs::read(cookies_path(&dir)).unwrap(), before);
        assert_eq!(cookie_count(&cookies_path(&dir)), 5);
    }

    #[cfg(unix)]
    #[test]
    fn the_import_scratch_is_never_world_readable() {
        let dir = temp_dir("scratch-mode");
        let mode_file = dir.join("mode.txt");
        let head_file = dir.join("head.txt");
        let fixture = format!(
            "{}/tests/fixtures/cookies-youtube.txt",
            env!("CARGO_MANIFEST_DIR")
        );
        // The child answers like the library: it opens the `--cookies` name for
        // writing (which keeps an existing file's mode) and reports what mode
        // that file had.
        let script = format!(
            "#!/bin/sh\n\
             prev=\"\"\n\
             target=\"\"\n\
             for arg in \"$@\"; do\n\
               if [ \"$prev\" = \"--cookies\" ]; then target=\"$arg\"; fi\n\
               prev=\"$arg\"\n\
             done\n\
             ls -ld \"$target\" 2>/dev/null | awk '{{print $1}}' > '{}'\n\
             head -n 1 \"$target\" 2>/dev/null > '{}'\n\
             cat '{}' > \"$target\"\n\
             ls -ld \"$target\" | awk '{{print $1}}' >> '{}'\n\
             echo 'Extracted 9 cookies from chrome' >&2\n",
            mode_file.display(),
            head_file.display(),
            fixture,
            mode_file.display(),
        );
        let bins = fake_engine(&dir, &script);
        assert_eq!(
            import_from_browser(BrowserChoice::Chrome, &bins, &dir, Duration::from_secs(20))
                .unwrap(),
            5
        );
        // Before the child opens the name, and after its `open(..., 'w')` has
        // run: an existing file keeps its mode, so the reservation holds for the
        // whole window the unfiltered jar is on disk.
        let marks = fs::read_to_string(&mode_file).unwrap();
        let seen: Vec<&str> = marks.lines().map(str::trim).collect();
        assert_eq!(
            seen,
            vec!["-rw-------", "-rw-------"],
            "the unfiltered jar sat at {marks:?} while the run was up"
        );
        // The library also loads `--cookies` before it writes it, and refuses a
        // file that does not open with its magic line: the reservation has to be a
        // real empty jar, or it breaks the very import it protects (measured with
        // the shipped binary, 2026-12-13: a zero-byte placeholder ends the run with
        // "does not look like a Netscape format cookies file").
        let head = fs::read_to_string(&head_file).unwrap();
        assert_eq!(head.trim(), "# Netscape HTTP Cookie File", "{head:?}");
    }

    #[test]
    fn the_import_scratch_names_are_reclaimable() {
        // `.tmp` is not enough: only the store's own scratch shape comes back
        // with `sweep_stale`, and a stranded import jar is plaintext cookies.
        let dir = temp_dir("reclaim");
        for base in ["cookies.import", "cookies.write"] {
            let path = scratch(&dir, base);
            fs::write(&path, "cookies").unwrap();
            set_modified(&path, 0);
            crate::store::sweep_stale(&dir);
            assert!(
                !path.exists(),
                "{} is never reclaimed by store::sweep_stale",
                path.display()
            );
        }
    }

    #[test]
    fn a_bom_does_not_make_a_windows_reexport_unusable() {
        let text = format!("\u{FEFF}{VALID}");
        assert_eq!(parse_netscape(&text).unwrap().len(), 5);
    }

    #[test]
    fn session_and_fractional_expiry_fields_stay_readable() {
        // curl leaves the expiry empty for a session cookie and some exporters
        // write a fraction; the library reads both, so refusing them would turn
        // a usable export into "not a cookies file".
        let text = ".youtube.com\tTRUE\t/\tTRUE\t\tSID\tblank\n\
                    .youtube.com\tTRUE\t/\tTRUE\t1893456000.75\tSPLIT\tfractional\n";
        let rows = parse_netscape(text).unwrap();
        assert_eq!(rows[0].expires, 0);
        assert_eq!(rows[1].expires, 1_893_456_000);
        assert_eq!(
            parse_netscape(".youtube.com\tTRUE\t/\tTRUE\t-5\tA\tb\n"),
            Err(CookieError::BadRow(1))
        );
        assert_eq!(
            parse_netscape(".youtube.com\tTRUE\t/\tTRUE\t1e5\tA\tb\n"),
            Err(CookieError::BadRow(1))
        );
    }

    #[test]
    fn an_export_larger_than_any_browser_can_write_is_refused() {
        let dir = temp_dir("huge");
        // A megabyte of rows is not a YouTube sign-in whatever the user picked in
        // the file dialog. 500 rows stays under the row cap, so this can only be
        // the size guard: the file is refused before it is held in memory.
        let mut text = String::from("# Netscape HTTP Cookie File\n");
        for index in 0..500 {
            text.push_str(&format!(
                ".youtube.com\tTRUE\t/\tTRUE\t1893456000\tn{index}\t{}\n",
                "v".repeat(4_096)
            ));
        }
        assert!(text.len() > MAX_COOKIE_BYTES, "{}", text.len());
        assert_eq!(import_file(&dir, &text), Err(FileImportError::TooLarge));
        assert_eq!(import_status(&dir), ImportStatus::None);
        assert!(names_in(&dir).is_empty(), "{:?}", names_in(&dir));
    }

    #[test]
    fn more_rows_than_a_browser_keeps_is_refused() {
        let mut text = String::from("# Netscape HTTP Cookie File\n");
        for index in 0..=MAX_COOKIE_ROWS {
            text.push_str(&format!(".youtube.com\tTRUE\t/\tTRUE\t0\tn{index}\tv\n"));
        }
        assert_eq!(parse_netscape(&text), Err(CookieError::TooLarge));
    }

    #[cfg(unix)]
    #[test]
    fn a_reused_scratch_name_is_tightened_before_it_holds_cookies() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("reused");
        let staging = dir.join("cookies.write.4242.0.tmp");
        // An older process, or a recycled pid, can leave this name at 0644.
        // `OpenOptions::mode` cannot change a file that already exists, so the
        // tightening has to be its own call and it has to come first.
        fs::write(&staging, "leftover").unwrap();
        fs::set_permissions(&staging, fs::Permissions::from_mode(0o644)).unwrap();
        let rows = parse_netscape(VALID).unwrap();
        install_netscape(&staging, &cookies_path(&dir), &rows).unwrap();
        assert_eq!(mode(&cookies_path(&dir)), 0o600);
        assert!(!staging.exists());
    }

    fn file_mtime_ms(path: &Path) -> i64 {
        let modified = fs::metadata(path).unwrap().modified().unwrap();
        i64::try_from(
            modified
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap()
    }
}
