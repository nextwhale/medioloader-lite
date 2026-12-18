// SPDX-License-Identifier: GPL-3.0-only
//! The browser shell: the tab strip, the toolbar, the address bar and the
//! content area the tabs' web views live in (spec §5.1, plan Task 14).
//!
//! # S2: overlays or a squeezed column
//!
//! **On Windows a `web_view` is a WebView2 control in a child window that
//! follows its view, and anything NSH draws over it — a dialog, a sheet, this
//! app's panel — stays *under* the page** ("NSH content drawn over it (a
//! dialog, a sheet) stays under it",
//! [nsh web views](https://nsh.dev/docs/web-view-and-video.md#webview)). A
//! floating panel there would be invisible, so Windows gets the panel and the
//! sidebar as sibling columns of the content row: the web view is `flex_1` and
//! narrows, nothing covers the page. macOS hosts the web view as an `NSView`
//! and Linux draws WebKitGTK inside its view ("NSH content over it (a dialog,
//! a sheet) covers it" — same page), so those two keep a true overlay.
//!
//! [`panels_overlay`] / [`PanelLayout`] decide this from the build target, and
//! [`ShellSlots`] mounts the panel accordingly: an `overlay()` child on macOS
//! and Linux, a fixed-width column ([`PANEL_COLUMN_WIDTH`]) on Windows. The
//! alternative for Windows — a separate always-on-top child window for the
//! panel — is only worth its own window/event plumbing if Task 21 finds the
//! squeezed column unacceptable on a real machine; until then the column is the
//! answer and there is no second layout.
//!
//! # Keeping tabs alive (S5)
//!
//! A tab's web view exists only while its id is in [`Tabs::keep_live_ids`]: the
//! active tab (always) plus the two most recently active others (spec §15-S5).
//! Every open/close/switch/revive calls `rebalance`, which marks the rest
//! `discarded` — the field a tab pill can show as "sleeping" — so the flag is
//! derived, not left for callers to remember. A tab outside the set is not laid
//! out, which unmounts its web view; when it comes back it loads its URL again.
//!
//! # One clock for the queue
//!
//! `App` owns the `Queue` and starts [`start_queue_ticker`], which calls
//! [`Queue::tick`] every [`queue_tick_period`] on the engine thread (plan
//! Task 14, Task 10's hand-off). The interval's owner is the **app component**,
//! not the window's content region and not any tab: switching tabs or losing
//! focus cannot stop it, and on macOS closing the window — which leaves the
//! process and its downloads running — cannot either. It ends when the app
//! component does.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use nsh_base::theme;
#[cfg(target_os = "windows")]
use nsh_core::desktop::WindowControl;
use nsh_core::{
    WebLoad,
    element::desktop::{MenuItem, set_application_menu, title_bar},
    element::input,
    prelude::*,
};

use crate::cfg;
use crate::download::queue::{Clock, Queue, TaskState, TaskView};
use crate::pageprobe::{self, ProbeReport};
use crate::promo::{self, DenyList, PromoCard, PromoInput};
use crate::settings::{SearchEngine, Settings};
use crate::site_icons;
use crate::sites::{self, PageKind, Site, SiteHit};
use crate::store;

/// Where the recent tabs' list lives, under the data directory (spec §5.1).
pub const VISITS_FILE: &str = "recent-visits.json";

/// How many recent visits a new tab page shows (spec §5.1).
pub const NEW_TAB_VISITS: usize = 8;

/// The most recent visits kept on disk (plan Task 14 Step 1).
pub const MAX_VISITS: usize = 100;

/// The active tab plus two recent ones keep a live web view (spec §15-S5).
const KEEP_LIVE: usize = 3;

/// The plan's S2 switch name, kept as the documentation anchor (spec §15-S2).
///
/// Its value already follows the platform ([`panels_overlay`]); Task 15/16
/// must call [`panels_overlay`] or [`PanelLayout::current`] at run time rather
/// than read a literal.
pub const PANEL_OVERLAYS: bool = !cfg!(target_os = "windows");

/// The width of the panel's column when it cannot float (spec §5.2: 340).
pub const PANEL_COLUMN_WIDTH: f32 = 340.0;

/// How a panel (Task 15) is placed against a web page (S2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelLayout {
    /// A true overlay above the page (macOS, Linux).
    Overlay,
    /// A fixed-width column beside the page (Windows: WebView2's child window
    /// keeps every NSH view under the page).
    Squeezed,
}

impl PanelLayout {
    /// The platform's placement. `is_windows` is a parameter so the decision is
    /// testable on every build host.
    pub fn for_platform(is_windows: bool) -> Self {
        if is_windows {
            PanelLayout::Squeezed
        } else {
            PanelLayout::Overlay
        }
    }

    pub fn current() -> Self {
        Self::for_platform(cfg!(target_os = "windows"))
    }

    pub fn overlays(self) -> bool {
        self == PanelLayout::Overlay
    }
}

/// Whether this build's panel can float above the page (see [`PanelLayout`]).
pub fn panels_overlay() -> bool {
    PanelLayout::current().overlays()
}

/// The installed copies of the three bundled binaries (spec §9.1). The queue
/// and the panel's metadata read both run them, so both take the paths from
/// here rather than spelling the layout out twice.
pub fn bin_paths(dir: &Path) -> crate::components::BinPaths {
    let bin = dir.join("bin");
    crate::components::BinPaths {
        dir: bin.clone(),
        ytdlp: bin.join(crate::components::Comp::Ytdlp.bin_name()),
        qjs: bin.join(crate::components::Comp::Qjs.bin_name()),
        ffmpeg: bin.join(crate::components::Comp::Ffmpeg.bin_name()),
    }
}

/// The queue the app runs, with a previous session's tasks put back
/// (spec §7.5). The shell owns it and drives it from its interval.
///
/// The cookies argument is the jar's *location*, not a check that a sign-in
/// exists (plan Task 14's hand-off, spec §12.2): the panel's「导入登录状态」can
/// succeed while this queue is already running, and a download that ignores the
/// file the user just imported is the broken chain that note describes.
/// `ProcLauncher::launch` tests the file per spawn.
pub fn build_queue(dir: &Path, settings: &Settings) -> Queue {
    let mut queue = Queue::with_proc(
        dir,
        bin_paths(dir),
        settings.clone(),
        Some(crate::account::cookies_path(dir)),
    );
    queue.restore(dir);
    queue
}

// --- Tabs -------------------------------------------------------------------

/// A tab's address, title and page-level state (plan Task 14 `TabModel`).
///
/// `streams` mirrors the probe's answer so tests and the toolbar do not have
/// to unpack [`TabModel::probe`]; `probe == None` means "the probe has not
/// answered for this document", which is a different thing from "it answered
/// zero" ([`promo::nudge`] keys on that difference).
#[derive(Debug, Clone, PartialEq)]
pub struct TabModel {
    pub id: u32,
    pub url: String,
    pub title: String,
    pub favicon: Option<String>,
    pub loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub site: Option<SiteHit>,
    pub streams: usize,
    pub discarded: bool,
    pub last_active_ms: u64,
    /// The last probe answer for **this document**, cleared on navigation
    /// (including an in-page `pushState` change; plan Task 14's probe wiring).
    pub probe: Option<ProbeReport>,
}

impl TabModel {
    /// A blank tab: the new tab page, not a page load.
    pub fn blank(id: u32, at_ms: u64) -> Self {
        Self {
            id,
            url: String::new(),
            title: String::new(),
            favicon: None,
            loading: false,
            can_go_back: false,
            can_go_forward: false,
            site: None,
            streams: 0,
            discarded: false,
            last_active_ms: at_ms,
            probe: None,
        }
    }

    /// Whether the probe has answered for the current document. This is what
    /// `PromoInput::reported` carries (plan Task 14, `promo::nudge`'s doc).
    pub fn reported(&self) -> bool {
        self.probe.is_some()
    }

    /// What a tab pill says: the title, else the host, else the localized
    /// "new tab". The title and host are the site's words, never a key.
    fn display_title(&self) -> String {
        if !self.title.is_empty() {
            return self.title.clone();
        }
        if !self.url.is_empty() {
            return promo::root_host(&self.url);
        }
        t!("shell.new_tab").to_string()
    }
}

/// One entry of the new tab page's recent list (spec §5.1, plan Task 14).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Visit {
    pub host: String,
    pub url: String,
    pub title: String,
    pub at_ms: u64,
}

/// The tabs and the recency policy (spec §15-S5).
///
/// All methods run on the engine thread (the caller's component). The clock is
/// injectable for the same reason `download::queue::Queue`'s is: recency and
/// visit timestamps must be testable without sleeping.
#[derive(Clone)]
pub struct Tabs {
    tabs: Vec<TabModel>,
    active: u32,
    next_id: u32,
    dir: PathBuf,
    visits: Vec<Visit>,
    clock: Clock,
}

impl Tabs {
    /// Tabs backed by `dir`'s `recent-visits.json`, with a fresh blank tab.
    pub fn new(dir: impl Into<PathBuf>, clock: Clock) -> Self {
        let dir = dir.into();
        let visits = store::read_json::<Vec<Visit>>(&dir, VISITS_FILE).unwrap_or_default();
        let now = clock.now_ms();
        let mut tabs = Self {
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            dir,
            visits,
            clock,
        };
        tabs.open_at(String::new(), now);
        tabs
    }

    /// Opens a tab and makes it active. An empty URL is the new tab page.
    pub fn open(&mut self, url: impl Into<String>) -> u32 {
        let at = self.clock.now_ms();
        self.open_at(url, at)
    }

    fn open_at(&mut self, url: impl Into<String>, at_ms: u64) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        let url = url.into();
        let mut tab = TabModel::blank(id, at_ms);
        tab.url = url;
        tab.site = sites::classify(&tab.url);
        self.tabs.push(tab);
        self.active = id;
        self.rebalance();
        id
    }

    /// Closes `id`. The last tab is never left missing: closing it opens a
    /// blank one, as a browser does.
    pub fn close(&mut self, id: u32) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            let at = self.clock.now_ms();
            self.open_at(String::new(), at);
            return;
        }
        if self.active == id {
            let at = self.clock.now_ms();
            let index = index.min(self.tabs.len() - 1);
            let next = &mut self.tabs[index];
            next.last_active_ms = at;
            next.discarded = false;
            self.active = next.id;
        }
        self.rebalance();
    }

    /// Makes `id` active and revives it if it was discarded (a discarded tab
    /// comes back by loading its URL again).
    pub fn switch(&mut self, id: u32) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            return false;
        };
        tab.last_active_ms = self.clock.now_ms();
        tab.discarded = false;
        self.active = id;
        self.rebalance();
        true
    }

    /// Puts a tab to sleep by hand (S5): its web view goes away, its URL and
    /// title stay for the tab pill. [`Tabs::rebalance`] derives the field on
    /// every open/close/switch, so this is for callers that want to sleep a tab
    /// before the cap reaches it.
    ///
    /// The active tab refuses: a sleeping tab shows no page, and the visible one
    /// always keeps its web view (see [`Tabs::keep_live_ids`]).
    pub fn mark_discarded(&mut self, id: u32) -> bool {
        if id == self.active {
            return false;
        }
        match self.tabs.iter_mut().find(|tab| tab.id == id) {
            Some(tab) => {
                tab.discarded = true;
                true
            }
            None => false,
        }
    }

    /// Brings a discarded tab back and makes it the most recent, so the live
    /// cap keeps it.
    pub fn revive(&mut self, id: u32) -> bool {
        let at = self.clock.now_ms();
        match self.tabs.iter_mut().find(|tab| tab.id == id) {
            Some(tab) => {
                tab.discarded = false;
                tab.last_active_ms = at;
                self.rebalance();
                true
            }
            None => false,
        }
    }

    /// The active tab. There is always one (closing the last opens a blank).
    pub fn active(&self) -> &TabModel {
        self.tabs
            .iter()
            .find(|tab| tab.id == self.active)
            .expect("a tab is always active")
    }

    pub fn active_id(&self) -> u32 {
        self.active
    }

    pub fn get(&self, id: u32) -> Option<&TabModel> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut TabModel> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    /// Every tab, in the tab strip's order.
    pub fn tab_models(&self) -> Vec<TabModel> {
        self.tabs.clone()
    }

    /// The tabs whose web views may be mounted: **the active tab, always**, plus
    /// the two most recently active others (spec §15-S5). The active id is
    /// placed first by construction rather than by winning a timestamp
    /// comparison, so a batch of tabs opened in the same millisecond (session
    /// restore) cannot push the visible tab out of its own set.
    pub fn keep_live_ids(&self) -> Vec<u32> {
        let mut ids = Vec::with_capacity(KEEP_LIVE);
        ids.push(self.active);
        let mut others: Vec<&TabModel> = self
            .tabs
            .iter()
            .filter(|tab| tab.id != self.active && !tab.discarded)
            .collect();
        others.sort_by_key(|tab| std::cmp::Reverse((tab.last_active_ms, tab.id)));
        ids.extend(others.into_iter().take(KEEP_LIVE - 1).map(|tab| tab.id));
        ids
    }

    /// Sleeps every tab outside [`Tabs::keep_live_ids`], so `TabModel::discarded`
    /// is a live fact a tab pill can show instead of a field only tests set.
    /// Called by every operation that changes recency (open/close/switch/revive).
    fn rebalance(&mut self) {
        let live = self.keep_live_ids();
        for tab in &mut self.tabs {
            tab.discarded = !live.contains(&tab.id);
        }
    }

    /// The ids that actually have a page to show, in tab order (a blank tab
    /// has no web view to mount).
    pub fn webview_ids(&self) -> Vec<u32> {
        let live = self.keep_live_ids();
        self.tabs
            .iter()
            .filter(|tab| live.contains(&tab.id) && !tab.url.is_empty())
            .map(|tab| tab.id)
            .collect()
    }

    /// A page started loading: a new document, so the previous document's
    /// probe answer is gone (plan Task 14's probe wiring).
    pub fn begin_load(&mut self, id: u32, url: &str) {
        if let Some(tab) = self.get_mut(id) {
            tab.loading = true;
            tab.url = url.to_string();
            tab.site = sites::classify(url);
            tab.probe = None;
            tab.streams = 0;
        }
    }

    /// A native navigation state change (a load, a history change, or an SPA
    /// `pushState` — nsh reports all three here, which is why the reported bit
    /// is cleared here and not only by the probe's in-page timer; plan Task 14,
    /// `promo::nudge`'s stale-count hazard).
    ///
    /// Returns whether the URL changed.
    pub fn navigation(
        &mut self,
        id: u32,
        url: &str,
        title: &str,
        loading: bool,
        can_go_back: bool,
        can_go_forward: bool,
    ) -> bool {
        let Some(tab) = self.get_mut(id) else {
            return false;
        };
        let changed = tab.url != url;
        if changed {
            tab.url = url.to_string();
            tab.site = sites::classify(url);
            tab.probe = None;
            tab.streams = 0;
        }
        if !title.is_empty() {
            tab.title = title.to_string();
        }
        tab.loading = loading;
        tab.can_go_back = can_go_back;
        tab.can_go_forward = can_go_forward;
        changed
    }

    /// Navigates the active tab to `url`, which the caller resolved (the
    /// address bar runs [`address_input_submits`] first). Telling the mounted
    /// web view to load is the caller's job; changing the URL here is what
    /// makes a blank tab grow its first web view.
    pub fn navigate_active(&mut self, url: &str) {
        let id = self.active;
        if let Some(tab) = self.get_mut(id)
            && tab.url != url
        {
            tab.url = url.to_string();
            tab.site = sites::classify(url);
            tab.probe = None;
            tab.streams = 0;
            tab.loading = true;
        }
    }

    /// Attaches a probe answer to `id`; the next navigation clears it.
    ///
    /// **A report about another document is dropped** (R14 P1#2). The probe
    /// keeps its candidate set for the whole tab session and an in-page
    /// navigation (`pushState`) does not reset it, so the script can post the
    /// previous page's count up to a second after the shell cleared the tab;
    /// accepting it would re-light the badge on a page nobody measured.
    /// `ProbeReport::href` is `location.href` verbatim, so the comparison is an
    /// exact string one (normalising here would make honest reports look stale).
    pub fn set_probe(&mut self, id: u32, report: ProbeReport) {
        let Some(tab) = self.get_mut(id) else {
            return;
        };
        if !report.href.is_empty() && report.href != tab.url {
            return;
        }
        tab.streams = report.streams;
        tab.probe = Some(report);
    }

    /// Records a finished page in the recent list: same URL moves to the
    /// front, the list keeps [`MAX_VISITS`] entries, and a page that is not
    /// `http(s)` (a blank tab, an error page) is not a visit.
    pub fn record_visit(&mut self, tab: &TabModel) {
        if !(tab.url.starts_with("https://") || tab.url.starts_with("http://")) {
            return;
        }
        let host = promo::root_host(&tab.url);
        if host.is_empty() {
            return;
        }
        let visit = Visit {
            host,
            url: tab.url.clone(),
            title: tab.title.clone(),
            at_ms: self.clock.now_ms(),
        };
        self.visits.retain(|old| old.url != visit.url);
        self.visits.insert(0, visit);
        self.visits.truncate(MAX_VISITS);
        if let Err(error) = store::write_json_atomic(&self.dir, VISITS_FILE, &self.visits) {
            log::warn!("recent visits not saved: {error}");
        }
    }

    /// The recent list, newest first (up to [`MAX_VISITS`]).
    pub fn visits(&self) -> Vec<Visit> {
        self.visits.clone()
    }

    /// The entries a new tab page shows ([`NEW_TAB_VISITS`]).
    pub fn new_tab_visits(&self) -> Vec<Visit> {
        self.visits.iter().take(NEW_TAB_VISITS).cloned().collect()
    }
}

