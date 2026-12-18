// SPDX-License-Identifier: GPL-3.0-only
//! The media panel: the one place under the「媒体」button that shows the
//! clarity grid, the professional-version card, or a failure (spec §5.2, §7.2,
//! §8.2, plan Task 15).
//!
//! # One panel, six contents
//!
//! [`PanelKind`] is the whole surface: [`PanelKind::Detecting`] (the two-phase
//! first screen, spec §7.2), [`PanelKind::Formats`] (the clarity grid),
//! [`PanelKind::CardBatch`] / [`PanelKind::CardOther`] (spec §8.1.1's A/B
//! cards), [`PanelKind::Empty`] (nothing to act on, which is also where the
//! human sentences of spec §7.4 are shown) and [`PanelKind::LibraryBroken`]
//! (spec §9's in-place update). [`kind_for`] derives it from the data the
//! state holds, so a state carrying formats cannot paint a card and vice
//! versa; the stored [`PanelState::kind`] only separates the two states no
//! field can — "still waiting for the library" versus "the library answered
//! with nothing".
//!
//! | kind | what makes it |
//! |---|---|
//! | `Detecting` | opened on a page, no library answer, no card |
//! | `Formats` | the library answered with at least one row |
//! | `CardBatch` | `promo::decide`/`decide_manual` answered `CardKind::Batch` |
//! | `CardOther` | the same, with `CardKind::Other` |
//! | `Empty` | no row, or a failure that is not the library's age |
//! | `LibraryBroken` | the answer was `ErrorKind::LibOutdated` |
//!
//! Auto and manual are the same machine: a probe answer opens the panel only
//! while [`PanelState::auto`] is on ([`PanelState::probe_answered`],
//! [`PanelState::sniff_answered`]); a press on the button opens it whatever
//! that bit says ([`PanelState::pressed`], plan Task 14's [`MediaPress`]).
//! Nothing else differs, so one page cannot answer differently to a click and
//! to a timer.
//!
//! # Content and geometry are separate functions
//!
//! [`panel_content`] turns a state into what is shown — keys, parameters,
//! buttons — without touching the engine, so every rule here is unit-testable;
//! [`panel_view`] draws that content; [`panel_slot`] wraps it in the
//! platform's container. The container is the *only* per-platform difference
//! ([`panels_overlay`], spec §5.2): macOS/Linux anchor the box under the
//! 「媒体」button as an `overlay()`, Windows puts the same box in the shell's
//! squeezed 340-wide column. There is no second panel view behind an `if`.
//!
//! # The format hint
//!
//! [`playback_hint`] is the only judge of "will the system player open this"
//! (Task 11's hand-off): the panel calls it **when the selection changes**
//! ([`PanelState::select_on`]) and stores the [`HintKey`], because it returns
//! an owned `String` and must not run per frame. The notice renders
//! `t!(hint.key, format = hint.format)`; the three `player.unsupported.*` keys
//! are Task 11's choice and Task 19's wording, and no fourth key is invented.
//! `hint.links_pro == false` (Linux, spec §13.4) draws no link.
//!
//! `hint.format` is never matched against a button badge to highlight a row:
//! Task 6 badges codecs (`· AV1`, `· VP9`, `· HEVC`) and frame rates only,
//! never dynamic range, so `hdr` / `dolby vision` has no counterpart to
//! match. The words are user words, and they are only ever displayed.

use std::fmt;
use std::rc::Rc;

use nsh_base::theme;
use nsh_core::prelude::*;

use crate::account::{BrowserChoice, FileImportError, ImportError};
use crate::cfg;
use crate::download::finish::{HintKey, Os, playback_hint};
use crate::error::ErrorKind;
use crate::promo::{CardKind, PromoCard};
use crate::settings::Settings;
use crate::sites::Site;
use crate::sniff::oembed::{self, PanelHeader};
use crate::sniff::{MediaFormat, MediaInfo, SniffError};
use crate::ui::shell::{MediaPress, PANEL_COLUMN_WIDTH, PanelLayout};

/// The panel's width: the overlay's and the squeezed column's alike
/// (spec §5.2). Task 14 owns the column's number and the two are the same by
/// construction, which a test pins.
pub const PANEL_WIDTH: f32 = 340.0;

/// The gap the floating panel keeps below the「媒体」button (spec §5.2: 8).
pub const ANCHOR_OFFSET: f32 = 8.0;

/// How much of the window's height the floating panel may take (spec §5.2).
pub const MAX_HEIGHT_RATIO: f32 = 0.62;

/// The float's stacking order (`ui/shell.rs`'s `body` mounts the panel **before**
/// the downloads column, so document order alone buries it under that list):
/// above every shell column and the collapsed bubble (20), below the settings
/// page (30), which is a full-window takeover.
pub const PANEL_Z_INDEX: i32 = 25;

/// Buttons per row in the clarity grid (spec §5.2).
pub const GRID_COLUMNS: usize = 3;

/// The panel's inner side padding (spec §5: multiples of 4).
pub const BODY_PADDING: f32 = 12.0;

/// The gap between grid cells and between the panel's sections.
pub const GRID_GAP: f32 = 4.0;

/// The thumbnail's box, kept even when there is no image (Task 7's hand-off).
pub const THUMBNAIL_SIZE: (f32, f32) = (64.0, 48.0);

/// The pro build's name inside the card's copy: a proper noun, never a key.
const PRO_NAME: &str = "MedioLoader";

/// The merge marker on a video-only row (spec §5.2).
const MERGE_MARK: &str = "+♪";

// --- The state --------------------------------------------------------------

/// Which of the six things the panel is showing (spec §5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelKind {
    /// Waiting for the media library: the first screen only (spec §7.2).
    Detecting,
    /// The clarity grid, or its single big button.
    Formats,
    /// A card for a whitelisted site's list page (spec §8.1.1's A type).
    CardBatch,
    /// A card for a site outside the whitelist (spec §8.1.1's B type).
    CardOther,
    /// Nothing to act on, including a failure the panel names.
    Empty,
    /// The one failure with an in-place fix: the bundled library is too old.
    LibraryBroken,
}

impl PanelKind {
    /// The kind a promo card opens as (spec §8.1.1).
    pub fn of_card(kind: CardKind) -> Self {
        match kind {
            CardKind::Batch => PanelKind::CardBatch,
            CardKind::Other => PanelKind::CardOther,
        }
    }

    /// Whether this kind shows a promo card.
    pub fn is_card(self) -> bool {
        matches!(self, PanelKind::CardBatch | PanelKind::CardOther)
    }
}

/// What the panel holds for the current page (plan Task 15's `Produces`).
///
/// `page_url` and `card` carry what the card's copy needs and nothing else
/// holds: the count and the `truncated` flag of spec §8.2's subline. Neither
/// is derivable from the fields the plan's sketch lists, so the state owns
/// them.
#[derive(Debug, Clone, PartialEq)]
pub struct PanelState {
    /// Whether the panel is mounted at all (spec §5.2: one panel at a time).
    pub open: bool,
    /// The kind the state was set to; [`kind_for`] is what gets painted and
    /// may correct it from the data.
    pub kind: PanelKind,
    /// The head row's Auto switch (spec §5.2): off means only a press opens.
    pub auto: bool,
    /// The first screen (spec §7.2 step 1), pending until the endpoint answers.
    pub header: PanelHeader,
    /// The page this panel belongs to; its host keys the card's suppression.
    pub page_url: String,
    /// The media library's answer, once there is one.
    pub info: Option<MediaInfo>,
    /// The card this page earned, with its count and truncation flag.
    pub card: Option<PromoCard>,
    /// The format id the user picked.
    pub selected: Option<String>,
    /// The failure, when the answer was one (spec §7.4's sentences).
    pub error: Option<ErrorKind>,
    /// The playback notice for [`PanelState::selected`], computed once per
    /// selection change (Task 11's hand-off).
    pub hint: Option<HintKey>,
    /// The 「导入登录状态」 progress, so the button locks while it runs and the
    /// result has one place to be said (spec §12.1).
    pub import: ImportStatus,
    /// The browser the import reads (spec §12.1). Chrome unless the user
    /// picks another; kept across pages so the choice is not re-made.
    pub browser: BrowserChoice,
    /// Whether `cookies.txt` already holds rows. The app seeds this from
    /// `account::import_status`, so 「清除登录状态」 is reachable for a sign-in
    /// imported before this page opened (spec §12.2).
    pub account_present: bool,
    /// The status a cancelled file picker puts back (a browser read has no
    /// cancel step).
    import_before: Option<ImportStatus>,
}

impl PanelState {
    /// A panel that is not showing anything.
    pub fn closed(header: PanelHeader) -> Self {
        Self {
            open: false,
            kind: PanelKind::Empty,
            auto: true,
            header,
            page_url: String::new(),
            info: None,
            card: None,
            selected: None,
            error: None,
            hint: None,
            import: ImportStatus::Idle,
            browser: BrowserChoice::default(),
            account_present: false,
            import_before: None,
        }
    }

    /// A panel opened on a page whose library answer has not arrived: the
    /// first screen and nothing else (spec §7.2).
    pub fn detecting(header: PanelHeader, page_url: impl Into<String>, auto: bool) -> Self {
        Self {
            open: true,
            kind: PanelKind::Detecting,
            auto,
            header,
            page_url: page_url.into(),
            info: None,
            card: None,
            selected: None,
            error: None,
            hint: None,
            import: ImportStatus::Idle,
            browser: BrowserChoice::default(),
            account_present: false,
            import_before: None,
        }
    }

    /// A panel opened on a card (spec §8.2).
    pub fn card(header: PanelHeader, page_url: impl Into<String>, card: PromoCard) -> Self {
        let mut state = Self::detecting(header, page_url, true);
        state.kind = PanelKind::of_card(card.kind);
        state.card = Some(card);
        state
    }

    /// A panel that answered with nothing to download (spec §5.2: 未命中).
    pub fn empty(
        header: PanelHeader,
        page_url: impl Into<String>,
        error: Option<ErrorKind>,
    ) -> Self {
        let mut state = Self::detecting(header, page_url, true);
        state.kind = PanelKind::Empty;
        state.error = error;
        state
    }

    /// A panel whose only answer is "the bundled library is too old".
    pub fn library_broken(header: PanelHeader, page_url: impl Into<String>) -> Self {
        Self::empty(header, page_url, Some(ErrorKind::LibOutdated))
    }

    /// The panel's kind for this state.
    pub fn kind(&self) -> PanelKind {
        kind_for(self)
    }

    /// A row by its library format id, video or audio.
    pub fn format(&self, id: &str) -> Option<&MediaFormat> {
        let info = self.info.as_ref()?;
        info.formats
            .iter()
            .chain(info.audio_formats.iter())
            .find(|row| row.id == id)
    }

    /// The new page: nothing of the previous one survives (spec §7.1's SPA
    /// rule), and pressing「媒体」again on the same page keeps its answer.
    pub fn open_page(&mut self, page_url: &str, header: PanelHeader) {
        if self.page_url != page_url {
            self.info = None;
            self.card = None;
            self.selected = None;
            self.error = None;
            self.hint = None;
            self.import = ImportStatus::Idle;
            self.import_before = None;
            self.kind = PanelKind::Detecting;
            self.page_url = page_url.to_string();
        }
        self.header = header;
        self.open = true;
    }

    /// A press on「媒体」opens the panel whatever Auto says (spec §5.2's
    /// 手动模式). `false` when the press had nothing to show.
    /// [`MediaPress::Hub`] is answered by the app's「媒体资源」entry, which
    /// composes its own [`MediaPress::Panel`]/[`MediaPress::Card`] here; the
    /// raw hub press opens nothing on its own.
    pub fn pressed(&mut self, page_url: &str, header: PanelHeader, press: &MediaPress) -> bool {
        match press {
            MediaPress::None | MediaPress::Hub(..) => false,
            MediaPress::Panel(_) => {
                self.open_page(page_url, header);
                if self.info.is_none() && self.card.is_none() {
                    self.kind = PanelKind::Detecting;
                }
                true
            }
            MediaPress::Card(_, card) => {
                self.open_page(page_url, header);
                self.show_card(*card);
                true
            }
        }
    }

    /// The auto entry for a card: the probe answered, and only an open switch
    /// may put a card on screen (spec §5.2, §8.1.6). `false` when nothing
    /// opened, which is the caller's cue to [`promo::rearm_badge`] rather than
    /// charge the site a showing.
    pub fn probe_answered(
        &mut self,
        page_url: &str,
        header: PanelHeader,
        card: Option<PromoCard>,
    ) -> bool {
        if !self.auto {
            return false;
        }
        let Some(card) = card else {
            return false;
        };
        self.open_page(page_url, header);
        self.show_card(card);
        true
    }

    /// The media library answered for `page_url` (spec §7.2 step 2). An
    /// answer that arrives while the panel is open fills it: Auto governs
    /// *opening*, not whether a result is thrown away.
    ///
    /// An answer for a page other than the open one is dropped — a late result
    /// from the tab's previous URL must not repopulate this panel.
    pub fn sniff_answered(
        &mut self,
        page_url: &str,
        header: PanelHeader,
        result: Result<MediaInfo, SniffError>,
    ) -> bool {
        if !self.open && !self.auto {
            return false;
        }
        if self.open && !self.page_url.is_empty() && self.page_url != page_url {
            return false;
        }
        // A page the user already closed stays closed: `dismiss` keeps `page_url`,
        // so `!open && page_url == self.page_url` means "this page was shown and
        // dismissed", and a cached answer replaying on an unrelated signal (a tab
        // switch, a theme change) must not undo that press of ✕. Auto governs
        // opening a page once, not reopening one (spec §5.2).
        if !self.open && self.page_url == page_url {
            return false;
        }
        self.open_page(page_url, header);
        match result {
            Ok(info) => self.show_info(info),
            Err(error) => match error {
                SniffError::Kind(kind) => {
                    self.info = None;
                    self.selected = None;
                    self.hint = None;
                    self.error = Some(kind);
                    self.kind = PanelKind::Empty;
                }
                SniffError::NoFormats | SniffError::NotASingleVideo => {
                    // Not a failure the user can act on: the page simply has
                    // nothing this build downloads (a collection is the card's
                    // subject, not the grid's).
                    self.show_info(no_media_info(self.page_url.clone()));
                }
                SniffError::Timeout | SniffError::Parse(_) => {
                    self.info = None;
                    self.selected = None;
                    self.hint = None;
                    self.error = Some(ErrorKind::Unknown);
                    self.kind = PanelKind::Empty;
                }
            },
        }
        true
    }

    /// The endpoint's terminal header (Task 7): the first screen settles; the
    /// panel keeps waiting for formats.
    pub fn set_header(&mut self, header: PanelHeader) {
        self.header = header;
    }

    /// Picks a row and recomputes the playback notice **once** (Task 11:
    /// [`playback_hint`] returns a `String`, so it may not run per frame).
    /// `false` for an id this page does not offer.
    pub fn select(&mut self, id: &str) -> bool {
        self.select_on(id, Os::current())
    }

    /// [`PanelState::select`] with the platform injected, so all three
    /// platforms' notices are testable on one build host.
    pub fn select_on(&mut self, id: &str, os: Os) -> bool {
        // The row is read before the state is written: it borrows `info`.
        let Some(format) = self.format(id) else {
            return false;
        };
        if locked_by_ceiling(format) {
            // The grid draws it grey with a 🔒; the press belongs to
            // [`PanelEvents::on_locked_row`], never to the selection.
            return false;
        }
        let format = format.clone();
        self.selected = Some(id.to_string());
        self.hint = playback_hint(&format, os);
        true
    }

    /// Flips the Auto switch (spec §5.2's panel head).
    pub fn toggle_auto(&mut self) {
        self.auto = !self.auto;
    }

