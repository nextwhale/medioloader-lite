// SPDX-License-Identifier: GPL-3.0-only
//! The professional-version card's decision (spec §8.1, plan Task 13): which
//! kind of card a page earns, whether it may open at all, and what showing one
//! records.
//!
//! Two card kinds, one gate (spec §8.1.1). A **B card** ([`CardKind::Other`])
//! offers the pro version on every page outside the three-site free
//! whitelist — including the four pro sites (Instagram, Twitch, Vimeo and
//! the pages that once downloaded here), which are recognised but never
//! downloadable on this build. An **A card** ([`CardKind::Batch`]) offers
//! batch download on a free site's page that is not one video. The split is
//! "`sites::site_for_url` names a **free** site, and `sites::classify` does
//! not name a `Single` page" — not `PageKind::List` — so `/playlist`,
//! `/@chan`, `/@chan/videos` and `/feed/trending` all land on the A card
//! (plan Task 13 Step 1). A free single-video page never earns a card: the
//! download panel owns it.
//!
//! The remaining conditions are shared (spec §8.1.2–§8.1.5): enough media
//! streams, not on the deny list, not seen on this install, and the day's
//! budget not spent. Any one failing keeps the card shut;
//! [`decide_manual`] lowers only the stream threshold (spec §8.1.2's "1–2
//! streams only on a manual press") and keeps every other condition.
//!
//! A third, weaker exit exists: [`nudge`], the badge on the toolbar's「媒体」
//! button. The owner's call: a page that passes every condition but measures
//! one media address below the card's gate gets no card — the fold puts a
//! single-title watch page exactly there, and lowering the gate would let a
//! blog with one embedded player auto-open — so the button advertises itself
//! instead, and the card appears only when the user presses it. A badge is
//! **not** a card: nothing is shown and no budget is spent. One press is all a
//! site gets (spec §8.1.7): the press is remembered in `Settings::nudged`, a
//! suppression set kept apart from `promo_seen` (a nudged site must keep its
//! card) and trimmed to [`NUDGED_MAX`] entries. Both exits run the same gate
//! chain, so they cannot disagree about a page.
//!
//! # The number on the card
//!
//! [`PromoInput::streams`] is a count of **distinct media addresses after
//! Task 12's directory fold** — one manifest per directory, that directory's
//! segments and per-representation `init.mp4` files folded into it — not a
//! count of videos. With the fold in place, a page holding one DASH title
//! measures 2, an HLS watch page carrying two titles plus an ad spot measures
//! 4, and a blog with one embedded `.mp4` measures 1. The anti-spam property
//! belongs to the **pair** of that fold and `cfg::PROMO_MIN_STREAMS = 3`: a
//! single-title page answers 2, which is below the gate, so lowering the
//! constant to 2 would reopen precisely the case the fold was added to close —
//! a blog embedding one dash.js player would auto-open again. The literal
//! `ask(url, 2)` assertion in the gate test is there to make that change loud.
//!
//! What each value means, from R12's measured table on the landed fold: 1 is a
//! page serving one progressive file (a blog's embedded `.mp4`, an ad asset);
//! 2 is one title played through a player (MSE/DASH/hls.js: a blob plus one
//! folded manifest directory); 3 is a page of files (an album of `.mp3`s) or a
//! manifest plus a second independent title; 4 is a rich watch page (the title,
//! an ad, a preloaded next episode, the blob) — a single-title DASH page split
//! across CDNs also reads 4, a known and accepted over-count. So the gate at 3
//! means "at least two independent titles", and moving it is a product decision
//! about which of those shapes may auto-open, informed by §15-S7's real-site
//! numbers rather than by a guess.
//!
//! Reading the count as "视频条数" would over-promise, so it does exactly one
//! job here: the gate. spec §8.2's headline carries no count at all, and
//! [`PromoCard`] exports the number anyway — with [`PromoCard::truncated`],
//! which says the candidate list was cut short at `pageprobe::MAX_CANDIDATES`:
//! the page is media-heavy and the count stopped moving, so the subline says
//! 多个 instead of printing a number as a total.
//!
//! # Keys
//!
//! The deny list, `promo_seen` and the day's budget all key on the page's
//! **registrable domain**, and exactly one function produces it:
//! [`root_host`], which delegates to `pageprobe::root_host_of` — the host
//! slicing (scheme, credentials, port, fragment) and then the public-suffix
//! fold, which is the same rule the stream dedup runs. One rule matters more
//! than either half of it: `registrable` returns a non-hostname **unchanged**,
//! so a URL or an `example.com:8080` handed straight to it becomes a key of its
//! own — the site costs two budget slots and a whole URL is written into
//! `settings.json`. An IP-literal host keeps its whole address as its key
//! (`127.0.0.1`, not the `0.1` the list's catch-all answers), so a page served
//! straight from an address is one site too.
//!
//! So `a.cdn.example.com`, `b.cdn.example.com`, `example.com:8080` and
//! `example.com` are one site for the day's budget and one entry in
//! `promo_seen` (spec §8.1.4).
//!
//! Nothing here reads a clock or the network: `today` comes from the caller
//! (as in [`crate::settings`]), the deny list is compiled in, and showing a
//! card writes two fields of `settings.json` and nothing else (spec §8.4).

use std::collections::HashSet;

use crate::cfg;
use crate::pageprobe::{self, ProbeReport};
use crate::settings::{DayCount, Settings};
use crate::sites::{self, PageKind};

/// Which of the two cards a page earns (spec §8.1.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CardKind {
    /// A card: a whitelisted site's page that is not one video — offer batch
    /// download (`/playlist`, a channel's `/videos`, a profile).
    Batch,
    /// B card: a page outside the whitelist — offer the pro version itself.
    Other,
}

/// A card that may open, with everything its text needs.
///
/// The count travels with the decision because a caller that re-read the
/// probe later (or mixed two reports) could show a number that did not earn
/// the card; see the module docs on why the number is only a threshold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromoCard {
    pub kind: CardKind,
    /// The page's distinct media addresses, folded. A threshold input and the
    /// subline's number; see the module docs for what it is and is not.
    pub streams: usize,
    /// The candidate list was cut short at `pageprobe::MAX_CANDIDATES`: the
    /// page is media-heavy and `streams` stopped moving, so the text must not
    /// print it as a total (it is not a lower bound either — the fold can turn
    /// 500 candidates into two titles).
    pub truncated: bool,
}

/// Everything the decision functions are allowed to look at, borrowed from the
/// caller's settings and the page probe.
#[derive(Debug, Clone, Copy)]
pub struct PromoInput<'a> {
    /// The page's own URL — the tab's address, not a media URL.
    pub url: &'a str,
    /// `ProbeReport::streams`: distinct media addresses after the fold, a
    /// threshold input only — see the module docs.
    pub streams: usize,
    /// `ProbeReport::truncated`, carried through to [`PromoCard`].
    pub truncated: bool,
    /// Whether the probe has answered for **this** document.
    ///
    /// [`decide`] does not read it: an empty report measures 0, which its gate
    /// already refuses. [`nudge`] does, because it keys on one exact count and
    /// that is the window a stale answer from the tab's previous page lands
    /// in — a badge on a page nobody measured is worse than no badge. A caller
    /// holding a probe answer says `true`; a tab that has none yet must build
    /// its own input with `false` (and should not ask for a badge at all).
    pub reported: bool,
    /// The caller's local date (`YYYY-MM-DD`). `decide` never parses it and
    /// never reads a clock: it only compares it with [`PromoInput::day`]'s
    /// date, so a counter left from yesterday cannot block today.
    pub today: &'a str,
    /// `Settings::promo_seen`: registrable domains already shown on.
    pub seen: &'a [String],
    /// `Settings::nudged`: sites whose badge has already been pressed. The
    /// badge is offered once per site, so membership silences [`nudge`] — and
    /// nothing else: the card's gate, its seen list and its budget never read
    /// this list.
    pub nudged: &'a [String],
    /// `Settings::promo_day`: the day's counter, with the date it belongs to.
    pub day: &'a DayCount,
}