/// The model layer's equality deliberately ignores the clock: a clock tick is
/// not a change any view binds to, and a `Signal<Tabs>` must not redraw when one
/// fires.
impl PartialEq for Tabs {
    fn eq(&self, other: &Self) -> bool {
        self.tabs == other.tabs
            && self.active == other.active
            && self.next_id == other.next_id
            && self.dir == other.dir
            && self.visits == other.visits
    }
}

impl std::fmt::Debug for Tabs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tabs")
            .field("tabs", &self.tabs)
            .field("active", &self.active)
            .field("visits", &self.visits.len())
            .finish()
    }
}

// --- The media button -------------------------------------------------------

/// What the toolbar's「媒体」button says (spec §5.1, plan Task 14).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaButtonLabel {
    /// Not ready or not decisive: 「媒体」.
    Idle,
    /// A whitelisted single item with formats ready: 「下载」.
    Download,
    /// A page that earns a card: 「专业版」.
    Pro,
    /// Nothing to act on: greyed out.
    Disabled,
}

impl MediaButtonLabel {
    /// The locale key the toolbar draws and screen readers hear.
    pub fn label_key(self) -> &'static str {
        match self {
            MediaButtonLabel::Idle => "shell.media.idle",
            MediaButtonLabel::Download => "shell.media.download",
            MediaButtonLabel::Pro => "shell.media.pro",
            MediaButtonLabel::Disabled => "shell.media.disabled",
        }
    }

    pub fn is_disabled(self) -> bool {
        self == MediaButtonLabel::Disabled
    }
}

/// The button's state on `tab` (plan Task 14 Step 1's table):
///
/// - whitelisted single item: `Download` once the probe saw media, else
///   `Idle` (the `-J` parse is still running);
/// - a page that may earn a card: `Pro` at the auto card's threshold,
///   `Idle` one below it (manual only, the [`promo::nudge`] tier);
/// - no media at all: `Disabled`.
pub fn media_label(tab: &TabModel) -> MediaButtonLabel {
    match tab.site {
        Some(SiteHit {
            kind: PageKind::Single,
            ..
        }) => {
            if tab.streams > 0 {
                MediaButtonLabel::Download
            } else {
                MediaButtonLabel::Idle
            }
        }
        Some(SiteHit {
            kind: PageKind::List,
            ..
        })
        | None => {
            if tab.streams == 0 {
                MediaButtonLabel::Disabled
            } else if tab.streams >= cfg::PROMO_MIN_STREAMS {
                MediaButtonLabel::Pro
            } else {
                MediaButtonLabel::Idle
            }
        }
    }
}

/// What a press on the「媒体」button does (plan Task 14's `decide_manual` path).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MediaPress {
    /// A whitelisted single item: open the format panel (Task 15). The id names
    /// the tab the press was made on, so an async consumer records against the
    /// right page even if the user switched tabs meanwhile.
    Panel(u32),
    /// The page earns a card when the user asks: open it (Task 15). Same tab id,
    /// because `after_shown`/`rearm_badge` key on that tab's URL.
    Card(u32, PromoCard),
    /// 「媒体资源」: show the panel on this tab and detect now, whatever Auto
    /// says (spec §5.2). The always-enabled manual entry: no badge handling,
    /// no disabled state, and every page answers the press.
    Hub(u32),
    /// Nothing to show.
    None,
}

/// The probe-backed input for `url`, whether or not it answered: a tab without
/// a report says `reported: false`, which is what keeps a stale count from
/// lighting the badge.
pub fn promo_input<'a>(
    tab: &'a TabModel,
    settings: &'a Settings,
    today: &'a str,
) -> PromoInput<'a> {
    PromoInput {
        url: &tab.url,
        streams: tab.streams,
        truncated: tab.probe.as_ref().is_some_and(|report| report.truncated),
        reported: tab.reported(),
        today,
        seen: &settings.promo_seen,
        nudged: &settings.nudged,
        day: &settings.promo_day,
    }
}

/// Whether the「媒体」button carries the 4px badge (plan Task 14: `nudge` is
/// the only consumer). Every condition is `promo::nudge`'s; this function adds
/// no gate of its own. Drawing the badge records nothing; pressing it consumes
/// it once per site ([`media_click`], spec §8.1.7).
pub fn badge(tab: &TabModel, settings: &Settings, deny: &DenyList, today: &str) -> bool {
    promo::nudge(&promo_input(tab, settings, today), deny)
}

/// What pressing the「媒体」button does on `tab`.
///
/// A whitelisted single item belongs to the format panel; everything else goes
/// through [`promo::decide_manual`], never [`promo::decide`], and nothing here
/// records a showing — `promo::after_shown` runs only when Task 15 actually
/// draws a card.
pub fn media_press(
    tab: &TabModel,
    settings: &Settings,
    deny: &DenyList,
    today: &str,
) -> MediaPress {
    if matches!(
        tab.site,
        Some(SiteHit {
            kind: PageKind::Single,
            ..
        })
    ) {
        return MediaPress::Panel(tab.id);
    }
    match promo::decide_manual(&promo_input(tab, settings, today), deny) {
        Some(card) => MediaPress::Card(tab.id, card),
        None => MediaPress::None,
    }
}

/// A toolbar press: the decision plus whether it used the badge (spec §8.1.7).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MediaClick {
    pub press: MediaPress,
    /// The badge was showing, so this press is remembered (`promo::consume_badge`:
    /// once per site, never a showing, never a budget slot). Task 15's half of the
    /// protocol, stated exactly:
    /// - the card this press asked for opened → `promo::after_shown` (the single
    ///   recording point);
    /// - `promo::rearm_badge` **only** for the navigation race, where the tab has
    ///   no `ProbeReport` any more (`reported == false`) and the press could not be
    ///   judged at all. A page that was measured and simply earned no card stays
    ///   consumed — that is the design, not a bug (T13).
    pub badge: bool,
}

/// The press's whole effect: decide (see [`media_press`]) and consume the
/// badge when the dot was showing. The caller saves `settings`; the button's
/// dot disappears because `promo::nudge` then reads the site as nudged.
pub fn media_click(
    tab: &TabModel,
    settings: &mut Settings,
    deny: &DenyList,
    today: &str,
) -> MediaClick {
    let badge = badge(tab, settings, deny, today);
    let press = media_press(tab, settings, deny, today);
    if badge {
        // The press marker without a showing: `consume_badge` writes
        // `Settings::nudged` (trimmed to `NUDGED_MAX`) and never `promo_seen`
        // or the day's budget (spec §8.1.7). The press is consumed whenever the
        // dot was up; `rearm_badge` answers a lost report, not a declined page.
        promo::consume_badge(settings, &tab.url);
    }
    MediaClick { press, badge }
}

// --- The address bar --------------------------------------------------------

/// Where an address-bar entry goes (spec §5.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Navigation {
    Url(String),
    Search(String),
}

/// What the user is doing with the address field: the current page's URL and
/// the typed text are two states, and a navigation must not overwrite typing
/// (plan Task 14's address-bar rule).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Address {
    pub text: String,
    /// Set by the first keystroke, cleared by a submit; while `true`,
    /// [`Address::follow`] leaves the text alone.
    pub editing: bool,
}

impl Address {
    /// The page navigated: show its URL unless the user is typing.
    pub fn follow(&mut self, url: &str) {
        if !self.editing {
            self.text = url.to_string();
        }
    }

    /// The user typed: remember it and stop navigation from stealing it. Only
    /// the field's `on_change` may call this — every programmatic change (a new
    /// tab, a closed tab, switching tabs) goes through [`Address::reset`], so a
    /// stray `typed("")` cannot leave the field permanently "being typed in".
    pub fn typed(&mut self, text: &str) {
        self.editing = true;
        self.text = text.to_string();
    }

    /// Shows `url` and hands the field back to the page (R14 P2#3): a tab
    /// change or a submitted navigation must clear `editing`, or every later
    /// [`Address::follow`] is swallowed and the bar never tracks the page again.
    pub fn reset(&mut self, url: &str) {
        self.text = url.to_string();
        self.editing = false;
    }

    /// The user pressed Enter. On a navigation the field keeps the typed text
    /// (a search term keeps its words) and stops being edited; on an empty entry
    /// nothing changes.
    pub fn submitted(&mut self, text: &str, engine: SearchEngine) -> Option<Navigation> {
        let navigation = address_input_submits(text, engine)?;
        self.text = text.trim().to_string();
        self.editing = false;
        Some(navigation)
    }
}

/// The four classes of an address-bar entry (plan Task 14 Step 1): empty does
/// nothing, anything with a scheme is a URL, a bare host is a URL with
/// `https://`, and everything else is a search.
pub fn address_input_submits(text: &str, engine: SearchEngine) -> Option<Navigation> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if has_scheme(text) {
        return Some(Navigation::Url(text.to_string()));
    }
    if looks_like_host(text) {
        return Some(Navigation::Url(format!("{}{text}", scheme_for(text))));
    }
    Some(Navigation::Search(engine.search_url(text)))
}

/// A scheme written out in full (`https://`, `nsh://`) or one of the schemes
/// that carries no `//` and is still a URL (`about:blank`, `mailto:…`).
fn has_scheme(text: &str) -> bool {
    if let Some(index) = text.find("://") {
        let scheme = &text[..index];
        if !scheme.is_empty() && is_scheme(scheme) {
            return true;
        }
    }
    let lower = text.to_ascii_lowercase();
    ["about:", "mailto:", "data:", "file:", "blob:"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

fn is_scheme(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Whether the text's authority is a hostname: a bracketed IPv6 literal, an
/// IPv4 literal, `localhost`, or a name whose last label is a suffix the public
/// suffix list actually lists. Anything with a space, an email's `@`, or a
/// one-word phrase is a search.
///
/// **The list is the whole rule, on purpose: no filename heuristics.** A token
/// with a listed suffix navigates, so `app.py` and `README.md` are hosts here
/// exactly as they are in Chrome and Firefox (`.py` is Paraguay, `.md` is
/// Moldova), while `node.js` is a search (`.js` is not listed). Adding a
/// "looks like a file" exception table would be a second, unverifiable rule that
/// also misfires on real sites (`site.md`, `blog.js`); the cost of being wrong
/// is one failed navigation, not lost data. Task 19/21: leave it as it is.
fn looks_like_host(text: &str) -> bool {
    let authority = text.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') || authority.chars().any(char::is_whitespace) {
        return false;
    }
    let authority = authority.strip_suffix('.').unwrap_or(authority);
    let Some(host) = host_of(authority) else {
        return false;
    };
    if host.is_empty() {
        return false;
    }
    if let Some(inner) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return inner.parse::<std::net::Ipv6Addr>().is_ok();
    }
    if host == "localhost" || is_ipv4(host) {
        return true;
    }
    // A listed suffix *with* a label in front of it. `psl` follows the list's
    // own "unknown TLD" fallback, so `psl::domain_str("node.js")` answers
    // `node.js` and would send the user to a site that cannot exist;
    // `Suffix::is_known` is the listed-or-not test, and `domain_str` is what
    // rejects a bare suffix with no label (`youtube` is a gTLD, not a site).
    let listed = psl::suffix(host.as_bytes()).is_some_and(|suffix| suffix.is_known());
    if listed && psl::domain_str(host).is_some() {
        return true;
    }
    // `psl` stores punycode, so a Unicode IDN (`пример.рф`) misses the list;
    // accept a dotted non-ASCII name, and keep ASCII words on the rule above.
    !host.is_ascii()
        && host.split('.').count() >= 2
        && host.split('.').all(|label| !label.is_empty())
        && host
            .rsplit('.')
            .next()
            .is_some_and(|tld| tld.chars().count() >= 2)
}

/// The host part of an authority, port stripped. Bracketed IPv6 keeps its
/// brackets (`[::1]`) so callers can tell it apart; a malformed port is `None`
/// (that is a search, not a page).
fn host_of(authority: &str) -> Option<&str> {
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest.find(']')?;
        let after = &rest[end + 1..];
        if !after.is_empty() {
            let port = after.strip_prefix(':')?;
            if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
        }
        return Some(&authority[..end + 2]);
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => {
            Some(host)
        }
        Some(_) => None,
        None => Some(authority),
    }
}

