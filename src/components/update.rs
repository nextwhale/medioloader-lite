// SPDX-License-Identifier: GPL-3.0-only
//! Checking and downloading updates for the three bundled binaries
//! (spec §9.2).
//!
//! # No backend, no HTTP crate, no REST API
//!
//! Every request is the system `curl` through [`crate::proc`], the same
//! discipline [`crate::updater`] uses for the app's own update probe and
//! `scripts/fetch-components.sh` uses at build time (spec §9.2). GitHub's
//! REST API rate-limits an unauthenticated shared IP after a handful of
//! calls, which would make the button fail for a whole household at once,
//! so the two web endpoints do the work instead:
//!
//! - `HEAD https://github.com/<repo>/releases/latest` answers with a 302
//!   whose `Location` (what `curl -w '%{url_effective}'` reports) ends in
//!   `/releases/tag/<tag>`. **The channel is the repository, not the
//!   endpoint**: `releases/latest` skips prereleases, so asking the stable
//!   repository can never return a nightly tag, and the nightly repository's
//!   own latest release *is* the nightly build. Verified against both repos
//!   on 2026-12-13; no atom feed is needed.
//! - `GET https://github.com/<repo>/releases/expanded_assets/<tag>` is the
//!   HTML that lists a release's assets, so it answers "is there a build for
//!   this machine" without a second request.
//!
//! The verification value comes from the upstream's own checksum file when the
//! release ships one (`SHA2-256SUMS`, spec §9.2), and from GitHub's digest for
//! the asset otherwise: quickjs-ng and ffmpeg-static publish no checksum file,
//! so [digest_for] is the only source for those two. Both are GitHub's hosts,
//! and the digests are what `scripts/fetch-components.sh` records.
//!
//! The user-agent is `<product>/<version>` (spec §9.2), and both hosts are
//! GitHub's: no telemetry, no mirror, no other domain.
//!
//! # Downloads are manual; checks also run on a schedule
//!
//! A download happens only when「下载更新」is pressed: an open-source app silently
//! pulling 40 MB binaries is the reputational accident spec §9.2 names. Checking
//! is different, and the spec asks for it (§9.2's 后台策略): [`sweep`] runs once
//! ten seconds after launch and then every 24 hours, and its whole output is the
//! row's version text plus one dot on the gear — ask, never fetch.
//!
//! The buttons stay the only way anything is written to `bin/`.
//!
//! A check that cannot reach GitHub keeps the previous result, keeps its
//! button, and opens nothing (plan Task 17, Review Focus 4): the row says
//! the check failed and still shows the last version it learned.
//!
//! # Replacing a running binary
//!
//! The protocol spec §9.2 states, in order: `curl` writes `bin/<name>.part`,
//! the file is hashed with the platform's own tool (`sha256sum` /
//! `shasum -a 256` / `certutil -hashfile`: no crypto dependency joins the
//! binary, spec §12.1's "no new dependency" rule), it is then run once —
//! `--version` / `-version` — and only a file that hashed right **and**
//! started is renamed over the live name. Anything else deletes the part, so
//! the name the download queue executes never holds a half-written or
//! unrunnable binary, and the old copy needs no rollback.
//!
//! A release whose digest could not be read is never offered for download,
//! and a machine whose hash tool is missing refuses the install rather than
//! skipping the check.
//!
//! Windows cannot rename over a running `.exe`: after five tries 1.5 s apart
//! the verified part stays where it is and [`finish_pending`] swaps it in at
//! the next start — the "重启后生效" sentence spec §9.2 asks for.
//!
//! # Tests
//!
//! The fetcher is the [`Fetch`] trait, so the parsing and the state machine
//! run against saved release pages (in `tests/fixtures/`) with no network,
//! exactly as [`crate::updater`] drives its probe against a loopback server.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nsh_core::prelude::{Owner, Signal, blocking, spawn, timer};
use serde::{Deserialize, Serialize};

use super::{COMPONENTS, Comp, make_executable};
use crate::proc;
use crate::store;
use crate::updater::unix_ms;

/// The file the last checks' results sit in, under the data directory.
pub const STATE_FILE: &str = "component-updates.json";

/// One metadata request's deadline. Both pages are small, so a slow answer
/// is treated as a failed one rather than a blocked settings page.
const META_TIMEOUT: Duration = Duration::from_secs(20);

/// One component download's deadline. ffmpeg-static is ~30 MB; `curl` kills
/// itself at the limit and the row says the download did not finish.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(900);

/// How often the in-flight download reports the size it reached.
const PROGRESS_PERIOD: Duration = Duration::from_millis(150);

/// One file's hash, from the platform tool. 80 MB hashes in well under this.
const HASH_TIMEOUT: Duration = Duration::from_secs(60);

/// The smoke test's own deadline: `--version` answers in a fraction of a
/// second, and a build that does not is a build not to install (spec §9.2).
const SMOKE_TIMEOUT: Duration = Duration::from_secs(30);

/// yt-dlp's release channels (spec §9.2: nightly is both the default and
/// what the package ships, because stable "is often broken by site changes"
/// upstream). Only this component has a choice; the other two repos publish
/// one line each.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Nightly,
    Stable,
}

impl Channel {
    /// The repository the channel publishes from.
    pub const fn repo(self) -> &'static str {
        match self {
            Channel::Nightly => "yt-dlp/yt-dlp-nightly-builds",
            Channel::Stable => "yt-dlp/yt-dlp",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            Channel::Nightly => "settings.components.channel_nightly",
            Channel::Stable => "settings.components.channel_stable",
        }
    }

    /// A stable id for headless UI tests; not shown to users.
    pub const fn test_id(self) -> &'static str {
        match self {
            Channel::Nightly => "component-channel-nightly",
            Channel::Stable => "component-channel-stable",
        }
    }
}

/// The upstream a component's updates come from (spec §9.2's table).
pub fn repo(comp: Comp, channel: Channel) -> &'static str {
    match comp {
        Comp::Ytdlp => channel.repo(),
        Comp::Qjs => "quickjs-ng/quickjs",
        Comp::Ffmpeg => "eugeneware/ffmpeg-static",
    }
}

/// The row's slot in every list the page keeps, in [`Comp::all`] order.
pub fn index_of(comp: Comp) -> usize {
    match comp {
        Comp::Ytdlp => 0,
        Comp::Qjs => 1,
        Comp::Ffmpeg => 2,
    }
}

/// This machine, as the upstream asset tables name it.
///
/// A value rather than `env::consts` reads inside the parsers so a test can
/// ask "what would this release page mean on a Windows arm64 machine".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub os: &'static str,
    pub arch: &'static str,
}

impl Target {
    pub const fn host() -> Self {
        Self {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
        }
    }
}

/// What one component's last successful check learned.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    /// The upstream tag, which is also what the row shows as the version
    /// (`2026.12.12.235104`, `v0.18.0`, `b6.1.1`).
    pub tag: String,
    /// The asset for this machine, or `None` when the release has none.
    pub asset: Option<String>,
    /// The digest the release page printed for that asset.
    pub sha256: Option<String>,
    /// When this was learned (`unix_ms`); 0 when never.
    pub checked_at_ms: u64,
}

/// The last checks, as they survive a restart.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub channel: Channel,
    /// Keyed by [`Comp::prefix`], so the file stays readable if a component
    /// is added or dropped.
    pub records: BTreeMap<String, Record>,
}

impl State {
    pub fn record(&self, comp: Comp) -> Option<&Record> {
        self.records
            .get(comp.prefix())
            .filter(|record| !record.tag.is_empty())
    }

    /// Point yt-dlp at another channel. The tag learned under the old one is
    /// dropped, because it is not this channel's answer (spec §9.2 keeps the
    /// two channels separate); the other components publish one line each and
    /// keep what they learned.
    pub fn set_channel(&mut self, channel: Channel) {
        if self.channel == channel {
            return;
        }
        self.channel = channel;
        self.records.remove(Comp::Ytdlp.prefix());
    }
}

/// What a row can say about a component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowStatus {
    /// No check has ever succeeded.
    Never,
    /// The installed copy is the release the channel points at.
    UpToDate,
    /// A newer release exists (and, when [`Row::sha256`] is set, can be
    /// verified after download).
    Update,
    /// The release has no asset for this OS and architecture, so there is
    /// nothing to update to here (spec §9.2's "此平台暂无发布版本").
    NoAsset,
}