impl<'a> PromoInput<'a> {
    /// The input for a page, straight from the three structures the app
    /// already has: no field here is the caller's to combine by hand.
    pub fn from_probe(
        url: &'a str,
        report: &'a ProbeReport,
        settings: &'a Settings,
        today: &'a str,
    ) -> Self {
        Self {
            url,
            streams: report.streams,
            truncated: report.truncated,
            // Whoever holds a report is holding an answer.
            reported: true,
            today,
            seen: &settings.promo_seen,
            nudged: &settings.nudged,
            day: &settings.promo_day,
        }
    }

    /// How many cards today has already spent. A counter that belongs to
    /// another date is not today's: `DayCount::roll` does the resetting, and
    /// reading it through `is_today` keeps that rule in one place.
    fn spent_today(&self) -> u8 {
        if self.day.is_today(self.today) {
            self.day.count
        } else {
            0
        }
    }
}

/// Whether a page earns a card by itself (spec §8.1), and which one.
pub fn decide(input: &PromoInput<'_>, deny: &DenyList) -> Option<PromoCard> {
    decide_at(input, deny, cfg::PROMO_MIN_STREAMS)
}

/// The manual press's floor: one media address is enough once the user asked
/// (spec §8.1.2). Named because the badge tier is derived from the automatic
/// gate and has to stay comparable with it.
const MANUAL_MIN_STREAMS: usize = 1;

/// Whether a page earns a card when the user presses「媒体」on it: the same
/// gate as [`decide`], but one stream is enough (spec §8.1.2, plan Task 13
/// Step 3). The whitelist's single-video pages still belong to the download
/// panel, and the deny list, the seen list and the day's budget all still
/// apply.
pub fn decide_manual(input: &PromoInput<'_>, deny: &DenyList) -> Option<PromoCard> {
    decide_at(input, deny, MANUAL_MIN_STREAMS)
}

/// One media address below the card's gate (2 while the gate is 3): the tier
/// the「媒体」button's badge exists for. Derived rather than written as a
/// literal, so moving the gate carries the badge with it — and that has a
/// consequence worth reading before changing `cfg::PROMO_MIN_STREAMS`: dropping
/// the gate to 2 moves the badge to **1**, so a blog holding a single embedded
/// clip would wear a badge on every visit. That may be the right trade (a badge
/// is not a card), but it should be chosen, not inherited: the pair is asserted
/// in `the_badge_sits_one_address_below_the_card`, and the module doc above
/// plus the gate test's four counts describe the same premise.
const NUDGE_STREAMS: usize = cfg::PROMO_MIN_STREAMS - 1;

/// Whether the toolbar's「媒体」button should carry a badge on this page.
///
/// **This is not a card and must never be treated as one.** Nothing is drawn
/// and no count is shown: the button merely advertises that pressing it will
/// offer something. Pressing it goes through [`decide_manual`], which is the
/// only thing that can actually open the card.
///
/// It records nothing, either — no `promo_seen` entry and no slot of the day's
/// budget. A badge the user never noticed was not a showing, and charging a
/// site its one appearance for it would be both theft and a bug: the caller
/// must not call [`after_shown`] on this path (and cannot, from the borrowed
/// input this takes).
///
/// Every card condition applies unchanged, because it is the same [`gate`]
/// chain: a readable host, the deny list, the seen list, the
/// day's budget, and the exclusion of whitelisted single-video pages — those
/// pages' button already opens the download panel, so a badge there would
/// advertise what the button already shows. The A/B split plays no part: a
/// badge has no kind, and `card_kind`'s `Some` is only used to know the page is
/// a card target at all.
///
/// One extra condition, [`PromoInput::reported`]: see its doc for why the badge
/// is stricter than the card about knowing the probe answered. One more:
/// [`PromoInput::nudged`] silences a site whose badge has had its press.
///
/// **What the badge is allowed to do, stated so it is a decision and not an
/// accident.** With Task 12's fold, exactly `NUDGE_STREAMS` addresses is the
/// shape of any single-title MSE/DASH/hls.js page — including the "blog with one
/// embedded dash.js player" spec §8.1.2 names as the case to avoid. The card
/// stays shut there (that is what the fold bought), and a badge is not a
/// showing, so the dot is bounded by the press instead: it shows once per site,
/// and [`consume_badge`] remembers the press. It also never appears on a site
/// whose card was already shown, because the shared [`gate`] checks `promo_seen`
/// before the count is ever compared.
///
/// **Task 15's protocol:** the badge is offered by this function; pressing the
/// button calls [`consume_badge`] **unconditionally** — the dot is spent whatever
/// the panel then shows — and the panel's own decision comes from
/// [`decide_manual`], which may open a card (`>= 1` stream) or not. A card opened
/// by either path is a showing and is recorded by [`after_shown`]; the badge path
/// never is. [`rearm_badge`] belongs to one case only: the click raced a
/// navigation and the tab no longer holds a report, so nothing had been offered
/// to consume. Never use it to undo a press because no card came out.
pub fn nudge(input: &PromoInput<'_>, deny: &DenyList) -> bool {
    if !input.reported || input.streams != NUDGE_STREAMS {
        return false;
    }
    let Some((_, host)) = gate(input, deny) else {
        return false;
    };
    !input.nudged.iter().any(|nudged| nudged == &host)
}

fn decide_at(input: &PromoInput<'_>, deny: &DenyList, min_streams: usize) -> Option<PromoCard> {
    let (kind, _) = gate(input, deny)?;
    (input.streams >= min_streams).then_some(PromoCard {
        kind,
        streams: input.streams,
        truncated: input.truncated,
    })
}

/// How many pressed badges one install remembers, beside the 512-name ceiling
/// `settings::PROMO_SEEN_MAX` puts on `promo_seen`: both lists ride in
/// `settings.json`, which is rewritten whole, so neither may grow with the
/// sites a user visits. This one is smaller because a badge can be pressed on
/// any page, while a card name is only written on a showing. Past it the oldest
/// press is forgotten, which only means that site may be offered a badge
/// again — insertion order is the eviction order, and [`consume_badge`] is the
/// only writer.
pub const NUDGED_MAX: usize = 64;

/// The badge tier must sit above the manual floor and below the automatic gate:
/// a gate at or below `1` would derive a tier of `0`, i.e. a red dot on a page
/// with no media at all, which no caller could tell from a bug. Checked at
/// compile time so moving `cfg::PROMO_MIN_STREAMS` cannot do it by accident —
/// see [`NUDGE_STREAMS`] for the other consequence of moving the gate (the badge
/// drops to 1, and a page holding one `.mp4` starts wearing a dot).
const _: () = assert!(
    cfg::PROMO_MIN_STREAMS > MANUAL_MIN_STREAMS,
    "PROMO_MIN_STREAMS must stay above the manual floor, or the badge tier degenerates to 0 streams"
);

/// Mark this site's badge as pressed (spec §8.1.7): the badge is consumed for
/// the install, trimmed to [`NUDGED_MAX`]. Returns whether anything changed.
///
/// **Call it on the press, not on the outcome.** Deciding consumption by whether
/// a card followed would make a transaction out of a side effect: the site's
/// budget slot would then depend on whether the count moved under the click, and
/// a press that found nothing would leave the dot lit for a page the user has
/// already acted on. Whatever the panel shows afterwards is [`decide_manual`]'s
/// business, and a card it opens is recorded by [`after_shown`] — which this is
/// not: no `promo_seen` entry, no budget slot, because pressing a badge is not a
/// showing.
pub fn consume_badge(settings: &mut Settings, url: &str) -> bool {
    let host = root_host(url);
    if host.is_empty() {
        return false;
    }
    let changed = settings.mark_nudged(&host);
    while settings.nudged.len() > NUDGED_MAX {
        // `mark_nudged` appends, so index 0 is the oldest press.
        settings.nudged.remove(0);
    }
    changed
}

/// Undo the press marker when the click landed on a tab with **no probe report
/// at all** (a navigation raced it, so [`nudge`] had nothing to offer): the site
/// is armed again. Returns whether an entry was there.
///
/// This is not a rollback for "no card came out" — see [`consume_badge`] for why
/// the press is spent regardless of what the panel then shows.
pub fn rearm_badge(settings: &mut Settings, url: &str) -> bool {
    let host = root_host(url);
    if host.is_empty() {
        return false;
    }
    settings.clear_nudged(&host)
}