fn is_ipv4(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.parse::<u8>().is_ok())
}

/// Hosts the user or a local proxy runs go over `http`; everything else gets
/// `https`.
fn scheme_for(text: &str) -> &'static str {
    let authority = text.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host_of(authority).unwrap_or_default();
    let local = host == "localhost"
        || is_ipv4(host)
        || host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .is_some_and(|inner| inner.parse::<std::net::Ipv6Addr>().is_ok());
    if local { "http://" } else { "https://" }
}

/// Advances the queue and publishes its snapshot: the one place the driver's
/// two halves meet, so the test that removes the tick lands here.
pub fn drive_queue(queue: &mut Queue) -> Vec<TaskView> {
    queue.tick();
    queue.snapshot()
}

// --- The queue driver -------------------------------------------------------

/// How often the shell drives the queue (plan Task 14, spec §7.5). One place so
/// a change to the period is a change a test can see.
pub fn queue_tick_period() -> Duration {
    Duration::from_millis(cfg::PROGRESS_FLUSH_MS)
}

/// The shell's queue driver: advances the queue and publishes its snapshot
/// every [`queue_tick_period`] on the engine thread, whatever tab is open and
/// whether or not the window has focus.
///
/// Started by `App` in its **component** scope, not inside the window's content
/// region: on macOS closing the window leaves the process (and the downloads)
/// running, and an interval owned by the window would stop the queue with it.
pub fn start_queue_ticker(
    queue: Rc<RefCell<Queue>>,
    downloads: Signal<Vec<TaskView>>,
) -> Spawned<()> {
    // Test seam (R14 M11): a headless run of `App` asserts that the app installs
    // exactly one driver and that it fires on its period. Compiled out of the
    // shipped app.
    #[cfg(test)]
    DRIVER_INSTALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    set_interval(queue_tick_period(), move || {
        #[cfg(test)]
        DRIVER_TICKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let snapshot = {
            let mut queue = queue.borrow_mut();
            drive_queue(&mut queue)
        };
        downloads.set(snapshot);
    })
}

/// Test scaffold only: how many queue drivers the app installed. Nothing in the
/// shipped app may read it — the driver's behaviour comes from `set_interval`, and
/// a runtime branch on this counter would be a bug, not a feature.
#[cfg(test)]
pub static DRIVER_INSTALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Test scaffold only: how many times the driver fired. No production logic reads
/// it (see [`DRIVER_INSTALLS`]); it exists so a headless test can assert the
/// install count and the period.
#[cfg(test)]
pub static DRIVER_TICKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Tests that mount [`crate::App`] must hold this for the whole mount: the
/// driver counters above are process-global, and two `App`s mounting at once
/// would make one test's "exactly one driver" assertion read the other's
/// install. Production code never touches it.
#[cfg(test)]
pub static APP_MOUNT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The app's local date as `YYYY-MM-DD`, for the promo day counter.
///
/// UTC rather than the platform's local zone: the value only decides when a
/// day's budget rolls over, and the alternative is a platform clock API this
/// task does not own (Task 17/19 can refine it). `now_ms` is a parameter so the
/// conversion is testable.
pub fn today_utc(now_ms: u64) -> String {
    let days = (now_ms / 86_400_000) as i64;
    // Howard Hinnant's days-from-civil, inverted (proleptic Gregorian).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    format!("{year:04}-{month:02}-{day:02}")
}

/// The promo gate's date, read at judgement time (R14 P1#1): `promo` compares
/// the caller's `today` with the day the budget counter belongs to, so a value
/// captured while the window was built would freeze the counter's rollover until
/// a restart.
pub fn today_now(clock: &Clock) -> String {
    today_utc(clock.now_ms())
}

/// [`badge`] against the clock: the callers' fresh-date entry point.
pub fn badge_now(tab: &TabModel, settings: &Settings, deny: &DenyList, clock: &Clock) -> bool {
    badge(tab, settings, deny, &today_now(clock))
}

/// [`media_click`] against the clock: the callers' fresh-date entry point.
pub fn media_click_now(
    tab: &TabModel,
    settings: &mut Settings,
    deny: &DenyList,
    clock: &Clock,
) -> MediaClick {
    media_click(tab, settings, deny, &today_now(clock))
}

// --- The new tab page -------------------------------------------------------

/// Tiles per row on the new tab page (owner's plan A: 4 + 3 on the seven tiles).
pub const TILES_PER_ROW: usize = 4;

/// The test-id stem of the "more sites" tile, which belongs to no [`Site`].
pub const MORE_TILE_KEY: &str = "more";

/// One tile of the new tab page's site grid (spec §5.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteTile {
    /// The site whose brand mark and name the tile shows; `None` is the
    /// 「更多网站 2000+」 tile: a generic globe, a translated name, no home page.
    pub site: Option<Site>,
    /// The pro build's territory: the tile wears a 🔒 and its press opens the
    /// pro prompt instead of navigating (spec §5.1).
    pub locked: bool,
    /// The site's display name, from the same table Task 15's panel header uses
    /// ([`crate::sniff::oembed::site_label`]). The grid names sites; it does not
    /// translate them, and a second spelling of "YouTube" is how these drift.
    /// Empty for the 「更多网站」 tile, whose name comes from `shell.newtab.more`.
    pub label: &'static str,
    /// Where pressing the tile navigates the current tab. Empty for a locked
    /// tile: the press never navigates.
    pub url: String,
}

impl SiteTile {
    /// The id stem shared by the tile's test ids: the site's domain, or
    /// [`MORE_TILE_KEY`] for the 「更多网站」 tile.
    pub fn key(&self) -> &'static str {
        match self.site {
            Some(site) => site.domain(),
            None => MORE_TILE_KEY,
        }
    }

    /// The name drawn under the mark: the brand's own for the six sites (a
    /// proper noun, never a key), the catalogue's for the 「更多网站」 tile.
    pub fn label_text(&self) -> String {
        match self.site {
            Some(_) => self.label.to_string(),
            None => t!("shell.newtab.more").to_string(),
        }
    }
}

/// The brand mark's side, in points (the grid's icon box).
pub const TILE_LOGO_SIZE: f32 = 44.0;

/// The mark's contrast ring, in points (see [`site_tile_view`]).
pub const TILE_RING_WIDTH: f32 = 1.0;

/// A tile's mark as SVG markup, from the vendored simple-icons paths
/// ([`crate::site_icons`]). Callers build it once per view, never in a reactive
/// closure: `markup` writes a `String`, and a repaint must not re-format it.
/// The 「更多网站」 tile has no [`Site`] and draws the generic globe in
/// [`site_tile_view`], not a brand path.
pub fn site_tile_logo(site: Site) -> String {
    site_icons::markup(site, TILE_LOGO_SIZE)
}

/// The grid's product list: the three free sites first, then the three
/// locked brand tiles this build hands to the pro version, then the locked
/// 「更多网站 2000+」 tile in the old Reddit slot — Reddit itself is gone from
/// the grid, and every locked tile carries the same pro prompt.
pub fn site_tiles() -> Vec<SiteTile> {
    let free = Site::FREE.iter().map(|site| SiteTile {
        site: Some(*site),
        locked: false,
        label: crate::sniff::oembed::site_label(*site),
        url: site.home_url(),
    });
    let pro = [Site::Instagram, Site::Twitch, Site::Vimeo]
        .iter()
        .map(|site| SiteTile {
            site: Some(*site),
            locked: true,
            label: crate::sniff::oembed::site_label(*site),
            url: String::new(),
        });
    let more = std::iter::once(SiteTile {
        site: None,
        locked: true,
        label: "",
        url: String::new(),
    });
    free.chain(pro).chain(more).collect()
}

/// The tiles in rows of [`TILES_PER_ROW`] (4 + 3).
pub fn tile_rows() -> Vec<Vec<SiteTile>> {
    site_tiles()
        .chunks(TILES_PER_ROW)
        .map(<[SiteTile]>::to_vec)
        .collect()
}

/// Which mutually exclusive lower section the page shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewTabSection {
    /// The three steps, only while there is nothing to remember.
    Steps,
    /// The recent visits, once there are any.
    Recent,
}

/// The three-step guide belongs to the empty state alone (owner's plan A): as
/// soon as the install has any recent visit, the cards replace it.
pub fn new_tab_section(visits: &[Visit]) -> NewTabSection {
    if visits.is_empty() {
        NewTabSection::Steps
    } else {
        NewTabSection::Recent
    }
}

/// A free tile press navigates the **current** tab to the site's home page — a
/// browser's "most visited" grid, not a new-tab open (owner's plan A). A
/// locked tile never navigates: the caller shows the pro prompt instead, and
/// this function refuses its press as the model's own guard.
pub fn press_site_tile(tabs: &mut Tabs, tile: &SiteTile) {
    if tile.locked {
        return;
    }
    tabs.navigate_active(&tile.url);
}
// --- The shell's view -------------------------------------------------------

/// The state the shell binds to. Later tasks add their own signals to the root
/// component; these are the ones the shell itself reads.
///
/// Created by `App` **once, in the component's scope** (not inside the window's
/// content region): the refs below are what Task 15 anchors its panel to, and
/// the queue's interval must outlive the window (macOS keeps the process alive
/// after the last window closes). `Clone` is cheap: signals are `Copy`, the
/// queue and deny list are `Rc`s.
#[derive(Clone)]
pub struct ShellState {
    pub tabs: Signal<Tabs>,
    pub address: Signal<Address>,
    pub settings: Signal<Settings>,
    pub downloads: Signal<Vec<TaskView>>,
    /// The last「媒体」press, for Task 15 to pick up and clear. The press
    /// carries its tab id, so a late consumer records against the right page.
    pub media_request: Signal<Option<MediaPress>>,
    pub sidebar_open: Signal<bool>,
    pub queue: Rc<RefCell<Queue>>,
    pub deny: Rc<DenyList>,
    /// The data directory: saving settings after a badge press (spec §8.1.7)
    /// and the recent-visits file share it.
    pub dir: PathBuf,
    /// Every promo judgement reads its date through this clock (R14 P1#1).
    pub clock: Clock,
    /// The「媒体」button: Task 15's panel anchors under it (spec §5.2).
    pub media_button: ElementRef,
    /// The toolbar's address input: the `mod+l` menu item focuses it.
    pub address_field: ElementRef,
    /// The newer version the quiet check — or the last cached check — found
    /// (plan Task 19). `None` when there is nothing to announce.
    pub update_notice: Signal<Option<String>>,
    /// Dismiss the notice for the version it shows: the settings saver
    /// records it and the strip goes away. It installs nothing and restarts
    /// nothing (spec §10).
    pub dismiss_update: Rc<dyn Fn()>,
    /// The locked press being confirmed: a locked tile on the new tab page
    /// raises it, and `App`'s prompt view answers it (spec §5.2's free tier).
    pub pro_prompt: Signal<Option<crate::ui::pro_prompt::ProPrompt>>,
}

/// Where later tasks mount their views.
///
/// `panel` is Task 15's element: while [`panels_overlay`] it should be an
/// `overlay()` anchored to [`ShellState::media_button`]; when the panels
/// squeeze, it is a fixed-width column. `sidebar` is Task 16's 320-wide column.
/// Both are inserted into the shell's content row, in that order.
#[derive(Default)]
pub struct ShellSlots {
    pub panel: Option<AnyElement>,
    pub sidebar: Option<AnyElement>,
}

impl ShellSlots {
    pub fn empty() -> Self {
        Self::default()
    }
}

/// A toolbar arrow or glyph button. Screen readers hear `key`, while the
/// drawn glyph stays the same in every language (`←`, `→`, `⟳`).
fn nav_button(
    key: &'static str,
    glyph: &'static str,
    enabled: impl Fn() -> bool + Copy + 'static,
    action: Rc<dyn Fn()>,
) -> impl IntoElement {
    text(glyph)
        .px(px(8.0))
        .text_size(px(15.0))
        .label(move || t!(key).to_string())
        .text_color(move || {
            if enabled() {
                theme().foreground
            } else {
                theme().muted_foreground
            }
        })
        .window_drag(false)
        .on_press(move || action())
}