    /// Takes the switch from the settings the app loaded (spec §5.2, §7.2's
    /// manual mode; `Settings::auto_sniff` is the stored half of the same bit).
    ///
    /// With it off, [`PanelState::probe_answered`] and
    /// [`PanelState::sniff_answered`] open nothing: the panel appears only on a
    /// press, and keeps showing the page's last result with 「重新扫描」
    /// ([`PanelContent::actions`]'s `rescan`).
    ///
    /// **The badge is not part of this switch.** `promo::nudge` — the red dot
    /// on「媒体」— stays lit with auto-sniff off, on purpose: the dot exists to
    /// send the user to the manual path this setting selects, so hiding it
    /// would turn "don't interrupt me" into "no way in". `nudge` never reads
    /// `auto_sniff`, and `badge_still_lights_when_auto_sniff_is_off` keeps it
    /// that way.
    pub fn follow_settings(&mut self, settings: &Settings) {
        self.auto = settings.auto_sniff;
    }

    /// Marks an import as started. `false` when one is already running — the
    /// button is not allowed to start a second one (spec §12.1: a macOS import
    /// can wait two minutes on a consent sheet, and a second press would stack
    /// another).
    pub fn begin_import(&mut self) -> bool {
        if self.import.is_running() {
            return false;
        }
        self.import_before = None;
        self.import = ImportStatus::Running;
        true
    }

    /// Records the import's answer: `Ok(count)` with the caller's time string,
    /// or the closed [`ImportError`]. Nothing else can be shown, which is the
    /// point of T18's enum.
    pub fn finish_import(&mut self, result: Result<usize, ImportError>, at: &str) {
        self.import_before = None;
        self.import = match result {
            Ok(count) => {
                self.account_present = true;
                ImportStatus::Done {
                    count,
                    at: at.to_string(),
                }
            }
            Err(error) => ImportStatus::Failed(error),
        };
    }

    /// Starts the manual `cookies.txt` path (spec §12.2). The system picker can
    /// stay open, so what was already said is kept and put back if the user
    /// cancels it.
    pub fn begin_manual_import(&mut self) -> bool {
        if self.import.is_running() {
            return false;
        }
        self.import_before = Some(self.import.clone());
        self.import = ImportStatus::Running;
        true
    }

    /// The picker was cancelled: say what was said before it opened.
    pub fn cancel_manual_import(&mut self) {
        if self.import.is_running() {
            self.import = self.import_before.take().unwrap_or(ImportStatus::Idle);
        }
    }

    /// Records a picked file's answer: `Ok(count)` with the caller's time, or
    /// the closed [`FileImportError`] (spec §12.2).
    pub fn finish_file_import(&mut self, result: Result<usize, FileImportError>, at: &str) {
        self.import_before = None;
        self.import = match result {
            Ok(count) => {
                self.account_present = true;
                ImportStatus::Done {
                    count,
                    at: at.to_string(),
                }
            }
            Err(error) => ImportStatus::FileFailed(error),
        };
    }

    /// The app removed `cookies.txt`: the next import starts clean and the
    /// panel says so. A failed removal keeps the old jar and says what
    /// happened, never the OS's own text (spec §12.2).
    pub fn finish_clear(&mut self, cleared: bool) {
        self.import_before = None;
        self.import = if cleared {
            self.account_present = false;
            ImportStatus::Cleared
        } else {
            ImportStatus::ClearFailed
        };
    }

    /// The jar a previous run installed, from `account::import_status`.
    pub fn set_account_present(&mut self, present: bool) {
        self.account_present = present;
    }

    /// Closes the panel, keeping what it learned: with Auto off the next press
    /// shows this page's last result (spec §5.2).
    pub fn dismiss(&mut self) {
        self.open = false;
    }

    /// The「媒体资源」press on a page that earns no card: the panel opens and
    /// says the page holds nothing — or keeps this page's own finished answer.
    /// Auto is not consulted: the user asked, so the panel opens (spec §5.2).
    pub fn hub_nothing(&mut self, page_url: &str, header: PanelHeader) {
        let had_result = self.page_url == page_url && (self.info.is_some() || self.card.is_some());
        self.open_page(page_url, header);
        if !had_result {
            self.error = None;
            self.kind = PanelKind::Empty;
        }
    }

    /// A card wins the panel outright: the grid's data belongs to a decision
    /// the probe already overruled.
    fn show_card(&mut self, card: PromoCard) {
        self.card = Some(card);
        self.info = None;
        self.selected = None;
        self.hint = None;
        self.error = None;
        self.kind = PanelKind::of_card(card.kind);
    }

    fn show_info(&mut self, info: MediaInfo) {
        let empty = info.formats.is_empty() && info.audio_formats.is_empty();
        self.card = None;
        self.selected = None;
        self.hint = None;
        self.error = None;
        self.kind = if empty {
            PanelKind::Empty
        } else {
            PanelKind::Formats
        };
        self.info = Some(info);
    }
}

/// The panel's kind, derived from what the state holds.
///
/// The order is the order of what the user must not lose: a library that is
/// too old is fixable in place and outranks anything the same page said; a
/// card outranks an empty grid; a real format list outranks both. With no
/// payload at all the stored kind is the only thing that knows whether an
/// answer is still coming.
pub fn kind_for(state: &PanelState) -> PanelKind {
    if matches!(state.error, Some(ErrorKind::LibOutdated)) {
        return PanelKind::LibraryBroken;
    }
    if let Some(card) = state.card {
        return PanelKind::of_card(card.kind);
    }
    if let Some(info) = state.info.as_ref() {
        return if info.formats.is_empty() && info.audio_formats.is_empty() {
            PanelKind::Empty
        } else {
            PanelKind::Formats
        };
    }
    if state.error.is_some() {
        return PanelKind::Empty;
    }
    if state.kind == PanelKind::Detecting {
        return PanelKind::Detecting;
    }
    PanelKind::Empty
}

/// A dump that listed nothing: the same state the library's own empty answer
/// produces, so the panel has one shape for "this page has nothing".
fn no_media_info(page_url: String) -> MediaInfo {
    MediaInfo {
        site: String::new(),
        page_url,
        title: String::new(),
        author: String::new(),
        thumbnail: None,
        duration_secs: None,
        formats: Vec::new(),
        audio_formats: Vec::new(),
        fetched_at_ms: 0,
    }
}

// --- The grid ---------------------------------------------------------------

/// One button of the clarity grid (spec §5.2: `1080p` + `60` + `mp4|webm` +
/// `≈86 MB`, plus `+♪` when the merge tool has to run).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatButton {
    /// The library's format id: what a task pins and dedupes on.
    pub id: String,
    /// `1080p`, `144p · VP9`: the label the sniffer built, codec badge and
    /// rate badge included (spec §7.3: rows say what they are).
    pub title: String,
    /// `60`: only above 30fps (spec §7.2), and only when the label does not
    /// already name the rate.
    pub fps: Option<String>,
    /// `mp4`, `webm`: lowercase, the case the hint's words use too.
    pub ext: String,
    /// `≈86 MB`, or `None` when the dump gave no size. An estimate is never
    /// painted as `≈0 MB` (Task 9's `total == None` rule, same honesty).
    pub size: Option<String>,
    /// The row has no audio track: the file only plays after a merge
    /// (`+♪`, spec §7.3).
    pub needs_audio_merge: bool,
    /// An audio-only row: the 仅音频 section, not the grid.
    pub is_audio_only: bool,
    /// A video row above the free ceiling ([`crate::cfg::FREE_MAX_HEIGHT`]):
    /// drawn grey with a 🔒, and a press opens the pro offer instead of
    /// selecting it (the owner's free-tier line).
    pub locked: bool,
}

impl FormatButton {
    /// The grid button's first line: `1080p · VP9 60`.
    pub fn headline(&self) -> String {
        match &self.fps {
            Some(fps) => format!("{} {fps}", self.title),
            None => self.title.clone(),
        }
    }

    /// The grid button's second line: `webm ≈86 MB +♪`.
    pub fn detail(&self) -> String {
        let mut parts = vec![self.ext.clone()];
        if let Some(size) = &self.size {
            parts.push(size.clone());
        }
        if self.needs_audio_merge {
            parts.push(MERGE_MARK.to_string());
        }
        parts.join(" ")
    }

    /// Everything the button says on one line: what the single big button
    /// writes, `720p · mp4 · ≈8 MB` (spec §5.2).
    pub fn text(&self) -> String {
        let mut parts = vec![self.headline()];
        if !self.ext.is_empty() {
            parts.push(self.ext.clone());
        }
        if let Some(size) = &self.size {
            parts.push(size.clone());
        }
        if self.needs_audio_merge {
            parts.push(MERGE_MARK.to_string());
        }
        parts.join(" · ")
    }
}

/// The video rows, in the sniffer's order (height down): the grid's content.
/// Three per row is the layout's job ([`GRID_COLUMNS`], [`grid_cell_width`]).
pub fn format_buttons(info: &MediaInfo) -> Vec<FormatButton> {
    info.formats.iter().map(button_of).collect()
}

/// The 仅音频 rows: drawn only when the page has separate audio tracks
/// (spec §5.2), which is what [`PanelContent::audio`] carries.
pub fn audio_buttons(info: &MediaInfo) -> Vec<FormatButton> {
    info.audio_formats.iter().map(button_of).collect()
}

fn button_of(format: &MediaFormat) -> FormatButton {
    // The label is what the sniffer settled on, badges included; only a rate
    // it already names is not repeated as a separate token.
    let (_, badges) = split_label(&format.label);
    let states_rate = badges.iter().any(|badge| badge.ends_with("fps"));
    FormatButton {
        id: format.id.clone(),
        title: format.label.clone(),
        fps: (!states_rate)
            .then_some(format.fps)
            .flatten()
            .filter(|fps| *fps > 30)
            .map(|fps| fps.to_string()),
        ext: format.ext.to_lowercase(),
        size: format.approx_size.map(approx_size),
        needs_audio_merge: format.needs_audio_merge,
        is_audio_only: format.is_audio_only,
        locked: locked_by_ceiling(format),
    }
}

/// Whether the free build must hand this row to the pro version: a video
/// taller than [`crate::cfg::FREE_MAX_HEIGHT`]. An audio row has no
/// resolution to gate, and a row whose height the dump never named is not
/// guessed at: only a measured height above the ceiling locks.
pub fn locked_by_ceiling(format: &MediaFormat) -> bool {
    !format.is_audio_only
        && format
            .height
            .is_some_and(|height| height > cfg::FREE_MAX_HEIGHT)
}

/// Splits a sniffer label into its height/bitrate and its badges
/// (`"1080p · VP9"` → `"1080p"`, `["VP9"]`).
fn split_label(label: &str) -> (String, Vec<String>) {
    let mut parts = label.split(" · ").map(str::to_string);
    let title = parts.next().unwrap_or_default();
    (title, parts.collect())
}

/// An estimated file size, always with the `≈` that says it is one
/// (spec §5.2). Decimal units, the way the sites state their own bitrates; a
/// size the library never gave stays `None` at the call site, never a zero.
pub fn approx_size(bytes: u64) -> String {
    const UNITS: [(&str, u64); 4] = [
        ("GB", 1_000_000_000),
        ("MB", 1_000_000),
        ("KB", 1_000),
        ("B", 1),
    ];
    let (unit, scale) = UNITS
        .iter()
        .find(|(_, scale)| bytes >= *scale)
        .copied()
        .unwrap_or(UNITS[UNITS.len() - 1]);
    if scale == 1 {
        return format!("≈{bytes} B");
    }
    let value = bytes as f64 / scale as f64;
    // One decimal while it still reads, none once the number is three digits.
    let number = if value >= 100.0 {
        format!("{}", value.round() as u64)
    } else {
        format!("{:.1}", value).trim_end_matches(".0").to_string()
    };
    format!("≈{number} {unit}")
}

/// A grid cell's width: three plus the gaps fit the panel, rounded down to the
/// 4pt scale (spec §5.2, §5's spacing rule).
pub fn grid_cell_width() -> f32 {
    let usable = PANEL_WIDTH - 2.0 * BODY_PADDING - GRID_GAP * (GRID_COLUMNS as f32 - 1.0);
    let cell = (usable / GRID_COLUMNS as f32).floor();
    cell - (cell % 4.0)
}

// --- The copy ---------------------------------------------------------------

/// One `t!` call: its key and its `%{name}` parameters, kept apart from the
/// element so a test can read what the panel would say without an engine.
/// [`CopyLine::text`] is exactly what the macro expands to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyLine {
    pub key: &'static str,
    pub args: Vec<(&'static str, String)>,
}

impl CopyLine {
    pub fn of(key: &'static str) -> Self {
        Self {
            key,
            args: Vec::new(),
        }
    }

    pub fn with(key: &'static str, args: &[(&'static str, &dyn fmt::Display)]) -> Self {
        Self {
            key,
            args: args
                .iter()
                .map(|(name, value)| (*name, value.to_string()))
                .collect(),
        }
    }

    /// The sentence in the language the app shows. `nsh_core::i18n::translate`
    /// is what `t!(key, name = value)` expands to; calling it directly is how
    /// a parameter list built at run time reaches the same text.
    pub fn text(&self) -> String {
        let args: Vec<(&str, &dyn fmt::Display)> = self
            .args
            .iter()
            .map(|(name, value)| (*name, value as &dyn fmt::Display))
            .collect();
        nsh_core::i18n::translate(self.key, None, &args)
    }
}

/// The card's text (spec §8.2). The main title carries no number: the count
/// is folded *media addresses*, not videos, and it belongs in the subline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardCopy {
    pub title: CopyLine,
    /// The count subline, B type only: an A-type list page has no honest
    /// number to quote.
    pub count: Option<CopyLine>,
    pub line: CopyLine,
    pub sub: CopyLine,
    pub cta: CopyLine,
}

impl CardCopy {
    /// The copy for one card. `truncated` means the candidate list stopped at
    /// `pageprobe::MAX_CANDIDATES`, so the number is not the page's total and
    /// the line says "多个" instead of printing 500 (spec §8.1.2).
    pub fn of(card: PromoCard) -> Self {
        let count = (card.kind == CardKind::Other).then(|| {
            if card.truncated {
                CopyLine::of("promo.detected_many")
            } else {
                CopyLine::with("promo.detected", &[("count", &card.streams)])
            }
        });
        let (line, sub) = match card.kind {
            CardKind::Batch => (
                CopyLine::of("promo.batch.line"),
                CopyLine::with("promo.batch.sub", &[("pro", &PRO_NAME)]),
            ),
            CardKind::Other => (
                CopyLine::with("promo.line", &[("pro", &PRO_NAME)]),
                CopyLine::with("promo.sub", &[("sites", &cfg::SITES_CLAIM)]),
            ),
        };
        Self {
            title: CopyLine::of("promo.title"),
            count,
            line,
            sub,
            cta: CopyLine::of("promo.cta"),
        }
    }

    /// Every key the card uses, for the "no site name is a key" rule.
    pub fn keys(&self) -> Vec<&'static str> {
        let mut keys = vec![self.title.key, self.line.key, self.sub.key, self.cta.key];
        keys.extend(self.count.iter().map(|line| line.key));
        keys
    }
}

/// The playback notice: the sentence, and its link only where a pro build
/// exists to link to (spec §7.3, §13.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HintContent {
    pub line: CopyLine,
    pub pro_url: Option<String>,
}

/// What a state paints, and what it offers.
#[derive(Debug, Clone, PartialEq)]
pub struct PanelContent {
    pub kind: PanelKind,
    /// The first screen: 64×48 thumbnail, title, author, site line (spec §7.2).
    pub header: HeaderContent,
    /// The clarity grid; empty when [`PanelContent::single`] is the whole
    /// answer (spec §5.2: one row parsed is one big button).
    pub grid: Vec<FormatButton>,
    pub single: Option<FormatButton>,
    /// The 仅音频 section: empty unless the page has separate tracks.
    pub audio: Vec<FormatButton>,
    pub selected: Option<String>,
    /// The browser the import would read (spec §12.1), drawn as five choices.
    pub browser: BrowserChoice,
    pub hint: Option<HintContent>,
    pub card: Option<CardContent>,
    /// The one line the non-format states say (解析中…, a failure, nothing
    /// found).
    pub message: Option<CopyLine>,
    /// Whether that line is a failure (spec §7.4) rather than "nothing here".
    pub failed: bool,
    /// The 「导入登录状态」 status line, `None` until one is worth saying.
    pub import: Option<ImportLine>,
    pub actions: PanelActions,
}

/// The card's own content: its copy and where its button goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardContent {
    pub copy: CardCopy,
    pub cta_url: String,
}