/// One row of the settings page's component list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub comp: Comp,
    /// What `bin/<name>.version` says, or the compiled table.
    pub local: String,
    /// The tag the last check resolved, until a newer check replaces it.
    pub latest: Option<String>,
    pub sha256: Option<String>,
    pub checked_at_ms: u64,
    pub status: RowStatus,
    /// The last attempt could not reach or read GitHub. The other fields
    /// still hold the previous result.
    pub failed: bool,
}

impl Row {
    /// Whether the row may offer a download: a newer release whose digest
    /// the release page printed.
    pub fn downloadable(&self) -> bool {
        self.status == RowStatus::Update && self.sha256.is_some()
    }
}

/// Why a download stopped, each with the sentence the row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallStop {
    /// Nothing newer to fetch.
    NoUpdate,
    /// The digest could not be established or checked: the release printed
    /// none for this asset, or the platform's hash tool was not there.
    Unverifiable,
    /// `curl` was missing, the network failed, or the deadline passed.
    Download,
    /// The bytes did not hash to the release's digest; the part was deleted.
    BadSha,
    /// The file hashed right but did not run; the part was deleted and the
    /// installed copy stayed (spec §9.2's smoke test).
    Smoke,
    /// The file system refused the swap.
    Write,
    /// Verified, but the running binary would not be replaced; it lands at
    /// the next start (spec §9.2's Windows rule).
    Restart,
}

impl InstallStop {
    pub const fn label_key(self) -> &'static str {
        match self {
            InstallStop::NoUpdate => "settings.components.stopped.no_update",
            InstallStop::Unverifiable => "settings.components.stopped.unverifiable",
            InstallStop::Download => "settings.components.stopped.download",
            InstallStop::BadSha => "settings.components.stopped.bad_sha",
            InstallStop::Smoke => "settings.components.stopped.smoke",
            InstallStop::Write => "settings.components.stopped.write",
            InstallStop::Restart => "settings.components.stopped.restart",
        }
    }
}

/// What a download attempt ended with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Installed {
    Done,
    Stop(InstallStop),
}

impl Installed {
    pub const fn label_key(self) -> &'static str {
        match self {
            Installed::Done => "settings.components.installed",
            Installed::Stop(stop) => stop.label_key(),
        }
    }
}

/// The signals [`check_async`] and [`download_async`] write, and the owner
/// their tasks belong to.
///
/// The owner is `App`'s, taken in its component body: a task spawned while
/// the settings overlay is on screen would otherwise be cancelled by
/// pressing ✕ halfway through a download (`spawn` ends the task with
/// `Owner::current()`, see the rule in `crate::updater::start`).
#[derive(Debug, Clone, Copy)]
pub struct Ui {
    pub owner: Owner,
    pub state: Signal<State>,
    pub rows: Signal<Vec<Row>>,
    pub progress: Signal<Vec<Option<f32>>>,
    pub busy: Signal<Vec<bool>>,
    pub note: Signal<Vec<Option<Installed>>>,
}

/// What one component's check learned: the row to show, and the record to
/// keep (`None` when the check failed and the previous result must stand).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub row: Row,
    pub record: Option<Record>,
}

/// Where the network is the system `curl`, and where a test says what a
/// release page looked like (spec §9.2's web endpoints only, never the REST
/// API).
pub trait Fetch {
    /// The tag `releases/latest` redirects to.
    fn latest_tag(&self, repo: &str) -> Option<String>;
    /// The `releases/expanded_assets/<tag>` HTML.
    fn expanded_assets(&self, repo: &str, tag: &str) -> Option<String>;
    /// The text of a small release asset — a checksum file.
    fn asset_text(&self, repo: &str, tag: &str, asset: &str) -> Option<String>;
}

/// The production fetcher. Every method blocks; call it from
/// [`blocking`], never on the engine thread.
pub struct Curl;

impl Fetch for Curl {
    fn latest_tag(&self, repo: &str) -> Option<String> {
        let url = format!("https://github.com/{repo}/releases/latest");
        let effective = curl(&url, &["-I", "-o", null_device(), "-w", "%{url_effective}"])?;
        tag_from_url(effective.trim())
    }

    fn expanded_assets(&self, repo: &str, tag: &str) -> Option<String> {
        let url = format!("https://github.com/{repo}/releases/expanded_assets/{tag}");
        curl(&url, &[])
    }

    fn asset_text(&self, repo: &str, tag: &str, asset: &str) -> Option<String> {
        let url = download_url(repo, tag, asset);
        curl(&url, &[])
    }
}

/// One `curl` GET/HEAD, with the discipline every request in this app uses:
/// fail on HTTP errors, follow redirects, HTTPS only, a named user agent,
/// and a deadline both inside `curl` and on the child process.
fn curl(url: &str, extra: &[&str]) -> Option<String> {
    let mut args: Vec<String> = vec![
        "-fsSL".to_string(),
        "--max-time".to_string(),
        META_TIMEOUT.as_secs().to_string(),
        "-A".to_string(),
        user_agent(),
    ];
    args.extend(extra.iter().map(|arg| (*arg).to_string()));
    args.push(url.to_string());
    let output = proc::run(Path::new("curl"), &args, META_TIMEOUT * 2).ok()?;
    if output.code != 0 {
        log::debug!(
            "components: curl got nothing from {url}: {}",
            output.stderr.trim()
        );
        return None;
    }
    Some(output.stdout)
}

fn user_agent() -> String {
    format!("MedioLoader-Lite/{}", env!("CARGO_PKG_VERSION"))
}

fn null_device() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

/// The tag a followed `/releases/latest` landed on.
///
/// GitHub answers with `.../releases/tag/<tag>`; a repository whose releases
/// are all prereleases answers with `.../releases` instead, which is not an
/// answer this can use.
pub fn tag_from_url(url: &str) -> Option<String> {
    let (_, tail) = url.split_once("/releases/tag/")?;
    let tag = tail.split(['?', '#']).next().unwrap_or(tail).trim();
    (!tag.is_empty() && !tag.contains('/')).then(|| tag.to_owned())
}

/// Whether the release page lists `asset` for `tag`.
pub fn has_asset(html: &str, tag: &str, asset: &str) -> bool {
    html.contains(&format!("/releases/download/{tag}/{asset}\""))
}

/// The SHA-256 the release page prints beside an asset, which is what
/// `scripts/fetch-components.sh` records as `<file>.sha256` (spec §9.2).
///
/// GitHub renders each digest as a copy button whose `id` is
/// `clipboard-button-sha256:<digest>` and whose `aria-label` names the asset
/// it belongs to; the two attributes are adjacent on the one element, so the
/// nearest id before the label is that asset's digest. `None` when the page
/// carries no digest for it, which makes the download unverifiable.
pub fn digest_for(html: &str, asset: &str) -> Option<String> {
    const ID: &str = "clipboard-button-sha256:";
    let label = format!("aria-label=\"Copy to clipboard digest for {asset}\"");
    let at = html.find(&label)?;
    let before = &html[..at];
    let start = before.rfind(ID)? + ID.len();
    let digest = before.get(start..start + 64)?;
    // The attribute ends right after the 64 hex digits.
    if !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        || before.as_bytes().get(start + 64) != Some(&b'"')
    {
        return None;
    }
    Some(digest.to_ascii_lowercase())
}

/// The installed copy's version: the marker the fetch script wrote beside it,
/// else the compiled table (spec §9.1's查找顺序 ends at `dataDir/bin`).
pub fn installed_version(comp: Comp, data: &Path) -> String {
    let dir = data.join("bin");
    read_marker(&dir.join(format!("{}.version", comp.bin_name())))
        .or_else(|| {
            COMPONENTS
                .iter()
                .find(|(entry, _, _)| *entry == comp)
                .map(|(_, tag, _)| (*tag).to_owned())
        })
        .unwrap_or_default()
}