/// Builds the shell (spec §5.1). The caller mounts the returned element as its
/// window content and keeps [`ShellState`] for the slots' signals and refs.
pub fn shell(state: ShellState, slots: ShellSlots) -> AnyElement {
    let ShellState {
        tabs,
        address,
        settings,
        downloads,
        media_request,
        sidebar_open,
        queue: _,
        deny,
        dir,
        clock,
        media_button,
        address_field,
        update_notice,
        dismiss_update,
        pro_prompt,
    } = state;
    let web_refs: Rc<RefCell<HashMap<u32, ElementRef>>> = Rc::new(RefCell::new(HashMap::new()));

    let new_tab = {
        move || {
            tabs.update(|tabs| {
                tabs.open(String::new());
            });
            // A new tab is not "typing": `typed("")` here would leave the field
            // permanently edited and swallow every later `follow` (R14 P2#3).
            address.update(|address| address.reset(""));
        }
    };

    let close_tab = {
        move |id: u32| {
            tabs.update(|tabs| tabs.close(id));
            let url = tabs.with(|tabs| tabs.active().url.clone());
            address.update(|address| address.reset(&url));
        }
    };

    let select_tab = {
        move |id: u32| {
            tabs.update(|tabs| {
                tabs.switch(id);
            });
            let url = tabs.with(|tabs| tabs.active().url.clone());
            address.update(|address| address.reset(&url));
        }
    };

    // Typing: only the address field's state changes; the page is untouched.
    let edit_address = { move |text: &str| address.update(|address| address.typed(text)) };

    // A navigation target, from the address bar or a recent visit: the model
    // gets the new URL, and a mounted web view is told to load it (a blank tab
    // grows its first web view with this URL instead).
    let goto = {
        let web_refs = Rc::clone(&web_refs);
        Rc::new(move |url: String| {
            tabs.update(|tabs| tabs.navigate_active(&url));
            let id = tabs.with(Tabs::active_id);
            let web = web_refs.borrow().get(&id).copied();
            if let Some(web) = web
                && let Some(load) = WebLoad::new(url, Vec::new())
            {
                web.load(load);
            }
        })
    };

    let submit_address: Rc<dyn Fn(&str)> = {
        let goto = Rc::clone(&goto);
        Rc::new(move |text: &str| {
            let engine = settings.with(|settings| settings.search_engine);
            let mut navigation = None;
            address.update(|address| navigation = address.submitted(text, engine));
            if let Some(navigation) = navigation {
                let url = match navigation {
                    Navigation::Url(url) | Navigation::Search(url) => url,
                };
                goto(url);
            }
        })
    };

    let on_media = {
        let deny = Rc::clone(&deny);
        let dir = dir.clone();
        let clock = clock.clone();
        move || {
            let tab = tabs.with(|tabs| tabs.active().clone());
            let mut updated = settings.with(|settings| settings.clone());
            // The date is read per judgement, through the clock: a build-time
            // `today` freezes the day's budget until the app restarts.
            let click = media_click_now(&tab, &mut updated, &deny, &clock);
            if click.badge {
                settings.set(updated.clone());
                if let Err(error) = crate::settings::save(&dir, &updated) {
                    log::warn!("settings not saved after a badge press: {error}");
                }
            }
            media_request.set(Some(click.press));
        }
    };
    let on_media_hub = {
        move || {
            let id = tabs.with(Tabs::active_id);
            media_request.set(Some(MediaPress::Hub(id)));
        }
    };

    let reload = {
        let web_refs = Rc::clone(&web_refs);
        move || {
            let id = tabs.with(Tabs::active_id);
            if let Some(web) = web_refs.borrow().get(&id).copied() {
                if tabs.with(|tabs| tabs.active().loading) {
                    web.stop_loading();
                } else {
                    web.reload();
                }
            }
        }
    };

    let go_back = {
        let web_refs = Rc::clone(&web_refs);
        move || {
            let id = tabs.with(Tabs::active_id);
            if let Some(web) = web_refs.borrow().get(&id).copied() {
                web.go_back();
            }
        }
    };

    let go_forward = {
        let web_refs = Rc::clone(&web_refs);
        move || {
            let id = tabs.with(Tabs::active_id);
            if let Some(web) = web_refs.borrow().get(&id).copied() {
                web.go_forward();
            }
        }
    };

    // Keyboard: the app's own menu is how nsh 0.9 registers shortcuts without a
    // web-page key listener (spec §5.1: mod+L / mod+T / mod+W).
    {
        let field = address_field;
        set_application_menu(vec![
            MenuItem::submenu(
                t!("shell.menu.file"),
                vec![
                    MenuItem::new(t!("shell.menu.new_tab"))
                        .shortcut("mod+t")
                        .on_select(move || {
                            tabs.update(|tabs| {
                                tabs.open(String::new());
                            });
                            address.update(|address| address.reset(""));
                        }),
                    MenuItem::new(t!("shell.menu.close_tab"))
                        .shortcut("mod+w")
                        .on_select({
                            move || {
                                let id = tabs.with(Tabs::active_id);
                                tabs.update(|tabs| tabs.close(id));
                                address.update(|address| {
                                    let url = tabs.with(|tabs| tabs.active().url.clone());
                                    address.reset(&url);
                                });
                            }
                        }),
                ],
            ),
            MenuItem::submenu(
                t!("shell.menu.view"),
                vec![
                    MenuItem::new(t!("shell.menu.focus_address"))
                        .shortcut("mod+l")
                        .on_select(move || field.focus()),
                ],
            ),
        ]);
    }

    // The tab strip.
    let tab_bar = {
        let close = close_tab;
        let select = select_tab;
        view()
            .h(px(42.0))
            .flex_row()
            .items_center()
            .window_drag(true)
            .pl(move || title_bar().left + px(8.0))
            // The system group (`ui::settings::settings_gear`) is mounted
            // absolutely over this row's right end, and the「+」below is the row's
            // last child: without this reservation the group sits on top of the
            //「+」and the press lands on the gear instead.
            .pr(move || title_bar().right + px(8.0) + px(crate::ui::settings::SYSTEM_GROUP_WIDTH))
            .gap(px(4.0))
            .bg(move || theme().background)
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .flex_1()
                    .child(each(
                        move || tabs.with(Tabs::tab_models),
                        |tab| tab.id,
                        move |tab, _| tab_pill(tabs, tab, select, close),
                    )),
            )
            .child(
                // A pressable "+" with no shortcut conflict (mod+t is the menu):
                // a button shape with the hover/active states the tiles already
                // use (spec §5), not a bare glyph.
                view()
                    .test_id("tab-new")
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(move || theme().radius)
                    .bg(move || theme().muted)
                    .label(move || t!("shell.tab.new").to_string())
                    .window_drag(false)
                    .hover(|style| style.bg(move || theme().accent))
                    .active(|style| style.bg(move || theme().primary))
                    .on_press(new_tab)
                    .child(
                        text("+")
                            .text_size(px(15.0))
                            .text_color(move || theme().muted_foreground),
                    ),
            )
            .child(window_controls())
    };

    // The toolbar.
    let toolbar = {
        let clock = clock.clone();

        let media_label_text = move || {
            let label = tabs.with(|tabs| media_label(tabs.active()));
            t!(label.label_key()).to_string()
        };
        let media_disabled = move || tabs.with(|tabs| media_label(tabs.active()).is_disabled());
        let badge_visible = move || {
            let tab = tabs.with(|tabs| tabs.active().clone());
            let settings = settings.with(|settings| settings.clone());
            // Fresh date on every render of the dot (R14 P1#1).
            badge_now(&tab, &settings, &deny, &clock)
        };
        // The tasks the queue has not finished with — spec §5.1's `[≡ 5]`.
        let active = move || {
            downloads.with(|downloads| {
                downloads
                    .iter()
                    .filter(|task| {
                        matches!(task.state, TaskState::Pending | TaskState::Downloading)
                    })
                    .count()
            })
        };

        view()
            .h(px(42.0))
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .px(px(8.0))
            .bg(move || theme().background)
            .child(nav_button(
                "shell.nav.back",
                "←",
                move || tabs.with(|tabs| tabs.active().can_go_back),
                Rc::new(go_back),
            ))
            .child(nav_button(
                "shell.nav.forward",
                "→",
                move || tabs.with(|tabs| tabs.active().can_go_forward),
                Rc::new(go_forward),
            ))
            .child(nav_button(
                "shell.nav.reload",
                "⟳",
                || true,
                Rc::new(reload),
            ))
            .child(
                input()
                    .value(move || address.with(|address| address.text.clone()))
                    .placeholder(move || t!("shell.address.placeholder").to_string())
                    .element_ref(&address_field)
                    .flex_1()
                    .window_drag(false)
                    .on_change(edit_address)
                    .on_submit({
                        let submit = Rc::clone(&submit_address);
                        move |text: &str| submit(text)
                    }),
            )
            .child(
                // The「媒体资源」button: the always-open panel entry. Unlike「媒体」
                // beside it it never disables — the press opens the float and
                // detects this page (spec §5.2's manual mode).
                view()
                    .test_id("media-hub-button")
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(move || theme().radius)
                    .bg(move || theme().muted)
                    .label(move || t!("shell.media.hub").to_string())
                    .window_drag(false)
                    .hover(|style| style.bg(move || theme().accent))
                    .active(|style| style.bg(move || theme().primary))
                    .on_press(on_media_hub)
                    .child(
                        text(move || t!("shell.media.hub").to_string())
                            .text_size(px(12.0))
                            .text_color(move || theme().foreground),
                    ),
            )
            .child(
                // The「媒体」button: its badge is promo::nudge's only consumer.
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(move || theme().radius)
                    .bg(move || theme().muted)
                    .element_ref(&media_button)
                    .window_drag(false)
                    .disabled(media_disabled)
                    .on_press(on_media)
                    .child(
                        text(media_label_text)
                            .text_size(px(12.0))
                            .text_color(move || {
                                if media_disabled() {
                                    theme().muted_foreground
                                } else {
                                    theme().foreground
                                }
                            }),
                    )
                    .child(
                        // 4px, light and dark keep their own red (spec §5.2,
                        // plan Task 14).
                        view()
                            .w(px(4.0))
                            .h(px(4.0))
                            .rounded_full()
                            .bg(AdaptiveColor::rgb(0xd13438, 0xff6b6b))
                            .opacity(move || if badge_visible() { 1.0_f32 } else { 0.0_f32 }),
                    ),
            )
            .child(
                // The downloads-list entry (spec §5.3). A bare `≡ 0` in the
                // corner reads as decoration, so this is a box like the media
                // buttons beside it — border, padding, hover — and the count
                // gets a pill that takes the primary colour while tasks move.
                // Open sidebar: accent fill, primary border.
                view()
                    .test_id("sidebar-toggle")
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(move || theme().radius)
                    .border(px(1.0))
                    .border_color(move || {
                        if sidebar_open.get() {
                            theme().primary
                        } else {
                            theme().border
                        }
                    })
                    .bg(move || {
                        if sidebar_open.get() {
                            theme().accent
                        } else {
                            theme().muted
                        }
                    })
                    .label(move || t!("shell.downloads.count", count = active()).to_string())
                    .window_drag(false)
                    .hover(|style| style.bg(move || theme().accent))
                    .active(|style| style.bg(move || theme().primary))
                    .on_press(move || sidebar_open.update(|open| *open = !*open))
                    .child(
                        text("≡")
                            .text_size(px(15.0))
                            .text_color(move || theme().foreground),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .px(px(6.0))
                            .rounded_full()
                            .bg(move || {
                                if active() > 0 {
                                    theme().primary
                                } else {
                                    theme().border
                                }
                            })
                            .child(
                                text(move || active().to_string())
                                    .text_size(px(12.0))
                                    .text_color(move || {
                                        if active() > 0 {
                                            theme().primary_foreground
                                        } else {
                                            theme().muted_foreground
                                        }
                                    }),
                            ),
                    ),
            )
    };

    // The content area: the active page, the web views kept alive behind it,
    // the new tab page, and the slots Task 15/16 fill.
    let web_views = {
        let web_refs = Rc::clone(&web_refs);
        let (before, after) = pageprobe_scripts();

        each(
            move || tabs.with(Tabs::webview_ids),
            |id| *id,
            move |id, _| {
                let id = id.get();
                let url =
                    tabs.with(|tabs| tabs.get(id).map(|tab| tab.url.clone()).unwrap_or_default());
                let web = element_ref();
                web_refs.borrow_mut().insert(id, web);
                let address_updates = address;
                let tabs_nav = tabs;
                let tabs_msg = tabs;
                let tabs_load = tabs;
                let tabs_start = tabs;
                view()
                    .absolute()
                    .inset(px(0.0))
                    .z_index(move || {
                        if tabs.with(|tabs| tabs.active_id()) == id {
                            1
                        } else {
                            0
                        }
                    })
                    .opacity(move || {
                        if tabs.with(|tabs| tabs.active_id()) == id {
                            1.0_f32
                        } else {
                            0.0_f32
                        }
                    })
                    .overflow_hidden()
                    .child(
                        web_view(url)
                            .element_ref(&web)
                            .size_full()
                            .injected_java_script_before_content(before)
                            .injected_java_script(after)
                            .on_load_start(move |nav: &WebNavigation| {
                                tabs_start.update(|tabs| tabs.begin_load(id, &nav.url));
                            })
                            .on_navigation_state_change(move |nav: &WebNavigation| {
                                let current =
                                    tabs_nav.with(|tabs| tabs.get(id).map(|tab| tab.url.clone()));
                                let changed = current.as_deref() != Some(nav.url.as_str());
                                tabs_nav.update(|tabs| {
                                    tabs.navigation(
                                        id,
                                        &nav.url,
                                        &nav.title,
                                        nav.loading,
                                        nav.can_go_back,
                                        nav.can_go_forward,
                                    );
                                });
                                if changed {
                                    address_updates.update(|address| address.follow(&nav.url));
                                }
                            })
                            .on_load(move |nav: &WebNavigation| {
                                tabs_load.update(|tabs| {
                                    tabs.navigation(
                                        id,
                                        &nav.url,
                                        &nav.title,
                                        false,
                                        nav.can_go_back,
                                        nav.can_go_forward,
                                    );
                                });
                                let tab = tabs_load.with(|tabs| tabs.get(id).cloned());
                                if let Some(tab) = tab {
                                    tabs_load.update(|tabs| tabs.record_visit(&tab));
                                }
                                address_updates.update(|address| address.follow(&nav.url));
                            })
                            .on_message(move |data: &str| {
                                // `None` is the probe saying "this payload said
                                // nothing" (too big, foreign, or from an older
                                // script): keep the tab's last answer.
                                if let Some(report) = pageprobe::on_message(data) {
                                    tabs_msg.update(|tabs| tabs.set_probe(id, report));
                                }
                            }),
                    )
            },
        )
    };

    let submit_for_new_tab: Rc<dyn Fn(&str)> = {
        let submit = Rc::clone(&submit_address);
        Rc::new(move |text: &str| submit(text))
    };
    let goto_for_new_tab: Rc<dyn Fn(String)> = goto;

    let layout = PanelLayout::current();
    let mut content = view()
        .flex_1()
        .relative()
        .overflow_hidden()
        .bg(move || theme().background)
        .child(web_views)
        .child(when(
            move || tabs.with(|tabs| tabs.active().url.is_empty()),
            move || {
                new_tab_page_view(
                    tabs,
                    address,
                    Rc::clone(&submit_for_new_tab),
                    Rc::clone(&goto_for_new_tab),
                    pro_prompt,
                )
            },
        ));

    // Task 19's passive update notice: a float above the page where nsh can
    // draw one; the squeezed row is added under the toolbar below.
    if layout.overlays() {
        content = content.child(crate::ui::update_notice::update_notice_view(
            update_notice,
            settings,
            Rc::clone(&dismiss_update),
            true,
        ));
    }

    let mut body = view().flex_1().flex_row().overflow_hidden().child(content);
    match layout {
        // The element is Task 15's `overlay()`: it leaves the row's layout and
        // is drawn above the page (macOS/Linux).
        PanelLayout::Overlay => {
            if let Some(panel) = slots.panel {
                body = body.child(panel);
            }
        }
        // Windows: a sibling column. `content` is `flex_1`, so the web view
        // narrows instead of being covered (see the module docs).
        PanelLayout::Squeezed => {
            if let Some(panel) = slots.panel {
                body = body.child(
                    view()
                        .w(px(PANEL_COLUMN_WIDTH))
                        .h_full()
                        .overflow_hidden()
                        .child(panel),
                );
            }
        }
    }

    // Task 16's column: the slot was declared with `ShellSlots` but nothing in
    // the shell read it, so the download column never reached the content row.
    // It mounts after the panel on both layouts: the column is fixed-width, and
    // the web view's `flex_1` narrows instead of being covered (spec §5.3). On
    // the overlay layout the float still lands **above** it — the panel's box
    // carries [`PANEL_Z_INDEX`](crate::ui::panel::PANEL_Z_INDEX), so an open
    // list never hides the media that was just detected.
    if let Some(sidebar) = slots.sidebar {
        body = body.child(sidebar);
    }

    let mut root = view()
        .test_id("shell-root")
        .flex_col()
        .size_full()
        .bg(move || theme().background)
        .text_color(move || theme().foreground)
        .child(tab_bar)
        .child(toolbar);
    if !layout.overlays() {
        root = root.child(crate::ui::update_notice::update_notice_view(
            update_notice,
            settings,
            Rc::clone(&dismiss_update),
            false,
        ));
    }
    root.child(body).into_element()
}