/// The conditions every card shares (spec §8.1.1, §8.1.3–§8.1.5), up to but
/// excluding the stream count: `Some((kind, host))` when only the count is left
/// to decide — the host comes back so [`nudge`] can consult `nudged` without
/// slicing the URL twice — and `None` when no card may open at all.
///
/// One chain for [`decide`], [`decide_manual`] and [`nudge`]. A second copy is
/// how two exits start disagreeing about one page — the failure R9's review
/// caught in another form ("两个变量做同一个判断").
fn gate(input: &PromoInput<'_>, deny: &DenyList) -> Option<(CardKind, String)> {
    // A URL with no readable host — no authority, a foreign scheme, a port
    // where the host should be — earns no card rather than an empty-string
    // key: nothing could be remembered or budgeted under it, so the card
    // would reopen on every visit. An IP host *is* a key; see [`root_host`].
    let domain = root_host(input.url);
    if domain.is_empty() {
        return None;
    }
    let kind = card_kind(input.url)?;
    // Two keys, because the file has two kinds of row: a page can be denied by
    // its own host (`apps.apple.com` closes the App Store and nothing else under
    // apple.com) or by its site (`amazon.com` closes the whole site). Asking the
    // list only the eTLD+1 is what made every host row in it silently dead.
    if deny.denies_page(input.url) || input.seen.iter().any(|seen| seen == &domain) {
        return None;
    }
    if input.spent_today() >= cfg::PROMO_DAILY_CAP {
        return None;
    }
    Some((kind, domain))
}

/// Which card the page's URL earns, or `None` where no card may ever open.
///
/// A free single-video page is the download panel's; everything else is a
/// card, and where the page sits relative to the **free** whitelist decides
/// which (`sites::site_for_url` plus `Site::is_free`, never a suffix match
/// on the README's domains, so `youtu.be` and `twitter.com` count as their
/// sites). The four pro sites are B-card material on every page, single
/// videos included: this build downloads nothing from them.
fn card_kind(url: &str) -> Option<CardKind> {
    if let Some(hit) = sites::classify(url) {
        return (hit.kind != PageKind::Single).then_some(CardKind::Batch);
    }
    Some(
        if sites::site_for_url(url).is_some_and(|site| site.is_free()) {
            CardKind::Batch
        } else {
            CardKind::Other
        },
    )
}

/// The page's registrable domain: the one key this module uses — for the deny
/// list, for `promo_seen`, for the day's budget — or `""` when the URL is not
/// an http(s) page.
///
/// A delegation, and it has to stay one. `pageprobe::root_host_of` owns the
/// host slicing and `pageprobe::registrable` owns the public suffix list and
/// its IP exception; a second slicer here is a second rule, which is how the
/// budget key and the stream key drift apart — `registrable("example.com:8080")`
/// is `"example.com:8080"`, so folding without slicing leaves the port (or a
/// `userinfo`, or the whole URL) in `promo_seen` and gives one site a fresh
/// budget slot per spelling (spec §8.1.4).
///
/// `""` is the "no card" answer, never a key: [`decide`] and [`after_shown`]
/// both refuse an empty host, so an unreadable page costs nothing and is
/// remembered as nothing.
///
/// An IP host is not refused: its key is the whole address (`127.0.0.1`,
/// `[::1]`, `192.168.1.10` — the port is not part of it), so a NAS, a camera or
/// a dev server is one site like any other. That is spec §8.1.4's rule and
/// `pageprobe::root_host_of`'s behaviour;
/// `an_ip_host_is_keyed_by_its_whole_address` here and
/// `two_ip_hosts_are_two_streams` in `pageprobe` assert it, so turning IP pages
/// into "no card" would have to break two tests on purpose.
pub fn root_host(url: &str) -> String {
    pageprobe::root_host_of(url).unwrap_or_default()
}

/// Record that a card was shown: roll the day, add the domain to
/// `promo_seen`, spend one slot (spec §8.1.4, §8.1.5).
///
/// Call it **after a card was actually shown, by either path** — the automatic
/// one ([`decide`]) or the manual one ([`decide_manual`], which is what the
/// toolbar button and a consumed badge both go through). What may not call it is
/// the badge itself: `nudge` draws a dot, not a card, and [`consume_badge`] is
/// that path's only recorder.
///
/// What a showing costs is decided here, not at the call sites: a site already in
/// `promo_seen` adds no entry and **spends no budget slot** (`mark_promo_seen`
/// returns false), so the daily count measures distinct sites shown, not cards
/// opened. That is the owner's accounting — re-showing a card on a site the user
/// asks for again is not a second impression, and the site's card cannot be
/// revoked by the budget anyway (`seen` blocks the automatic path, not the
/// manual one). A card the budget or the seen list kept shut was never shown, so
/// it is not recorded: that is what lets a budget-blocked site be offered again
/// tomorrow (spec §8.1.4).
///
/// The bookkeeping is delegated to [`Settings::mark_promo_seen`] (dedupe,
/// first-seen order, the 512-name ceiling, an empty host dropped) and [`DayCount`]
/// (`roll`, `bump`); this only decides the order they run in.
///
/// Persisting is the caller's: `nsh_core::data_dir()` answers only on the
/// engine thread, so this cannot pick the directory itself — the UI saves
/// with `settings::save(dir, …)` (the same reason `settings::load` takes a
/// `dir`).
pub fn after_shown(settings: &mut Settings, url: &str, today: &str) {
    settings.promo_day.roll(today);
    let host = root_host(url);
    if host.is_empty() {
        return;
    }
    if settings.mark_promo_seen(&host) {
        settings.promo_day.bump();
    }
}

/// The public, hand-maintained list of pages that never earn a card
/// (spec §8.1.3), compiled in from `assets/promo-deny.txt`.
///
/// It is a list of categories, not of the pro version's capabilities: search
/// engines, code hosting and package registries, mail, cloud storage, banks
/// and payment services, government, medical, mainstream news, shopping and
/// app stores. The work it does is keeping a commercial card off pages where
/// it is noise or worse; erring towards denying is the intended direction
/// ("宁可少弹，不可误伤").
///
/// Three kinds of row, kept in three sets because they mean three different
/// things: a **host** row names one host (`apps.apple.com`, and only it), a
/// **domain** row names a registrable domain or a public suffix and covers
/// everything under it (`amazon.com`, `gov.uk`), and a **pattern** row names a
/// second-level label under any real public suffix (`google.*`, for the dozen
/// search fronts a ccTLD-by-ccTLD list would never cover).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DenyList {
    hosts: HashSet<String>,
    domains: HashSet<String>,
    patterns: HashSet<String>,
}

impl DenyList {
    /// The list that ships with the app. No file is read at run time: the
    /// text is compiled in, so the deny list cannot be missing, moved or
    /// edited out from under a running build.
    pub fn load() -> DenyList {
        Self::parse(include_str!("../assets/promo-deny.txt"))
    }

    /// Parse the file's text: one entry per line, `#` starts a comment (whole
    /// line or trailing), case-insensitive, blank lines ignored.
    ///
    /// Anything that is not a plain dotted host (or a `label.*` pattern) is
    /// ignored rather than panicking — the file is hand-edited. That includes a
    /// one-label line such as `com` or `gov`: it would deny the whole internet
    /// (or a whole TLD), which is never the intent, so the loader drops it
    /// instead of treating it as a wildcard.
    pub fn parse(text: &str) -> DenyList {
        let mut list = DenyList::default();
        for entry in text
            .lines()
            .map(|line| match line.split_once('#') {
                Some((entry, _)) => entry,
                None => line,
            })
            .map(|entry| entry.trim().to_ascii_lowercase())
        {
            if let Some(label) = entry.strip_suffix(".*") {
                if is_deny_label(label) {
                    list.patterns.insert(label.to_string());
                }
                continue;
            }
            if !is_deny_entry(&entry) {
                continue;
            }
            // Which kind of row it is, decided with the same fold the page key
            // uses: folding changes `apps.apple.com` (so it names a host) and
            // leaves `apple.com` and `gov.uk` alone (so they name a site, the
            // latter being a public suffix that no page folds *to* but many
            // pages sit under).
            if pageprobe::registrable(&entry) == entry {
                list.domains.insert(entry);
            } else {
                list.hosts.insert(entry);
            }
        }
        list
    }