fn read_marker(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

/// The rows the page shows from what is already known: the persisted checks
/// and the installed copies. No network.
pub fn rows(state: &State, data: &Path) -> Vec<Row> {
    Comp::all()
        .into_iter()
        .map(|comp| row(comp, state, data))
        .collect()
}

/// One row from the persisted state.
pub fn row(comp: Comp, state: &State, data: &Path) -> Row {
    let local = installed_version(comp, data);
    match state.record(comp) {
        Some(record) => Row {
            latest: Some(record.tag.clone()),
            sha256: record.sha256.clone(),
            checked_at_ms: record.checked_at_ms,
            status: status_of(comp, &local, record),
            failed: false,
            comp,
            local,
        },
        None => Row {
            comp,
            local,
            latest: None,
            sha256: None,
            checked_at_ms: 0,
            status: RowStatus::Never,
            failed: false,
        },
    }
}

fn status_of(comp: Comp, local: &str, record: &Record) -> RowStatus {
    if record.asset.is_none() {
        return RowStatus::NoAsset;
    }
    if is_newer(comp, local, &record.tag) {
        RowStatus::Update
    } else {
        RowStatus::UpToDate
    }
}

/// Whether `remote` is a newer release than `local`.
///
/// The three tag shapes are all dot-separated numbers once the upstream's
/// letter prefix is off (`v` on quickjs-ng, `b` on ffmpeg-static), so one
/// numeric comparison covers them: yt-dlp's nightly is
/// `2026.12.12.235104`, its stable `2026.12.10`, and a shorter tag of the
/// same date is the *older* build (the nightly's fourth part is the time).
/// A tag that is not numbers compares as "different", which is the honest
/// answer: the row then shows both versions and the user decides.
pub fn is_newer(comp: Comp, local: &str, remote: &str) -> bool {
    match (parts(comp, local), parts(comp, remote)) {
        (Some(local), Some(remote)) => remote > local,
        _ => remote != local,
    }
}

fn parts(comp: Comp, tag: &str) -> Option<Vec<u64>> {
    let tag = tag.trim();
    let stem = match comp {
        Comp::Ytdlp => tag,
        Comp::Qjs => tag.strip_prefix('v').unwrap_or(tag),
        Comp::Ffmpeg => tag.strip_prefix('b').unwrap_or(tag),
    };
    if stem.is_empty() {
        return None;
    }
    stem.split('.')
        .map(|part| part.parse::<u64>().ok())
        .collect::<Option<Vec<u64>>>()
}

/// Ask GitHub what the newest release of `comp` is, without touching the
/// file system beyond reading the installed version.
///
/// Blocking: two `curl` calls. Runs under [`blocking`] in [`check_async`]
/// and directly in tests.
pub fn check_with(
    fetch: &dyn Fetch,
    target: &Target,
    comp: Comp,
    channel: Channel,
    data: &Path,
    previous: &State,
    now_ms: u64,
) -> Outcome {
    let local = installed_version(comp, data);
    let upstream = repo(comp, channel);
    let Some(tag) = fetch.latest_tag(upstream) else {
        return failed(comp, previous, data);
    };

    // A release the upstream never built for this machine is still an
    // answer: record it, so the row says 此平台暂无发布版本 instead of
    // claiming an update there is no file for (spec §9.2).
    let Some(asset) = super::release_asset(comp, target.os, target.arch) else {
        return no_asset(comp, local, tag, now_ms);
    };

    let Some(html) = fetch.expanded_assets(upstream, &tag) else {
        return failed(comp, previous, data);
    };
    if !has_asset(&html, &tag, &asset) {
        return no_asset(comp, local, tag, now_ms);
    }

    let sha256 = digest_for_asset(fetch, upstream, &tag, comp, &asset, &html);
    let record = Record {
        tag: tag.clone(),
        asset: Some(asset),
        sha256: sha256.clone(),
        checked_at_ms: now_ms,
    };
    let status = if is_newer(comp, &local, &tag) {
        RowStatus::Update
    } else {
        RowStatus::UpToDate
    };
    Outcome {
        row: Row {
            comp,
            local,
            latest: Some(tag),
            sha256,
            checked_at_ms: now_ms,
            status,
            failed: false,
        },
        record: Some(record),
    }
}

/// A check that could not reach or read GitHub: the previous result stands,
/// the row says the check failed, and the button stays (plan Task 17, Review
/// Focus 4). Nothing is written to disk.
fn failed(comp: Comp, previous: &State, data: &Path) -> Outcome {
    let mut row = row(comp, previous, data);
    row.failed = true;
    Outcome { row, record: None }
}

/// The row and record for a release with no asset for this machine.
fn no_asset(comp: Comp, local: String, tag: String, now_ms: u64) -> Outcome {
    Outcome {
        row: Row {
            comp,
            local,
            latest: Some(tag.clone()),
            sha256: None,
            checked_at_ms: now_ms,
            status: RowStatus::NoAsset,
            failed: false,
        },
        record: Some(Record {
            tag,
            asset: None,
            sha256: None,
            checked_at_ms: now_ms,
        }),
    }
}

/// The row's「检查更新」: read GitHub off the engine thread, then write the
/// state file and the page. A failed read leaves both as they were.
///
/// Engine thread only.
pub fn check_async(comp: Comp, data: PathBuf, ui: Ui) {
    let previous = ui.state.get();
    let target = Target::host();
    let now = unix_ms();
    // The task belongs to `App`'s owner, not to whoever pressed the button:
    // closing the settings page must not cancel a check halfway through.
    ui.owner.run(|| {
        spawn(async move {
            let read_dir = data.clone();
            let fetched = blocking(move || {
                check_with(
                    &Curl,
                    &target,
                    comp,
                    previous.channel,
                    &read_dir,
                    &previous,
                    now,
                )
            })
            .await;
            let Ok(outcome) = fetched else {
                log::warn!("components: the check task did not finish");
                return;
            };
            apply(outcome, comp, &data, ui);
        });
    });
}

/// Merge a check's answer into the page, then the disk.
fn apply(outcome: Outcome, comp: Comp, data: &Path, ui: Ui) {
    match outcome.record {
        Some(record) => {
            ui.state.update(|state| {
                state.records.insert(comp.prefix().to_owned(), record);
            });
            save(data, &ui.state.get());
            ui.rows.update(|current| {
                // `rows()` rebuilds every row from the state file, while `failed`
                // lives only in the signal. A component that could not be reached
                // must keep saying so when a *different* component's success lands
                // after it — which is the normal shape of `sweep`, applying in
                // `Comp::all()` order.
                let mut fresh = rows(&ui.state.get(), data);
                for row in fresh.iter_mut() {
                    if row.comp != comp {
                        row.failed = current.iter().any(|old| old.comp == row.comp && old.failed);
                    }
                }
                *current = fresh;
            });
        }
        None => ui.rows.update(|rows| {
            if let Some(slot) = rows.iter_mut().find(|row| row.comp == comp) {
                *slot = outcome.row;
            }
        }),
    }
}

/// The background sweep (spec §9.2's 后台策略): ask GitHub for all three
/// components once, off the engine thread, and let the rows and the gear's dot
/// say what it learned.
///
/// One task rather than three: each [`check_with`] is two or three `curl` calls,
/// and a household behind one IP gets rate-limited by GitHub's API but not by
/// these two web endpoints — still, three scheduled sweeps a day should not
/// become nine connections when four would do. It never downloads anything: the
/// bytes only move on a press (see the module doc).
pub fn sweep(data: PathBuf, ui: Ui) {
    let previous = ui.state.get_untracked();
    let target = Target::host();
    let now = unix_ms();
    let read_dir = data.clone();
    ui.owner.run(|| {
        spawn(async move {
            let answers = blocking(move || {
                Comp::all().map(|comp| {
                    (
                        comp,
                        check_with(
                            &Curl,
                            &target,
                            comp,
                            previous.channel,
                            &read_dir,
                            &previous,
                            now,
                        ),
                    )
                })
            })
            .await;
            let Ok(answers) = answers else {
                log::warn!("components: the sweep task did not finish");
                return;
            };
            for (comp, outcome) in answers {
                apply(outcome, comp, &data, ui);
            }
        });
    });
}

/// Whether any row has an update the user can actually take: newer, and with a
/// digest to verify against. The gear's dot asks for a press, so it may only
/// light when that press has something to download (spec §9.2's 角标).
pub fn update_available(rows: &[Row]) -> bool {
    rows.iter().any(Row::downloadable)
}

/// The row's「下载更新」: `curl` the asset into `bin/<name>.part`, watch it
/// grow, verify, swap.
///
/// Engine thread only. Nothing here runs without the press: spec §9.2 keeps
/// the download manual.
pub fn download_async(comp: Comp, data: PathBuf, ui: Ui) {
    let state = ui.state.get();
    let index = index_of(comp);
    let Some(record) = state.record(comp).cloned() else {
        note_only(&ui, index, Installed::Stop(InstallStop::NoUpdate));
        return;
    };
    let local = installed_version(comp, &data);
    let (Some(asset), Some(sha256)) = (record.asset.clone(), record.sha256.clone()) else {
        note_only(&ui, index, Installed::Stop(InstallStop::Unverifiable));
        return;
    };
    if !is_newer(comp, &local, &record.tag) {
        note_only(&ui, index, Installed::Stop(InstallStop::NoUpdate));
        return;
    }

    let url = download_url(repo(comp, state.channel), &record.tag, &asset);
    let part = data.join("bin").join(format!("{}.part", comp.bin_name()));
    ui.busy.update(|busy| busy[index] = true);
    ui.note.update(|notes| notes[index] = None);
    ui.progress.update(|progress| progress[index] = Some(0.0));

    let version = record.tag.clone();
    // See `check_async`: a download outlives the page that started it.
    ui.owner.run(|| {
        spawn(async move {
            let probe = url.clone();
            let total = blocking(move || content_length(&probe))
                .await
                .ok()
                .flatten();
            let args = download_args(&url, &part);
            let Ok(child) = proc::spawn(Path::new("curl"), &args, download_silent) else {
                finish(&data, &ui, index, Installed::Stop(InstallStop::Download));
                return;
            };
            while child.is_running() {
                if let Some(total) = total.filter(|total| *total > 0) {
                    let got = fs::metadata(&part).map(|meta| meta.len()).unwrap_or(0);
                    let fraction = (got as f64 / total as f64).clamp(0.0, 0.99) as f32;
                    ui.progress
                        .update(|progress| progress[index] = Some(fraction));
                }
                timer(PROGRESS_PERIOD).await;
            }
            // `proc` forbids joining on the engine thread (a descendant can
            // hold the pipes open); the reader threads only drain `curl`'s two
            // empty streams by now, but the rule is the rule.
            if blocking(move || child.join()).await.unwrap_or(-1) != 0 {
                let _ = fs::remove_file(&part);
                finish(&data, &ui, index, Installed::Stop(InstallStop::Download));
                return;
            }
            ui.progress.update(|progress| progress[index] = Some(1.0));
            let install_dir = data.clone();
            let staged = part.clone();
            let expected = sha256.clone();
            let installing =
                blocking(move || install_part(comp, &install_dir, &staged, &expected, &version))
                    .await;
            let outcome = match installing {
                Ok(Ok(())) => Installed::Done,
                Ok(Err(stop)) => Installed::Stop(stop),
                Err(_) => Installed::Stop(InstallStop::Write),
            };
            finish(&data, &ui, index, outcome);
        });
    });
}

/// `proc::spawn` wants a line sink; `curl` only writes a progress meter,
/// which the page reads off the file's size instead.
fn download_silent(_line: proc::ProcLine<'_>) {}

/// The asset's URL on the release.
pub fn download_url(repo: &str, tag: &str, asset: &str) -> String {
    format!("https://github.com/{repo}/releases/download/{tag}/{asset}")
}

/// `curl`'s argv for one asset download. HTTPS only, and the deadline is
/// `curl`'s own so a stalled connection cannot outlive the task.
pub fn download_args(url: &str, dest: &Path) -> Vec<String> {
    vec![
        "-fsSL".to_string(),
        "--proto".to_string(),
        "=https".to_string(),
        "--no-progress-meter".to_string(),
        "--max-time".to_string(),
        DOWNLOAD_TIMEOUT.as_secs().to_string(),
        "-A".to_string(),
        user_agent(),
        "-o".to_string(),
        dest.to_string_lossy().into_owned(),
        url.to_string(),
    ]
}

/// The size the asset's download would produce, for the progress bar.
///
/// Blocking. `None` when the host will not say: the bar then stays empty
/// until the file lands, which is honest and not fatal.
pub fn content_length(url: &str) -> Option<u64> {
    let headers = curl(url, &["-I"])?;
    parse_content_length(&headers)
}

/// The last `Content-Length` of a followed redirect chain.
fn parse_content_length(headers: &str) -> Option<u64> {
    headers.lines().rev().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        if !name.trim().eq_ignore_ascii_case("content-length") {
            return None;
        }
        value.trim().parse::<u64>().ok()
    })
}