/// Where the 「导入登录状态」 action stands (spec §12.1, T18's hand-off).
///
/// The import itself is the app's call — the panel only tracks it, because
/// `account::import_from_browser` blocks up to `account::IMPORT_TIMEOUT`
/// (120 s, deliberately long: macOS waits on a Keychain consent sheet), and a
/// panel that could not show "running" would let the user press it again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportStatus {
    /// Never attempted on this page.
    Idle,
    /// On its way: the button is disabled and says 正在导入…
    Running,
    /// `count` cookies landed, stamped with the caller's time string.
    Done { count: usize, at: String },
    /// The closed browser-read failure set; only [`ImportError::t_key`] is
    /// ever shown, so no raw stderr can reach the sentence.
    Failed(ImportError),
    /// The closed manual-file failure set (spec §12.2).
    FileFailed(FileImportError),
    /// The jar was removed: the next import starts clean (spec §12.2).
    Cleared,
    /// Removing the jar failed; the jar is still there.
    ClearFailed,
}

impl ImportStatus {
    fn is_running(&self) -> bool {
        matches!(self, ImportStatus::Running)
    }

    /// A read or a pick failed, so the manual route belongs beside it.
    fn is_failed(&self) -> bool {
        matches!(self, ImportStatus::Failed(_) | ImportStatus::FileFailed(_))
    }

    /// Only a browser read has a browser to quit.
    fn browser_failed(&self) -> bool {
        matches!(self, ImportStatus::Failed(_))
    }

    /// The line the panel says about it, `None` while idle.
    fn line(&self) -> Option<CopyLine> {
        match self {
            ImportStatus::Idle => None,
            ImportStatus::Running => Some(CopyLine::of("account.importing")),
            ImportStatus::Done { count, at } => Some(CopyLine::with(
                "account.imported",
                &[("count", count), ("time", at)],
            )),
            ImportStatus::Failed(error) => Some(CopyLine::of(error.t_key())),
            ImportStatus::FileFailed(error) => {
                let mut line = CopyLine::of(error.t_key());
                if let Some(row) = error.row() {
                    line.args.push(("row", row.to_string()));
                }
                Some(line)
            }
            ImportStatus::Cleared => Some(CopyLine::of("account.cleared")),
            ImportStatus::ClearFailed => Some(CopyLine::of("account.clear_failed")),
        }
    }
}

/// The import's status line: what to say, and whether the button is locked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportLine {
    pub line: CopyLine,
    pub busy: bool,
}

/// Which extra buttons the panel shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PanelActions {
    /// The main「下载」button (spec §5.2).
    pub download: bool,
    /// 「重新扫描」: manual mode shows the last result plus this (spec §5.2).
    pub rescan: bool,
    /// 「更新」 in place, for a too-old library (spec §9).
    pub update_library: bool,
    /// 「导入登录状态」 for the two walls an account gets past (spec §12).
    pub sign_in: bool,
    /// 「导入 cookies.txt 文件…」: the fallback beside a wall or a failed read
    /// (spec §12.2).
    pub manual_import: bool,
    /// A browser read failed, so say the browser must be quit (spec §12.1).
    pub quit_hint: bool,
    /// 「清除登录状态」: a jar is installed (spec §12.2).
    pub clear_account: bool,
    /// 「在系统浏览器打开 YouTube 登录」 (spec §12.2).
    pub open_login: bool,
    /// The import is running: 「导入登录状态」 is disabled (T18's hand-off).
    pub import_busy: bool,
}

/// The first screen's rows (spec §7.2, §5.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderContent {
    pub title: String,
    /// `None` hides the author row: the endpoint may have named nobody, and an
    /// empty `MediaInfo::author` means the same as no author at all.
    pub author: Option<String>,
    /// The site's display name. A proper noun: never a `t!` key (Task 7).
    pub subtitle: String,
    /// `None` keeps the 64×48 placeholder (Task 7's hand-off).
    pub thumbnail: Option<String>,
    pub duration: Option<String>,
}

impl HeaderContent {
    /// Of a state, preferring the library's answer once there is one: the
    /// endpoint's fields are best-effort, the dump is authoritative.
    pub fn of(state: &PanelState) -> Self {
        let info = state.info.as_ref();
        let author = info.map_or_else(
            || non_empty_opt(state.header.author.clone().unwrap_or_default()),
            |info| non_empty(&info.author),
        );
        Self {
            title: info
                .and_then(|info| non_empty(&info.title))
                .or_else(|| non_empty_opt(state.header.title.clone()))
                .unwrap_or_default(),
            author,
            subtitle: state.header.subtitle.clone(),
            // The one field of a remote answer the app *loads* instead of printing,
            // so it goes through the scheme filter (`remote_image`).
            thumbnail: info
                .and_then(|info| remote_image(info.thumbnail.clone().unwrap_or_default()))
                .or_else(|| remote_image(state.header.thumbnail.clone().unwrap_or_default())),
            duration: info.and_then(|info| info.duration_secs.map(seconds_label)),
        }
    }
}

fn non_empty(text: &str) -> Option<String> {
    non_empty_opt(text.to_string())
}

/// A thumbnail only reaches the image loader when it is an `https:` URL.
///
/// Both sources of one (`oembed.rs`'s answer and the `-J` dump's `thumbnail`) are
/// remote data, and this app declares no network capabilities — so an unchecked
/// string would let a hostile or MITM'd response name a `file:` path for the app to
/// read, or any host for it to contact (a tracking pixel carrying the user's IP).
/// Titles and author names are printed as text and need no such rule; this is the
/// one place the response becomes a request (spec §8.1.2's "page data decides
/// nothing privileged", §1's no-telemetry promise).
fn remote_image(url: String) -> Option<String> {
    let url = url.trim();
    url.strip_prefix("https://")
        .filter(|rest| rest.contains('/'))
        .map(|_| url.to_string())
}

fn non_empty_opt(text: String) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn seconds_label(secs: u64) -> String {
    let (hours, rest) = (secs / 3600, secs % 3600);
    if hours > 0 {
        format!("{hours}:{:02}:{:02}", rest / 60, rest % 60)
    } else {
        format!("{:02}:{:02}", rest / 60, rest % 60)
    }
}

/// What a state shows (spec §5.2, §7.2, §8.2).
pub fn panel_content(state: &PanelState) -> PanelContent {
    let kind = kind_for(state);
    let header = HeaderContent::of(state);
    let buttons = state.info.as_ref().map(format_buttons).unwrap_or_default();
    let audio = state.info.as_ref().map(audio_buttons).unwrap_or_default();
    // One row parsed is one big button, not a grid of one cell (spec §5.2).
    let single = match kind {
        PanelKind::Formats if buttons.len() == 1 => buttons.first().cloned(),
        _ => None,
    };
    let grid = if single.is_some() {
        Vec::new()
    } else {
        buttons
    };
    let rows: Vec<&FormatButton> = grid
        .iter()
        .chain(single.iter())
        .chain(audio.iter())
        .collect();
    let selected = state
        .selected
        .clone()
        .filter(|id| rows.iter().any(|row| &row.id == id));
    let hint = state.hint.as_ref().map(|hint| HintContent {
        line: CopyLine::with(hint.key, &[("format", &hint.format)]),
        pro_url: hint
            .links_pro
            .then(|| pro_link("format-hint"))
            .filter(|url| !url.is_empty()),
    });
    let card = kind
        .is_card()
        .then_some(state.card)
        .flatten()
        .map(|card| CardContent {
            copy: CardCopy::of(card),
            cta_url: pro_link("promo"),
        });
    let (message, failed) = match kind {
        PanelKind::Detecting => (Some(CopyLine::of("panel.detecting")), false),
        PanelKind::Empty => match state.error {
            Some(error) => (Some(CopyLine::of(error.t_key())), true),
            None => (Some(CopyLine::of("panel.empty")), false),
        },
        PanelKind::LibraryBroken => (Some(CopyLine::of(ErrorKind::LibOutdated.t_key())), true),
        _ => (None, false),
    };
    let import = state.import.line().map(|line| ImportLine {
        busy: state.import.is_running(),
        line,
    });
    let busy = state.import.is_running();
    let sign_in = matches!(
        state.error,
        Some(ErrorKind::NeedsLogin) | Some(ErrorKind::SiteLoginRequired)
    );
    let actions = PanelActions {
        download: kind == PanelKind::Formats,
        rescan: !state.auto && !kind.is_card(),
        update_library: kind == PanelKind::LibraryBroken,
        import_busy: busy,
        sign_in,
        manual_import: (sign_in || state.import.is_failed()) && !busy,
        quit_hint: state.import.browser_failed(),
        clear_account: state.account_present && !busy,
        open_login: sign_in,
    };
    PanelContent {
        kind,
        header,
        grid,
        single,
        audio,
        selected,
        browser: state.browser,
        hint,
        card,
        message,
        failed,
        import,
        actions,
    }
}

/// The external link the panel offers (spec §8.3, §8.5). `PRO_SITE_URL` has no
/// trailing slash, so every link writes its own `/?`.
pub fn pro_link(medium: &str) -> String {
    format!(
        "{}/?utm_medium={}&utm_source=oss-lite&utm_campaign=inapp-card&utm_version={}",
        cfg::PRO_SITE_URL,
        medium,
        env!("CARGO_PKG_VERSION")
    )
}

/// The system-browser sign-in link (spec §12.2's `utm_medium`).
///
/// Same shape as [`pro_link`], but it points at YouTube itself: this version
/// cannot host Google's sign-in, and spec §8.3 forbids opening it inside the
/// app's own web view.
pub fn login_link() -> String {
    format!(
        "{}?utm_medium=account-hint&utm_source=oss-lite&utm_campaign=account-hint&utm_version={}",
        crate::account::IMPORT_URL,
        env!("CARGO_PKG_VERSION")
    )
}

// --- The events -------------------------------------------------------------

/// What the panel can ask of the app. Each callback is bound to the page the
/// panel shows; the panel itself writes no settings and starts no task.
#[derive(Clone)]
pub struct PanelEvents {
    /// The head row's Auto switch (spec §5.2).
    pub on_auto_toggle: Rc<dyn Fn()>,
    /// A row was picked: the state recomputes its hint (spec §7.3).
    pub on_select: Rc<dyn Fn(&str)>,
    /// The main「下载」button, for this format id (spec §7.3).
    pub on_download: Rc<dyn Fn(&str)>,
    /// 「重新扫描」: manual mode's one more pass (spec §5.2).
    pub on_rescan: Rc<dyn Fn()>,
    /// A locked row (above the free resolution ceiling) was pressed, by this
    /// format id: the app asks whether to get the pro version (spec §5.2).
    pub on_locked_row: Rc<dyn Fn(&str)>,
    /// 「更新」 for a too-old library (spec §9).
    pub on_update_library: Rc<dyn Fn()>,
    /// 「导入登录状态」 for a login wall (spec §12).
    ///
    /// **It must not block the engine thread.** `account::import_from_browser`
    /// runs a child process through `proc::run` and waits up to
    /// `account::IMPORT_TIMEOUT` (120 s, long on purpose: macOS waits on a
    /// Keychain consent sheet), so calling it here would freeze the whole UI
    /// for two minutes. Start it off the engine thread and report back on the
    /// queue's shape (channel + `tick`/effect polling — `run_on_main_thread`
    /// panics off the engine, and the queue settled on that in plan Task 10),
    /// or run the blocking part through `element::blocking` from a task spawned
    /// on the engine thread (Task 20's probe shape). Call
    /// [`PanelState::begin_import`] first — it refuses a second run while one is
    /// going and the button renders 正在导入… disabled.
    pub on_import_account: Rc<dyn Fn(BrowserChoice)>,
    /// The browser chips: the choice the next import will read (spec §12.1).
    pub on_browser_choice: Rc<dyn Fn(BrowserChoice)>,
    /// 「导入 cookies.txt 文件…」: the app opens the system picker, validates
    /// the file and records a [`FileImportError`] on this page's state
    /// (spec §12.2). It must not block the engine thread either.
    pub on_import_file: Rc<dyn Fn()>,
    /// 「清除登录状态」: the app removes `cookies.txt` and records the answer
    /// (spec §12.2).
    pub on_clear_account: Rc<dyn Fn()>,
    /// An external link, in the system browser — never the app's own web view
    /// (spec §8.3).
    pub on_open_pro: Rc<dyn Fn(&str)>,
    /// The head row's ✕.
    pub on_close: Rc<dyn Fn()>,
}

impl fmt::Debug for PanelEvents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PanelEvents")
    }
}

// --- The owner --------------------------------------------------------------

/// The panel's owner: its state, plus the requests it is waiting on.
///
/// [`oembed::fetch`] returns a [`Spawned`] handle (`nsh_core::element::Spawned`;
/// `oembed.rs`'s own rule "keep the returned handle alive while the panel shows
/// this header"). Held in a local, that handle is released the moment the render
/// returns; held here the request lives as long as the panel does.
///
/// Holding is **not** cancelling. nsh 0.9's `spawn` detaches its task
/// (`element/task.rs:1172`, and `Task::drop` cancels only an un-detached task),
/// so the work ends two ways and no third: [`PanelOwner::close`] calling
/// `Spawned::cancel`, or the owning `Owner` being disposed. An earlier version of
/// this comment called the handle's drop "the whole cancellation story" — it is
/// not, which is why every replacement below cancels the task it supersedes.
pub struct PanelOwner {
    pub state: Signal<PanelState>,
    first_screen: Option<Spawned<()>>,
    /// The metadata read in flight (spec §7.2 step 2): same handle, same rules.
    sniff: Option<Spawned<()>>,
}

impl PanelOwner {
    pub fn new(state: PanelState) -> Self {
        Self {
            state: signal_with(state, SignalEquals::Never),
            first_screen: None,
            sniff: None,
        }
    }

    /// The two-phase first screen: the pending header is painted **before** the
    /// request goes out (Task 7's hand-off), then the endpoint's terminal
    /// header arrives exactly once, within `oembed::FIRST_SCREEN_DEADLINE`.
    ///
    /// The page is recorded with the header, so a later「媒体」press can tell a
    /// header that already settled for this page from one left over from the
    /// previous tab, and keep the settled one instead of painting the pending
    /// frame over an answer that came in while the panel was closed.
    pub fn begin_first_screen(&mut self, site: Site, page_url: &str, page_title: String) {
        self.state.update(|state| {
            // The SPA reset `open_page` performs, repeated here because this is the
            // only page write that does not go through it: swapping the header while
            // the old page's rows stay on screen would let a press build a task out of
            // one page's URL and another page's format id.
            if state.page_url != page_url {
                state.info = None;
                state.card = None;
                state.selected = None;
                state.error = None;
                state.hint = None;
                state.import = ImportStatus::Idle;
                state.kind = PanelKind::Detecting;
            }
            state.page_url = page_url.to_string();
            state.set_header(oembed::pending_header(site, page_title.clone()));
        });
        let page = page_url.to_string();
        let state = self.state;
        replace_held(
            &mut self.first_screen,
            oembed::fetch(site, page_url, page_title, move |header| {
                state.update(|state| {
                    // The answer belongs to the page it was asked for. nsh 0.9's
                    // `spawn` detaches its task, so dropping this handle does not
                    // stop it: without this guard a slow reply for the video the
                    // user left paints over the one they are on.
                    if state.page_url == page {
                        state.set_header(header);
                    }
                });
            }),
        );
    }

    /// Whether a first-screen request is held (and so cancellable).
    pub fn holds_first_screen(&self) -> bool {
        self.first_screen.is_some()
    }

    /// Holds the panel's in-flight metadata read. One read at a time: a rescan
    /// replaces the task it supersedes, and the superseded one is ended rather
    /// than left running to write a panel that has moved on.
    pub fn hold_sniff(&mut self, task: Spawned<()>) {
        replace_held(&mut self.sniff, task);
    }

    /// Closes the panel and ends the requests in flight.
    pub fn close(&mut self) {
        if let Some(task) = self.first_screen.take() {
            task.cancel();
        }
        if let Some(task) = self.sniff.take() {
            task.cancel();
        }
        self.state.update(PanelState::dismiss);
    }
}