    /// Whether `host` is denied: exactly by a host row, or by a domain row that
    /// it is or sits under (`github.com` covers `gist.github.com`, `gov.uk`
    /// covers `www.gov.uk`).
    ///
    /// For a page, ask [`DenyList::denies_page`]: the page's host is a
    /// different string from its registrable domain, and only the first one
    /// answers a host row.
    pub fn contains(&self, host: &str) -> bool {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        if host.is_empty() {
            return false;
        }
        if self.hosts.contains(&host) {
            return true;
        }
        let mut start = 0;
        loop {
            if self.domains.contains(&host[start..]) {
                return true;
            }
            match host[start..].find('.') {
                // The byte after an ASCII '.' is a char boundary, so slicing
                // stays valid even for a non-ASCII host a caller passes in.
                Some(offset) => start += offset + 1,
                None => return false,
            }
        }
    }

    /// Whether the deny list refuses this **page**, under either name it can be
    /// listed by: its own host, or its registrable domain — plus a `label.*`
    /// pattern row, which only ever applies to a registrable domain.
    ///
    /// `gate` asks this, and so should any test about the shipped file: asking
    /// [`DenyList::contains`] a bare hostname asks a different question than the
    /// card decision ever makes.
    pub fn denies_page(&self, url: &str) -> bool {
        let Some(host) = pageprobe::host_of(url) else {
            return false;
        };
        let domain = pageprobe::registrable(&host);
        self.contains(&host) || self.contains(&domain) || self.matches_pattern(&domain)
    }

    /// A `google.*` row: the pattern's label must be the second-level label of
    /// a domain whose remainder is a **listed** public suffix, so `google.fr`
    /// and `google.co.uk` are one row each while `google.example` — an unlisted
    /// TLD, therefore a name somebody else owns — matches nothing.
    fn matches_pattern(&self, domain: &str) -> bool {
        if self.patterns.is_empty() {
            return false;
        }
        let Some((label, suffix)) = domain.split_once('.') else {
            return false;
        };
        let listed = psl::suffix(suffix.as_bytes()).is_some_and(|suffix| suffix.is_known());
        listed && self.patterns.contains(label)
    }
}

/// A line the loader keeps: at least two labels, labels of `[a-z0-9-]` that do
/// not start or end with `-`, and not an IP address
/// ([`pageprobe::is_ip_literal`]: the list is a list of sites, and a line of
/// digits reads as a typo rather than a rule).
fn is_deny_entry(entry: &str) -> bool {
    !entry.is_empty()
        && entry.contains('.')
        && entry.len() < 254
        && entry
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-')
        && entry
            .split('.')
            .all(|label| !label.is_empty() && !label.starts_with('-') && !label.ends_with('-'))
        && !pageprobe::is_ip_literal(entry)
}