/// Verify the downloaded part, prove it runs, then swap it onto the installed
/// name (spec §9.2's order: `*.part` → 校验 → 冒烟 → 原子改名).
///
/// A hash mismatch or a binary that will not start deletes the part and leaves
/// the live copy alone; the swap is one `rename`, so the name the download
/// queue executes is never a partial file. Blocking: it hashes up to ~80 MB
/// and runs the candidate once.
pub fn install_part(
    comp: Comp,
    data: &Path,
    part: &Path,
    expected: &str,
    version: &str,
) -> Result<(), InstallStop> {
    let actual = sha256_file(part).ok_or(InstallStop::Unverifiable)?;
    if !actual.eq_ignore_ascii_case(expected) {
        let _ = fs::remove_file(part);
        log::warn!(
            "components: {} did not match its release digest",
            comp.prefix()
        );
        return Err(InstallStop::BadSha);
    }
    let dir = data.join("bin");
    fs::create_dir_all(&dir).map_err(|_| InstallStop::Write)?;
    make_executable(part).map_err(|_| InstallStop::Write)?;
    if !smoke_test(comp, part) {
        let _ = fs::remove_file(part);
        return Err(InstallStop::Smoke);
    }
    let target = dir.join(comp.bin_name());
    match replace(part, &target) {
        Ok(()) => {}
        #[cfg(windows)]
        Err(_) => return Err(InstallStop::Restart),
        #[cfg(not(windows))]
        Err(_) => return Err(InstallStop::Write),
    }
    fs::write(
        dir.join(format!("{}.version", comp.bin_name())),
        version.as_bytes(),
    )
    .map_err(|_| InstallStop::Write)?;
    // The panel's cached rows were produced by the old binary (spec §7.2):
    // the page has no handle on that cache, so the staleness is logged here
    // and the next sniff reads the page with the new build.
    log::info!(
        "components: {} replaced with {version}; cached media rows are stale",
        comp.prefix()
    );
    Ok(())
}

/// Move the verified part onto the live name.
fn replace(part: &Path, target: &Path) -> std::io::Result<()> {
    #[cfg(not(windows))]
    {
        fs::rename(part, target)
    }
    #[cfg(windows)]
    {
        // A running `.exe` cannot be renamed over. Five tries, then the part
        // stays verified on disk for `finish_pending` at the next start
        // (spec §9.2).
        let mut last = None;
        for attempt in 0..5 {
            match fs::rename(part, target) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    last = Some(error);
                    if attempt < 4 {
                        std::thread::sleep(Duration::from_millis(1500));
                    }
                }
            }
        }
        Err(last.unwrap_or_else(|| std::io::Error::other("rename did not run")))
    }
}

/// Install what a blocked swap left behind, at startup.
///
/// A `<name>.part` whose digest still matches the last check is the update
/// the running app could not take; anything else (an interrupted download, a
/// record that moved on) is deleted, so the file never grows stale silently.
/// Returns whether a component was replaced.
pub fn finish_pending(data: &Path) -> bool {
    let state = load(data);
    let dir = data.join("bin");
    let mut replaced = false;
    for comp in Comp::all() {
        let part = dir.join(format!("{}.part", comp.bin_name()));
        if !part.is_file() {
            continue;
        }
        let expected = state
            .record(comp)
            .and_then(|record| record.sha256.as_deref());
        let verified = match expected {
            Some(expected) => {
                sha256_file(&part).is_some_and(|actual| actual.eq_ignore_ascii_case(expected))
            }
            None => false,
        };
        if !verified {
            let _ = fs::remove_file(&part);
            continue;
        }
        let target = dir.join(comp.bin_name());
        let version = state.record(comp).map(|record| record.tag.clone());
        if replace(&part, &target).is_ok()
            && let Some(version) = version
        {
            let _ = make_executable(&target);
            let _ = fs::write(
                dir.join(format!("{}.version", comp.bin_name())),
                version.as_bytes(),
            );
            replaced = true;
            log::info!(
                "components: finished the staged update of {}",
                comp.prefix()
            );
        }
    }
    replaced
}