impl Drop for PanelOwner {
    fn drop(&mut self) {
        // The owner is going away with the component. Its callbacks write a
        // `Signal` that dies with it, so a reply that still landed would write
        // nothing — but the work itself (an oEmbed read, a 60-second `yt-dlp`)
        // keeps running unless it is ended here.
        if let Some(task) = self.first_screen.take() {
            task.cancel();
        }
        if let Some(task) = self.sniff.take() {
            task.cancel();
        }
    }
}

/// Stores `task` and ends whatever it replaced.
fn replace_held(slot: &mut Option<Spawned<()>>, task: Spawned<()>) {
    if let Some(previous) = slot.replace(task) {
        previous.cancel();
    }
}

// --- The view ---------------------------------------------------------------

/// The panel's box: the head row and one scrolling body (spec §5.2). Where the
/// box sits is [`panel_slot`]'s business, and the only thing that differs
/// between platforms.
pub fn panel_view(state: &PanelState, on: &PanelEvents) -> AnyElement {
    panel_view_within(state, on, MAX_HEIGHT_RATIO, 0.0)
}

/// [`panel_view`] with the height budget the container gives it: 62% of the
/// window floating, the whole column squeezed, and `chrome` the rows of the shell
/// that container does not get (spec §5.2).
fn panel_view_within(
    state: &PanelState,
    on: &PanelEvents,
    height_ratio: f32,
    chrome: f32,
) -> AnyElement {
    let content = panel_content(state);
    let auto = state.auto;
    let auto_toggle = Rc::clone(&on.on_auto_toggle);
    let close = Rc::clone(&on.on_close);
    let body = body(&content, on);

    view()
        .test_id("panel-root")
        .flex_col()
        .w(px(PANEL_WIDTH))
        .overflow_hidden()
        .bg(move || theme().popover)
        .border(px(1.0))
        .border_color(move || theme().border)
        .rounded(move || theme().radius)
        .child(
            // The head: the panel's name, then the switch and「自动」, then ✕
            // (spec §5.2).
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px(px(BODY_PADDING))
                .py(px(8.0))
                .child(
                    text(move || t!("panel.title"))
                        .flex_1()
                        .text_size(px(11.0))
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .test_id("panel-auto")
                        .window_drag(false)
                        .on_press(move || auto_toggle())
                        .child(
                            view()
                                .w(px(20.0))
                                .h(px(12.0))
                                .rounded_full()
                                .bg(move || if auto { theme().primary } else { theme().muted })
                                .child(
                                    view()
                                        .w(px(8.0))
                                        .h(px(8.0))
                                        .mt(px(2.0))
                                        .ml(if auto { px(10.0) } else { px(2.0) })
                                        .rounded_full()
                                        .bg(move || theme().popover),
                                ),
                        )
                        .child(
                            text(move || t!("panel.auto"))
                                .text_size(px(11.0))
                                .text_color(move || {
                                    if auto {
                                        theme().foreground
                                    } else {
                                        theme().muted_foreground
                                    }
                                }),
                        ),
                )
                .child(
                    text("✕")
                        .test_id("panel-close")
                        .text_size(px(11.0))
                        .text_color(move || theme().muted_foreground)
                        .window_drag(false)
                        .on_press(move || close()),
                ),
        )
        .child(
            scroll()
                .h(px(body_height(
                    &content,
                    body_cap(height_ratio, footer_height(&content), chrome),
                )))
                .child(
                    view()
                        .flex_col()
                        .gap(px(8.0))
                        .child(head_block(&content))
                        .child(body),
                ),
        )
        .children(footer(&content, on))
        .into_element()
}

/// The box in its platform's container (spec §5.2, plan Task 14's switch): an
/// anchored overlay where nsh can draw above the page, the shell's squeezed
/// column where it cannot. Same content, same width, one geometry per build.
///
/// `media_button` is [`ShellState::media_button`](crate::ui::shell::ShellState),
/// the ref the shell draws its「媒体」button with: the app creates the state
/// once, builds its slot with this function, and hands the slot to
/// [`shell`](crate::ui::shell::shell). Re-rendering is the app's `dynamic`
/// region around this call — the panel itself is a function of a state
/// snapshot, which is what makes [`panel_content`] testable.
/// Where the panel's box sits, as data: the two placements are one decision
/// (spec §5.2) and never both.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PanelContainer {
    /// The fixed float inside the content area: top-left offsets and the
    /// 62% height budget. **The anchored alignment to the「媒体」button is
    /// deferred** — nsh 0.9 lays an anchored `overlay()` out only when it is
    /// mounted at the window content root, not through the shell's slot
    /// ([`panel_overlay`]).
    Overlay {
        top: f32,
        right: f32,
        width: f32,
        height_ratio: f32,
    },
    /// The shell's squeezed column: full height, no offsets.
    Column { width: f32, height_ratio: f32 },
}

/// The container for a panel layout (the test surface for the geometry).
pub fn container(layout: PanelLayout) -> PanelContainer {
    match layout {
        PanelLayout::Overlay => PanelContainer::Overlay {
            top: ANCHOR_OFFSET,
            right: ANCHOR_OFFSET,
            width: PANEL_WIDTH,
            height_ratio: MAX_HEIGHT_RATIO,
        },
        // The column fills its width and takes the window less the shell's two
        // rows; that deduction is `panel_slot`'s to make (it is the one that knows
        // which container it is drawing, and `window()` is only readable inside a
        // reactive context, which `container` is also called from in tests).
        PanelLayout::Squeezed => PanelContainer::Column {
            width: PANEL_COLUMN_WIDTH,
            height_ratio: 1.0,
        },
    }
}

/// The panel's box in its platform's container (spec §5.2, plan Task 14's
/// switch): a fixed float in the content area's top-right corner where nsh can
/// draw above the page, the shell's squeezed column where it cannot. Same
/// content, same width, one container per build.
///
/// `media_button` is [`ShellState::media_button`](crate::ui::shell::ShellState),
/// the ref the shell draws its「媒体」button with. The log mounting it feeds is
/// kept for [`panel_overlay`]; the float needs no anchor, and is what the app
/// uses today.
pub fn panel_slot(state: &PanelState, on: &PanelEvents, media_button: &ElementRef) -> AnyElement {
    match container(PanelLayout::current()) {
        PanelContainer::Overlay {
            top,
            right,
            width,
            height_ratio,
        } => {
            let _ = media_button;
            view()
                .absolute()
                .z_index(PANEL_Z_INDEX)
                .top(px(top))
                .right(px(right))
                .w(px(width))
                .child(panel_view_within(state, on, height_ratio, 0.0))
                .into_element()
        }
        PanelContainer::Column {
            width,
            height_ratio,
        } => view()
            .flex_col()
            .w(px(width))
            .h_full()
            .child(panel_view_within(
                state,
                on,
                height_ratio,
                SHELL_CHROME_HEIGHT,
            ))
            .into_element(),
    }
}

/// The spec's anchored form: the box under the「媒体」button, its right edge on
/// the button's (spec §5.2). **Not wired today** — kept for the integration
/// that can mount it at the window's content root.
///
/// It **must** be mounted at the window's content root, as a sibling of the
/// shell's element. Measured on the macOS development host (2026-12-13):
/// mounted there it laid out at 340×383 on a 1200×800 window; mounted through
/// `ShellSlots::panel` inside the content row it produced **no layout at all**
/// and never appeared. A minimal repro proved anchoring itself works (an
/// anchored overlay in its anchor's own view and a cross-subtree one at the
/// root both laid out at 180×90), so the limit is the mount point, not the ref
/// or the API. Keep this unwired until nsh changes that or Task 21's real-device
/// pass approves it; [`panel_slot`] renders from either mount point.
pub fn panel_overlay(
    state: &PanelState,
    on: &PanelEvents,
    media_button: &ElementRef,
) -> AnyElement {
    overlay()
        .anchor(media_button)
        .placement(Placement::Bottom)
        .align(Align::End)
        .offset(px(ANCHOR_OFFSET))
        .child(panel_view_within(state, on, MAX_HEIGHT_RATIO, 0.0))
        .into_element()
}

/// The head row's height (spec §5.2's Auto / title / ✕ line).
const HEAD_HEIGHT: f32 = 33.0;

/// The shell rows a squeezed column does not get: the tab strip and the toolbar,
/// 42 pt each (`ui/shell.rs`'s `tab_bar` / `toolbar`).
const SHELL_CHROME_HEIGHT: f32 = 84.0;

/// The least the body is ever given: a state with nothing in it still shows a
/// panel rather than a strip.
const MIN_BODY_HEIGHT: f32 = 96.0;

/// The body's height: its content's, clamped to `cap`.
///
/// A native scroll view measures **zero** without a definite height (verified on
/// the macOS development host: the grid only drew once the scroll was sized;
/// plan's Global Constraints). The panel therefore sizes it from the content
/// model ([`estimate_body`]) and clamps that to the container's budget.
fn body_height(content: &PanelContent, cap: f32) -> f32 {
    estimate_body(content).min(cap).max(MIN_BODY_HEIGHT)
}

/// The cap a container gives the scrolling body: `height_ratio` of the window
/// (the float's share is spec §5.2's 62 %), less the shell rows that container
/// does not get, less the head row and the footer.
fn body_cap(height_ratio: f32, footer: f32, chrome: f32) -> f32 {
    window().height.0 * height_ratio - chrome - HEAD_HEIGHT - footer
}

/// The body's estimated height. Generous: under-counting only scrolls, while
/// over-counting leaves blank space in the panel.
fn estimate_body(content: &PanelContent) -> f32 {
    let mut height = 12.0 + GRID_GAP;
    match content.kind {
        PanelKind::Formats => {
            height += THUMBNAIL_SIZE.1 + 8.0 + 44.0; // the first-screen block
            if content.actions.rescan {
                height += 36.0;
            }
            if content.single.is_some() {
                height += 54.0;
            } else {
                let rows = content.grid.len().div_ceil(GRID_COLUMNS);
                height += rows as f32 * 54.0 + (rows.saturating_sub(1)) as f32 * GRID_GAP;
            }
            if !content.audio.is_empty() {
                height += 20.0 + content.audio.len() as f32 * 46.0;
            }
            if selected_needs_merge(content) {
                height += 20.0;
            }
            // The hint and the download button are the footer's, not the
            // scroll's: [`footer_height`] budgets them outside this estimate.
            height += 12.0;
        }
        PanelKind::CardBatch | PanelKind::CardOther => height += 268.0,
        PanelKind::Detecting | PanelKind::Empty | PanelKind::LibraryBroken => height += 84.0,
    }
    height
}

fn head_block(content: &PanelContent) -> AnyElement {
    if content.kind.is_card() {
        // A card brings its own heading (spec §8.2); the page header belongs
        // to the grid.
        return view().into_element();
    }
    let header = content.header.clone();
    let thumbnail: AnyElement = match header.thumbnail.clone() {
        Some(url) => image(url)
            .w(px(THUMBNAIL_SIZE.0))
            .h(px(THUMBNAIL_SIZE.1))
            .rounded(px(4.0))
            .into_element(),
        None => view()
            .w(px(THUMBNAIL_SIZE.0))
            .h(px(THUMBNAIL_SIZE.1))
            .rounded(px(4.0))
            .bg(move || theme().muted)
            .items_center()
            .justify_center()
            .child(text("🎬").text_size(px(14.0)))
            .into_element(),
    };
    let author: AnyElement = match header.author.clone() {
        Some(author) => text(author)
            .text_size(px(11.0))
            .number_of_lines(1)
            .text_color(move || theme().muted_foreground)
            .into_element(),
        None => view().into_element(),
    };
    let duration: AnyElement = match header.duration.clone() {
        Some(duration) => text(duration)
            .text_size(px(11.0))
            .text_color(move || theme().muted_foreground)
            .into_element(),
        None => view().into_element(),
    };
    view()
        .flex_row()
        .gap(px(8.0))
        .px(px(BODY_PADDING))
        .child(thumbnail)
        .child(
            view()
                .flex_col()
                .flex_1()
                .gap(px(4.0))
                .child(
                    text(header.title.clone())
                        .text_size(px(12.0))
                        .number_of_lines(2)
                        .text_color(move || theme().foreground),
                )
                .child(author)
                .child(
                    // The site's display name is a proper noun: drawn as what
                    // it is, never looked up in a catalogue (Task 7's rule).
                    view()
                        .flex_row()
                        .gap(px(4.0))
                        .child(
                            text(header.subtitle.clone())
                                .text_size(px(11.0))
                                .text_color(move || theme().muted_foreground),
                        )
                        .child(duration),
                ),
        )
        .into_element()
}

fn body(content: &PanelContent, on: &PanelEvents) -> AnyElement {
    match content.kind {
        PanelKind::Formats => formats_body(content, on),
        PanelKind::CardBatch | PanelKind::CardOther => card_body(content, on),
        PanelKind::Detecting | PanelKind::Empty | PanelKind::LibraryBroken => {
            message_body(content, on)
        }
    }
}

fn formats_body(content: &PanelContent, on: &PanelEvents) -> AnyElement {
    let rows: AnyElement = match &content.single {
        Some(single) => view()
            .flex_col()
            .gap(px(GRID_GAP))
            .child(format_button(single, true, content, on))
            .into_element(),
        None => view()
            .flex_row()
            .flex_wrap()
            .gap(px(GRID_GAP))
            .children(
                content
                    .grid
                    .iter()
                    .map(|row| format_button(row, false, content, on)),
            )
            .into_element(),
    };
    let mut panel = view()
        .flex_col()
        .px(px(BODY_PADDING))
        .pb(px(12.0))
        .gap(px(8.0));
    if content.actions.rescan {
        panel = panel.child(rescan_row(on));
    }
    panel = panel.child(rows);
    if !content.audio.is_empty() {
        // The 仅音频 section exists only when the page has separate tracks.
        let audio = view()
            .flex_col()
            .gap(px(GRID_GAP))
            .child(
                text(move || t!("panel.audio"))
                    .text_size(px(11.0))
                    .text_color(move || theme().muted_foreground),
            )
            .children(
                content
                    .audio
                    .iter()
                    .map(|row| format_button(row, true, content, on)),
            );
        panel = panel.child(audio);
    }
    if selected_needs_merge(content) {
        panel = panel.child(
            text(move || t!("panel.merge"))
                .text_size(px(11.0))
                .text_color(move || theme().muted_foreground),
        );
    }
    if let Some(account) = account_body(content, on) {
        panel = panel.child(account);
    }
    panel.into_element()
}

/// The panel's footer: the format hint and the download button, pinned under the
/// scrolling grid. Both speak about the *selection*, and a page with forty
/// quality rows would otherwise bury the app's one primary action below the
/// fold — the row the user came here to press must not need a scroll to find.
fn footer(content: &PanelContent, on: &PanelEvents) -> Option<AnyElement> {
    if content.kind != PanelKind::Formats {
        return None;
    }
    let mut foot = view()
        .flex_col()
        .px(px(BODY_PADDING))
        .pb(px(10.0))
        .gap(px(8.0));
    let mut drawn = false;
    if let Some(hint) = &content.hint {
        foot = foot.child(hint_row(hint, on));
        drawn = true;
    }
    if content.actions.download {
        foot = foot.child(download_row(content, on));
        drawn = true;
    }
    drawn.then(|| foot.into_element())
}

/// What the footer takes out of the container's height budget, so the panel
/// still fits spec §5.2's share of the window with the grid scrolling inside it.
fn footer_height(content: &PanelContent) -> f32 {
    if content.kind != PanelKind::Formats {
        return 0.0;
    }
    // The footer's own `pb(10)` and `gap(8)`, then its rows: the download button
    // is `py(10)` around one line, and the notice is an 11 pt sentence in a 308 pt
    // column that wraps to three lines for the owner's longest wording
    // (`player.unsupported.*`), so it is budgeted at three.
    let hint = if content.hint.is_some() { 56.0 } else { 0.0 };
    let download = if content.actions.download { 44.0 } else { 0.0 };
    if hint + download == 0.0 {
        return 0.0;
    }
    18.0 + hint + download
}