fn tab_pill(
    tabs: Signal<Tabs>,
    tab: ReadSignal<TabModel>,
    select: impl Fn(u32) + Copy + 'static,
    close: impl Fn(u32) + Copy + 'static,
) -> impl IntoElement {
    let id = tab.get().id;
    view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(move || theme().radius)
        .bg(move || {
            if tabs.with(Tabs::active_id) == id {
                theme().muted
            } else {
                theme().background
            }
        })
        .window_drag(false)
        .on_press(move || select(id))
        .child(
            text(move || tab.get().display_title())
                .text_size(px(12.0))
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        )
        .child(
            text("✕")
                .label(move || t!("shell.tab.close").to_string())
                .text_size(px(11.0))
                .text_color(move || theme().muted_foreground)
                .on_press(move || close(id)),
        )
}

/// The new tab page (spec §5.1, owner's plan A): headline, address field, the
/// seven-tile grid — three free sites, three locked brand tiles and the
/// 「更多网站 2000+」 tile — and either the three steps (nothing remembered
/// yet) or the recent cards. No download statistics: the sidebar owns that
/// state, and the owner did not ask for a second copy of it here.
///
/// The column sits in one scroll view sized by `flex_1` with `min_h(0)`: an
/// 800pt window shows the whole page, a shorter one scrolls it instead of
/// clipping the cards (the same guard that keeps the sidebar's list alive).
fn new_tab_page_view(
    tabs: Signal<Tabs>,
    address: Signal<Address>,
    submit: Rc<dyn Fn(&str)>,
    goto: Rc<dyn Fn(String)>,
    pro_prompt: Signal<Option<crate::ui::pro_prompt::ProPrompt>>,
) -> impl IntoElement {
    view()
        .absolute()
        .inset(px(0.0))
        .flex_col()
        .items_center()
        .overflow_hidden()
        .child(
            scroll().flex_1().min_h(px(0.0)).child(
                view()
                    .flex_col()
                    .w_full()
                    .items_center()
                    .gap(px(24.0))
                    .px(px(24.0))
                    .py(px(32.0))
                    .child(
                        text(move || {
                            t!(
                                "shell.newtab.headline",
                                name = t!("app.name").to_string(),
                                count = Site::FREE.len().to_string()
                            )
                            .to_string()
                        })
                        .text_size(px(18.0))
                        .text_color(move || theme().foreground),
                    )
                    .child(
                        input()
                            .value(move || address.with(|address| address.text.clone()))
                            .placeholder(move || t!("shell.address.placeholder").to_string())
                            .w(px(560.0))
                            .on_change(move |text: &str| {
                                address.update(|address| address.typed(text))
                            })
                            .on_submit(move |text: &str| submit(text)),
                    )
                    .child(site_grid(tabs, address, Rc::clone(&goto), pro_prompt))
                    .child(
                        when(
                            move || {
                                matches!(
                                    new_tab_section(&tabs.with(Tabs::new_tab_visits)),
                                    NewTabSection::Steps
                                )
                            },
                            steps_view,
                        )
                        .otherwise(move || recent_visits_view(tabs, address, Rc::clone(&goto))),
                    )
                    .child(pro_note_view()),
            ),
        )
}

/// The site grid: one row per [`TILES_PER_ROW`] tiles, built from
/// [`site_tiles`] so the product list stays the only list.
fn site_grid(
    tabs: Signal<Tabs>,
    address: Signal<Address>,
    goto: Rc<dyn Fn(String)>,
    pro_prompt: Signal<Option<crate::ui::pro_prompt::ProPrompt>>,
) -> impl IntoElement {
    let mut grid = view().flex_col().items_center().gap(px(12.0));
    for row in tile_rows() {
        let mut line = view().flex_row().justify_center().gap(px(12.0));
        for tile in row {
            line = line.child(site_tile_view(
                tile,
                tabs,
                address,
                Rc::clone(&goto),
                pro_prompt,
            ));
        }
        grid = grid.child(line);
    }
    grid
}

/// One tile: the site's brand mark over its display name. The mark is the
/// vendored simple-icons path ([`crate::site_icons`]) - no favicon service, no
/// network fetch (spec §5.1). Pressing a free tile navigates the **current**
/// tab through the same `goto` the address bar uses; a locked tile wears a
/// 🔒 on the mark's top-right corner and its press raises the pro prompt
/// instead — it navigates nowhere and downloads nothing.
fn site_tile_view(
    tile: SiteTile,
    tabs: Signal<Tabs>,
    address: Signal<Address>,
    goto: Rc<dyn Fn(String)>,
    pro_prompt: Signal<Option<crate::ui::pro_prompt::ProPrompt>>,
) -> impl IntoElement {
    let key = tile.key();
    // Read the name inside the closures: the 「更多网站」 tile's name is a
    // translation, and an eager `t!` here freezes it in whichever locale was
    // current when the grid was first built — which is the system language,
    // because the shell mounts before the saved locale is applied.
    let named = tile.clone();
    let announced = tile.clone();
    let locked = tile.locked;
    // Built once for this view: `markup` formats a `String`, and a reactive
    // closure would rebuild it on every repaint.
    let logo = tile.site.map(site_tile_logo);
    let mark: AnyElement = match logo {
        // The ring: a 1px frame in `theme().border` around the mark, so X
        // and TikTok - whose tile is pure `#000000` - keep an edge on a dark
        // background. A padded frame rather than a CSS border because the
        // screen model reports a background colour, which is what lets a
        // test check the contrast in both themes; the mark's own corners
        // are transparent, so the ring shows through them.
        Some(logo) => view()
            .p(px(TILE_RING_WIDTH))
            .rounded(px(TILE_LOGO_SIZE * 0.25 + TILE_RING_WIDTH))
            .bg(move || theme().border)
            .test_id(&format!("site-tile-ring-{key}"))
            // The desktop app marks its icon `aria-hidden`; nsh's
            // equivalent hides the subtree, so a screen reader says the
            // name below and nothing else.
            .accessibility_elements_hidden(true)
            .child(
                svg(nsh_core::element::ImageSrc::svg_markup(&logo))
                    .w(px(TILE_LOGO_SIZE))
                    .h(px(TILE_LOGO_SIZE))
                    .rounded(px(TILE_LOGO_SIZE * 0.25))
                    .test_id(&format!("site-tile-logo-{key}")),
            )
            .into_element(),
        // The 「更多网站」 tile has no brand to vendor: a generic globe in
        // the same 44 pt box.
        None => view()
            .w(px(TILE_LOGO_SIZE))
            .h(px(TILE_LOGO_SIZE))
            .rounded(px(TILE_LOGO_SIZE * 0.25))
            .bg(move || theme().background)
            .items_center()
            .justify_center()
            .accessibility_elements_hidden(true)
            .test_id(&format!("site-tile-logo-{key}"))
            .child(text("🌐").text_size(px(22.0)))
            .into_element(),
    };
    let press = tile.clone();
    view()
        .relative()
        .w(px(120.0))
        .h(px(104.0))
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .rounded(move || theme().radius)
        .bg(move || theme().muted)
        .label(move || announced.label_text())
        .test_id(&format!("site-tile-{key}"))
        .hover(|style| style.bg(move || theme().accent))
        .active(|style| style.bg(move || theme().primary))
        .on_press(move || {
            if press.locked {
                // The pro-version answer, not a navigation (spec §5.1).
                pro_prompt.set(Some(crate::ui::pro_prompt::ProPrompt::Site));
                return;
            }
            tabs.update(|tabs| press_site_tile(tabs, &press));
            address.update(|address| address.reset(&press.url));
            goto(press.url.clone());
        })
        .child(mark)
        .child(when(
            move || locked,
            move || {
                text("🔒")
                    .test_id(&format!("site-tile-lock-{key}"))
                    .absolute()
                    .top(px(4.0))
                    .right(px(10.0))
                    .text_size(px(12.0))
                    .into_element()
            },
        ))
        .child(
            text(move || named.label_text())
                .text_size(px(12.0))
                .text_color(move || theme().foreground),
        )
}

/// The empty-state guide (owner's plan A): shown only while there is no recent
/// visit. The ordinal is part of each translation, not a number this view
/// derives, so a translator can choose its own.
fn steps_view() -> impl IntoElement {
    view()
        .flex_col()
        .items_center()
        .gap(px(8.0))
        .child(
            text(move || t!("shell.newtab.steps_title").to_string())
                .text_size(px(13.0))
                .text_color(move || theme().foreground),
        )
        .child(step_line(move || t!("shell.newtab.step_open").to_string()))
        .child(step_line(move || t!("shell.newtab.step_media").to_string()))
        .child(step_line(move || {
            t!("shell.newtab.step_quality").to_string()
        }))
}

fn step_line(line: impl Fn() -> String + 'static) -> impl IntoElement {
    text(line)
        .text_size(px(12.0))
        .text_color(move || theme().muted_foreground)
}

/// The recent visits, once there are any: a horizontal band of cards, each one
/// navigating the current tab to the page it remembers.
fn recent_visits_view(
    tabs: Signal<Tabs>,
    address: Signal<Address>,
    goto: Rc<dyn Fn(String)>,
) -> impl IntoElement {
    view()
        .flex_col()
        .items_center()
        .gap(px(8.0))
        .child(
            text(move || t!("shell.newtab.recent").to_string())
                .text_size(px(11.0))
                .text_color(move || theme().muted_foreground),
        )
        .child(scroll().horizontal().h(px(72.0)).w(px(560.0)).child(
            view().flex_row().gap(px(8.0)).child(each(
                move || tabs.with(Tabs::new_tab_visits),
                |visit| visit.url.clone(),
                move |visit, _| recent_card(visit, address, Rc::clone(&goto)),
            )),
        ))
}

fn recent_card(
    visit: ReadSignal<Visit>,
    address: Signal<Address>,
    goto: Rc<dyn Fn(String)>,
) -> impl IntoElement {
    let shown = visit.get();
    let url = shown.url.clone();
    let initial = shown
        .host
        .chars()
        .next()
        .unwrap_or('?')
        .to_uppercase()
        .to_string();
    let title = shown.title.clone().if_empty(&shown.host);
    let host = shown.host.clone();
    view()
        .w(px(160.0))
        .h(px(64.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(8.0))
        .rounded(move || theme().radius)
        .bg(move || theme().muted)
        .hover(|style| style.bg(move || theme().accent))
        .active(|style| style.bg(move || theme().primary))
        .on_press(move || {
            address.update(|address| address.reset(&url));
            goto(url.clone());
        })
        .child(
            view()
                .w(px(24.0))
                .h(px(24.0))
                .items_center()
                .justify_center()
                .rounded(move || theme().radius)
                .bg(move || theme().background)
                .child(
                    text(initial)
                        .text_size(px(10.0))
                        .text_color(move || theme().foreground),
                ),
        )
        .child(
            view()
                .flex_col()
                .flex_1()
                .gap(px(2.0))
                .child(
                    text(title)
                        .text_size(px(12.0))
                        .number_of_lines(1)
                        .text_color(move || theme().foreground),
                )
                .child(
                    text(host)
                        .text_size(px(10.0))
                        .number_of_lines(1)
                        .text_color(move || theme().muted_foreground),
                ),
        )
}

/// The one prose link to the professional version (spec §8.5, `utm_medium=newtab`).
/// A link, so it is drawn underlined and one point above the notes around it.
fn pro_note_view() -> impl IntoElement {
    text(move || t!("promo.cta").to_string())
        .text_size(px(12.0))
        .underline()
        .text_color(move || theme().muted_foreground)
        .on_press(move || {
            // An external link in the system browser: the shell has no web view
            // for the professional site (spec §8.5).
            drop(open_url(format!(
                "{}/?utm_medium=newtab",
                cfg::PRO_SITE_URL
            )));
        })
}

// A tiny convenience for the recent list's title fallback.
trait IfEmpty {
    fn if_empty(self, fallback: &str) -> String;
}

impl IfEmpty for String {
    fn if_empty(self, fallback: &str) -> String {
        if self.is_empty() {
            fallback.to_string()
        } else {
            self
        }
    }
}

/// The two injection slots' text, in the webview's order
/// (`before_content`, `after_load`). Both receive the same idempotent script.
/// Turning the probe off is one switch in `cfg` (`PAGE_PROBE_ENABLED`), read by
/// [`pageprobe::injection`]; the shell must not bypass it (plan Task 14).
pub fn pageprobe_scripts() -> (&'static str, &'static str) {
    pageprobe::injection()
}

#[cfg(target_os = "windows")]
fn window_controls() -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .child(
            text("–")
                .px(px(8.0))
                .window_control(WindowControl::Minimize),
        )
        .child(
            text("□")
                .px(px(8.0))
                .window_control(WindowControl::Maximize),
        )
        .child(text("✕").px(px(8.0)).window_control(WindowControl::Close))
}