// --- state file -------------------------------------------------------------

/// The last checks; missing or unreadable is "never checked".
pub fn load(data: &Path) -> State {
    store::read_json(data, STATE_FILE).unwrap_or_default()
}

/// Write them atomically, as every other file under the data directory is
/// written (`store`, spec §6.2).
pub fn save(data: &Path, state: &State) {
    if let Err(error) = store::write_json_atomic(data, STATE_FILE, state) {
        log::warn!("components: could not cache the check results: {error}");
    }
}

/// The channel the user chose: nightly or stable for yt-dlp.
pub fn set_channel(channel: Channel, data: &Path, ui: Ui) {
    let changed = ui.state.get().channel != channel;
    ui.state.update(|state| state.set_channel(channel));
    if changed {
        save(data, &ui.state.get());
    }
    ui.rows.set(rows(&ui.state.get(), data));
}

// --- the digest -------------------------------------------------------------

/// The file's SHA-256, from the platform's own hashing tool.
///
/// A child process rather than a crate: the app adds no HTTP or crypto
/// dependency (spec §12.1 states the rule for the cookie importer, and the
/// same reasoning holds here), and [`crate::proc`] already owns the
/// kill-on-timeout discipline this needs.
///
/// `None` means "not verified" — no tool on this machine, an unreadable file,
/// a timeout — and every caller treats it as a refusal to install, never as a
/// licence to skip the check.
pub fn sha256_file(path: &Path) -> Option<String> {
    let path = path.to_string_lossy().into_owned();
    let (program, argv) = hash_argv(&path);
    let output = proc::run(Path::new(program), &argv, HASH_TIMEOUT).ok()?;
    if output.code != 0 {
        log::warn!(
            "components: {program} refused to hash a file: {}",
            output.stderr.trim()
        );
        return None;
    }
    parse_hash(&output.stdout).or_else(|| parse_hash(&output.stderr))
}

/// The tool that hashes a file on this OS, with the arguments in the order it
/// wants them: all three desktops ship one (`sha256sum` is coreutils on Linux,
/// `/usr/bin/shasum` is macOS, `certutil.exe` is Windows).
#[cfg(target_os = "macos")]
fn hash_argv(path: &str) -> (&'static str, Vec<String>) {
    (
        "shasum",
        vec!["-a".to_owned(), "256".to_owned(), path.to_owned()],
    )
}

#[cfg(target_os = "windows")]
fn hash_argv(path: &str) -> (&'static str, Vec<String>) {
    (
        "certutil",
        vec!["-hashfile".to_owned(), path.to_owned(), "SHA256".to_owned()],
    )
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn hash_argv(path: &str) -> (&'static str, Vec<String>) {
    ("sha256sum", vec![path.to_owned()])
}

/// The 64 hex digits in a hash tool's answer. `sha256sum` and `shasum` print
/// `digest  name`; `certutil` prints the digest on its own line between two
/// sentences, so the shape both agree on is the token itself.
fn parse_hash(text: &str) -> Option<String> {
    text.split_whitespace()
        .find(|token| token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase)
}

/// The checksum files a release might carry this asset's digest in, best
/// first (spec §9.2: 校验值直接取上游的 `SHA2-256SUMS` / `*.sha256sum`).
///
/// yt-dlp publishes `SHA2-256SUMS` on every release, including the nightly
/// builds; quickjs-ng and ffmpeg-static publish no checksum file at all
/// (measured 2026-12-13), which is why the per-asset `<name>.sha256sum` shape
/// is tried for them too and why [digest_for] exists as the fallback.
pub fn sums_candidates(comp: Comp, asset: &str) -> Vec<String> {
    let mut names = Vec::new();
    if comp == Comp::Ytdlp {
        names.push("SHA2-256SUMS".to_owned());
    }
    names.push(format!("{asset}.sha256sum"));
    names
}

/// The asset's expected digest: the upstream's own checksum file when the
/// release has one that names it, else GitHub's digest for the asset.
///
/// The upstream file wins because it is the claim the project publishes, and
/// it is what [`install_part`] checks against. `None` from both sources means
/// the row shows the update and refuses to download it.
fn digest_for_asset(
    fetch: &dyn Fetch,
    upstream: &str,
    tag: &str,
    comp: Comp,
    asset: &str,
    html: &str,
) -> Option<String> {
    for name in sums_candidates(comp, asset) {
        if !has_asset(html, tag, &name) {
            continue;
        }
        let Some(text) = fetch.asset_text(upstream, tag, &name) else {
            continue;
        };
        if let Some(digest) = parse_sums(&text, asset) {
            log::debug!("components: {asset} digest from {name}");
            return Some(digest);
        }
    }
    digest_for(html, asset)
}

/// The entry for `asset` in a `sha256sum`-style file: `<64 hex>  <name>`,
/// where a leading `*` marks a binary-mode name.
pub fn parse_sums(text: &str, asset: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let digest = fields.next()?;
        if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let named = fields.next()?.trim_start_matches('*');
        (named == asset).then(|| digest.to_ascii_lowercase())
    })
}

// --- the smoke test ---------------------------------------------------------

/// The flag that makes a freshly downloaded binary print its version:
/// `--version` for the resolver and the engine, `-version` for the muxing
/// tool, which reads it as an input option and exits 0 (spec §9.2).
pub const fn smoke_args(comp: Comp) -> &'static str {
    match comp {
        Comp::Ytdlp | Comp::Qjs => "--version",
        Comp::Ffmpeg => "-version",
    }
}

/// Run the candidate once, before it takes the live name.
///
/// Spec §9.2 asks for a smoke test after the download and a rollback when it
/// fails; running the verified part first is the same guarantee with less to
/// undo, because the installed copy is never moved aside.
fn smoke_test(comp: Comp, path: &Path) -> bool {
    let args = vec![smoke_args(comp).to_owned()];
    match proc::run(path, &args, SMOKE_TIMEOUT) {
        Ok(output) if output.code == 0 => true,
        Ok(output) => {
            log::warn!(
                "components: the downloaded {} exited {}: {}",
                comp.prefix(),
                output.code,
                output.stderr.trim()
            );
            false
        }
        Err(error) => {
            log::warn!(
                "components: could not run the downloaded {}: {error}",
                comp.prefix()
            );
            false
        }
    }
}

// --- the page's bookkeeping -------------------------------------------------

/// Record that a download is over, and show what it learned.
fn finish(data: &Path, ui: &Ui, index: usize, outcome: Installed) {
    ui.busy.update(|busy| busy[index] = false);
    ui.progress.update(|progress| progress[index] = None);
    ui.note.update(|notes| notes[index] = Some(outcome));
    // The installed copy's version changed, or it did not: either way the
    // row is rebuilt from disk, so the "当前版本" text is never a stale one.
    ui.rows.set(rows(&ui.state.get(), data));
}