/// The picked row, whether it came from the grid, the big button or the audio
/// section.
fn selected_row(content: &PanelContent) -> Option<&FormatButton> {
    let id = content.selected.as_deref()?;
    content
        .grid
        .iter()
        .chain(content.single.iter())
        .chain(content.audio.iter())
        .find(|row| row.id == id)
}

fn selected_needs_merge(content: &PanelContent) -> bool {
    selected_row(content).is_some_and(|row| row.needs_audio_merge)
}

fn format_button(
    row: &FormatButton,
    full: bool,
    content: &PanelContent,
    on: &PanelEvents,
) -> AnyElement {
    let id = row.id.clone();
    let selected = content.selected.as_deref() == Some(id.as_str());
    let select = Rc::clone(&on.on_select);
    let locked = Rc::clone(&on.on_locked_row);
    let is_locked = row.locked;
    let pressed = {
        let id = id.clone();
        move || {
            if is_locked {
                locked(&id);
            } else {
                select(&id);
            }
        }
    };
    // A locked row says so on its face: grey text and a 🔒 (spec §5.2's
    // free-tier line), and the press belongs to the pro offer, not to the
    // selection.
    let headline = if is_locked {
        format!("{} 🔒", row.headline())
    } else {
        row.headline()
    };
    let detail = row.detail();
    // Selected: border plus inverted fill — no shadow, no gradient (spec §5).
    view()
        .test_id(&format!("panel-format-{id}"))
        .flex_col()
        .gap(px(4.0))
        .px(if full { px(8.0) } else { px(4.0) })
        .py(px(8.0))
        .when(full, |v| v.w_full())
        .when(!full, |v| v.w(px(grid_cell_width())))
        .rounded(move || theme().radius)
        .border(px(1.0))
        .border_color(move || {
            if selected {
                theme().primary
            } else {
                theme().input
            }
        })
        .bg(move || {
            if selected {
                theme().primary
            } else {
                theme().muted
            }
        })
        .window_drag(false)
        .on_press(pressed)
        .child(text(headline).text_size(px(12.0)).text_color(move || {
            if is_locked {
                theme().muted_foreground
            } else if selected {
                theme().primary_foreground
            } else {
                theme().foreground
            }
        }))
        .child(text(detail).text_size(px(10.0)).text_color(move || {
            if is_locked {
                theme().muted_foreground
            } else if selected {
                theme().primary_foreground
            } else {
                theme().muted_foreground
            }
        }))
        .into_element()
}

fn hint_row(hint: &HintContent, on: &PanelEvents) -> AnyElement {
    let line = hint.line.clone();
    let mut row = view().flex_col().gap(px(4.0)).child(
        text(move || line.text())
            .text_size(px(11.0))
            .text_color(move || theme().destructive),
    );
    if let Some(url) = hint.pro_url.clone() {
        let open = Rc::clone(&on.on_open_pro);
        row = row.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .window_drag(false)
                .on_press(move || open(&url))
                .child(
                    text("↗")
                        .text_size(px(11.0))
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    text(move || t!("panel.get_pro"))
                        .text_size(px(11.0))
                        .text_color(move || theme().primary),
                ),
        );
    }
    row.into_element()
}