/// The single label a `google.*` row may name: `[a-z0-9-]`, no leading or
/// trailing `-`. Anything else (`*`, `-`, a dot) is a typo and is dropped.
fn is_deny_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() < 64
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: &str = "2026-12-12";

    fn deny() -> DenyList {
        DenyList::load()
    }

    fn input<'a>(
        url: &'a str,
        streams: usize,
        day: &'a DayCount,
        seen: &'a [String],
    ) -> PromoInput<'a> {
        PromoInput {
            url,
            streams,
            truncated: false,
            reported: true,
            today: TODAY,
            seen,
            nudged: &[],
            day,
        }
    }

    fn kind_of(card: Option<PromoCard>) -> Option<CardKind> {
        card.map(|card| card.kind)
    }

    /// The automatic decision on a fresh day, nothing seen.
    fn ask(url: &str, streams: usize) -> Option<CardKind> {
        let day = DayCount::new(TODAY);
        kind_of(decide(&input(url, streams, &day, &[]), &deny()))
    }

    fn ask_manual(url: &str, streams: usize) -> Option<CardKind> {
        let day = DayCount::new(TODAY);
        kind_of(decide_manual(&input(url, streams, &day, &[]), &deny()))
    }

    // ---- the table in plan Task 13 Step 1, row by row ----

    #[test]
    fn a_page_outside_the_whitelist_with_enough_streams_gets_the_other_card() {
        let url = "https://video.example.org/series/1";
        assert_eq!(ask(url, 5), Some(CardKind::Other));
        assert_eq!(
            ask(url, cfg::PROMO_MIN_STREAMS),
            Some(CardKind::Other),
            "the threshold is inclusive"
        );
        assert_eq!(ask(url, cfg::PROMO_MIN_STREAMS - 1), None);
        // Review Focus 1: a blog with one embedded clip, an ad asset.
        assert_eq!(
            ask(url, 2),
            None,
            "two streams never open a card by themselves"
        );
        assert_eq!(ask(url, 1), None);
        assert_eq!(ask(url, 0), None);
    }

    /// A payload this side expects to read; `on_message` answers `None` for anything
    /// it cannot parse, and a `None` here would be a broken test fixture, not data.
    fn seam_report(json: &str) -> pageprobe::ProbeReport {
        pageprobe::on_message(json).expect("the seam payload is well formed")
    }

    /// The seam between the two modules: what a page posts, what the fold
    /// leaves, and what the gate then says.
    ///
    /// Each side can rewrite its own rule and keep its own tests green — this
    /// is the one place that reads the whole chain, and the only place that
    /// pins `PromoInput::streams` to the **folded** count rather than to a
    /// hand-built `ProbeReport`.
    #[test]
    fn the_probe_payload_is_what_the_gate_reads() {
        let post = |candidates: &[&str], has_blob: bool| {
            serde_json::json!({
                "v": pageprobe::PROBE_VERSION,
                "href": "https://dash.example.net/watch/9",
                "candidates": candidates,
                "hasBlob": has_blob,
                "truncated": false,
            })
            .to_string()
        };
        let settings = Settings::default();

        // One DASH title: the manifest, two representation `init.mp4` files and
        // the MediaSource playing them. The fold leaves the manifest and the
        // blob, so the page is 2 — under the gate.
        let report = seam_report(&post(
            &[
                "https://dash.example.net/streams/9/manifest.mpd",
                "https://dash.example.net/streams/9/video/init.mp4",
                "https://dash.example.net/streams/9/audio/init.mp4",
                "blob:https://dash.example.net/mse-1",
            ],
            true,
        ));
        assert_eq!(
            report.streams, 2,
            "the folded count is the number the gate reads"
        );
        let dash = PromoInput::from_probe(
            "https://dash.example.net/watch/9",
            &report,
            &settings,
            TODAY,
        );
        assert!(
            decide(&dash, &deny()).is_none(),
            "one title does not open a card by itself"
        );
        assert_eq!(
            kind_of(decide_manual(&dash, &deny())),
            Some(CardKind::Other),
            "the manual press still shows it"
        );

        // Three separate titles in one directory are files, not pieces of one
        // stream, so the fold keeps three — and three is the gate.
        let report = seam_report(&post(
            &[
                "https://audio.example.org/albums/42/01.mp3",
                "https://audio.example.org/albums/42/02.mp3",
                "https://audio.example.org/albums/42/03.mp3",
            ],
            false,
        ));
        assert_eq!(report.streams, 3);
        let url = "https://audio.example.org/albums/42";
        let list = PromoInput::from_probe(url, &report, &settings, TODAY);
        assert_eq!(kind_of(decide(&list, &deny())), Some(CardKind::Other));

        // Showing that card takes the site out of the pool for the install: the
        // same payload on the next visit is silent, and it was the domain that
        // got stored, not the URL (spec §8.1.4).
        let mut shown = settings.clone();
        after_shown(&mut shown, url, TODAY);
        let again = PromoInput::from_probe(url, &report, &shown, TODAY);
        assert!(decide(&again, &deny()).is_none());
        assert_eq!(shown.promo_seen, vec!["example.org".to_string()]);

        // The number that reaches the card is the folded total, not the capped
        // sample list: six titles measure 6 while the log keeps five paths.
        let report = seam_report(&post(
            &[
                "https://music.example.net/albums/7/01.mp3",
                "https://music.example.net/albums/7/02.mp3",
                "https://music.example.net/albums/7/03.mp3",
                "https://music.example.net/albums/7/04.mp3",
                "https://music.example.net/albums/7/05.mp3",
                "https://music.example.net/albums/7/06.mp3",
            ],
            false,
        ));
        assert_eq!(report.streams, 6);
        assert_eq!(report.samples.len(), pageprobe::MAX_SAMPLES);
        let card = decide(
            &PromoInput::from_probe(
                "https://music.example.net/albums/7",
                &report,
                &settings,
                TODAY,
            ),
            &deny(),
        )
        .expect("six titles is past the gate");
        assert_eq!(
            card.streams, 6,
            "the card's number is the folded total, not the sample list"
        );
    }

    #[test]
    fn the_manual_press_takes_one_stream_and_the_auto_open_does_not() {
        let blog = "https://blog.example.com/post/1";
        assert_eq!(ask_manual(blog, 1), Some(CardKind::Other));
        assert_eq!(ask_manual(blog, 0), None, "no media is still no card");
        // The same relaxation on a whitelisted list page is the A card.
        assert_eq!(
            ask_manual("https://www.youtube.com/@chan/videos", 1),
            Some(CardKind::Batch)
        );
        assert_eq!(ask("https://www.youtube.com/@chan/videos", 2), None);
    }

    #[test]
    fn a_whitelisted_single_video_page_is_the_download_panels() {
        for url in [
            "https://www.youtube.com/watch?v=abc123",
            "https://youtu.be/abc123",
            "https://music.youtube.com/watch?v=abc123",
            "https://www.youtube.com/shorts/abc123",
            "https://www.tiktok.com/@user/video/7312345678901",
            "https://x.com/foo/status/1789999999999999999",
        ] {
            assert_eq!(
                ask(url, 9),
                None,
                "{url}: a single video is the panel's, at any count"
            );
            assert_eq!(
                ask_manual(url, 9),
                None,
                "{url}: nor does the manual press card it"
            );
        }
    }

    #[test]
    fn the_pro_sites_are_b_card_material_on_every_page() {
        // Instagram, Twitch, Vimeo and Reddit pages once opened the download
        // panel; on this build every one of them — single videos included —
        // earns the "pro version only" card instead (spec §7.1, §8.1).
        for url in [
            "https://www.instagram.com/reel/CabcDEF/",
            "https://www.instagram.com/someuser/",
            "https://www.twitch.tv/videos/1234567890",
            "https://www.twitch.tv/foo/videos",
            "https://vimeo.com/76979871",
            "https://vimeo.com/album/12345",
            "https://www.reddit.com/r/sub/comments/1ab/name/",
            "https://www.reddit.com/r/gaming/",
        ] {
            assert_eq!(
                ask(url, 9),
                Some(CardKind::Other),
                "{url}: a pro site's page is the B card, never the panel"
            );
            assert_eq!(
                ask_manual(url, 1),
                Some(CardKind::Other),
                "{url}: the manual press answers it the same way"
            );
        }
    }

    #[test]
    fn a_live_page_is_not_the_panels_and_takes_the_card() {
        // This build records nothing live (spec §2/G12, README's "No live
        // recording"), so a live URL is not the download panel's subject. It is a
        // whitelisted site on a non-single page, which is exactly the A-card's
        // definition (§8.1.1).
        for url in [
            "https://www.youtube.com/live/abc123",
            "https://x.com/i/spaces/1yqJdxLmNvWxK",
        ] {
            assert_eq!(
                ask(url, 9),
                Some(CardKind::Batch),
                "{url}: a live page must not reach the panel"
            );
        }
    }

    #[test]
    fn a_whitelisted_page_that_is_not_one_video_gets_the_batch_card() {
        for url in [
            "https://www.youtube.com/@chan",
            "https://www.youtube.com/@chan/videos",
            "https://www.youtube.com/channel/UCabc/videos",
            "https://www.youtube.com/playlist?list=PL1",
            "https://www.youtube.com/feed/trending",
            "https://www.tiktok.com/@user",
            "https://www.tiktok.com/tag/cats",
            "https://x.com/foo",
            "https://x.com/hashtag/mp4",
            "https://twitter.com/foo",
        ] {
            assert_eq!(
                ask(url, cfg::PROMO_MIN_STREAMS),
                Some(CardKind::Batch),
                "{url}"
            );
        }
    }

    #[test]
    fn a_deny_listed_host_gets_no_card_however_many_streams() {
        let list = deny();
        assert!(list.denies_page("https://github.com/longbridge/nsh"));
        assert!(list.denies_page("https://www.google.com/search?q=mp4"));
        for url in [
            "https://github.com/longbridge/nsh",
            "https://gist.github.com/x",
            "https://www.google.com/search?q=mp4",
        ] {
            assert_eq!(ask(url, 50), None, "{url}");
            assert_eq!(
                ask_manual(url, 50),
                None,
                "{url}: the manual press is no way around the deny list"
            );
        }
    }

    #[test]
    fn a_site_that_already_showed_a_card_gets_no_second_one() {
        let day = DayCount::new(TODAY);
        let seen = vec!["example.com".to_string()];
        for url in [
            "https://www.example.com/watch/1",
            "https://shop.example.com/1",
        ] {
            assert_eq!(
                kind_of(decide(&input(url, 9, &day, &seen), &deny())),
                None,
                "{url}"
            );
        }
        assert_eq!(
            kind_of(decide(
                &input("https://example.net/watch/1", 9, &day, &seen),
                &deny()
            )),
            Some(CardKind::Other),
            "another site is another card"
        );
    }

    #[test]
    fn cdn_siblings_and_the_bare_domain_are_one_site() {
        let day = DayCount::new(TODAY);
        let mut settings = Settings::default();
        after_shown(
            &mut settings,
            "https://a.cdn.example.net/hls/master.m3u8",
            TODAY,
        );
        assert_eq!(settings.promo_seen, vec!["example.net".to_string()]);
        assert_eq!(settings.promo_day.count, 1);
        for url in [
            "https://b.cdn.example.net/other/master.m3u8",
            "https://example.net/",
        ] {
            assert_eq!(
                kind_of(decide(
                    &PromoInput {
                        url,
                        streams: 9,
                        truncated: false,
                        reported: true,
                        today: TODAY,
                        seen: &settings.promo_seen,
                        nudged: &settings.nudged,
                        day: &day,
                    },
                    &deny()
                )),
                None,
                "{url}"
            );
        }
        // A two-label public suffix stops at its registrable domain.
        after_shown(&mut settings, "https://a.example.co.uk/x", TODAY);
        assert_eq!(settings.promo_seen[1], "example.co.uk");
        assert_eq!(
            kind_of(decide(
                &input("https://b.example.co.uk/y", 9, &day, &settings.promo_seen),
                &deny()
            )),
            None
        );
    }

    #[test]
    fn the_daily_budget_closes_the_card_and_writes_no_seen_entry() {
        let mut settings = Settings {
            promo_day: DayCount {
                date: TODAY.to_string(),
                count: cfg::PROMO_DAILY_CAP,
            },
            ..Settings::default()
        };
        let report = ProbeReport {
            streams: 9,
            ..ProbeReport::default()
        };
        let url = "https://video.example.org/watch/1";
        let shown = decide(
            &PromoInput::from_probe(url, &report, &settings, TODAY),
            &deny(),
        );
        assert!(shown.is_none(), "the day's last card is the last");
        // The UI's contract: record only what it actually showed.
        if shown.is_some() {
            after_shown(&mut settings, url, TODAY);
        }
        assert!(
            settings.promo_seen.is_empty(),
            "a card the budget kept shut was never shown, so it is not seen"
        );
        assert_eq!(settings.promo_day.count, cfg::PROMO_DAILY_CAP);
        // A hand-edited count past the cap is still "no budget".
        settings.promo_day.count = 200;
        assert!(
            decide(
                &PromoInput::from_probe(url, &report, &settings, TODAY),
                &deny()
            )
            .is_none()
        );
        // And the manual press does not refill it.
        assert!(
            decide_manual(
                &PromoInput::from_probe(url, &report, &settings, TODAY),
                &deny()
            )
            .is_none()
        );
    }

    #[test]
    fn a_counter_left_from_yesterday_does_not_spend_todays_budget() {
        let stale = DayCount {
            date: "2026-12-11".to_string(),
            count: cfg::PROMO_DAILY_CAP,
        };
        assert_eq!(
            kind_of(decide(
                &input("https://video.example.org/1", 9, &stale, &[]),
                &deny()
            )),
            Some(CardKind::Other),
            "a counter from another date is not today's, as settings::load rolls it"
        );
        let odd = DayCount {
            date: "not-a-date".to_string(),
            count: 250,
        };
        assert_eq!(
            kind_of(decide(
                &input("https://video.example.org/1", 9, &odd, &[]),
                &deny()
            )),
            Some(CardKind::Other)
        );
    }

    #[test]
    fn dirty_input_decides_by_the_rules_instead_of_panicking() {
        let day = DayCount::new(TODAY);
        let huge = PromoInput {
            truncated: true,
            ..input("https://video.example.org/1", usize::MAX, &day, &[])
        };
        let card = decide(&huge, &deny()).expect("an absurd count is still enough");
        assert_eq!(card.streams, usize::MAX);
        assert!(card.truncated);
        // A date string is compared, never parsed: any of these is a day.
        for today in ["", "not-a-date", "2026-13-45"] {
            let day = DayCount::new(today);
            let odd = PromoInput {
                url: "https://video.example.org/1",
                streams: 9,
                truncated: false,
                reported: true,
                today,
                seen: &[],
                nudged: &[],
                day: &day,
            };
            assert_eq!(
                kind_of(decide(&odd, &deny())),
                Some(CardKind::Other),
                "{today:?}"
            );
            assert_eq!(
                kind_of(decide_manual(&odd, &deny())),
                Some(CardKind::Other),
                "{today:?}"
            );
        }
    }

    #[test]
    fn a_page_without_a_host_gets_no_card() {
        for url in [
            "",
            "not a url",
            "ftp://example.com/a.mp4",
            "file:///media/movie.mp4",
            "blob:https://example.com/1",
            "javascript:alert(1)",
            "http:///x",
            "https://user@/x",
            "about:blank",
            "https://[::1/x",
        ] {
            assert_eq!(root_host(url), "", "{url}");
            assert_eq!(ask(url, 50), None, "{url}");
            assert_eq!(ask_manual(url, 50), None, "{url}");
        }
    }

    #[test]
    fn a_key_is_never_a_url_or_an_authority() {
        // The trap Task 12's review found: `registrable` passes a non-hostname
        // through, so whatever the page's URL carries, the stored key is still a
        // domain — not a port, not credentials, not a path.
        for url in [
            "https://example.com:8080/a",
            "http://user:secret@example.com:3000/x?q=1#f",
            "https://a.cdn.example.com/path/one.mp4",
            "http://ex ample.com/",
        ] {
            let key = root_host(url);
            assert!(!key.is_empty(), "{url}");
            assert!(!key.contains("://"), "{url} -> {key}");
            assert!(!key.contains('/'), "{url} -> {key}");
            assert!(!key.contains('?') && !key.contains('#'), "{url} -> {key}");
            assert!(key != url, "{url} -> {key}");
        }
    }

    #[test]
    fn the_key_is_pageprobes_answer_and_nothing_else() {
        // Structural pin on the delegation: the card's key and the probe's
        // stream key are the same string for the same URL, always. Replace
        // `root_host`'s body with a local slicer and this goes red.
        for url in [
            "https://example.com:8080/a",
            "https://user@example.com/x",
            "https://a.cdn.Example.COM/watch?v=1",
            "http://127.0.0.1:3000/x",
            "http://[::1]:3000/x",
            "https://edge-1.a.example.co.uk/x",
            "http://localhost:3000/x",
            "ftp://example.com/x",
            "not a url",
            "",
        ] {
            assert_eq!(
                root_host(url),
                pageprobe::root_host_of(url).unwrap_or_default(),
                "{url}"
            );
        }
    }

    #[test]
    fn one_site_is_one_key_whatever_the_port_or_the_credentials() {
        // `registrable` returns a non-hostname unchanged, so the host must be
        // sliced first: otherwise `example.com:8080` and `example.com` cost
        // two budget slots and a URL ends up stored in `promo_seen`.
        assert_eq!(
            root_host("https://example.com:8080/a"),
            root_host("https://example.com/b"),
            "the port is not part of the site"
        );
        assert_eq!(root_host("https://example.com:8080/a"), "example.com");
        assert_eq!(root_host("https://user@example.com/x"), "example.com");
        let day = DayCount::new(TODAY);
        let mut settings = Settings::default();
        after_shown(&mut settings, "https://example.com:8080/a", TODAY);
        assert_eq!(settings.promo_seen, vec!["example.com".to_string()]);
        assert_eq!(
            kind_of(decide(
                &input("https://example.com/b", 9, &day, &settings.promo_seen),
                &deny()
            )),
            None,
            "one visit, one slot spent for the whole site"
        );
    }

    #[test]
    fn an_ip_host_is_keyed_by_its_whole_address() {
        // The address is the key: `registrable`'s IP exception, because the
        // public suffix list's catch-all reads `127.0.0.1` as `0.1` and would
        // fold every address ending in `.1` onto one site.
        assert_eq!(root_host("http://127.0.0.1:3000/x"), "127.0.0.1");
        assert_eq!(
            root_host("http://192.168.1.10:8080/media/movie.m3u8"),
            "192.168.1.10"
        );
        assert_eq!(root_host("http://[::1]:3000/x"), "[::1]");
        let day = DayCount::new(TODAY);
        let seen = vec!["127.0.0.1".to_string()];
        assert_eq!(
            kind_of(decide(
                &input("http://127.0.0.1:8080/x", 9, &day, &seen),
                &deny()
            )),
            None,
            "an addressed page is still one card per site"
        );
        assert_eq!(
            kind_of(decide(
                &input("http://192.168.1.10/x", 9, &day, &seen),
                &deny()
            )),
            Some(CardKind::Other),
            "and another address is another site"
        );
    }

    #[test]
    fn root_host_is_the_page_domain_through_pageprobe() {
        assert_eq!(
            root_host("https://a.cdn.Example.COM:8443/watch?v=1"),
            "example.com"
        );
        assert_eq!(
            root_host("https://edge-1.a.example.co.uk/x"),
            "example.co.uk"
        );
        assert_eq!(
            root_host("https://user:secret@www.example.net/x"),
            "example.net"
        );
        assert_eq!(root_host("https://example.net./x"), "example.net");
        assert_eq!(root_host("http://localhost:3000/x"), "localhost");
        // The key is `registrable`'s answer, not a second guess: one site must
        // not spend its budget under one name and be seen under another.
        assert_eq!(
            root_host("https://a.b.example.org/x"),
            pageprobe::registrable("a.b.example.org")
        );
    }

    #[test]
    fn showing_a_card_records_the_domain_and_spends_one_slot() {
        let mut settings = Settings::default();
        let url = "https://www.example.org/watch/1";
        after_shown(&mut settings, url, TODAY);
        assert_eq!(settings.promo_seen, vec!["example.org".to_string()]);
        assert_eq!(
            settings.promo_day,
            DayCount {
                date: TODAY.to_string(),
                count: 1
            }
        );
        // The recorder is idempotent: no second entry, no second slot.
        after_shown(&mut settings, url, TODAY);
        assert_eq!(settings.promo_seen.len(), 1);
        assert_eq!(settings.promo_day.count, 1);
        // A new day rolls the counter before the new card is counted.
        after_shown(&mut settings, "https://other.example.net/1", "2026-12-13");
        assert_eq!(
            settings.promo_day,
            DayCount {
                date: "2026-12-13".to_string(),
                count: 1
            }
        );
        // A URL with no readable host records nothing and spends nothing: the
        // empty answer is never a key.
        let before = settings.clone();
        for url in ["not a url", "ftp://example.com/x", "http:///y"] {
            after_shown(&mut settings, url, "2026-12-13");
        }
        assert_eq!(settings.promo_seen, before.promo_seen);
        assert_eq!(settings.promo_day, before.promo_day);
    }

    // ---- the badge ----

    #[test]
    fn the_badge_sits_one_address_below_the_card() {
        // The owner's split: the card at the gate, a badge one media address
        // below it, silence under that. Two exits on one gate chain.
        for (streams, card, badge) in [
            (0usize, false, false),
            (1, false, false),
            (2, false, true),
            (3, true, false),
            (4, true, false),
            (9, true, false),
        ] {
            let day = DayCount::new(TODAY);
            let input = input("https://video.example.org/series/1", streams, &day, &[]);
            assert_eq!(decide(&input, &deny()).is_some(), card, "{streams}: card");
            assert_eq!(nudge(&input, &deny()), badge, "{streams}: badge");
            assert!(
                !(decide(&input, &deny()).is_some() && nudge(&input, &deny())),
                "{streams}: a badge and a card are never both"
            );
        }
    }

    #[test]
    fn the_badge_obeys_every_card_condition() {
        let day = DayCount::new(TODAY);
        // The deny list.
        assert!(!nudge(
            &input("https://github.com/longbridge/nsh", 2, &day, &[]),
            &deny()
        ));
        // Already seen: the site had its one appearance elsewhere, so the badge
        // goes out together with the card.
        let seen = vec!["example.org".to_string()];
        assert!(!nudge(
            &input("https://video.example.org/1", 2, &day, &seen),
            &deny()
        ));
        // The day's budget.
        let spent = DayCount {
            date: TODAY.to_string(),
            count: cfg::PROMO_DAILY_CAP,
        };
        assert!(!nudge(
            &input("https://video.example.org/1", 2, &spent, &[]),
            &deny()
        ));
        // A whitelisted single-video page: its button opens the download panel,
        // so a badge there would advertise what the button already shows.
        assert!(!nudge(
            &input("https://www.youtube.com/watch?v=abc123", 2, &day, &[]),
            &deny()
        ));
        // A whitelisted list page may wear it: a badge has no kind.
        assert!(nudge(
            &input("https://www.youtube.com/@chan/videos", 2, &day, &[]),
            &deny()
        ));
        // A URL with no readable host.
        assert!(!nudge(&input("not a url", 2, &day, &[]), &deny()));
    }

    #[test]
    fn the_badge_records_nothing_and_spends_nothing() {
        // Fifty badges on one page through the UI's own branching: the card
        // path records, the badge path must not. Nothing seen, nothing spent.
        let mut settings = Settings::default();
        let before = settings.clone();
        let report = ProbeReport {
            streams: 2,
            ..ProbeReport::default()
        };
        let url = "https://video.example.org/series/1";
        for _ in 0..50 {
            let input = PromoInput::from_probe(url, &report, &settings, TODAY);
            match decide(&input, &deny()) {
                Some(_) => after_shown(&mut settings, url, TODAY),
                None => assert!(nudge(&input, &deny()), "the badge is the quiet exit"),
            }
        }
        assert_eq!(
            settings.promo_seen, before.promo_seen,
            "fifty badges are zero shows"
        );
        assert_eq!(settings.promo_day, before.promo_day);
        // Once a card really is shown for the site, the badge goes quiet too.
        let mut shown = settings.clone();
        after_shown(&mut shown, url, TODAY);
        let after = PromoInput::from_probe(url, &report, &shown, TODAY);
        assert!(!nudge(&after, &deny()));
    }

    #[test]
    fn a_page_without_a_probe_answer_gets_no_badge() {
        let day = DayCount::new(TODAY);
        // A count left on the tab by the previous page is not evidence about
        // this one, and the badge keys on one exact count.
        let stale = PromoInput {
            reported: false,
            ..input("https://video.example.org/1", 2, &day, &[])
        };
        assert!(!nudge(&stale, &deny()));
        // Only the badge reads the flag — the card gate is unchanged (owner:
        // "不改现有判定"), and an empty report already measures 0.
        let measured = PromoInput {
            reported: false,
            ..input("https://video.example.org/1", 9, &day, &[])
        };
        assert_eq!(kind_of(decide(&measured, &deny())), Some(CardKind::Other));
    }

    #[test]
    fn the_badge_is_offered_once_per_site() {
        let mut settings = Settings::default();
        let url = "https://video.example.org/series/1";
        let report = ProbeReport {
            streams: NUDGE_STREAMS,
            ..ProbeReport::default()
        };
        let before = settings.clone();
        assert!(nudge(
            &PromoInput::from_probe(url, &report, &settings, TODAY),
            &deny()
        ));
        assert!(consume_badge(&mut settings, url));
        assert_eq!(settings.nudged, vec!["example.org".to_string()]);
        assert!(!nudge(
            &PromoInput::from_probe(url, &report, &settings, TODAY),
            &deny()
        ));
        // A second press is not a second entry.
        assert!(!consume_badge(&mut settings, url));
        assert_eq!(settings.nudged.len(), 1);
        // The badge's memory touches neither the card's seen list nor the books.
        assert_eq!(settings.promo_seen, before.promo_seen);
        assert_eq!(settings.promo_day, before.promo_day);
        let at_gate = ProbeReport {
            streams: cfg::PROMO_MIN_STREAMS,
            ..ProbeReport::default()
        };
        assert_eq!(
            kind_of(decide(
                &PromoInput::from_probe(url, &at_gate, &settings, TODAY),
                &deny()
            )),
            Some(CardKind::Other),
            "a pressed badge does not cost the site its card"
        );
        // Another site still gets its own badge.
        assert!(nudge(
            &PromoInput::from_probe("https://other.example.net/1", &report, &settings, TODAY),
            &deny()
        ));
    }

    #[test]
    fn a_press_consumes_the_badge_and_rearm_is_only_for_a_lost_report() {
        let mut settings = Settings::default();
        let url = "https://video.example.org/series/1";
        let report = ProbeReport {
            streams: NUDGE_STREAMS,
            ..ProbeReport::default()
        };
        let before = settings.clone();
        // Pressing spends the site's badge, whatever the panel shows afterwards.
        assert!(consume_badge(&mut settings, url));
        assert!(!nudge(
            &PromoInput::from_probe(url, &report, &settings, TODAY),
            &deny()
        ));
        // The one case `rearm_badge` exists for: the click raced a navigation, so
        // the tab had no report and nothing was ever offered to consume.
        assert!(rearm_badge(&mut settings, url));
        assert!(nudge(
            &PromoInput::from_probe(url, &report, &settings, TODAY),
            &deny()
        ));
        assert!(!rearm_badge(&mut settings, url), "nothing left to re-arm");
        assert_eq!(settings.nudged, before.nudged);
        // And no path here touches the card's books.
        assert_eq!(settings.promo_seen, before.promo_seen);
        assert_eq!(settings.promo_day, before.promo_day);
        // A URL with no site in it is neither pressed nor armed.
        assert!(!consume_badge(&mut settings, "not a url"));
        assert!(!rearm_badge(&mut settings, "not a url"));
    }

    #[test]
    fn a_manually_opened_card_spends_no_second_slot() {
        // The accounting is by site, not by card: the first showing of a site
        // costs one budget slot, every later one costs nothing — including the
        // cards the manual path opens on a site the user already saw.
        let mut settings = Settings::default();
        let url = "https://video.example.org/series/1";
        after_shown(&mut settings, url, TODAY);
        assert_eq!(settings.promo_seen.len(), 1);
        assert_eq!(settings.promo_day.count, 1);
        after_shown(&mut settings, url, TODAY);
        after_shown(&mut settings, url, TODAY);
        assert_eq!(
            settings.promo_seen.len(),
            1,
            "the same site is not a second entry"
        );
        assert_eq!(
            settings.promo_day.count, 1,
            "nor a second slot, however many cards it opens"
        );
        // A different site on the same day is the next slot.
        after_shown(&mut settings, "https://other.example.net/1", TODAY);
        assert_eq!(settings.promo_day.count, 2);
    }

    #[test]
    fn the_badge_memory_is_capped_and_forgets_the_oldest_press() {
        let mut settings = Settings::default();
        for index in 0..NUDGED_MAX + 5 {
            assert!(
                consume_badge(&mut settings, &format!("https://site{index}.example/list")),
                "site{index}"
            );
        }
        assert_eq!(settings.nudged.len(), NUDGED_MAX);
        assert!(
            !settings.nudged.iter().any(|host| host == "site0.example"),
            "the oldest press is the one forgotten"
        );
        let newest = format!("site{}.example", NUDGED_MAX + 4);
        assert!(
            settings.nudged.iter().any(|host| host == &newest),
            "the newest press is remembered"
        );
        // Eviction only forgets a press; it never records a showing.
        assert!(settings.promo_seen.is_empty());
        assert_eq!(settings.promo_day, DayCount::default());
    }

    #[test]
    fn the_badge_tier_sits_between_the_manual_floor_and_the_gate() {
        // Pinned as relations, not only as values: whoever moves
        // `cfg::PROMO_MIN_STREAMS` for §15-S7 sees this fail if the badge tier
        // stops being the one rung under the gate.
        assert_eq!(NUDGE_STREAMS, cfg::PROMO_MIN_STREAMS - 1);
        const {
            assert!(
                NUDGE_STREAMS >= MANUAL_MIN_STREAMS,
                "a badge must never advertise a page the manual path would show nothing for"
            )
        };
        const { assert!(NUDGE_STREAMS < cfg::PROMO_MIN_STREAMS) };
        assert_eq!(
            NUDGE_STREAMS, 2,
            "the tier the owner chose, with the gate at 3"
        );
    }

    // ---- the deny list ----

    #[test]
    fn the_deny_loader_takes_three_kinds_of_row_and_ignores_the_rest() {
        let list = DenyList::parse(
            "# a comment\n\n\
             GitHub.com   # a site row\n\
             apps.Example.com  # a host row, base not listed\n\
             gov.uk\n\
             google.*\n\
             .*\n\
             bad label.*\n\
             com\n\
             https://evil.example\n\
             bad host\n\
             *.wild.example\n\
             192.168.0.1\n\
             -leading.example\n\
             trailing-.example\n\
             ..\n\
             ok.example.\n",
        );
        // Sorting is by what the fold does to the row: unchanged means it names a
        // site (`github.com`, and the public suffix `gov.uk`, which folds to
        // itself); changed means it names one host (`apps.example.com`, whose
        // base is not listed, so only that host is closed).
        assert_eq!(list.domains.len(), 2, "only `github.com` and `gov.uk`");
        assert_eq!(list.hosts.len(), 1, "only `apps.example.com`");
        assert_eq!(list.patterns.len(), 1, "only `google.*`");
        assert!(list.contains("github.com"));
        assert!(list.contains("GITHUB.COM"));
        assert!(
            list.contains("m.github.com"),
            "a subdomain matches a site row"
        );
        assert!(
            list.contains("www.gov.uk"),
            "a suffix row covers pages under it"
        );
        assert!(
            list.denies_page("https://apps.example.com/x"),
            "a host row denies exactly its host"
        );
        assert!(
            !list.denies_page("https://tv.example.com/x"),
            "and nothing beside it"
        );
        assert!(list.denies_page("https://www.google.fr/search?q=x"));
        assert!(
            !list.denies_page("https://google.example/"),
            "an unlisted TLD is a name somebody else owns, not the pattern"
        );
        assert!(
            !list.contains("com"),
            "a bare TLD line is ignored, not a wildcard for the internet"
        );
        assert!(!list.contains("notgithub.com"), "matching stops at a dot");
        assert!(!list.contains("good.example"));
        assert!(!list.contains(""));
        assert!(!list.denies_page("not a url"), "no host, no match");
    }

    #[test]
    fn host_rows_close_exactly_one_host() {
        // The rows that exist because a site's media siblings are the point of
        // being there: the app-store front is noise, its video store is not.
        let list = deny();
        for url in [
            "https://apps.apple.com/us/app/x/id123",
            "https://itunes.apple.com/us/app/x/id123",
            "https://store.steampowered.com/app/123/Widget",
            "https://appgallery.huawei.com/app/C123",
        ] {
            assert!(list.denies_page(url), "{url} is a host row");
            assert_eq!(ask(url, 50), None, "{url}");
            assert_eq!(ask_manual(url, 50), None, "{url}");
        }
        for url in [
            "https://tv.apple.com/show/x",
            "https://music.apple.com/album/x",
            "https://help.steampowered.com/en/x",
        ] {
            assert!(!list.denies_page(url), "{url} sits beside a host row");
            assert_eq!(ask(url, 50), Some(CardKind::Other), "{url}");
        }
    }

    #[test]
    fn pattern_rows_match_a_listed_suffix_and_fold_case() {
        // One row covers the ccTLD fronts; the boundary matters as much as the
        // match, because a looser rule would let anyone's `google.*` name in.
        let list = deny();
        for url in [
            "https://www.google.fr/search?q=x",
            "https://google.co.uk/",
            "https://GOOGLE.FR/", // the page host is lowercased before the test
            "https://yandex.com/",
            "https://yandex.ru/",
        ] {
            assert!(list.denies_page(url), "{url} is a search front");
        }
        for url in [
            "https://google.evil.example/", // the SLD is `evil`, not `google`
            "https://google.example/",      // `example` is not a listed suffix
            "https://notgoogle.fr/",        // the label is not `google`
        ] {
            assert!(
                !list.denies_page(url),
                "{url} only looks like a search front"
            );
        }
    }

    #[test]
    fn the_bundled_deny_list_covers_the_review_categories() {
        let list = deny();
        let rows = list.domains.len() + list.hosts.len() + list.patterns.len();
        assert!(
            (100..=210).contains(&rows),
            "{rows} rows: the review's categories, kept short on purpose so the \
             file never reads as a map of where media lives"
        );
        // Asked the way the card asks it: a page URL, not a bare name.
        for url in [
            "https://www.google.fr/search?q=mp4", // search, via `google.*`
            "https://www.google.com/search?q=mp4",
            "https://yandex.ru/search?text=mp4", // same, other engine
            "https://github.com/longbridge/nsh", // code hosting
            "https://raw.githubusercontent.com/a/b", // host file storage
            "https://www.npmjs.com/package/x",   // package registry
            "https://en.wikipedia.org/wiki/MP4", // encyclopedia
            "https://www.office.com/",           // portal
            "https://mail.google.com/mail/u/0/", // mail
            "https://mail.com/inbox",            // webmail
            "https://www.dropbox.com/s/x/file",  // cloud storage
            "https://onedrive.live.com/x",       // cloud storage
            "https://www.paypal.com/myaccount",  // payments
            "https://www.nhs.uk/appointments",   // medical, via a suffix row
            "https://edition.cnn.com/videos",    // mainstream news
            "https://www.amazon.com/dp/1",       // shopping
            "https://1password.com/vault",       // password managers
            "https://apps.apple.com/us/app/x",   // app stores
        ] {
            assert!(list.denies_page(url), "{url} is a review category");
            assert_eq!(ask(url, 50), None, "{url}");
        }
    }

    #[test]
    fn the_deny_list_leaves_streaming_sites_out_of_itself() {
        // Owner decision: whether a site carries a lot of downloadable media is
        // what the card is *for*, so it can never be a reason to deny one. The
        // file ships publicly, and a line there would read as a product stance
        // about which sites are acceptable — that belongs to an owner decision
        // on this file, not to a code change.
        let list = deny();
        for host in ["dailymotion.com", "rumble.com", "odysee.com", "kick.com"] {
            assert!(
                !list.contains(host),
                "{host} is a media site: the card's job, not the deny list's"
            );
        }
        // A row is a name, never a category judgement, and the bound keeps the
        // file from growing into a map of where media lives.
        assert!(
            list.domains.len() + list.hosts.len() + list.patterns.len() <= 210,
            "the shipped list stays short on purpose"
        );
    }

    #[test]
    fn the_bundled_deny_list_never_denies_a_whitelisted_site() {
        let list = deny();
        // The README's domains, plus every alias `sites` recognises: a row that
        // caught one of these would shut off the A card (or the panel's own
        // sites) permanently, and the mistake is invisible in the file. Asked as
        // a page, because that is the only form that can hit a host or pattern row.
        for host in [
            "youtube.com",
            "youtu.be",
            "music.youtube.com",
            "m.youtube.com",
            "tiktok.com",
            "www.tiktok.com",
            "vm.tiktok.com",
            "x.com",
            "twitter.com",
            "instagram.com",
            "www.instagram.com",
            "twitch.tv",
            "clips.twitch.tv",
            "vimeo.com",
            "reddit.com",
            "old.reddit.com",
        ] {
            let url = format!("https://{host}/watch");
            assert!(
                !list.contains(host) && !list.denies_page(&url),
                "{host} is whitelisted and must never be denied a card"
            );
        }
        for site in crate::sites::Site::ALL {
            assert!(!list.contains(site.domain()), "{}", site.domain());
        }
    }
}