/// A refusal that never started a download.
fn note_only(ui: &Ui, index: usize, outcome: Installed) {
    ui.note.update(|notes| notes[index] = Some(outcome));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A release page and a checksum file, served from disk instead of GitHub.
    struct Fake {
        tag: Option<String>,
        page: Option<String>,
        sums: Option<(String, String)>,
    }

    impl Fake {
        /// The real page for `tag`, as saved under `tests/fixtures/`.
        fn resolving(tag: &str, page: &str) -> Self {
            Self {
                tag: Some(tag.to_owned()),
                page: Some(fixture(page)),
                sums: None,
            }
        }

        /// Offline, rate limited, or DNS dead.
        fn unreachable() -> Self {
            Self {
                tag: None,
                page: None,
                sums: None,
            }
        }

        fn with_sums(mut self, name: &str, text: &str) -> Self {
            self.sums = Some((name.to_owned(), text.to_owned()));
            self
        }
    }

    impl Fetch for Fake {
        fn latest_tag(&self, _repo: &str) -> Option<String> {
            self.tag.clone()
        }

        fn expanded_assets(&self, _repo: &str, _tag: &str) -> Option<String> {
            self.page.clone()
        }

        fn asset_text(&self, _repo: &str, _tag: &str, asset: &str) -> Option<String> {
            self.sums
                .as_ref()
                .filter(|(name, _)| name == asset)
                .map(|(_, text)| text.clone())
        }
    }

    fn fixture(name: &str) -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
    }

    fn temp_data(tag: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "medioloader-component-update-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp data dir");
        path
    }

    /// What the row shows as 当前版本: the marker beside the installed copy.
    fn mark_installed(dir: &Path, comp: Comp, version: &str) {
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).expect("bin dir");
        fs::write(bin.join(format!("{}.version", comp.bin_name())), version).expect("marker");
    }

    const QJS_TAG: &str = "v0.18.0";
    const MAC: Target = Target {
        os: "macos",
        arch: "aarch64",
    };

    #[test]
    fn the_followed_redirect_names_the_tag() {
        // The three real answers, measured 2026-12-13: the nightly repository's
        // own `latest` is a nightly build, so no atom feed is needed.
        assert_eq!(
            tag_from_url(
                "https://github.com/yt-dlp/yt-dlp-nightly-builds/releases/tag/2026.12.12.235104"
            )
            .as_deref(),
            Some("2026.12.12.235104")
        );
        assert_eq!(
            tag_from_url("https://github.com/quickjs-ng/quickjs/releases/tag/v0.18.0").as_deref(),
            Some("v0.18.0")
        );
        assert_eq!(
            tag_from_url("https://github.com/eugeneware/ffmpeg-static/releases/tag/b6.1.1")
                .as_deref(),
            Some("b6.1.1")
        );
        // A release list rather than a tag, and a tag with a query on it.
        assert_eq!(tag_from_url("https://github.com/o/r/releases"), None);
        assert_eq!(tag_from_url("https://github.com/o/r/releases/tag/"), None);
        assert_eq!(
            tag_from_url("https://github.com/o/r/releases/tag/v1.2.3?expanded=1").as_deref(),
            Some("v1.2.3")
        );
    }

    #[test]
    fn the_saved_page_answers_both_the_asset_and_its_digest() {
        let html = fixture("components-qjs-v0.18.0.html");
        assert!(has_asset(&html, QJS_TAG, "qjs-darwin-arm64"));
        assert!(has_asset(&html, QJS_TAG, "qjs-windows-x86_64.exe"));
        // An asset of another release, or a prefix of a real name, is not here.
        assert!(!has_asset(&html, "v0.17.0", "qjs-darwin-arm64"));
        assert!(!has_asset(&html, QJS_TAG, "qjs-darwin"));
        assert_eq!(
            digest_for(&html, "qjs-darwin-arm64").as_deref(),
            Some("91fe89916d3b0a6c01c4dc8382a99c3c1fd91ecfc214aa81ca051902bcce590d")
        );
        // Each row's digest is its own: the neighbouring x86_64 build differs.
        assert_eq!(
            digest_for(&html, "qjs-darwin-x86_64").as_deref(),
            Some("fa2c5dc78095daff566b32fab995ced12927875253b84216b91b834af2ef2b74")
        );
        assert_eq!(digest_for(&html, "qjs-darwin"), None);
    }

    #[test]
    fn ffmpeg_and_yt_dlp_pages_name_the_builds_this_app_ships() {
        let ffmpeg = fixture("components-ffmpeg-b6.1.1.html");
        assert!(has_asset(&ffmpeg, "b6.1.1", "ffmpeg-darwin-x64"));
        assert_eq!(
            digest_for(&ffmpeg, "ffmpeg-darwin-x64").as_deref(),
            Some("ebdddc936f61e14049a2d4b549a412b8a40deeff6540e58a9f2a2da9e6b18894")
        );
        // The one macOS binary serves both architectures, and the release ships
        // no checksum file, so the page digest is the only source (spec §9.1).
        let ytdlp = fixture("components-ytdlp-2026.12.12.235104.html");
        assert!(has_asset(&ytdlp, "2026.12.12.235104", "yt-dlp_macos"));
        assert!(has_asset(&ytdlp, "2026.12.12.235104", "SHA2-256SUMS"));
        assert_eq!(
            digest_for(&ytdlp, "yt-dlp_macos").as_deref(),
            Some("743b522d6549a8cddc9dd81a6b555472e64827d1645346f24580c7a419f1492c")
        );
    }

    #[test]
    fn the_upstream_checksum_file_beats_the_page_digest() {
        // Both sources are read and the file wins (spec §9.2). They are made to
        // disagree here because on the real release they agree, and a fixture
        // where they match could not tell the two apart.
        let page = fixture("components-ytdlp-2026.12.12.235104.html");
        let from_page = digest_for(&page, "yt-dlp_linux").expect("the page prints a digest");
        let from_file = "f".repeat(64);
        let sums = format!("{from_file}  yt-dlp_linux\n");
        let data = temp_data("sums-first");
        mark_installed(&data, Comp::Ytdlp, "2020.01.01");
        let linux = Target {
            os: "linux",
            arch: "x86_64",
        };

        let outcome = check_with(
            &Fake::resolving(
                "2026.12.12.235104",
                "components-ytdlp-2026.12.12.235104.html",
            )
            .with_sums("SHA2-256SUMS", &sums),
            &linux,
            Comp::Ytdlp,
            Channel::Nightly,
            &data,
            &State::default(),
            10,
        );
        assert_eq!(outcome.row.sha256.as_deref(), Some(from_file.as_str()));
        assert!(outcome.row.downloadable());

        // A release that ships no checksum file — quickjs-ng and ffmpeg-static
        // publish none — falls back to GitHub's digest for the asset.
        let fell_back = check_with(
            &Fake::resolving(
                "2026.12.12.235104",
                "components-ytdlp-2026.12.12.235104.html",
            ),
            &linux,
            Comp::Ytdlp,
            Channel::Nightly,
            &data,
            &State::default(),
            10,
        );
        assert_eq!(fell_back.row.sha256.as_deref(), Some(from_page.as_str()));
        let _ = fs::remove_dir_all(data);
    }

    #[test]
    fn a_sums_line_is_read_by_name_not_by_position() {
        let sums = fixture("components-ytdlp-SHA2-256SUMS.txt");
        assert_eq!(
            parse_sums(&sums, "yt-dlp.exe").as_deref(),
            Some("e071df798830ca9c5ad48cf0f5a0190e5e86611e5d929f91b79730d4efc919b9")
        );
        // GNU coreutils marks a binary-mode entry with `*` before the name.
        assert_eq!(
            parse_sums(
                "743b522d6549a8cddc9dd81a6b555472e64827d1645346f24580c7a419f1492c  *yt-dlp_macos",
                "yt-dlp_macos",
            )
            .as_deref(),
            Some("743b522d6549a8cddc9dd81a6b555472e64827d1645346f24580c7a419f1492c")
        );
        // Two entries differ only by an extension: the lookup takes the whole
        // name, so the `.zip` beside an asset cannot answer for it.
        assert_eq!(
            parse_sums(&sums, "yt-dlp_linux").as_deref(),
            Some("779d8a076e81da189fbd529cb7dacc29ac9f13425343e4c4dee7712f6d4eb3c6")
        );
        assert_eq!(parse_sums(&sums, "yt-dlp_webi"), None);
        assert_eq!(
            parse_sums("not a digest  yt-dlp_macos", "yt-dlp_macos"),
            None
        );
    }

    #[test]
    fn a_release_with_no_build_for_this_machine_never_claims_an_update() {
        let data = temp_data("no-asset");
        let outcome = check_with(
            &Fake::resolving(QJS_TAG, "components-qjs-no-darwin-assets.html"),
            &MAC,
            Comp::Qjs,
            Channel::Nightly,
            &data,
            &State::default(),
            10,
        );
        assert_eq!(outcome.row.status, RowStatus::NoAsset);
        assert_eq!(outcome.row.latest.as_deref(), Some(QJS_TAG));
        assert!(!outcome.row.downloadable());
        let record = outcome.record.expect("a resolved release is a result");
        assert_eq!(record.asset, None);
        // And the row keeps saying so after a restart, from the persisted record.
        let rows = rows(
            &State {
                channel: Channel::Nightly,
                records: [(Comp::Qjs.prefix().to_owned(), record)]
                    .into_iter()
                    .collect(),
            },
            &data,
        );
        assert_eq!(rows[1].status, RowStatus::NoAsset);
        let _ = fs::remove_dir_all(data);
    }

    #[test]
    fn an_asset_whose_digest_cannot_be_read_is_not_downloadable() {
        let data = temp_data("no-digest");
        mark_installed(&data, Comp::Qjs, "v0.17.0");
        let outcome = check_with(
            &Fake::resolving(QJS_TAG, "components-qjs-digest-missing.html"),
            &MAC,
            Comp::Qjs,
            Channel::Nightly,
            &data,
            &State::default(),
            10,
        );
        // Newer, and the row shows it — but there is nothing to verify against.
        assert_eq!(outcome.row.status, RowStatus::Update);
        assert_eq!(outcome.row.sha256, None);
        assert!(!outcome.row.downloadable());
        // The same page does carry the x86_64 digest, so that row could download.
        let x86 = check_with(
            &Fake::resolving(QJS_TAG, "components-qjs-digest-missing.html"),
            &Target {
                os: "macos",
                arch: "x86_64",
            },
            Comp::Qjs,
            Channel::Nightly,
            &data,
            &State::default(),
            10,
        );
        assert!(x86.row.downloadable());
        let _ = fs::remove_dir_all(data);
    }

    #[test]
    fn a_failed_check_keeps_the_previous_result() {
        let data = temp_data("failed");
        mark_installed(&data, Comp::Qjs, "v0.17.0");
        let checked = State {
            channel: Channel::Nightly,
            records: [(
                Comp::Qjs.prefix().to_owned(),
                Record {
                    tag: "v0.17.9".to_owned(),
                    asset: Some("qjs-darwin-arm64".to_owned()),
                    sha256: Some("b".repeat(64)),
                    checked_at_ms: 4_321,
                },
            )]
            .into_iter()
            .collect(),
        };
        let outcome = check_with(
            &Fake::unreachable(),
            &MAC,
            Comp::Qjs,
            Channel::Nightly,
            &data,
            &checked,
            9_000,
        );
        assert!(outcome.row.failed);
        assert_eq!(outcome.row.latest.as_deref(), Some("v0.17.9"));
        assert_eq!(outcome.row.checked_at_ms, 4_321, "the old time stays");
        assert_eq!(outcome.row.status, RowStatus::Update);
        assert!(outcome.record.is_none(), "nothing is written");
        let _ = fs::remove_dir_all(data);
    }

    #[test]
    fn an_unchecked_row_says_nothing_was_ever_learned() {
        let data = temp_data("never");
        let rows = rows(&State::default(), &data);
        assert_eq!(rows.len(), 3);
        for row in &rows {
            assert_eq!(row.status, RowStatus::Never);
            assert_eq!(row.latest, None);
            assert_eq!(row.checked_at_ms, 0);
            assert!(!row.downloadable());
        }
        // With no marker on disk the compiled table is the installed version, so
        // the row is never blank (spec §9.1's查找顺序).
        assert_eq!(
            rows[0].local,
            COMPONENTS
                .iter()
                .find(|(comp, _, _)| *comp == Comp::Ytdlp)
                .map(|(_, tag, _)| (*tag).to_owned())
                .expect("yt-dlp is in the table")
        );
        let _ = fs::remove_dir_all(data);
    }

    #[test]
    fn nightly_dates_and_prefixed_semver_compare_the_right_way() {
        // yt-dlp: the nightly tag is a date plus a time, stable is the date.
        assert!(is_newer(
            Comp::Ytdlp,
            "2026.12.10.232943",
            "2026.12.12.235104"
        ));
        assert!(!is_newer(
            Comp::Ytdlp,
            "2026.12.12.235104",
            "2026.12.12.235104"
        ));
        assert!(!is_newer(Comp::Ytdlp, "2026.12.12.235104", "2026.12.10"));
        assert!(is_newer(Comp::Ytdlp, "2026.12.10", "2026.12.10.001200"));
        // quickjs-ng: semver with a `v`.
        assert!(is_newer(Comp::Qjs, "v0.17.0", "v0.18.0"));
        assert!(is_newer(Comp::Qjs, "v0.18.0", "v0.18.1"));
        assert!(!is_newer(Comp::Qjs, "v0.18.0", "v0.18.0"));
        assert!(!is_newer(Comp::Qjs, "v0.19.0", "v0.18.0"));
        // ffmpeg-static: semver with a `b`, and a part count that moves.
        assert!(is_newer(Comp::Ffmpeg, "b6.0", "b6.1.1"));
        assert!(is_newer(Comp::Ffmpeg, "b6.1.0", "b6.1.1"));
        assert!(!is_newer(Comp::Ffmpeg, "b6.1.1", "b6.1.1"));
        // A tag the app cannot parse is reported as different, never as equal.
        assert!(is_newer(Comp::Qjs, "v0.18.0", "nightly"));
    }

    #[test]
    fn the_checks_survive_the_disk() {
        let data = temp_data("state");
        let mut state = State {
            channel: Channel::Stable,
            ..State::default()
        };
        state.records.insert(
            Comp::Ffmpeg.prefix().to_owned(),
            Record {
                tag: "b6.1.1".to_owned(),
                asset: Some("ffmpeg-darwin-arm64".to_owned()),
                sha256: Some("a".repeat(64)),
                checked_at_ms: 1_700_000_000_000,
            },
        );
        save(&data, &state);
        assert_eq!(load(&data), state);

        // A file that is not the app's own is a first run, not a crash.
        fs::write(data.join(STATE_FILE), b"half a json {").expect("dirty file");
        assert_eq!(load(&data), State::default());

        // The channel is the user's choice and outlives the records.
        fs::write(
            data.join(STATE_FILE),
            br#"{"channel":"stable","records":{}}"#,
        )
        .expect("hand-written state");
        assert_eq!(load(&data).channel, Channel::Stable);
        let _ = fs::remove_dir_all(data);
    }

    #[test]
    fn switching_channel_drops_the_answer_from_the_other_one() {
        let mut state = State {
            channel: Channel::Nightly,
            records: [
                (
                    Comp::Ytdlp.prefix().to_owned(),
                    Record {
                        tag: "2026.12.12.235104".to_owned(),
                        asset: Some("yt-dlp_macos".to_owned()),
                        sha256: Some("a".repeat(64)),
                        checked_at_ms: 10,
                    },
                ),
                (
                    Comp::Qjs.prefix().to_owned(),
                    Record {
                        tag: QJS_TAG.to_owned(),
                        asset: Some("qjs-darwin-arm64".to_owned()),
                        sha256: Some("b".repeat(64)),
                        checked_at_ms: 10,
                    },
                ),
            ]
            .into_iter()
            .collect(),
        };
        state.set_channel(Channel::Stable);
        assert_eq!(state.channel, Channel::Stable);
        assert!(state.record(Comp::Ytdlp).is_none());
        // The other two publish one line each, so their answers stand.
        assert!(state.record(Comp::Qjs).is_some());
        // Choosing the channel already in use changes nothing.
        state.set_channel(Channel::Stable);
        assert!(state.record(Comp::Qjs).is_some());
    }

    #[test]
    fn a_row_is_rebuilt_from_the_persisted_record_alone() {
        let data = temp_data("rebuild");
        mark_installed(&data, Comp::Qjs, "v0.17.0");
        let state = State {
            channel: Channel::Nightly,
            records: [(
                Comp::Qjs.prefix().to_owned(),
                Record {
                    tag: QJS_TAG.to_owned(),
                    asset: Some("qjs-darwin-arm64".to_owned()),
                    sha256: Some("b".repeat(64)),
                    checked_at_ms: 1_700_000_000_000,
                },
            )]
            .into_iter()
            .collect(),
        };
        save(&data, &state);
        let rows = rows(&load(&data), &data);
        assert_eq!(rows[index_of(Comp::Qjs)].status, RowStatus::Update);
        assert_eq!(rows[index_of(Comp::Qjs)].local, "v0.17.0");
        assert_eq!(rows[index_of(Comp::Qjs)].latest.as_deref(), Some(QJS_TAG));
        assert_eq!(rows[index_of(Comp::Qjs)].checked_at_ms, 1_700_000_000_000);
        assert!(rows[index_of(Comp::Qjs)].downloadable());
        // Nothing was learned about the other two, so they say "not yet".
        assert_eq!(rows[index_of(Comp::Ytdlp)].status, RowStatus::Never);
        let _ = fs::remove_dir_all(data);
    }

    #[test]
    fn each_hash_tool_is_understood() {
        let digest = "a".repeat(64);
        assert_eq!(
            parse_hash(&format!("{digest}  /tmp/yt-dlp\n")).as_deref(),
            Some(digest.as_str())
        );
        assert_eq!(
            parse_hash(&format!("{digest} *build/bin/qjs\n")).as_deref(),
            Some(digest.as_str())
        );
        assert_eq!(
            parse_hash(&format!(
                "SHA256 hash of file build/bin/ffmpeg:\n{digest}\nCertutil succeeded."
            ))
            .as_deref(),
            Some(digest.as_str())
        );
        assert_eq!(parse_hash("no digest here"), None);
        assert_eq!(parse_hash(&"b".repeat(63)), None);
    }

    #[test]
    fn the_download_and_metadata_urls_are_githubs_only() {
        let args = download_args(
            &download_url("yt-dlp/yt-dlp", "2026.12.10", "yt-dlp_linux"),
            Path::new("/tmp/yt-dlp.part"),
        );
        let joined = args.join(" ");
        assert!(joined.contains("https://github.com/yt-dlp/yt-dlp/releases/download/"));
        assert!(joined.contains("--proto =https"), "{joined}");
        assert!(joined.contains("-o /tmp/yt-dlp.part"), "{joined}");
        assert!(
            args.iter().any(|arg| arg.starts_with("MedioLoader-Lite/")),
            "the user agent names the app: {joined}"
        );
        assert_eq!(
            parse_content_length(
                "HTTP/2 302\r\nlocation: https://objects.githubusercontent.com/x\r\n\
                 HTTP/2 200\r\ncontent-length: 36536465\r\ncontent-type: application/octet-stream\r\n"
            ),
            Some(36_536_465)
        );
        assert_eq!(
            parse_content_length("HTTP/2 200\r\nserver: github\r\n"),
            None
        );
    }

    /// A file that starts and prints a version, which is all the smoke test can
    /// see of a downloaded binary. A `#!/bin/sh` body runs on both unix builds;
    /// the Windows branch of `replace` is exercised on Windows only.
    #[cfg(unix)]
    const WORKING: &[u8] = b"#!/bin/sh\necho 2026.12.12.235104\n";

    #[cfg(unix)]
    const BROKEN: &[u8] = b"#!/bin/sh\nexit 7\n";

    #[cfg(unix)]
    fn write_part(dir: &Path, comp: Comp, bytes: &[u8]) -> PathBuf {
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).expect("bin dir");
        fs::write(bin.join(format!("{}.part", comp.bin_name())), bytes).expect("part");
        bin.join(format!("{}.part", comp.bin_name()))
    }

    #[cfg(unix)]
    #[test]
    fn a_verified_update_lands_on_the_live_name_with_its_version() {
        let data = temp_data("install");
        let bin = data.join("bin");
        fs::create_dir_all(&bin).expect("bin dir");
        let target = bin.join(Comp::Ytdlp.bin_name());
        fs::write(&target, b"old resolver").expect("old binary");
        fs::write(bin.join("yt-dlp.version"), "2026.12.10.232943").expect("old marker");
        let part = write_part(&data, Comp::Ytdlp, WORKING);
        let digest = sha256_file(&part).expect("the platform tool hashes");

        install_part(Comp::Ytdlp, &data, &part, &digest, "2026.12.12.235104")
            .expect("verified and running installs");

        assert_eq!(fs::read(&target).expect("read target"), WORKING);
        assert!(
            !part.exists(),
            "the swap takes the part's name, so none is left"
        );
        assert_eq!(
            fs::read_to_string(bin.join("yt-dlp.version")).expect("marker"),
            "2026.12.12.235104"
        );
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&target).expect("stat").permissions().mode();
        assert_ne!(mode & 0o111, 0, "the installed copy runs");
        // The row now reads the new version off the marker.
        assert_eq!(installed_version(Comp::Ytdlp, &data), "2026.12.12.235104");
        let _ = fs::remove_dir_all(data);
    }

    #[cfg(unix)]
    #[test]
    fn a_digest_mismatch_deletes_the_part_and_keeps_the_old_binary() {
        let data = temp_data("bad-sha");
        let bin = data.join("bin");
        fs::create_dir_all(&bin).expect("bin dir");
        let target = bin.join(Comp::Qjs.bin_name());
        fs::write(&target, b"the engine in use").expect("old binary");
        let part = write_part(&data, Comp::Qjs, WORKING);

        let err = install_part(Comp::Qjs, &data, &part, &"0".repeat(64), "v0.18.0")
            .expect_err("the digest does not match");

        assert_eq!(err, InstallStop::BadSha);
        assert!(!part.exists(), "an unverified part is not left on disk");
        assert_eq!(
            fs::read(&target).expect("read target"),
            b"the engine in use"
        );
        let _ = fs::remove_dir_all(data);
    }

    #[cfg(unix)]
    #[test]
    fn a_build_that_hashes_right_but_will_not_run_is_not_installed() {
        let data = temp_data("smoke");
        let bin = data.join("bin");
        fs::create_dir_all(&bin).expect("bin dir");
        let target = bin.join(Comp::Ffmpeg.bin_name());
        fs::write(&target, b"working ffmpeg").expect("old binary");
        let part = write_part(&data, Comp::Ffmpeg, BROKEN);
        let digest = sha256_file(&part).expect("hash");

        let err = install_part(Comp::Ffmpeg, &data, &part, &digest, "b9.9.9")
            .expect_err("the smoke test refuses it");

        assert_eq!(err, InstallStop::Smoke);
        assert!(!part.exists());
        assert_eq!(fs::read(&target).expect("read target"), b"working ffmpeg");
        assert!(
            !bin.join("ffmpeg.version").exists(),
            "no marker was written"
        );
        let _ = fs::remove_dir_all(data);
    }

    #[cfg(unix)]
    #[test]
    fn a_staged_update_lands_at_the_next_start_and_a_stale_part_goes_away() {
        let data = temp_data("pending");
        let bin = data.join("bin");
        fs::create_dir_all(&bin).expect("bin dir");
        let target = bin.join(Comp::Qjs.bin_name());
        fs::write(&target, b"the engine in use").expect("old binary");
        let part = write_part(&data, Comp::Qjs, WORKING);
        let digest = sha256_file(&part).expect("hash");
        let state = State {
            channel: Channel::Nightly,
            records: [(
                Comp::Qjs.prefix().to_owned(),
                Record {
                    tag: "v0.18.1".to_owned(),
                    asset: Some("qjs-darwin-arm64".to_owned()),
                    sha256: Some(digest),
                    checked_at_ms: 10,
                },
            )]
            .into_iter()
            .collect(),
        };
        save(&data, &state);

        assert!(finish_pending(&data), "the verified part was waiting");
        assert_eq!(fs::read(&target).expect("read target"), WORKING);
        assert_eq!(
            fs::read_to_string(bin.join("qjs.version")).expect("marker"),
            "v0.18.1"
        );
        assert!(!part.exists());
        // Nothing left to do: a second start is a no-op.
        assert!(!finish_pending(&data));

        // A part from a download that never finished is not installed and not
        // kept: the record moved on, so it hashes to something else.
        let stale = write_part(&data, Comp::Qjs, b"half a binary");
        assert!(!finish_pending(&data));
        assert!(!stale.exists(), "the leftovers must not accumulate");
        let _ = fs::remove_dir_all(data);
    }

    #[test]
    fn the_gear_dot_only_lights_for_a_release_that_can_be_taken() {
        let row = |status, sha: Option<&str>| Row {
            comp: Comp::Qjs,
            local: "v0.17.0".into(),
            latest: Some("v0.18.0".into()),
            sha256: sha.map(str::to_string),
            checked_at_ms: 0,
            status,
            failed: false,
        };
        assert!(update_available(&[row(RowStatus::Update, Some("ab"))]));
        // Newer but unverifiable: the dot invites a press whose download would
        // stop at `Unverifiable`, so it must stay dark.
        assert!(!update_available(&[row(RowStatus::Update, None)]));
        assert!(!update_available(&[row(RowStatus::UpToDate, Some("ab"))]));
        assert!(!update_available(&[row(RowStatus::NoAsset, Some("ab"))]));
        assert!(!update_available(&[]), "no rows, no promise");
    }
}