#[cfg(not(target_os = "windows"))]
fn window_controls() -> impl IntoElement {
    // macOS and Linux keep their system buttons; nothing here.
    view()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::download::args::DownloadSpec;
    use crate::download::queue::{LaunchError, LaunchRequest, Launcher, Running, Stream, Task};
    use crate::sniff::MediaFormat;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{SystemTime, UNIX_EPOCH};

    // --- Fixtures -----------------------------------------------------------

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("medioloader-shell-{nanos}-{tag}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    struct TestClock(Arc<AtomicU64>);

    impl TestClock {
        fn new() -> Self {
            Self(Arc::new(AtomicU64::new(0)))
        }

        fn advance(&self, millis: u64) {
            self.0.fetch_add(millis, Ordering::SeqCst);
        }

        fn clock(&self) -> Clock {
            let now = Arc::clone(&self.0);
            Clock::new(move || now.load(Ordering::SeqCst))
        }
    }

    fn tabs(dir: &Path, clock: &TestClock) -> Tabs {
        Tabs::new(dir, clock.clock())
    }

    fn tab_model(id: u32, url: &str, streams: usize, reported: bool) -> TabModel {
        let mut tab = TabModel::blank(id, 0);
        tab.url = url.to_string();
        tab.site = sites::classify(url);
        tab.streams = streams;
        if reported {
            tab.probe = Some(ProbeReport {
                streams,
                href: url.to_string(),
                ..ProbeReport::default()
            });
        }
        tab
    }

    fn default_settings() -> Settings {
        Settings::default()
    }

    const TODAY: &str = "2026-12-12";

    // --- Tabs / S5 ----------------------------------------------------------

    #[test]
    fn keep_live_caps_to_active_plus_two_recent() {
        let clock = TestClock::new();
        let mut tabs = tabs(&temp_dir("keep-live"), &clock);
        let blank = tabs.active_id();
        let first = tabs.open("https://example.com/1");
        clock.advance(1);
        let second = tabs.open("https://example.com/2");
        clock.advance(1);
        let third = tabs.open("https://example.com/3");
        clock.advance(1);
        // The blank tab `Tabs::new` made is the oldest and drops out.
        assert_eq!(tabs.keep_live_ids(), vec![third, second, first]);

        // Switching makes the oldest the most recent; the one below the cap
        // is now the blank tab, not `second`.
        clock.advance(1);
        tabs.switch(first);
        let ids = tabs.keep_live_ids();
        assert_eq!(ids, vec![first, third, second]);
        assert!(!ids.contains(&blank));
    }

    #[test]
    fn discarded_tabs_are_not_live_and_switch_revives() {
        let clock = TestClock::new();
        let mut tabs = tabs(&temp_dir("discard"), &clock);
        let blank = tabs.active_id();
        let id = tabs.open("https://example.com/a");
        assert!(
            !tabs.mark_discarded(id),
            "the visible tab cannot be put to sleep"
        );
        clock.advance(1);
        assert!(tabs.mark_discarded(blank));
        assert!(!tabs.keep_live_ids().contains(&blank));
        assert!(tabs.webview_ids().contains(&id));
        assert!(tabs.switch(blank));
        assert!(!tabs.active().discarded);
        assert!(tabs.keep_live_ids().contains(&blank));
    }

    #[test]
    fn closing_the_last_tab_leaves_a_blank_one() {
        let clock = TestClock::new();
        let mut tabs = tabs(&temp_dir("close-last"), &clock);
        let id = tabs.active_id();
        tabs.close(id);
        assert_eq!(tabs.tab_models().len(), 1);
        assert!(tabs.active().url.is_empty());
    }

    #[test]
    fn overlay_mode_is_off_on_windows() {
        // Windows: WebView2's child window keeps every NSH view under the page,
        // so the panel must squeeze into a column.
        assert_eq!(PanelLayout::for_platform(true), PanelLayout::Squeezed);
        assert!(!PanelLayout::for_platform(true).overlays());
        // macOS and Linux really composite above the page.
        assert_eq!(PanelLayout::for_platform(false), PanelLayout::Overlay);
        assert!(PanelLayout::for_platform(false).overlays());

        // The build-target value follows the same rule, and the plan's anchor
        // name cannot disagree with the function Task 15/16 call.
        assert_eq!(
            PanelLayout::current(),
            PanelLayout::for_platform(cfg!(target_os = "windows"))
        );
        assert_eq!(PANEL_OVERLAYS, panels_overlay());
        assert_eq!(
            PANEL_OVERLAYS,
            PanelLayout::for_platform(cfg!(target_os = "windows")).overlays()
        );
    }

    #[test]
    fn webview_ids_skip_blank_tabs() {
        let clock = TestClock::new();
        let mut tabs = tabs(&temp_dir("webview-ids"), &clock);
        let blank = tabs.active_id();
        let page = tabs.open("https://example.com/watch");
        assert_eq!(tabs.webview_ids(), vec![page]);
        assert!(
            !tabs.webview_ids().contains(&blank),
            "a blank active tab has no page to mount"
        );
    }

    #[test]
    fn closing_the_active_tab_leaves_a_neighbour_active() {
        let clock = TestClock::new();
        let mut tabs = tabs(&temp_dir("close-active"), &clock);
        let first = tabs.open("https://example.com/1");
        clock.advance(1);
        let second = tabs.open("https://example.com/2");
        clock.advance(1);
        let third = tabs.open("https://example.com/3");
        assert_eq!(tabs.active_id(), third);

        tabs.close(second);
        assert_ne!(tabs.active_id(), second);
        assert!(tabs.get(tabs.active_id()).is_some());
        // The invariant `active()` relies on must hold after a close.
        let _ = tabs.active();

        tabs.close(third);
        assert!(tabs.get(tabs.active_id()).is_some());
        let _ = tabs.active();
        assert_eq!(tabs.tab_models().len(), 2);
        let _ = first;
    }

    #[test]
    fn navigation_records_history_flags() {
        let clock = TestClock::new();
        let mut tabs = tabs(&temp_dir("nav-flags"), &clock);
        let id = tabs.open("https://example.com/a");
        tabs.navigation(id, "https://example.com/b", "B", false, true, true);
        let tab = tabs.active();
        assert!(tab.can_go_back, "the ← button follows can_go_back");
        assert!(tab.can_go_forward, "the → button follows can_go_forward");
        assert_eq!(tab.title, "B");
    }

    #[test]
    fn keep_live_always_contains_the_active_tab() {
        // Every tab opened in the same millisecond (session restore): ties in
        // the timestamp must not push the visible tab out of its own set.
        let clock = TestClock::new();
        let mut tabs = tabs(&temp_dir("keep-live-active"), &clock);
        let active = tabs.active_id();
        for i in 0..4 {
            tabs.open(format!("https://example.com/{i}"));
        }
        assert!(tabs.switch(active));
        assert_eq!(
            tabs.keep_live_ids().first(),
            Some(&active),
            "the active tab is kept by construction, not by winning a tie"
        );
        assert_eq!(tabs.keep_live_ids().len(), KEEP_LIVE);
    }

    #[test]
    fn eviction_marks_tabs_outside_the_cap_as_discarded() {
        let clock = TestClock::new();
        let mut tabs = tabs(&temp_dir("evict"), &clock);
        for i in 0..3 {
            clock.advance(1);
            tabs.open(format!("https://example.com/{i}"));
        }
        let all = tabs.tab_models();
        assert!(all.len() > KEEP_LIVE);
        let live = tabs.keep_live_ids();
        let slept: Vec<u32> = all
            .iter()
            .filter(|tab| tab.discarded)
            .map(|tab| tab.id)
            .collect();
        assert_eq!(slept.len(), all.len() - KEEP_LIVE);
        assert!(slept.iter().all(|id| !live.contains(id)));
        assert!(!tabs.active().discarded, "the active tab is never slept");

        // Reviving makes it the most recent, and the cap sleeps the oldest.
        let oldest = slept[0];
        assert!(tabs.revive(oldest));
        assert!(!tabs.get(oldest).unwrap().discarded);
        assert!(tabs.keep_live_ids().contains(&oldest));
    }

    // --- Media button -------------------------------------------------------

    #[test]
    fn label_is_download_for_youtube_single_with_formats() {
        let tab = tab_model(1, "https://www.youtube.com/watch?v=vid", 6, true);
        assert_eq!(media_label(&tab), MediaButtonLabel::Download);
        // Still detecting: no formats yet, still pressable.
        let detecting = tab_model(2, "https://www.youtube.com/watch?v=vid", 0, false);
        assert_eq!(media_label(&detecting), MediaButtonLabel::Idle);
    }

    #[test]
    fn label_is_pro_for_non_whitelist_with_streams() {
        let tab = tab_model(1, "https://blog.example.com/a-video", 3, true);
        assert_eq!(media_label(&tab), MediaButtonLabel::Pro);
    }

    #[test]
    fn label_manual_tier_is_idle_not_disabled() {
        // One below the auto card: no card by itself, but the button can be
        // pressed (decide_manual's min is 1).
        for streams in [1, cfg::PROMO_MIN_STREAMS - 1] {
            let tab = tab_model(1, "https://blog.example.com/a-video", streams, true);
            assert_eq!(media_label(&tab), MediaButtonLabel::Idle);
        }
    }

    #[test]
    fn label_is_disabled_when_streams_zero_on_media_site() {
        let channel = tab_model(1, "https://www.youtube.com/@someone/videos", 0, true);
        assert_eq!(media_label(&channel), MediaButtonLabel::Disabled);
        let unknown = tab_model(2, "https://example.com/", 0, false);
        assert_eq!(media_label(&unknown), MediaButtonLabel::Disabled);
    }

    #[test]
    fn badge_is_nudged_one_below_the_gate_but_not_on_whitelist_single() {
        let settings = default_settings();
        let deny = DenyList::load();
        let nudge_tier = tab_model(
            1,
            "https://blog.example.com/a-video",
            cfg::PROMO_MIN_STREAMS - 1,
            true,
        );
        assert!(badge(&nudge_tier, &settings, &deny, TODAY));

        let whitelisted_single = tab_model(
            2,
            "https://www.youtube.com/watch?v=vid",
            cfg::PROMO_MIN_STREAMS - 1,
            true,
        );
        assert!(
            !badge(&whitelisted_single, &settings, &deny, TODAY),
            "the gate, not this caller, decides a whitelisted single gets no card"
        );

        // A stale count without a probe answer is the hazard the reported bit
        // exists for.
        let stale = tab_model(
            3,
            "https://blog.example.com/a-video",
            cfg::PROMO_MIN_STREAMS - 1,
            false,
        );
        assert!(!badge(&stale, &settings, &deny, TODAY));
    }

    #[test]
    fn badge_press_is_remembered_but_spends_no_budget_or_seen() {
        let mut settings = default_settings();
        let deny = DenyList::load();
        let tab = tab_model(
            1,
            "https://blog.example.com/a-video",
            cfg::PROMO_MIN_STREAMS - 1,
            true,
        );
        let seen_before = settings.promo_seen.clone();
        let day_before = settings.promo_day.clone();
        assert!(badge(&tab, &settings, &deny, TODAY));
        assert_eq!(
            settings.promo_seen, seen_before,
            "drawing a badge records nothing"
        );
        assert_eq!(settings.promo_day, day_before);

        // The press remembers the badge once per site (spec §8.1.7) and still
        // records no showing: after_shown is Task 15's call when it draws the
        // card this press asked for.
        let click = media_click(&tab, &mut settings, &deny, TODAY);
        assert!(click.badge);
        assert!(matches!(click.press, MediaPress::Card(_, _)));
        assert_eq!(
            settings.promo_seen, seen_before,
            "a badge press is not a showing"
        );
        assert_eq!(settings.promo_day, day_before, "no budget slot");
        assert_eq!(settings.nudged, vec!["example.com".to_string()]);
        assert!(!badge(&tab, &settings, &deny, TODAY), "one press per site");

        // media_press alone mutates nothing; only media_click consumes.
        let untouched = settings.clone();
        let _ = media_press(&tab, &settings, &deny, TODAY);
        assert_eq!(settings, untouched);
        settings.promo_day.roll(TODAY);
    }

    #[test]
    fn day_rollover_restores_the_daily_budget() {
        const DAY_MS: u64 = 86_400_000;
        let source = TestClock::new(); // 1970-01-01 UTC
        let clock = source.clock();
        let deny = DenyList::load();
        let tab = tab_model(
            1,
            "https://blog.example.com/a-video",
            cfg::PROMO_MIN_STREAMS - 1,
            true,
        );
        let mut settings = default_settings();
        settings.promo_day.date = today_now(&clock);
        settings.promo_day.count = cfg::PROMO_DAILY_CAP;
        assert!(
            !badge_now(&tab, &settings, &deny, &clock),
            "today's budget is spent"
        );

        // Past UTC midnight the same settings earn a badge again: the date is
        // read per judgement, so nothing had to restart (R14 P1#1).
        source.advance(DAY_MS);
        assert_eq!(today_now(&clock), "1970-01-02");
        assert!(
            badge_now(&tab, &settings, &deny, &clock),
            "a new day is a fresh budget"
        );
        let click = media_click_now(&tab, &mut settings, &deny, &clock);
        assert!(matches!(click.press, MediaPress::Card(_, _)));

        // The card gate observes the same rollover (not just the badge).
        let today = today_now(&clock);
        let input = promo_input(&tab, &settings, &today);
        assert!(promo::decide_manual(&input, &deny).is_some());
    }

    #[test]
    fn media_press_uses_decide_manual_not_decide() {
        let settings = default_settings();
        let deny = DenyList::load();
        // One stream: decide() refuses, decide_manual() allows.
        let tab = tab_model(1, "https://blog.example.com/a-video", 1, true);
        let input = promo_input(&tab, &settings, TODAY);
        assert!(promo::decide(&input, &deny).is_none());
        match media_press(&tab, &settings, &deny, TODAY) {
            MediaPress::Card(id, card) => {
                assert_eq!(id, tab.id);
                assert_eq!(card.streams, 1);
            }
            other => panic!("expected a manual card, got {other:?}"),
        }

        // A whitelisted single is the panel's, not a card's.
        let single = tab_model(2, "https://www.youtube.com/watch?v=vid", 6, true);
        assert_eq!(
            media_press(&single, &settings, &deny, TODAY),
            MediaPress::Panel(single.id)
        );
    }

    // --- Address bar --------------------------------------------------------

    #[test]
    fn address_treats_domain_and_url_like_as_url() {
        let engine = SearchEngine::Google;
        assert_eq!(
            address_input_submits("example.com", engine),
            Some(Navigation::Url("https://example.com".to_string()))
        );
        assert_eq!(
            address_input_submits("www.example.com/watch?v=1#t=2", engine),
            Some(Navigation::Url(
                "https://www.example.com/watch?v=1#t=2".to_string()
            ))
        );
        assert_eq!(
            address_input_submits("https://example.com/a", engine),
            Some(Navigation::Url("https://example.com/a".to_string()))
        );
        assert_eq!(
            address_input_submits("localhost:3000", engine),
            Some(Navigation::Url("http://localhost:3000".to_string()))
        );
        assert_eq!(
            address_input_submits("192.168.1.5:8080/x", engine),
            Some(Navigation::Url("http://192.168.1.5:8080/x".to_string()))
        );
    }

    #[test]
    fn address_treats_plain_words_as_search() {
        let engine = SearchEngine::DuckDuckGo;
        let navigation = address_input_submits("cat video", engine);
        match navigation {
            Some(Navigation::Search(url)) => {
                assert!(url.starts_with("https://duckduckgo.com/"));
                assert!(url.contains("cat%20video"));
            }
            other => panic!("expected a search, got {other:?}"),
        }
        // One word without a dot is a search too.
        assert!(matches!(
            address_input_submits("youtube", engine),
            Some(Navigation::Search(_))
        ));
    }

    #[test]
    fn empty_input_does_nothing() {
        assert_eq!(address_input_submits("", SearchEngine::Google), None);
        assert_eq!(address_input_submits("   \t ", SearchEngine::Google), None);
        let mut address = Address::default();
        assert_eq!(address.submitted("  ", SearchEngine::Google), None);
        assert_eq!(address.text, "");
    }

    #[test]
    fn address_edit_is_not_overwritten_by_navigation() {
        let mut address = Address::default();
        address.follow("https://example.com/one");
        assert_eq!(address.text, "https://example.com/one");

        address.typed("https://example.com/two");
        address.follow("https://example.com/one"); // a late navigation callback
        assert_eq!(
            address.text, "https://example.com/two",
            "typing must win over a navigation refresh"
        );

        // Submitting hands the field back to the page's URL.
        assert!(
            address
                .submitted("example.com/three", SearchEngine::Google)
                .is_some()
        );
        assert!(!address.editing);
        address.follow("https://example.com/three");
        assert_eq!(address.text, "https://example.com/three");
    }

    #[test]
    fn reset_hands_the_field_back_to_the_page() {
        let mut address = Address::default();
        address.typed("");
        address.follow("https://example.com/page");
        assert_eq!(address.text, "", "typing wins while editing");

        address.reset("");
        assert!(!address.editing);
        address.follow("https://example.com/page");
        assert_eq!(address.text, "https://example.com/page");

        // A reset is a programmatic change, not a keystroke: the next page's
        // URL still lands (R14 P2#3).
        address.reset("https://example.com/next");
        address.follow("https://example.com/after");
        assert_eq!(address.text, "https://example.com/after");
    }

    #[test]
    fn closing_a_tab_while_editing_keeps_following() {
        let mut address = Address::default();
        address.typed("half-typed"); // the user was in the field
        address.reset("https://example.com/next"); // close_tab / select_tab
        address.follow("https://example.com/after");
        assert_eq!(address.text, "https://example.com/after");
    }

    #[test]
    fn dotted_words_are_searches_not_hosts() {
        // Only a listed public suffix makes a host: these last labels are not in
        // the list, so they are words and the entry is a search (R14 A).
        for word in ["node.js", "index.html", "photo.jpg"] {
            assert!(
                matches!(
                    address_input_submits(word, SearchEngine::Google),
                    Some(Navigation::Search(_))
                ),
                "{word} is a word, not a site"
            );
        }
        // `.py` (Paraguay) and `.md` (Moldova) are real ccTLDs, so `app.py`
        // navigates here exactly as it does in a browser: the list decides, not a
        // guess about which extensions look like files.
        for host in ["app.py", "README.md"] {
            assert!(
                matches!(
                    address_input_submits(host, SearchEngine::Google),
                    Some(Navigation::Url(_))
                ),
                "{host} has a listed suffix"
            );
        }
        assert_eq!(
            address_input_submits("sub.example.co.uk/x", SearchEngine::Google),
            Some(Navigation::Url("https://sub.example.co.uk/x".to_string()))
        );
        // A real IDN TLD and a bracketed IPv6 literal are hosts.
        assert_eq!(
            address_input_submits("пример.рф", SearchEngine::Google),
            Some(Navigation::Url("https://пример.рф".to_string()))
        );
        assert_eq!(
            address_input_submits("[::1]:8080/x", SearchEngine::Google),
            Some(Navigation::Url("http://[::1]:8080/x".to_string()))
        );
    }

    // --- Visits -------------------------------------------------------------

    #[test]
    fn record_visit_dedupes_same_url_and_caps_at_100() {
        let clock = TestClock::new();
        let dir = temp_dir("visits");
        let mut tabs = tabs(&dir, &clock);
        fn visit(tabs: &mut Tabs, clock: &TestClock, i: usize) {
            clock.advance(1);
            let tab = tab_model(
                1,
                &format!("https://site{i}.example.com/watch/{i}"),
                0,
                false,
            );
            tabs.record_visit(&tab);
        }
        visit(&mut tabs, &clock, 0);
        visit(&mut tabs, &clock, 1);
        visit(&mut tabs, &clock, 0);
        assert_eq!(
            tabs.visits().len(),
            2,
            "the same URL moves, it does not add"
        );
        assert_eq!(tabs.visits()[0].url, "https://site0.example.com/watch/0");

        for i in 2..(MAX_VISITS + 5) {
            visit(&mut tabs, &clock, i);
        }
        assert_eq!(tabs.visits().len(), MAX_VISITS);
        assert_eq!(tabs.new_tab_visits().len(), NEW_TAB_VISITS);

        // The file is the same list, so a relaunch shows it.
        let again = Tabs::new(&dir, clock.clock());
        assert_eq!(again.visits(), tabs.visits());
    }

    #[test]
    fn blank_pages_are_not_visits() {
        let clock = TestClock::new();
        let mut tabs = tabs(&temp_dir("blank-visit"), &clock);
        let active = tabs.active().clone();
        tabs.record_visit(&active);
        assert!(tabs.visits().is_empty());
    }

    // --- Probe wiring -------------------------------------------------------

    #[test]
    fn probe_answer_is_cleared_by_navigation() {
        let clock = TestClock::new();
        let mut tabs = tabs(&temp_dir("probe-nav"), &clock);
        let id = tabs.open("https://www.youtube.com/watch?v=one");
        tabs.set_probe(
            id,
            ProbeReport {
                streams: 7,
                ..ProbeReport::default()
            },
        );
        assert!(tabs.active().reported());
        assert_eq!(tabs.active().streams, 7);

        // A pushState-style URL change: same load, new document.
        let changed = tabs.navigation(
            id,
            "https://www.youtube.com/watch?v=two",
            "Two",
            false,
            true,
            false,
        );
        assert!(changed);
        assert!(!tabs.active().reported());
        assert_eq!(tabs.active().streams, 0);

        // The new document answers: reported is true again.
        tabs.set_probe(
            id,
            ProbeReport {
                streams: 2,
                ..ProbeReport::default()
            },
        );
        assert!(tabs.active().reported());

        // A reload of the same URL is a new document too.
        tabs.begin_load(id, "https://www.youtube.com/watch?v=two");
        assert!(!tabs.active().reported());
    }

    #[test]
    fn both_probe_slots_get_the_same_text_and_off_is_empty() {
        let (before, after) = pageprobe_scripts();
        assert!(!before.is_empty());
        assert_eq!(before, after, "one idempotent script feeds both slots");
        assert_eq!(before, pageprobe::INJECT_BEFORE);
    }

    #[test]
    fn probe_answer_for_another_document_is_dropped() {
        let clock = TestClock::new();
        let mut tabs = tabs(&temp_dir("probe-href"), &clock);
        let id = tabs.open("https://x.com/someone/status/1");
        let report = |href: &str| ProbeReport {
            href: href.to_string(),
            streams: 2,
            ..ProbeReport::default()
        };

        // The probe's candidate set survives an in-page navigation, so the old
        // document's count can arrive after the shell cleared the tab.
        tabs.set_probe(id, report("https://x.com/home"));
        assert!(
            !tabs.active().reported(),
            "a stale document cannot answer for this one"
        );
        assert_eq!(tabs.active().streams, 0);

        tabs.set_probe(id, report("https://x.com/someone/status/1"));
        assert!(tabs.active().reported());
        assert_eq!(tabs.active().streams, 2);
    }

    // --- Queue driver -------------------------------------------------------

    struct FakeRunning(Arc<std::sync::atomic::AtomicBool>);

    impl Running for FakeRunning {
        fn is_running(&self) -> bool {
            self.0.load(Ordering::SeqCst)
        }
        fn kill(&self) {
            self.0.store(false, Ordering::SeqCst);
        }
        fn wait(self: Box<Self>) -> i32 {
            0
        }
    }

    struct FakeLauncher {
        lines: Arc<Mutex<Vec<String>>>,
        running: Arc<std::sync::atomic::AtomicBool>,
    }

    impl Launcher for FakeLauncher {
        fn launch(
            &self,
            _request: &LaunchRequest,
            mut on_line: Box<dyn FnMut(Stream, String) + Send>,
        ) -> Result<Box<dyn Running>, LaunchError> {
            for line in self.lines.lock().unwrap().iter() {
                on_line(Stream::Out, line.clone());
            }
            Ok(Box::new(FakeRunning(Arc::clone(&self.running))))
        }
    }

    fn spec(dir: &Path) -> DownloadSpec {
        DownloadSpec {
            page_url: "https://www.youtube.com/watch?v=fake".to_string(),
            format: MediaFormat {
                id: "18".to_string(),
                label: "360p".to_string(),
                height: Some(360),
                fps: Some(30),
                ext: "mp4".to_string(),
                vcodec: "avc1.42001E".to_string(),
                acodec: "mp4a.40.2".to_string(),
                approx_size: None,
                needs_audio_merge: false,
                is_audio_only: false,
                width: Some(640),
                tbr: Some(500),
                dynamic_range: None,
            },
            out_dir: dir.to_path_buf(),
            out_stem: String::new(),
            title: "Fake".to_string(),
            source_host: "youtube.com".to_string(),
            video_lang: None,
            sys_lang: None,
        }
    }

    #[test]
    fn progress_is_frozen_until_tick_and_moves_on_tick() {
        let dir = temp_dir("queue-tick");
        let lines = Arc::new(Mutex::new(vec![
            "[download]  10.0% of 10.00MiB at 1.00MiB/s".to_string(),
        ]));
        let running = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let queue = Queue::new(
            &dir,
            Arc::new(FakeLauncher {
                lines,
                running: Arc::clone(&running),
            }),
        )
        .with_clock(Clock::new(|| 0));
        let mut queue = queue;
        queue.enqueue(vec![Task::new(spec(&dir), None)]);

        // Enqueue starts the child, which writes progress into the queue's
        // channel; nothing has been applied until a tick runs.
        let frozen = queue.snapshot();
        assert_eq!(
            frozen[0].done_size, 0,
            "a line on the channel is not progress"
        );
        assert_eq!(frozen[0].state, TaskState::Downloading);

        // A tick drains the channel; without one the snapshot stays frozen.
        let advanced = drive_queue(&mut queue);
        assert!(
            advanced[0].done_size > 0,
            "the next tick applies the worker's progress"
        );
        // Kill the fake child so its poller ends instead of outliving the
        // test; the assertions above already used its progress.
        queue.shutdown();
    }

    #[test]
    fn queue_driver_runs_at_the_progress_flush_period() {
        assert_eq!(
            queue_tick_period(),
            Duration::from_millis(cfg::PROGRESS_FLUSH_MS)
        );
        assert_eq!(
            queue_tick_period().as_millis(),
            250,
            "the shell drives the queue every 250ms (spec §7.5)"
        );
    }

    /// The app really installs the queue driver, and only one of it (R14 M11).
    /// A headless engine on a manual clock mounts `App`; the driver counters
    /// live in `start_queue_ticker`, so deleting its call in `App` leaves the
    /// delta at zero and adding a second call makes it two.
    ///
    /// What it catches and what it does not: the assertion is **per mount** — one
    /// `App` mount installs exactly one driver, so "App installs two" is red
    /// (delta 2). It cannot catch a second driver installed *somewhere other than
    /// `App`*: that is a whole-repo property (`start_queue_ticker` has exactly one
    /// caller, `App` in `lib.rs`), held by that single call site and grep, not by
    /// this test. The delta is taken under [`super::APP_MOUNT_LOCK`] because other
    /// lib tests (the sidebar's) mount `App` too, in this same process.
    ///
    #[test]
    fn app_installs_exactly_one_queue_driver_that_fires_on_its_period() {
        let _mounting = super::APP_MOUNT_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = temp_dir("driver");
        let before = super::DRIVER_INSTALLS.load(Ordering::SeqCst);
        let mut config = nsh_engine::EngineConfig::new(nsh_core::element::Root::of::<crate::App>());
        config.clock = nsh_core::time::Clock::manual(SystemTime::now());
        config.data_dir = Some(dir);
        let mut app = nsh_testing::Headless::start(config).expect("headless engine starts");

        // A frame mounts the root; `App`'s body is where the driver is made.
        app.run_for(Duration::from_millis(16)).expect("mount");
        let installed = super::DRIVER_INSTALLS.load(Ordering::SeqCst) - before;
        assert_eq!(installed, 1, "App installs exactly one queue driver");

        let ticks_before = super::DRIVER_TICKS.load(Ordering::SeqCst);
        app.run_for(Duration::from_millis(800))
            .expect("advance the manual clock");
        let ticks = super::DRIVER_TICKS.load(Ordering::SeqCst) - ticks_before;
        assert!(
            ticks >= 2,
            "a {:?} driver fires at least twice in 800ms (it fired {ticks} times)",
            queue_tick_period()
        );
    }

    // --- The new tab page ---------------------------------------------------

    #[test]
    fn tiles_are_the_three_free_sites_then_the_locked_four() {
        let tiles = site_tiles();
        assert_eq!(tiles.len(), Site::ALL.len());
        for (tile, site) in tiles.iter().zip(Site::FREE) {
            assert_eq!(tile.site, Some(site), "the free tiles come first");
            assert!(!tile.locked, "{} downloads on this build", tile.label);
            assert_eq!(
                tile.label,
                crate::sniff::oembed::site_label(site),
                "the tile shows the site's own display name, not a second spelling"
            );
            assert_eq!(
                tile.url,
                site.home_url(),
                "the tile opens the site's own home page"
            );
        }
        for (tile, site) in tiles[3..5].iter().zip([Site::Instagram, Site::Twitch]) {
            assert_eq!(tile.site, Some(site));
            assert!(tile.locked, "{site:?} is the pro version's");
            assert!(tile.url.is_empty(), "a locked tile navigates nowhere");
        }
        let more = tiles.last().expect("the grid has a last tile");
        assert_eq!(more.site, None, "the Reddit slot is now 「更多网站」");
        assert!(more.locked);
        assert_eq!(more.key(), MORE_TILE_KEY);
        assert_eq!(
            tiles.iter().filter(|tile| tile.locked).count(),
            4,
            "three pro sites plus 「更多网站」 wear the lock"
        );
    }

    #[test]
    fn tiles_are_laid_out_four_then_three() {
        let rows: Vec<usize> = tile_rows().iter().map(Vec::len).collect();
        assert_eq!(rows, vec![TILES_PER_ROW, 3]);
    }

    #[test]
    fn the_steps_are_the_empty_state_and_the_cards_follow() {
        let clock = TestClock::new();
        let mut tabs = tabs(&temp_dir("newtab-section"), &clock);
        assert!(
            tabs.new_tab_visits().is_empty(),
            "a fresh install has nothing remembered"
        );
        assert_eq!(
            new_tab_section(&tabs.new_tab_visits()),
            NewTabSection::Steps,
            "the steps belong to the empty state"
        );

        tabs.open("https://vimeo.com/12345");
        let visited = tabs.active().clone();
        tabs.record_visit(&visited);
        assert_eq!(tabs.new_tab_visits().len(), 1);
        assert_eq!(
            new_tab_section(&tabs.new_tab_visits()),
            NewTabSection::Recent,
            "one remembered visit replaces the steps with the cards"
        );
    }

    #[test]
    fn pressing_a_tile_navigates_the_current_tab_home() {
        let clock = TestClock::new();
        let mut tabs = tabs(&temp_dir("newtab-tile"), &clock);
        let blank = tabs.active_id();
        tabs.open("https://example.com/a");
        assert!(tabs.switch(blank));
        let before = tabs.tab_models().len();

        let tile = site_tiles()
            .into_iter()
            .find(|tile| tile.site == Some(Site::Youtube))
            .expect("a YouTube tile");
        press_site_tile(&mut tabs, &tile);

        assert_eq!(tabs.tab_models().len(), before, "a tile opens no new tab");
        assert_eq!(
            tabs.active_id(),
            blank,
            "the tile navigates the current tab"
        );
        assert_eq!(tabs.active().url, Site::Youtube.home_url());
        assert_eq!(
            sites::site_for_url(&tabs.active().url),
            Some(Site::Youtube),
            "the grid lands on a free site"
        );
    }

    #[test]
    fn a_locked_tile_press_navigates_nothing() {
        // Instagram, Twitch, Vimeo and 「更多网站」: the model refuses the
        // press; the view's job is the pro prompt (spec §5.1).
        let clock = TestClock::new();
        let mut tabs = tabs(&temp_dir("newtab-lock"), &clock);
        let blank = tabs.active_id();
        let before = tabs.active().url.clone();
        for tile in site_tiles().into_iter().filter(|tile| tile.locked) {
            press_site_tile(&mut tabs, &tile);
            assert_eq!(tabs.active_id(), blank, "{} opened a tab", tile.key());
            assert_eq!(
                tabs.active().url,
                before,
                "{} navigated the current tab",
                tile.key()
            );
        }
    }

    /// Mounts the real shell on a private data directory. Callers hold
    /// `APP_MOUNT_LOCK` for the whole scope, and read only: one engine per
    /// process is all the headless runtime gives.
    fn mount_shell_at(dir: &std::path::Path) -> nsh_testing::Headless {
        let mut config = nsh_engine::EngineConfig::new(nsh_core::element::Root::of::<crate::App>());
        config.clock = nsh_core::time::Clock::manual(SystemTime::now());
        config.data_dir = Some(dir.to_path_buf());
        let mut app = nsh_testing::Headless::start(config).expect("headless engine starts");
        app.run_for(Duration::from_millis(16)).expect("mount");
        app
    }

    /// The grid really reaches the shell's content area: a headless mount of
    /// `App` shows every site's name, so the page is not just its headline.
    #[test]
    fn the_new_tab_page_paints_the_site_grid() {
        let _mounting = super::APP_MOUNT_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let app = mount_shell_at(&temp_dir("newtab-grid"));
        for site in Site::FREE
            .into_iter()
            .chain([Site::Instagram, Site::Twitch, Site::Vimeo])
        {
            let label = crate::sniff::oembed::site_label(site);
            assert!(
                app.screen().shows(label),
                "the grid paints the {label} tile"
            );
        }
        assert!(
            app.screen()
                .matches("id:site-tile-more")
                .unwrap_or_else(|_| panic!("the 「更多网站」 tile is missing")),
            "the grid replaced the Reddit slot with 「更多网站」"
        );
    }

    /// With a remembered visit the page swaps the steps for that host's card
    /// (owner's plan A). The host is not translated, so the assertion holds in
    /// either language.
    #[test]
    fn a_remembered_visit_paints_its_card_on_the_new_tab_page() {
        let _mounting = super::APP_MOUNT_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = temp_dir("newtab-recent");
        let visits = vec![Visit {
            host: "example.com".to_string(),
            url: "https://example.com/a-video".to_string(),
            title: "A video".to_string(),
            at_ms: 1,
        }];
        store::write_json_atomic(&dir, VISITS_FILE, &visits).expect("visits written");

        let app = mount_shell_at(&dir);
        assert!(
            app.screen().shows("example.com"),
            "the remembered host shows on the new tab page"
        );
        assert!(
            app.screen().shows("YouTube"),
            "the site grid stays put beside the cards"
        );
    }

    /// A tile's icon is the vendored brand path at the tile's own size - not a
    /// letter, and not a fetched favicon (spec §5.1).
    #[test]
    fn the_tile_logo_is_the_vendored_brand_mark() {
        for site in Site::FREE
            .into_iter()
            .chain([Site::Instagram, Site::Twitch, Site::Vimeo])
        {
            let mark = site_icons::logo(site);
            let markup = site_tile_logo(site);
            assert!(
                markup.contains(mark.path),
                "{}'s tile draws the vendored glyph",
                mark.name
            );
            assert!(
                markup.contains(mark.bg),
                "{}'s tile keeps its brand colour",
                mark.name
            );
            assert!(
                markup.contains("width=\"44\""),
                "{}'s mark is built for the tile's 44pt box",
                mark.name
            );
        }
    }

    /// 0 = black, 1 = white, over the `0xRRGGBBAA` the screen model stores.
    fn luma(color: u32) -> f32 {
        let channel = |shift: u32| ((color >> shift) & 0xff) as f32 / 255.0;
        0.2126 * channel(24) + 0.7152 * channel(16) + 0.0722 * channel(8)
    }

    /// `fg` over `bg` (`0xRRGGBBAA` both): what the eye gets, since a theme's
    /// border token is a translucent white in the dark palette.
    fn over(fg: u32, bg: u32) -> u32 {
        let channel = |color: u32, shift: u32| ((color >> shift) & 0xff) as f32;
        let alpha = channel(fg, 0) / 255.0;
        let mixed = |shift: u32| {
            (channel(fg, shift) * alpha + channel(bg, shift) * (1.0 - alpha)) as u32 & 0xff
        };
        (mixed(24) << 24) | (mixed(16) << 16) | (mixed(8) << 8) | 0xff
    }

    /// A brand colour (`#RRGGBB`) as the same luminance.
    fn brand_luma(hex: &str) -> f32 {
        let digits = hex.trim_start_matches('#');
        let value = u32::from_str_radix(digits, 16).expect("a brand colour");
        luma((value << 8) | 0xff)
    }

    /// The colour a node paints.
    fn painted_background(app: &nsh_testing::Headless, selector: &str) -> u32 {
        app.screen()
            .view_style(selector)
            .unwrap_or_else(|error| panic!("{selector}: {error}"))
            .unwrap_or_else(|| panic!("{selector}: the node paints a background"))
            .background_color
            .unwrap_or_else(|| panic!("{selector}: the background is transparent"))
    }

    /// The marks reach the shell, ringed so each brand fill keeps an edge: X and
    /// TikTok paint their tile `#000000` (invisible on a dark background),
    /// YouTube paints it `#FFFFFF` (invisible on a light one).
    #[test]
    fn every_tile_paints_its_mark_with_a_ring() {
        let _mounting = super::APP_MOUNT_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let cases = [
            ("light", r#"{"theme":"light","agreed_notice":"2"}"#),
            ("dark", r#"{"theme":"dark","agreed_notice":"2"}"#),
        ];
        for (name, settings) in cases {
            let dir = temp_dir(&format!("tile-marks-{name}"));
            std::fs::write(dir.join("settings.json"), settings).expect("settings written");
            let app = mount_shell_at(&dir);
            for (site, tile) in site_tiles()
                .into_iter()
                .filter_map(|tile| tile.site.map(|site| (site, tile)))
            {
                let key = tile.key();
                let logo = format!("site-tile-logo-{key}");
                let nodes = app.screen().layout_nodes();
                let id = app.screen().id(&logo).expect("the mark is on screen");
                let node = nodes
                    .iter()
                    .find(|node| node.id == id)
                    .expect("the mark is laid out");
                assert!(
                    matches!(
                        node.kind,
                        nsh_core::ViewKind::Canvas | nsh_core::ViewKind::Image
                    ),
                    "{logo}: the tile's icon is the drawn mark, not a letter (it is a {:?})",
                    node.kind
                );
                assert!(
                    node.corners[0].0 > 0.0,
                    "{logo}: the mark keeps the recipe's rounded corners"
                );
                let tile_bg = painted_background(&app, &format!("site-tile-{key}"));
                let ring = over(
                    painted_background(&app, &format!("site-tile-ring-{key}")),
                    tile_bg,
                );
                let fill = site_icons::logo(site).bg;
                assert!(
                    (luma(ring) - luma(tile_bg)).abs() > 0.02,
                    "{name} theme, {key}: the ring ({ring:#010x}) does not read against its tile ({tile_bg:#010x})"
                );
                assert!(
                    (luma(ring) - brand_luma(fill)).abs() > 0.05,
                    "{name} theme, {key}: the ring ({ring:#010x}) does not read against the brand fill ({fill})"
                );
            }
            for tile in site_tiles().into_iter().filter(|tile| tile.locked) {
                let lock = format!("site-tile-lock-{}", tile.key());
                assert!(
                    app.screen().matches(&format!("id:{lock}")).unwrap(),
                    "{lock}: a locked tile wears no 🔒"
                );
            }
            assert!(
                !app.screen()
                    .matches("id:site-tile-lock-youtube.com")
                    .unwrap(),
                "a free tile wears the lock"
            );
        }
    }

    /// Assistive technology hears a site's name once: the tile is labelled, the
    /// decorative mark is out of the tree (the desktop app's `aria-hidden`), and
    /// no child repeats the name.
    #[test]
    fn a_tile_is_announced_once() {
        let _mounting = super::APP_MOUNT_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let app = mount_shell_at(&temp_dir("tile-a11y"));
        for tile in site_tiles() {
            let Some(site) = tile.site else { continue };
            let name = crate::sniff::oembed::site_label(site);
            let id = format!("site-tile-{}", tile.key());
            let node = app
                .screen()
                .accessibility(Some(&id))
                .expect("the tile selector")
                .unwrap_or_else(|| panic!("{id}: the tile is in the accessibility tree"));
            assert_eq!(
                node.label.as_deref(),
                Some(name),
                "{id}: the tile reads its site name"
            );
            assert!(
                node.children.is_empty(),
                "{id}: nothing inside the tile is announced beside its name"
            );
            for decorative in [
                format!("site-tile-ring-{}", tile.key()),
                format!("site-tile-logo-{}", tile.key()),
            ] {
                assert!(
                    app.screen()
                        .accessibility(Some(&decorative))
                        .expect("the decorative selector")
                        .is_none(),
                    "{decorative}: the mark is decorative, not announced"
                );
            }
        }
    }

    // --- Clock helper -------------------------------------------------------

    #[test]
    fn today_is_a_utc_date() {
        assert_eq!(today_utc(0), "1970-01-01");
        assert_eq!(today_utc(86_400_000), "1970-01-02");
        assert_eq!(today_utc(1_797_033_600_000), "2026-12-12");
    }
}