/// The footer's primary action. Only drawn when `content.actions.download` says
/// so — [`footer`] is the one caller and it does that gating, so nothing here
/// needs a second answer for the same question.
fn download_row(content: &PanelContent, on: &PanelEvents) -> AnyElement {
    let enabled = content.selected.is_some();
    let id = content.selected.clone();
    let download = Rc::clone(&on.on_download);
    view()
        .test_id("panel-download")
        .flex_row()
        .justify_center()
        .py(px(10.0))
        .rounded(move || theme().radius)
        .bg(move || {
            if enabled {
                theme().primary
            } else {
                theme().muted
            }
        })
        .window_drag(false)
        .disabled(!enabled)
        .on_press(move || {
            if let Some(id) = &id {
                download(id);
            }
        })
        .child(
            text(move || t!("panel.download"))
                .text_size(px(12.0))
                .text_color(move || {
                    if enabled {
                        theme().primary_foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
        .into_element()
}

fn rescan_row(on: &PanelEvents) -> AnyElement {
    let rescan = Rc::clone(&on.on_rescan);
    action_row("panel.rescan", "⟳", "panel-rescan", move || rescan())
}

fn card_body(content: &PanelContent, on: &PanelEvents) -> AnyElement {
    let Some(card) = content.card.clone() else {
        return view().into_element();
    };
    let open = Rc::clone(&on.on_open_pro);
    let title = card.copy.title.clone();
    let line = card.copy.line.clone();
    let sub = card.copy.sub.clone();
    let cta = card.copy.cta.clone();
    let count = card.copy.count.clone();
    let url = card.cta_url.clone();
    let count_line: AnyElement = match count {
        Some(count) => text(move || count.text())
            .text_size(px(11.0))
            .text_color(move || theme().muted_foreground)
            .into_element(),
        None => view().into_element(),
    };
    view()
        .flex_col()
        .gap(px(12.0))
        .px(px(BODY_PADDING))
        .pb(px(12.0))
        .child(
            view()
                .flex_row()
                .gap(px(8.0))
                .items_center()
                .child(
                    view()
                        .w(px(THUMBNAIL_SIZE.0))
                        .h(px(THUMBNAIL_SIZE.1))
                        .rounded(px(4.0))
                        .bg(move || theme().muted)
                        .items_center()
                        .justify_center()
                        .child(text("🎬").text_size(px(14.0))),
                )
                .child(
                    view()
                        .flex_col()
                        .flex_1()
                        .gap(px(4.0))
                        .child(
                            text(move || title.text())
                                .text_size(px(12.0))
                                .number_of_lines(2)
                                .text_color(move || theme().foreground),
                        )
                        .child(count_line),
                ),
        )
        .child(
            text(move || line.text())
                .text_size(px(12.0))
                .text_color(move || theme().foreground),
        )
        .child(
            text(move || sub.text())
                .text_size(px(11.0))
                .text_color(move || theme().muted_foreground),
        )
        .child(
            // The CTA: an external link with its UTM (spec §8.3), never a page
            // the app's own web view loads.
            view()
                .test_id("panel-pro")
                .flex_row()
                .justify_center()
                .py(px(10.0))
                .rounded(move || theme().radius)
                .bg(move || theme().primary)
                .window_drag(false)
                .on_press(move || open(&url))
                .child(
                    text(move || cta.text())
                        .text_size(px(12.0))
                        .text_color(move || theme().primary_foreground),
                ),
        )
        .into_element()
}

fn message_body(content: &PanelContent, on: &PanelEvents) -> AnyElement {
    let mut body = view()
        .flex_col()
        .gap(px(8.0))
        .px(px(BODY_PADDING))
        .pb(px(12.0));
    if content.actions.rescan {
        body = body.child(rescan_row(on));
    }
    if let Some(message) = content.message.clone() {
        let failed = content.failed;
        body = body.child(
            text(move || message.text())
                .text_size(px(12.0))
                .text_color(move || {
                    if failed {
                        theme().destructive
                    } else {
                        theme().muted_foreground
                    }
                }),
        );
    }
    if content.actions.update_library {
        let update = Rc::clone(&on.on_update_library);
        body = body.child(action_row(
            "panel.update_library",
            "⟳",
            "panel-update-library",
            move || update(),
        ));
    }
    if let Some(account) = account_body(content, on) {
        body = body.child(account);
    }
    if let Some(hint) = content.hint.clone() {
        body = body.child(hint_row(&hint, on));
    }
    body.into_element()
}

/// The account surface (spec §12): the browser choice and import action on a
/// login wall, the manual `cookies.txt` fallback, the failure sentences, the
/// system-browser login link, and 「清除登录状态」 once a jar is installed.
///
/// One definition, drawn by whichever body is showing: a wall's sentence in
/// `message_body`, and the grid in `formats_body` after a successful import has
/// cleared the wall. `None` when there is nothing to say or offer.
fn account_body(content: &PanelContent, on: &PanelEvents) -> Option<AnyElement> {
    let actions = content.actions;
    if !(actions.sign_in
        || actions.manual_import
        || actions.clear_account
        || actions.open_login
        || content.import.is_some())
    {
        return None;
    }
    let mut col = view().flex_col().gap(px(6.0)).pt(px(4.0));
    if actions.sign_in {
        col = col.child(browser_picker(content.browser, on));
        if actions.import_busy {
            // One import at a time (T18: it can wait two minutes).
            col = col.child(locked_row("account.importing", "🔑"));
        } else {
            let import = Rc::clone(&on.on_import_account);
            let choice = content.browser;
            col = col.child(action_row(
                "panel.import_account",
                "🔑",
                "panel-import",
                move || import(choice),
            ));
        }
        col = col.child(
            text(move || t!("account.sign_in_hint"))
                .text_size(px(11.0))
                .text_color(move || theme().muted_foreground),
        );
        let open = Rc::clone(&on.on_open_pro);
        let url = login_link();
        col = col.child(link_row(
            "account.open_login",
            "panel-open-login",
            move || open(&url),
        ));
    }
    if let Some(import) = &content.import
        && !import.busy
    {
        // The result line: a closed failure key, the count and time, or
        // 「已清除登录状态」.
        let line = import.line.clone();
        col = col.child(
            view().test_id("panel-account-status").child(
                text(move || line.text())
                    .text_size(px(11.0))
                    .text_color(move || theme().muted_foreground),
            ),
        );
    }
    if actions.quit_hint {
        col = col.child(
            text(move || t!("account.quit_hint"))
                .text_size(px(11.0))
                .text_color(move || theme().muted_foreground),
        );
    }
    if actions.manual_import {
        col = col.child(
            text(move || t!("account.manual_hint"))
                .text_size(px(11.0))
                .text_color(move || theme().muted_foreground),
        );
        let pick = Rc::clone(&on.on_import_file);
        col = col.child(action_row(
            "account.manual",
            "📄",
            "panel-import-file",
            move || pick(),
        ));
    }
    if actions.clear_account {
        let clear = Rc::clone(&on.on_clear_account);
        col = col.child(action_row(
            "account.clear",
            "🗑",
            "panel-clear-account",
            move || clear(),
        ));
    }
    Some(col.into_element())
}

/// The `account.browser` label and one chip per [`BrowserChoice`]. Browser
/// names are proper nouns and stay untranslated (spec §12.1).
fn browser_picker(selected: BrowserChoice, on: &PanelEvents) -> AnyElement {
    view()
        .flex_col()
        .gap(px(4.0))
        .child(
            text(move || t!("account.browser"))
                .text_size(px(11.0))
                .text_color(move || theme().muted_foreground),
        )
        .child(
            view().flex_row().flex_wrap().gap(px(4.0)).children(
                BrowserChoice::all()
                    .into_iter()
                    .map(|choice| browser_chip(choice, choice == selected, on)),
            ),
        )
        .into_element()
}

fn browser_chip(choice: BrowserChoice, selected: bool, on: &PanelEvents) -> AnyElement {
    let pick = Rc::clone(&on.on_browser_choice);
    let label = choice.as_label();
    view()
        .test_id(&format!("panel-browser-{}", choice.as_arg()))
        .px(px(6.0))
        .py(px(3.0))
        .rounded(move || theme().radius)
        .border(px(1.0))
        .border_color(move || {
            if selected {
                theme().primary
            } else {
                theme().input
            }
        })
        .bg(move || {
            if selected {
                theme().primary
            } else {
                theme().muted
            }
        })
        .window_drag(false)
        .on_press(move || pick(choice))
        .child(text(label).text_size(px(11.0)).text_color(move || {
            if selected {
                theme().primary_foreground
            } else {
                theme().foreground
            }
        }))
        .into_element()
}

/// A sentence that opens something outside the app (spec §8.3). The arrow is
/// what says "this leaves the app".
fn link_row(key: &'static str, id: &str, action: impl Fn() + 'static) -> AnyElement {
    view()
        .test_id(id)
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .window_drag(false)
        .on_press(action)
        .child(
            text("↗")
                .text_size(px(11.0))
                .text_color(move || theme().muted_foreground),
        )
        .child(
            text(move || t!(key))
                .text_size(px(11.0))
                .text_color(move || theme().primary),
        )
        .into_element()
}

/// An action row that is there but cannot be pressed (the import running).
fn locked_row(key: &'static str, glyph: &'static str) -> AnyElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .px(px(8.0))
        .py(px(8.0))
        .rounded(move || theme().radius)
        .bg(move || theme().muted)
        .window_drag(false)
        .disabled(true)
        .child(
            text(glyph)
                .text_size(px(11.0))
                .text_color(move || theme().muted_foreground),
        )
        .child(
            text(move || t!(key))
                .text_size(px(12.0))
                .text_color(move || theme().muted_foreground),
        )
        .into_element()
}

fn action_row(
    key: &'static str,
    glyph: &'static str,
    id: &str,
    action: impl Fn() + 'static,
) -> AnyElement {
    view()
        .test_id(id)
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .px(px(8.0))
        .py(px(8.0))
        .rounded(move || theme().radius)
        .bg(move || theme().muted)
        .window_drag(false)
        .on_press(action)
        .child(
            text(glyph)
                .text_size(px(11.0))
                .text_color(move || theme().foreground),
        )
        .child(
            text(move || t!(key))
                .text_size(px(12.0))
                .text_color(move || theme().foreground),
        )
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::promo::{self, PromoInput};
    use crate::sniff::oembed::fallback_header;

    const YT: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";

    fn header() -> PanelHeader {
        PanelHeader {
            title: "A video".to_string(),
            author: Some("A channel".to_string()),
            thumbnail: None,
            subtitle: "YouTube".to_string(),
            ready: true,
        }
    }

    /// A fixture row: every field a panel reads, because the real rows come
    /// from a dump and differ in all of them at once.
    #[allow(clippy::too_many_arguments)]
    fn row(
        id: &str,
        label: &str,
        height: Option<u32>,
        fps: Option<u32>,
        ext: &str,
        vcodec: &str,
        acodec: &str,
        size: Option<u64>,
        needs_audio_merge: bool,
        is_audio_only: bool,
    ) -> MediaFormat {
        MediaFormat {
            id: id.to_string(),
            label: label.to_string(),
            height,
            fps,
            ext: ext.to_string(),
            vcodec: vcodec.to_string(),
            acodec: acodec.to_string(),
            approx_size: size,
            needs_audio_merge,
            is_audio_only,
            width: height.map(|h| h * 16 / 9),
            tbr: Some(1_000),
            dynamic_range: None,
        }
    }

    fn youtube_info(formats: Vec<MediaFormat>, audio: Vec<MediaFormat>) -> MediaInfo {
        MediaInfo {
            site: "youtube".to_string(),
            page_url: YT.to_string(),
            title: "A video".to_string(),
            author: "A channel".to_string(),
            thumbnail: None,
            duration_secs: Some(125),
            formats,
            audio_formats: audio,
            fetched_at_ms: 0,
        }
    }

    fn six_rows() -> Vec<MediaFormat> {
        vec![
            row(
                "248",
                "1080p · VP9",
                Some(1080),
                Some(30),
                "webm",
                "vp09.00.40.08",
                "none",
                Some(86_000_000),
                true,
                false,
            ),
            row(
                "137",
                "1080p",
                Some(1080),
                Some(30),
                "mp4",
                "avc1.640028",
                "none",
                Some(120_000_000),
                true,
                false,
            ),
            row(
                "399",
                "720p · AV1",
                Some(720),
                Some(60),
                "mp4",
                "av01.0.12M.08",
                "none",
                Some(40_000_000),
                true,
                false,
            ),
            row(
                "18",
                "360p",
                Some(360),
                Some(30),
                "mp4",
                "avc1.42001E",
                "mp4a.40.2",
                Some(8_600_000),
                false,
                false,
            ),
            row(
                "243",
                "240p · VP9",
                Some(240),
                Some(25),
                "webm",
                "vp09.00.10.08",
                "none",
                None,
                true,
                false,
            ),
            row(
                "160",
                "144p",
                Some(144),
                Some(15),
                "mp4",
                "avc1.4d4015",
                "none",
                Some(2_000_000),
                true,
                false,
            ),
        ]
    }

    fn audio_rows() -> Vec<MediaFormat> {
        vec![row(
            "140",
            "128kbps",
            None,
            None,
            "m4a",
            "none",
            "mp4a.40.2",
            Some(3_400_000),
            false,
            true,
        )]
    }

    /// A state that has been through the machine, exactly as the app drives it:
    /// open on the page, then the library's answer.
    fn formats_state(formats: Vec<MediaFormat>, audio: Vec<MediaFormat>) -> PanelState {
        let info = youtube_info(formats, audio);
        let url = info.page_url.clone();
        let mut state = PanelState::detecting(header(), url.clone(), true);
        assert!(
            state.sniff_answered(&url, header(), Ok(info)),
            "the state machine refused its own page"
        );
        state
    }

    fn card(kind: CardKind, streams: usize, truncated: bool) -> PromoCard {
        PromoCard {
            kind,
            streams,
            truncated,
        }
    }

    // --- The six states -----------------------------------------------------

    #[test]
    fn detecting_state_shows_header_without_formats() {
        let state = PanelState::detecting(header(), YT, true);
        let content = panel_content(&state);
        assert_eq!(content.kind, PanelKind::Detecting);
        assert_eq!(kind_for(&state), PanelKind::Detecting);
        assert!(content.grid.is_empty() && content.single.is_none());
        assert!(!content.actions.download);
        // The first screen is already there: title, author, site.
        assert_eq!(content.header.title, "A video");
        assert_eq!(content.header.author.as_deref(), Some("A channel"));
        assert_eq!(content.header.subtitle, "YouTube");
        assert_eq!(content.message.unwrap().key, "panel.detecting");
        assert!(!content.failed);
    }

    #[test]
    fn formats_state_lists_the_grid() {
        let state = formats_state(six_rows(), audio_rows());
        let content = panel_content(&state);
        assert_eq!(content.kind, PanelKind::Formats);
        assert_eq!(content.grid.len(), 6);
        assert_eq!(content.single, None);
        assert_eq!(content.audio.len(), 1);
        assert!(content.actions.download);
        assert!(content.message.is_none());
    }

    #[test]
    fn card_other_shows_stream_count() {
        let state = PanelState::card(
            fallback_header(Site::Vimeo, String::new()),
            "https://video.example.org/page",
            card(CardKind::Other, 4, false),
        );
        let content = panel_content(&state);
        assert_eq!(content.kind, PanelKind::CardOther);
        let copy = content.card.unwrap().copy;
        let count = copy.count.expect("the B card quotes the count");
        assert_eq!(count.key, "promo.detected");
        assert_eq!(count.args, vec![("count", "4".to_string())]);
        // The main title carries no number (spec §8.1.2).
        assert_eq!(copy.title.key, "promo.title");
        assert!(copy.title.args.is_empty());
        assert_eq!(copy.line.key, "promo.line");
        assert_eq!(copy.sub.key, "promo.sub");
        assert_eq!(copy.sub.args[0].1, cfg::SITES_CLAIM);
    }

    #[test]
    fn truncated_card_says_many_instead_of_the_cap() {
        let state = PanelState::card(
            header(),
            "https://video.example.org/page",
            card(CardKind::Other, 500, true),
        );
        let content = panel_content(&state);
        assert_eq!(
            content.card.unwrap().copy.count.unwrap().key,
            "promo.detected_many"
        );
    }

    #[test]
    fn card_batch_used_for_whitelist_list_page() {
        let state = PanelState::card(
            fallback_header(Site::Youtube, "Channel".to_string()),
            "https://www.youtube.com/@channel/videos",
            card(CardKind::Batch, 12, false),
        );
        let content = panel_content(&state);
        assert_eq!(content.kind, PanelKind::CardBatch);
        let card = content.card.clone().unwrap();
        let copy = card.copy;
        assert_eq!(copy.line.key, "promo.batch.line");
        assert_eq!(copy.sub.key, "promo.batch.sub");
        // A-type has no count subline: 12 folded addresses is not 12 videos.
        assert!(copy.count.is_none());
        // A and B share the CTA.
        assert_eq!(copy.cta.key, "promo.cta");
        assert_eq!(card.cta_url, pro_link("promo"));
    }

    #[test]
    fn empty_state_has_no_download_and_says_so() {
        let state = PanelState::empty(header(), "https://example.org/", None);
        let content = panel_content(&state);
        assert_eq!(content.kind, PanelKind::Empty);
        assert!(!content.actions.download);
        assert_eq!(content.message.unwrap().key, "panel.empty");
        assert!(!content.failed);
    }

    #[test]
    fn library_broken_state_offers_repair_action() {
        let state = PanelState::library_broken(header(), "https://www.instagram.com/p/x/");
        let content = panel_content(&state);
        assert_eq!(content.kind, PanelKind::LibraryBroken);
        assert!(content.actions.update_library, "the in-place 更新 button");
        assert_eq!(content.message.unwrap().key, "error.lib_outdated");
        assert!(content.failed);
    }

    #[test]
    fn a_dump_that_listed_nothing_lands_in_the_empty_state() {
        let mut state = PanelState::detecting(header(), YT, true);
        assert!(
            state.sniff_answered(YT, header(), Err(SniffError::NoFormats)),
            "an open panel always takes its own page's answer"
        );
        assert_eq!(state.kind(), PanelKind::Empty);
        assert_eq!(panel_content(&state).message.unwrap().key, "panel.empty");
        assert!(state.error.is_none(), "nothing found is not a failure");
    }

    #[test]
    fn login_walls_offer_the_account_import() {
        for (kind, expects_import) in [
            (ErrorKind::NeedsLogin, true),
            (ErrorKind::SiteLoginRequired, true),
            (ErrorKind::Network, false),
            (ErrorKind::Unknown, false),
        ] {
            let state = PanelState::empty(header(), "https://x.com/a/status/1", Some(kind));
            let content = panel_content(&state);
            assert_eq!(content.kind, PanelKind::Empty, "{kind:?}");
            assert_eq!(content.actions.sign_in, expects_import, "{kind:?}");
            // The sentence is the one Task 9 mapped, never a tool name.
            assert_eq!(content.message.unwrap().key, kind.t_key());
            assert!(content.failed);
        }
    }

    #[test]
    fn a_failure_that_is_not_the_library_stays_a_plain_empty_panel() {
        let mut state = PanelState::detecting(header(), "https://vimeo.com/1", true);
        assert!(state.sniff_answered(
            "https://vimeo.com/1",
            header(),
            Err(SniffError::Kind(ErrorKind::Network)),
        ));
        assert_eq!(state.kind(), PanelKind::Empty);
        assert_eq!(state.error, Some(ErrorKind::Network));
    }

    #[test]
    fn a_card_and_a_grid_never_share_the_panel() {
        // The library's answer is the more specific knowledge of one page.
        let mut state = PanelState::card(page_header(), YT, card(CardKind::Batch, 4, false));
        assert!(state.sniff_answered(
            YT,
            page_header(),
            Ok(youtube_info(six_rows(), audio_rows()))
        ));
        let content = panel_content(&state);
        assert_eq!(content.kind, PanelKind::Formats);
        assert!(content.card.is_none());

        let mut state = formats_state(six_rows(), audio_rows());
        assert!(state.probe_answered(YT, page_header(), Some(card(CardKind::Other, 9, false))));
        let content = panel_content(&state);
        assert_eq!(content.kind, PanelKind::CardOther);
        assert!(content.grid.is_empty() && content.single.is_none());
        assert!(!content.actions.update_library);
    }

    fn page_header() -> PanelHeader {
        header()
    }

    // --- The grid -----------------------------------------------------------

    #[test]
    fn single_format_becomes_one_big_button() {
        let state = formats_state(
            vec![row(
                "18",
                "720p",
                Some(720),
                Some(30),
                "mp4",
                "avc1.42001E",
                "mp4a.40.2",
                Some(8_000_000),
                false,
                false,
            )],
            vec![],
        );
        let content = panel_content(&state);
        assert_eq!(content.kind, PanelKind::Formats);
        assert!(content.grid.is_empty(), "one row is not a grid");
        let single = content.single.expect("the big button");
        assert_eq!(single.text(), "720p · mp4 · ≈8 MB");
    }

    #[test]
    fn six_formats_produce_six_buttons_with_ext_tag() {
        let info = youtube_info(six_rows(), audio_rows());
        let buttons = format_buttons(&info);
        assert_eq!(buttons.len(), 6);
        assert_eq!(buttons[0].headline(), "1080p · VP9");
        assert_eq!(buttons[0].detail(), "webm ≈86 MB +♪");
        assert_eq!(buttons[1].detail(), "mp4 ≈120 MB +♪");
        for button in &buttons {
            let detail = button.detail();
            assert!(
                detail.contains("mp4") || detail.contains("webm"),
                "{detail}"
            );
        }
        // A row above 30fps says so (spec §7.2).
        assert_eq!(buttons[2].headline(), "720p · AV1 60");
        assert!(
            !buttons[0].headline().ends_with("30"),
            "30fps is not a badge"
        );
        // A row whose label already names its rate is not doubled.
        let labelled = row(
            "603",
            "144p · VP9 · 25fps",
            Some(144),
            Some(25),
            "webm",
            "vp09.00.10.08",
            "none",
            None,
            true,
            false,
        );
        assert_eq!(button_of(&labelled).headline(), "144p · VP9 · 25fps");
    }

    #[test]
    fn needs_audio_merge_marks_plus_note() {
        let info = youtube_info(six_rows(), audio_rows());
        let buttons = format_buttons(&info);
        assert!(buttons[0].needs_audio_merge);
        assert!(buttons[0].detail().contains(MERGE_MARK));
        assert!(
            !buttons[3].needs_audio_merge,
            "the 360p progressive row carries its own audio"
        );
        assert!(!buttons[3].detail().contains(MERGE_MARK));
        // And the panel explains the mark once that row is picked. (The
        // 1080p rows are locked to the pro version, so the free merge rows
        // are the ones a selection can reach.)
        let mut state = formats_state(six_rows(), audio_rows());
        assert!(state.select_on("243", Os::Mac));
        assert!(selected_needs_merge(&panel_content(&state)));
        assert!(state.select_on("18", Os::Mac));
        assert!(!selected_needs_merge(&panel_content(&state)));
    }

    #[test]
    fn rows_above_the_free_ceiling_are_locked_and_below_are_not() {
        let info = youtube_info(six_rows(), audio_rows());
        let buttons = format_buttons(&info);
        assert!(buttons[0].locked, "1080p belongs to the pro version");
        assert!(buttons[1].locked, "1080p mp4 too");
        assert!(!buttons[2].locked, "720p is at the ceiling, not above it");
        for button in &buttons[3..] {
            assert!(!button.locked, "{} must stay free", button.title);
        }
        // An audio row has no resolution to gate.
        assert!(!audio_buttons(&info)[0].locked);
        // A row the dump never measured is not guessed at.
        let unnamed = row(
            "x",
            "best",
            None,
            None,
            "mp4",
            "avc1.640028",
            "mp4a.40.2",
            None,
            false,
            false,
        );
        assert!(!button_of(&unnamed).locked);
    }

    #[test]
    fn a_locked_row_cannot_take_the_selection() {
        let mut state = formats_state(six_rows(), audio_rows());
        assert!(
            !state.select_on("137", Os::Mac),
            "a locked row never becomes the picked one"
        );
        assert_eq!(state.selected, None);
        assert!(state.select_on("18", Os::Mac), "a free row still selects");
        let content = panel_content(&state);
        assert_eq!(content.selected.as_deref(), Some("18"));
    }

    #[test]
    fn the_hub_press_opens_the_panel_says_empty_and_keeps_an_answer() {
        // 「媒体资源」 with no card to show: the panel opens and says the page
        // holds nothing, Auto or not.
        let url = "https://blog.example.org/post";
        let mut state = PanelState::closed(header());
        state.auto = false;
        state.hub_nothing(url, header());
        assert!(state.open, "the press always opens");
        assert_eq!(state.kind(), PanelKind::Empty);
        assert_eq!(panel_content(&state).message.unwrap().key, "panel.empty");

        // The page's finished answer survives a close and the next press; the
        // waiting frame does not outlive an empty judgement.
        let info = youtube_info(six_rows(), vec![]);
        assert!(state.sniff_answered(url, header(), Ok(info)));
        assert_eq!(state.kind(), PanelKind::Formats);
        state.dismiss();
        state.hub_nothing(url, header());
        assert_eq!(state.kind(), PanelKind::Formats);
    }

    #[test]
    fn unknown_size_is_never_painted_as_zero() {
        let info = youtube_info(six_rows(), audio_rows());
        let buttons = format_buttons(&info);
        let unknown = &buttons[4];
        assert_eq!(unknown.size, None);
        assert_eq!(unknown.detail(), "webm +♪", "no estimate, no ≈ line");
        assert!(!unknown.detail().contains('≈'));
        assert_eq!(buttons[0].size.as_deref(), Some("≈86 MB"));
        assert_eq!(buttons[3].size.as_deref(), Some("≈8.6 MB"));
        assert_eq!(approx_size(8_000_000), "≈8 MB");
        assert_eq!(approx_size(1_200_000_000), "≈1.2 GB");
        assert_eq!(approx_size(900), "≈900 B");
    }

    #[test]
    fn audio_row_only_shown_when_independent_tracks_exist() {
        let with_audio = panel_content(&formats_state(six_rows(), audio_rows()));
        assert_eq!(with_audio.audio.len(), 1);
        let without = panel_content(&formats_state(six_rows(), vec![]));
        assert!(without.audio.is_empty(), "no 仅音频 section to draw");
        let audio_only = formats_state(vec![], audio_rows());
        assert_eq!(
            audio_only.kind,
            PanelKind::Formats,
            "a song page is still a page"
        );
    }

    #[test]
    fn grid_lays_three_buttons_to_a_row() {
        assert_eq!(GRID_COLUMNS, 3);
        let cell = grid_cell_width();
        assert_eq!(cell % 4.0, 0.0, "the grid snaps to the 4pt scale");
        assert!(
            cell * GRID_COLUMNS as f32
                + GRID_GAP * (GRID_COLUMNS as f32 - 1.0)
                + 2.0 * BODY_PADDING
                <= PANEL_WIDTH,
            "three {cell}-wide cells must fit {PANEL_WIDTH}"
        );
    }

    #[test]
    fn panel_width_is_the_column_width() {
        assert_eq!(PANEL_WIDTH, PANEL_COLUMN_WIDTH);
        assert_eq!(ANCHOR_OFFSET, 8.0);
        assert_eq!(MAX_HEIGHT_RATIO, 0.62);
        assert_eq!(THUMBNAIL_SIZE, (64.0, 48.0));
    }

    // --- The two entries ----------------------------------------------------

    #[test]
    fn auto_off_does_not_autoopen_but_manual_works() {
        let url = "https://video.example.org/page";
        // Auto off: a probe answer never opens a card (spec §5.2, §8.1.6).
        let mut state =
            PanelState::detecting(fallback_header(Site::Vimeo, String::new()), url, false);
        assert!(
            !state.probe_answered(url, header(), Some(card(CardKind::Other, 4, false))),
            "an automatic card while Auto is off"
        );
        assert!(state.card.is_none(), "the card did not take the panel over");
        assert_eq!(state.kind(), PanelKind::Detecting);
        // Auto off does not stop the sniff from filling a panel the user opened.
        assert!(state.pressed(url, header(), &MediaPress::Panel(1)));
        assert_eq!(state.kind(), PanelKind::Detecting);
        // A press opens whatever Auto says — decide_manual's one-stream card.
        let mut closed = PanelState::closed(header());
        closed.auto = false;
        assert!(closed.pressed(
            url,
            header(),
            &MediaPress::Card(1, card(CardKind::Other, 1, false))
        ));
        assert_eq!(closed.kind(), PanelKind::CardOther);
        assert!(!closed.auto, "the switch is the panel's, not the entry's");
        // A press with nothing to show opens nothing.
        let mut nothing = PanelState::closed(header());
        assert!(!nothing.pressed(url, header(), &MediaPress::None));
        assert!(!nothing.open);
    }

    #[test]
    fn auto_on_opens_a_card_a_probe_answer_gives() {
        let url = "https://video.example.org/page";
        let mut state = PanelState::closed(header());
        assert!(state.probe_answered(url, header(), Some(card(CardKind::Other, 3, false))));
        assert_eq!(state.kind(), PanelKind::CardOther);
        assert!(state.open);
        let mut none = PanelState::closed(header());
        assert!(
            !none.probe_answered(url, header(), None),
            "no card, no panel"
        );
    }

    #[test]
    fn a_press_on_a_new_page_clears_the_previous_page() {
        let mut state = formats_state(six_rows(), audio_rows());
        state.select_on("399", Os::Mac);
        assert!(state.pressed("https://example.org/other", header(), &MediaPress::Panel(2)));
        assert_eq!(state.kind(), PanelKind::Detecting);
        assert!(state.info.is_none() && state.selected.is_none() && state.hint.is_none());
        // Pressing again on the same page keeps the answer it already had.
        assert!(state.pressed(YT, header(), &MediaPress::Panel(1)));
        assert_eq!(
            state.kind(),
            PanelKind::Detecting,
            "the other page's info is gone"
        );
    }

    #[test]
    fn a_late_answer_for_another_page_is_dropped() {
        let mut state = PanelState::detecting(header(), "https://example.org/a", true);
        let info = youtube_info(six_rows(), vec![]);
        let other = info.page_url.clone();
        assert!(
            !state.sniff_answered(&other, header(), Ok(info)),
            "a result from a page the panel is not showing"
        );
        assert_eq!(state.kind(), PanelKind::Detecting);
    }

    #[test]
    fn a_page_the_user_dismissed_is_not_reopened_by_a_replay() {
        let page = "https://example.org/a";
        let mut state = PanelState::detecting(header(), page, true);
        let mut info = youtube_info(six_rows(), vec![]);
        info.page_url = page.to_string();
        assert!(state.sniff_answered(page, header(), Ok(info.clone())));
        state.dismiss();
        // The same page's answer arriving again — out of the cache, on a tab switch
        // or a mute toggle — must not undo the ✕: Auto opens a page, it does not
        // reopen one (spec §5.2).
        assert!(
            !state.sniff_answered(page, header(), Ok(info.clone())),
            "a dismissed page reopened itself"
        );
        // A page Auto has never opened still opens.
        let other = "https://example.org/b";
        info.page_url = other.to_string();
        assert!(state.sniff_answered(other, header(), Ok(info)));
        assert_eq!(state.page_url, other);
    }

    #[test]
    fn a_closed_panel_with_auto_off_throws_its_sniff_away() {
        let mut state = PanelState::closed(header());
        state.auto = false;
        let info = youtube_info(six_rows(), vec![]);
        assert!(
            !state.sniff_answered(&info.page_url.clone(), header(), Ok(info)),
            "nothing is waiting for it"
        );
        assert!(!state.open);
    }

    // --- The hint -----------------------------------------------------------

    #[test]
    fn the_hint_is_computed_once_per_selection() {
        let mut state = formats_state(six_rows(), audio_rows());
        assert!(
            state.hint.is_none(),
            "nothing picked, nothing to warn about"
        );
        assert!(state.select_on("243", Os::Mac));
        let hint = state.hint.clone().expect("webm is a wall on macOS");
        assert_eq!(hint.key, "player.unsupported.mac");
        assert_eq!(hint.format, "webm", "the container is met before the codec");
        assert!(hint.links_pro);
        let content = panel_content(&state);
        let hint = content.hint.expect("the notice");
        assert_eq!(hint.line.key, "player.unsupported.mac");
        assert_eq!(hint.line.args, vec![("format", "webm".to_string())]);
        assert_eq!(hint.pro_url, Some(pro_link("format-hint")));

        // H.264 in mp4 needs no notice; an audio row is delivered as mp3.
        assert!(state.select_on("18", Os::Mac));
        assert!(state.hint.is_none());
        assert!(state.select_on("140", Os::Mac));
        assert!(state.hint.is_none());

        // Linux names another player and links to nothing (spec §13.4).
        assert!(state.select_on("243", Os::Linux));
        let content = panel_content(&state);
        let hint = content.hint.expect("the Linux notice");
        assert_eq!(hint.line.key, "player.unsupported.linux");
        assert!(hint.pro_url.is_none(), "no pro build to buy on Linux");

        // An id the page does not offer is refused, not selected.
        assert!(!state.select_on("nope", Os::Mac));
        assert_eq!(state.selected.as_deref(), Some("243"));
    }

    #[test]
    fn hint_format_words_are_user_words() {
        // `format` is the one word the owner's sentence swallows: never blank,
        // never padded, never the library's own spelling.
        let rows = [
            row(
                "a",
                "1080p",
                Some(1080),
                Some(30),
                "webm",
                "vp09.00.40.08",
                "none",
                None,
                true,
                false,
            ),
            row(
                "b",
                "1080p",
                Some(1080),
                Some(30),
                "mkv",
                "av01.0.12M.08",
                "none",
                None,
                true,
                false,
            ),
            row(
                "c",
                "720p",
                Some(720),
                Some(30),
                "mp4",
                "hev1.1.6.L93.B0",
                "mp4a.40.2",
                None,
                false,
                false,
            ),
            row(
                "d",
                "720p",
                Some(720),
                Some(30),
                "mp4",
                "hvc1.1.6.L93.B0",
                "mp4a.40.2",
                None,
                false,
                false,
            ),
            row(
                "e",
                "720p",
                Some(720),
                Some(30),
                "mp4",
                "mp4v.20",
                "mp4a.40.2",
                None,
                false,
                false,
            ),
            row(
                "f",
                "720p",
                Some(720),
                Some(30),
                "mp4",
                " H.264 ",
                "mp4a.40.2",
                None,
                false,
                false,
            ),
            row(
                "g",
                "720p",
                Some(720),
                Some(30),
                "webm",
                "dvh1.05.06",
                "none",
                None,
                true,
                false,
            ),
        ];
        let mut seen = 0;
        for os in [Os::Mac, Os::Windows, Os::Linux] {
            for format in rows.iter() {
                let Some(hint) = playback_hint(format, os) else {
                    continue;
                };
                seen += 1;
                let word = &hint.format;
                // The shape a sentence can swallow: `format` is a closed set
                // for the known walls plus a trimmed fallback for a codec the
                // family table does not know (` H.264 ` → `h.264`), so the
                // assertions are about shape, not membership.
                assert!(!word.is_empty(), "{} on {os:?}", format.id);
                assert_eq!(word, word.trim(), "padded word: {word:?}");
                assert!(word.chars().count() >= 2, "single-letter word: {word:?}");
                assert_eq!(
                    word,
                    word.to_lowercase().as_str(),
                    "an upstream spelling: {word:?}"
                );
                assert!(
                    !word.chars().any(|c| c.is_control()),
                    "control character in {word:?}"
                );
                assert!(
                    !word.contains("hdr10") && !word.contains("hlg") && !word.contains("dovi"),
                    "raw upstream tag in {word:?}"
                );
                assert_eq!(
                    hint.links_pro,
                    os != Os::Linux,
                    "only platforms with a pro build get a link"
                );
            }
        }
        assert!(seen >= 12, "the fixture produced no hints to check");
    }

    #[test]
    fn a_dolby_vision_word_reaches_the_notice_unchanged() {
        // `format` is one noun phrase the sentence swallows: never uppercased
        // (`DOLBY VISION`), never switched on for layout.
        let mut dovi = row(
            "dovi",
            "720p",
            Some(720),
            Some(30),
            "mp4",
            "hvc1.1.6.L93.B0",
            "mp4a.40.2",
            None,
            false,
            false,
        );
        dovi.dynamic_range = Some("dovi with hdr".to_string());
        let hint = playback_hint(&dovi, Os::Mac).expect("Dolby Vision is a wall");
        assert_eq!(hint.format, "dolby vision", "two words, lowercase");
        let info = youtube_info(vec![dovi], vec![]);
        let url = info.page_url.clone();
        let mut state = PanelState::detecting(header(), url.clone(), true);
        assert!(state.sniff_answered(&url, header(), Ok(info)));
        assert!(state.select_on("dovi", Os::Mac));
        let content = panel_content(&state);
        assert_eq!(
            content.hint.unwrap().line.args,
            vec![("format", "dolby vision".to_string())]
        );
        // The button, by contrast, shows the sniffer's codec badge only.
        assert_eq!(
            button_of(&state.info.as_ref().unwrap().formats[0]).headline(),
            "720p"
        );
    }

    #[test]
    fn hdr_has_no_badge_to_match_against() {
        // Task 6 badges codecs and rates only, so a hint word for dynamic
        // range has nothing to match — the panel never compares the two.
        let mut hdr = row(
            "h",
            "1080p",
            Some(1080),
            Some(30),
            "mp4",
            "hvc1.1.6.L93.B0",
            "mp4a.40.2",
            None,
            false,
            false,
        );
        hdr.dynamic_range = Some("HDR10+".to_string());
        let hint = playback_hint(&hdr, Os::Mac).expect("HDR is a wall of its own");
        assert_eq!(hint.format, "hdr");
        assert_eq!(button_of(&hdr).headline(), "1080p", "there is no HDR badge");
        assert!(!button_of(&hdr).headline().to_lowercase().contains("hdr"));
    }

    // --- The first screen ---------------------------------------------------

    #[test]
    fn advancing_clock_past_deadline_ends_the_waiting_frame() {
        // The waiting frame is `FirstScreen`'s and the endpoint's own deadline
        // ends it; `unavailable()` is the write `fetch` makes when the timer
        // wins, so this is the same terminal state the clock produces.
        let mut screen = oembed::FirstScreen::new(Site::Youtube, "A page".to_string());
        assert!(!screen.is_settled(), "an endpoint request is on the wire");
        assert!(!screen.header().ready, "the frame paints 解析中");
        let settled = screen
            .unavailable()
            .expect("the deadline is a terminal write")
            .clone();
        assert!(screen.is_settled());
        assert!(settled.ready, "no answer may leave the panel waiting");
        assert!(
            screen.unavailable().is_none(),
            "settle-once: a late answer is dropped"
        );

        let mut state = PanelState::detecting(
            oembed::pending_header(Site::Youtube, "A page".to_string()),
            YT,
            true,
        );
        assert_eq!(state.kind(), PanelKind::Detecting);
        state.set_header(settled.clone());
        // The header settled; the library is still running, so the kind holds
        // with a settled title rather than reopening the frame.
        assert_eq!(state.kind(), PanelKind::Detecting);
        assert!(state.header.ready);
        assert_eq!(panel_content(&state).header.title, "A page");
        // A second write cannot put the panel back into a wait it left.
        state.set_header(oembed::pending_header(Site::Youtube, "A page".to_string()));
        assert!(
            !state.header.ready,
            "the app may re-paint a pending frame on a new page"
        );
        state.set_header(settled.clone());
        assert!(state.header.ready);
    }

    #[test]
    fn held_spawned_is_required_and_drop_is_documented() {
        // Type-level: the handle lives in the owner, and only there. A local
        // `let handle = fetch(...)` would cancel the request at the end of the
        // render (`oembed.rs`: "dropping the task ends the request, and the
        // header stays pending"; `Spawned` has no detach).
        fn owner_holds_it(owner: &PanelOwner) -> &Option<Spawned<()>> {
            &owner.first_screen
        }
        let _holds: fn(&PanelOwner) -> &Option<Spawned<()>> = owner_holds_it;
        // `fetch` is `#[must_use]`: a dropped handle is a compile warning, and
        // the owner is where the value goes.
        fn requested(owner: &mut PanelOwner, site: Site, url: &str) {
            owner.begin_first_screen(site, url, String::new());
            assert!(
                owner.holds_first_screen(),
                "the handle was stored, not dropped"
            );
        }
        let _requested: fn(&mut PanelOwner, Site, &str) = requested;
        // Closing the panel cancels it, and so does dropping the owner.
        fn closing(owner: &mut PanelOwner) {
            owner.close();
            assert!(
                !owner.holds_first_screen(),
                "close leaves no request behind"
            );
        }
        let _closing: fn(&mut PanelOwner) = closing;
    }

    #[test]
    fn author_none_hides_the_row_and_empty_media_author_maps_to_none() {
        let pending = fallback_header(Site::Tiktok, String::new());
        assert_eq!(pending.author, None, "TikTok's endpoint names nobody");
        let state = PanelState::detecting(pending, "https://www.tiktok.com/@a/video/1", true);
        let content = panel_content(&state);
        assert_eq!(content.header.author, None, "the row is hidden, not blank");
        assert_eq!(content.header.subtitle, "TikTok");
        assert!(
            content.header.thumbnail.is_none(),
            "a placeholder box stands in"
        );

        // `-J` answered with blank fields: the same as having none.
        let mut info = youtube_info(six_rows(), vec![]);
        info.author = String::new();
        info.title = "   ".to_string();
        let url = info.page_url.clone();
        let mut state = PanelState::detecting(header(), url.clone(), true);
        assert!(state.sniff_answered(&url, header(), Ok(info)));
        let content = panel_content(&state);
        assert_eq!(content.header.author, None);
        // A blank dump title falls back to the endpoint's, not to "".
        assert_eq!(content.header.title, "A video");
        assert_eq!(content.header.duration.as_deref(), Some("02:05"));
    }

    #[test]
    fn only_an_https_thumbnail_reaches_the_image_loader() {
        assert_eq!(
            remote_image("https://i.ytimg.com/vi/x/hqdefault.jpg".into()),
            Some("https://i.ytimg.com/vi/x/hqdefault.jpg".into()),
            "the normal case still loads"
        );
        for hostile in [
            "file:///etc/passwd",
            "http://tracker.example/x.gif",
            "javascript:alert(1)",
            "https://",
            "",
            "   ",
        ] {
            assert_eq!(remote_image(hostile.into()), None, "{hostile:?}");
        }
    }

    #[test]
    fn site_label_is_never_used_as_a_translation_key() {
        let states = [
            formats_state(six_rows(), audio_rows()),
            PanelState::card(
                header(),
                "https://video.example.org/page",
                card(CardKind::Other, 4, false),
            ),
            PanelState::card(
                fallback_header(Site::Youtube, "Channel".to_string()),
                "https://www.youtube.com/@a/videos",
                card(CardKind::Batch, 9, false),
            ),
            PanelState::detecting(header(), YT, true),
            PanelState::library_broken(header(), "https://www.instagram.com/p/x/"),
            PanelState::empty(header(), "https://example.org/", None),
        ];
        let fixed = [
            "panel.auto",
            "panel.title",
            "panel.download",
            "panel.audio",
            "panel.merge",
            "panel.detecting",
            "panel.empty",
            "panel.rescan",
            "panel.update_library",
            "panel.import_account",
            "panel.get_pro",
            "promo.title",
            "promo.detected",
            "promo.detected_many",
            "promo.line",
            "promo.sub",
            "promo.cta",
            "player.unsupported.mac",
        ];
        let labels: Vec<&str> = Site::ALL.iter().copied().map(oembed::site_label).collect();
        for state in &states {
            let content = panel_content(state);
            let mut keys: Vec<&str> = content
                .message
                .iter()
                .map(|line| line.key)
                .chain(content.card.iter().flat_map(|card| card.copy.keys()))
                .chain(content.hint.iter().map(|hint| hint.line.key))
                .collect();
            keys.retain(|key| {
                error_keys().contains(key) || fixed.contains(key) || {
                    key.starts_with("panel.")
                        || key.starts_with("promo.")
                        || key.starts_with("player.")
                }
            });
            assert_eq!(
                keys.len(),
                content.message.iter().count()
                    + content
                        .card
                        .iter()
                        .map(|card| card.copy.keys().len())
                        .sum::<usize>()
                    + content.hint.iter().count(),
                "a key the panel invents appeared: {keys:?}"
            );
            for key in &keys {
                assert!(!labels.contains(key), "a site name reached a t! key: {key}");
            }
            // The subtitle is the site's display name, drawn as text.
            assert!(!keys.contains(&content.header.subtitle.as_str()));
        }
    }

    fn error_keys() -> Vec<&'static str> {
        [
            ErrorKind::Network,
            ErrorKind::NeedsLogin,
            ErrorKind::SiteLoginRequired,
            ErrorKind::LibOutdated,
            ErrorKind::Unknown,
        ]
        .iter()
        .map(|kind| kind.t_key())
        .collect()
    }

    #[test]
    fn no_copy_key_or_its_wording_names_a_bundled_tool() {
        // spec §7.2: the panel says 媒体解析库, never a binary's name.
        let banned = ["yt-dlp", "ffmpeg", "quickjs", "qjs", "deno"];
        for file in [
            include_str!("../../locales/en.yml"),
            include_str!("../../locales/zh-CN.yml"),
        ] {
            for name in banned {
                assert!(!file.contains(name), "{name} in a locale file");
            }
        }
        for kind in [
            ErrorKind::Network,
            ErrorKind::NeedsLogin,
            ErrorKind::SiteLoginRequired,
            ErrorKind::LibOutdated,
            ErrorKind::Unknown,
        ] {
            let text = kind.to_string();
            assert!(!banned.iter().any(|name| text.contains(name)), "{text}");
            assert!(!banned.iter().any(|name| kind.t_key().contains(name)));
        }
        for state in [
            formats_state(six_rows(), audio_rows()),
            PanelState::card(
                header(),
                "https://video.example.org/page",
                card(CardKind::Other, 4, true),
            ),
            PanelState::library_broken(header(), YT),
        ] {
            let content = panel_content(&state);
            for key in content
                .message
                .iter()
                .map(|line| line.key)
                .chain(content.card.iter().flat_map(|card| card.copy.keys()))
            {
                assert!(!banned.iter().any(|name| key.contains(name)), "{key}");
            }
        }
    }

    #[test]
    fn pro_links_slash_and_utm() {
        for medium in ["promo", "format-hint", "resolution-lock", "site-lock"] {
            let url = pro_link(medium);
            assert!(
                url.starts_with(&format!("{}/?utm_medium={}", cfg::PRO_SITE_URL, medium)),
                "{url} must add the slash the constant leaves out"
            );
            assert!(url.contains("utm_source=oss-lite"), "{url}");
            assert!(url.contains("utm_campaign=inapp-card"), "{url}");
            assert!(url.contains("utm_version="), "{url}");
            assert!(!url.ends_with('/'), "{url}");
        }
        let content = panel_content(&PanelState::card(
            header(),
            "https://video.example.org/page",
            card(CardKind::Other, 4, false),
        ));
        let card = content.card.unwrap();
        assert_eq!(card.cta_url, pro_link("promo"));
    }

    #[test]
    fn manual_mode_offers_a_rescan_and_auto_mode_does_not() {
        let auto = formats_state(six_rows(), audio_rows());
        assert!(!panel_content(&auto).actions.rescan);
        let mut manual = auto.clone();
        manual.auto = false;
        assert!(
            panel_content(&manual).actions.rescan,
            "spec §5.2's 重新扫描"
        );
        let mut card = PanelState::card(
            header(),
            "https://video.example.org/page",
            card(CardKind::Other, 3, false),
        );
        card.auto = false;
        let content = panel_content(&card);
        assert!(!content.actions.rescan, "a card has no scan to redo");
        // An opened-and-dismissed panel keeps its result for the next press.
        manual.dismiss();
        assert!(!manual.open && manual.info.is_some());
    }

    #[test]
    fn selecting_a_row_that_is_not_there_keeps_the_panel_intact() {
        let mut state = formats_state(six_rows(), audio_rows());
        assert!(!state.select_on("999", Os::Mac));
        assert_eq!(state.selected, None);
        // A selection survives the state's own cloning for a render.
        assert!(state.select_on("243", Os::Mac));
        let copy = state.clone();
        assert_eq!(panel_content(&copy).selected.as_deref(), Some("243"));
        assert_eq!(
            panel_content(&copy).hint.unwrap().line.key,
            "player.unsupported.mac"
        );
        // A grid the page no longer offers drops the stale selection.
        let mut empty = copy;
        empty.info = Some(youtube_info(vec![], vec![]));
        empty.kind = PanelKind::Empty;
        assert_eq!(panel_content(&empty).selected, None);
    }

    // --- `settings.auto_sniff` (spec §5.2's manual mode) ---------------------

    fn manual_settings() -> Settings {
        Settings {
            auto_sniff: false,
            ..Settings::default()
        }
    }

    fn probe_input<'a>(url: &'a str, streams: usize, settings: &'a Settings) -> PromoInput<'a> {
        PromoInput {
            url,
            streams,
            truncated: false,
            reported: true,
            today: "2026-12-13",
            seen: &settings.promo_seen,
            nudged: &settings.nudged,
            day: &settings.promo_day,
        }
    }

    #[test]
    fn auto_sniff_off_never_opens_the_panel() {
        let settings = manual_settings();
        let url = "https://video.example.org/page";
        let info = youtube_info(six_rows(), vec![]);
        let mut state = PanelState::closed(header());
        state.follow_settings(&settings);
        assert!(!state.auto, "the switch mirrors the setting");
        assert!(
            !state.probe_answered(url, header(), Some(card(CardKind::Other, 9, false))),
            "an auto card with auto-sniff off"
        );
        assert!(
            !state.sniff_answered(&info.page_url.clone(), header(), Ok(info)),
            "an auto grid with auto-sniff off"
        );
        assert!(!state.open, "nothing opens by itself");
    }

    #[test]
    fn auto_sniff_off_still_opens_on_a_press_at_one_stream() {
        let settings = manual_settings();
        let deny = promo::DenyList::parse("");
        let url = "https://blog.example.org/post";
        let input = probe_input(url, 1, &settings);
        // The same page: the auto gate refuses it, the press takes it.
        assert!(
            promo::decide(&input, &deny).is_none(),
            "9 would be needed to auto-open"
        );
        let earned = promo::decide_manual(&input, &deny).expect("one address is enough on a press");
        let mut state = PanelState::closed(header());
        state.follow_settings(&settings);
        assert!(state.pressed(url, header(), &MediaPress::Card(3, earned)));
        assert_eq!(state.kind(), PanelKind::CardOther);

        // Manual mode keeps the page's last result and offers 重新扫描 (§5.2).
        let mut grid = PanelState::closed(header());
        grid.follow_settings(&settings);
        assert!(grid.pressed(YT, header(), &MediaPress::Panel(1)));
        let info = youtube_info(six_rows(), audio_rows());
        assert!(
            grid.sniff_answered(YT, header(), Ok(info)),
            "a panel the user opened still fills"
        );
        let content = panel_content(&grid);
        assert_eq!(content.kind, PanelKind::Formats);
        assert!(content.actions.rescan, "spec §5.2's 重新扫描");
    }

    #[test]
    fn badge_still_lights_when_auto_sniff_is_off() {
        // The decision, stated: the dot sends the user to the manual path the
        // setting selects, so it is not silenced by it. `promo::nudge` has no
        // `auto_sniff` input at all — this test is what keeps it that way.
        let settings = manual_settings();
        let deny = promo::DenyList::parse("");
        let input = probe_input("https://blog.example.org/post", 2, &settings);
        assert!(
            promo::nudge(&input, &deny),
            "the badge is the manual entry's affordance"
        );
        // And the panel still refuses to open by itself.
        let mut state = PanelState::closed(header());
        state.follow_settings(&settings);
        assert!(!state.probe_answered(
            "https://blog.example.org/post",
            header(),
            Some(card(CardKind::Other, 2, false))
        ));
    }

    #[test]
    fn the_body_is_sized_to_its_content_within_the_cap() {
        let grid = panel_content(&formats_state(six_rows(), audio_rows()));
        let card = panel_content(&PanelState::card(
            header(),
            "https://video.example.org/page",
            card(CardKind::Other, 4, false),
        ));
        let waiting = panel_content(&PanelState::detecting(header(), YT, true));
        assert!(estimate_body(&grid) > estimate_body(&card));
        assert!(estimate_body(&card) > estimate_body(&waiting));
        // Clamped: no panel is ever taller than its cap, none shorter than a
        // readable strip (a native scroll view measures zero when unbounded).
        assert_eq!(body_height(&grid, 10_000.0), estimate_body(&grid));
        assert_eq!(
            body_height(&grid, 300.0),
            300.0,
            "the cap wins over the estimate"
        );
        assert!(body_height(&waiting, 463.0) >= MIN_BODY_HEIGHT);
        assert!(body_height(&waiting, -100.0) >= MIN_BODY_HEIGHT);
        assert_eq!(HEAD_HEIGHT, 33.0);
    }

    // --- The container geometry ---------------------------------------------

    #[test]
    fn the_float_sits_eight_inside_the_top_right_and_the_column_does_not() {
        // The float: top = toolbar bottom + 8 (the content row starts there),
        // right = window right - 8, 340 wide, 62% of the window tall.
        let float = container(PanelLayout::Overlay);
        assert_eq!(
            float,
            PanelContainer::Overlay {
                top: 8.0,
                right: 8.0,
                width: 340.0,
                height_ratio: 0.62,
            }
        );
        assert_eq!(ANCHOR_OFFSET, 8.0);
        assert_eq!(PANEL_WIDTH, 340.0);
        assert_eq!(MAX_HEIGHT_RATIO, 0.62);

        // The squeezed column is the other placement, not the float plus a
        // flag: no offsets exist on it at all, and it fills the window.
        let column = container(PanelLayout::Squeezed);
        assert_eq!(
            column,
            PanelContainer::Column {
                width: PANEL_COLUMN_WIDTH,
                height_ratio: 1.0,
            }
        );
        assert_ne!(float, column);
        assert_eq!(column_width(&column), PANEL_COLUMN_WIDTH);
        assert_eq!(column_width(&float), PANEL_WIDTH);
        assert!(matches!(column, PanelContainer::Column { .. }));
        assert!(!matches!(float, PanelContainer::Column { .. }));
        // 62% applies to the float only.
        assert!(
            matches!(float, PanelContainer::Overlay { height_ratio, .. } if height_ratio == 0.62)
        );
        assert!(
            matches!(column, PanelContainer::Column { height_ratio, .. } if height_ratio == 1.0)
        );
    }

    fn column_width(container: &PanelContainer) -> f32 {
        match *container {
            PanelContainer::Overlay { width, .. } | PanelContainer::Column { width, .. } => width,
        }
    }

    // --- The account import (T18's hand-off) ---------------------------------

    #[test]
    fn the_import_locks_while_it_runs_and_never_stacks() {
        let mut state = PanelState::empty(
            header(),
            "https://x.com/a/status/1",
            Some(ErrorKind::NeedsLogin),
        );
        assert!(state.begin_import(), "the first press starts it");
        assert!(
            !state.begin_import(),
            "a second press while running is refused"
        );
        let content = panel_content(&state);
        assert!(content.actions.import_busy);
        let import = content.import.expect("the running line");
        assert!(import.busy);
        assert_eq!(import.line.key, "account.importing");
    }

    #[test]
    fn an_import_reports_only_the_closed_error_or_the_count() {
        let mut state = PanelState::empty(
            header(),
            "https://x.com/a/status/1",
            Some(ErrorKind::SiteLoginRequired),
        );
        state.begin_import();
        state.finish_import(Err(ImportError::Refused), "12:00");
        let content = panel_content(&state);
        assert!(!content.actions.import_busy);
        let line = content.import.unwrap().line;
        assert_eq!(line.key, ImportError::Refused.t_key());
        assert!(line.args.is_empty(), "the closed key carries no raw text");

        state.begin_import();
        state.finish_import(Ok(7), "12:34");
        let content = panel_content(&state);
        let line = content.import.unwrap().line;
        assert_eq!(line.key, "account.imported");
        assert_eq!(
            line.args,
            vec![("count", "7".to_string()), ("time", "12:34".to_string())]
        );
        // A new page never shows the previous page's import.
        state.pressed("https://example.org/", header(), &MediaPress::Panel(2));
        assert_eq!(panel_content(&state).import, None);
    }

    #[test]
    fn the_account_block_offers_the_five_browsers_with_chrome_selected() {
        let state = PanelState::empty(
            header(),
            "https://x.com/a/status/1",
            Some(ErrorKind::NeedsLogin),
        );
        let content = panel_content(&state);
        assert_eq!(content.browser, BrowserChoice::Chrome);
        assert_eq!(
            BrowserChoice::all().map(BrowserChoice::as_label),
            ["Chrome", "Edge", "Brave", "Chromium", "Safari"]
        );
        assert!(content.actions.sign_in);
        assert!(content.actions.open_login);
        assert!(content.actions.manual_import);
        assert!(!content.actions.quit_hint, "nothing has failed yet");
        assert!(!content.actions.clear_account, "no jar is installed");
    }

    #[test]
    fn a_browser_failure_offers_the_manual_route_and_the_quit_hint() {
        let mut state = PanelState::empty(
            header(),
            "https://x.com/a/status/1",
            Some(ErrorKind::NeedsLogin),
        );
        state.begin_import();
        state.finish_import(Err(ImportError::BrowserRunning), "12:00");
        let content = panel_content(&state);
        assert!(content.actions.quit_hint);
        assert!(content.actions.manual_import);
        let line = content.import.unwrap().line;
        assert_eq!(line.key, ImportError::BrowserRunning.t_key());
        assert!(line.args.is_empty(), "the closed key carries no raw text");
    }

    #[test]
    fn a_picked_file_failure_says_its_closed_reason_or_row() {
        let mut state = PanelState::empty(
            header(),
            "https://x.com/a/status/1",
            Some(ErrorKind::SiteLoginRequired),
        );
        assert!(state.begin_manual_import());
        state.finish_file_import(Err(FileImportError::BadRow(7)), "12:00");
        let content = panel_content(&state);
        assert!(!content.actions.quit_hint, "no browser was read");
        let line = content.import.unwrap().line;
        assert_eq!(line.key, "account.bad_row");
        assert_eq!(line.args, vec![("row", "7".to_string())]);

        assert!(state.begin_manual_import());
        state.finish_file_import(Err(FileImportError::Read), "12:01");
        let line = panel_content(&state).import.unwrap().line;
        assert_eq!(line.key, "account.file_unreadable");
        assert!(
            line.args.is_empty(),
            "the OS reason never reaches the panel"
        );
    }

    #[test]
    fn a_cancelled_picker_puts_the_previous_line_back() {
        let mut state = PanelState::empty(
            header(),
            "https://x.com/a/status/1",
            Some(ErrorKind::NeedsLogin),
        );
        state.begin_import();
        state.finish_import(Ok(3), "12:00");
        assert!(state.begin_manual_import());
        state.cancel_manual_import();
        let content = panel_content(&state);
        assert_eq!(content.import.unwrap().line.key, "account.imported");
        assert!(content.actions.clear_account);
    }

    #[test]
    fn clearing_the_sign_in_says_so_and_is_offered_until_it_works() {
        let mut state = PanelState::empty(header(), "https://x.com/a/status/1", None);
        state.set_account_present(true);
        assert!(panel_content(&state).actions.clear_account);

        state.finish_clear(true);
        let content = panel_content(&state);
        assert!(!content.actions.clear_account, "nothing left to clear");
        assert_eq!(content.import.unwrap().line.key, "account.cleared");

        // A failed removal keeps the jar, the action and an honest sentence.
        state.set_account_present(true);
        state.finish_clear(false);
        let content = panel_content(&state);
        assert!(content.actions.clear_account);
        assert_eq!(content.import.unwrap().line.key, "account.clear_failed");
    }

    #[test]
    fn the_login_link_opens_youtube_with_the_account_hint() {
        let url = login_link();
        assert!(url.starts_with(crate::account::IMPORT_URL), "{url}");
        assert!(url.contains("utm_medium=account-hint"), "{url}");
        assert!(url.contains("utm_source=oss-lite"), "{url}");
        assert!(url.contains(env!("CARGO_PKG_VERSION")), "{url}");
    }

    #[test]
    fn every_import_error_key_is_an_account_or_error_key() {
        for error in [
            ImportError::NotInstalled,
            ImportError::BrowserRunning,
            ImportError::Refused,
            ImportError::Network,
            ImportError::Unknown,
        ] {
            let key = error.t_key();
            assert!(
                key.starts_with("account.") || key.starts_with("error."),
                "{key}"
            );
        }
    }
}
