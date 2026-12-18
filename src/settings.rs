// SPDX-License-Identifier: GPL-3.0-only
//! What the user chose, and how it survives a restart (spec §6.2, §8.1,
//! §11, §14).
//!
//! Nothing here reads a clock: the local date arrives as a parameter
//! (`load(dir, today)`, `DayCount::roll(today)`), so the day-rollover rules
//! are testable. The UI tasks own the clock and the directory — `load` and
//! `save` take the data directory from the caller rather than reaching for
//! `nsh_core::data_dir()` themselves, which is `None` off the engine thread
//! (plain `cargo test` included).

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::store;

/// The file the settings live in, under the app's data directory (spec §6.2).
pub const SETTINGS_FILE: &str = "settings.json";

/// How the app draws itself, as the user chose it (spec §11): the system's,
/// or one of the app's own. Task 19 maps it to `nsh_core`'s `Appearance`,
/// which has the same three states. The app starts light; the toolbar switch
/// and the settings page both move it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    System,
    #[default]
    Light,
    Dark,
}

/// The engine an address-bar entry that is not a URL is sent to (spec §5.1).
/// The default is the one that works in most of the markets this ships to;
/// the user can pick any of the six, and nothing else reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchEngine {
    #[default]
    Google,
    Bing,
    DuckDuckGo,
    Yandex,
    Ecosia,
    Qwant,
}

impl SearchEngine {
    /// Every engine, in the order the settings page shows them.
    pub const fn all() -> [Self; 6] {
        [
            Self::Google,
            Self::Bing,
            Self::DuckDuckGo,
            Self::Yandex,
            Self::Ecosia,
            Self::Qwant,
        ]
    }

    /// The choice's label. Engine names are proper nouns, so they are not
    /// translated (and therefore not `t!` keys), the same rule as
    /// `account::BrowserChoice::as_label`.
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::Bing => "Bing",
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Yandex => "Yandex",
            Self::Ecosia => "Ecosia",
            Self::Qwant => "Qwant",
        }
    }

    /// A stable id for headless UI tests; not shown to users.
    pub const fn test_id(self) -> &'static str {
        match self {
            Self::Google => "engine-google",
            Self::Bing => "engine-bing",
            Self::DuckDuckGo => "engine-duckduckgo",
            Self::Yandex => "engine-yandex",
            Self::Ecosia => "engine-ecosia",
            Self::Qwant => "engine-qwant",
        }
    }

    /// The engine's search page for `query`. No template takes a second
    /// parameter, and none is added: the app sends the engine nothing but
    /// the words the user typed (spec §1, §8.4).
    pub fn search_url(self, query: &str) -> String {
        let template = match self {
            SearchEngine::Google => "https://www.google.com/search?q={q}",
            SearchEngine::Bing => "https://www.bing.com/search?q={q}",
            SearchEngine::DuckDuckGo => "https://duckduckgo.com/?q={q}",
            SearchEngine::Yandex => "https://yandex.com/search/?text={q}",
            SearchEngine::Ecosia => "https://www.ecosia.org/search?q={q}",
            SearchEngine::Qwant => "https://www.qwant.com/?q={q}",
        };
        template.replace("{q}", &encode_query(query))
    }
}

/// RFC 3986's unreserved set, everything else as `%XX` over its UTF-8 bytes.
/// Strict rather than minimal: the result lands in a query string the webview
/// will parse, and `+`, `&`, `#` or a space left raw would split the query
/// into something the user did not type.
fn encode_query(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    for byte in query.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// How many promo cards have shown in one local day (spec §8.1.5).
///
/// The date is a string the caller supplies (`YYYY-MM-DD`), so comparing it
/// is equality and nothing here reads a clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DayCount {
    pub date: String,
    pub count: u8,
}

impl Default for DayCount {
    /// A counter belonging to no day: the first `roll` of the run is what
    /// gives it today.
    fn default() -> Self {
        Self {
            date: String::new(),
            count: 0,
        }
    }
}

impl DayCount {
    /// A day's counter, empty.
    pub fn new(today: &str) -> Self {
        Self {
            date: today.to_string(),
            count: 0,
        }
    }

    /// Whether this counter is still the running day's.
    pub fn is_today(&self, today: &str) -> bool {
        self.date == today
    }

    /// Move to `today`, emptying the count if the day changed (spec §8.1.5):
    /// the budget is per local day, so a file from yesterday — or one with a
    /// date we cannot trust, ahead or behind — starts over rather than
    /// inheriting a spent budget. Returns whether it reset.
    pub fn roll(&mut self, today: &str) -> bool {
        if self.is_today(today) {
            return false;
        }
        self.date = today.to_string();
        self.count = 0;
        true
    }

    /// One card shown. Saturating on purpose: `count` is compared against
    /// `cfg::PROMO_DAILY_CAP`, and a wrapped `u8` would hand a day its whole
    /// budget back.
    pub fn bump(&mut self) {
        self.count = self.count.saturating_add(1);
    }
}

/// A download-directory move in flight (spec §6.2): the copy, not a pointer
/// change. Task 17 drives it; this is the state a running move shows the UI,
/// and the reason new downloads are refused while it does.
///
/// `Settings::migrating` is `#[serde(skip)]`, so it never reaches the file: a
/// move that outlives the process is Task 17's to notice from the two
/// directories, not something a stale flag decides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Migration {
    pub from: PathBuf,
    pub to: PathBuf,
    pub total_files: u64,
    pub done_files: u64,
}

impl Migration {
    /// The share of the copy done, 0–100. An empty source directory has no
    /// files to count, and reporting 0 beats dividing by nothing; a
    /// `done_files` past the total (files appeared while copying) reads as
    /// finished.
    pub fn percent(&self) -> u8 {
        if self.total_files == 0 {
            return 0;
        }
        let done = self.done_files.min(self.total_files);
        ((done * 100) / self.total_files) as u8
    }
}

/// Everything the user chose, as it sits in `settings.json` (spec §6.2,
/// §8.1, §11, §14).
///
/// `#[serde(default)]` on the struct is the forward-compatibility rule: an
/// older build reading a newer file keeps the fields it knows and ignores the
/// ones it does not (plan Task 5 Step 2). A field of a known name but the
/// wrong shape fails the whole read, and `load` falls back to defaults with
/// the bytes preserved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub search_engine: SearchEngine,
    pub download_subtitles: bool,
    /// Sniff on every page load, rather than only when「媒体」is pressed
    /// (spec §5.2).
    pub auto_sniff: bool,
    pub theme: ThemeMode,
    /// The language the user forced, `None` following the system (spec §11).
    pub locale: Option<String>,
    /// The registrable domains a card has already shown on this install
    /// (spec §8.1.4). See [`Settings::mark_promo_seen`], its only writer: the
    /// [`PROMO_SEEN_MAX`] ceiling lives inside that method, so nothing may grow
    /// the list past it by pushing here.
    pub promo_seen: Vec<String>,
    pub promo_day: DayCount,
    /// Sites whose「媒体」button badge the user has already pressed (spec
    /// §8.1.7). A **suppression** set: a site in here never wears the badge
    /// again, and it must never join [`Settings::promo_seen`] — that would
    /// cancel the site's card — nor touch `promo_day`, because a badge is not a
    /// showing. Its ceiling belongs to the promo rules, not here.
    pub nudged: Vec<String>,
    /// The version of the first-run notice agreed to; empty is never
    /// (spec §14, Task 19).
    pub agreed_notice: String,
    /// The update-notice version the user dismissed; empty is none
    /// (spec §10, Task 19). One version's notice never returns; a later
    /// release is a new notice.
    pub dismissed_update: String,
    /// Runtime only.
    #[serde(skip)]
    pub migrating: Option<Migration>,
}

impl Default for Settings {
    /// The shape a first run gets (plan Task 5 Step 1). `promo_day` carries
    /// no date until something rolls it.
    fn default() -> Self {
        Self {
            search_engine: SearchEngine::default(),
            download_subtitles: true,
            auto_sniff: true,
            theme: ThemeMode::Light,
            locale: None,
            promo_seen: Vec::new(),
            promo_day: DayCount::default(),
            nudged: Vec::new(),
            agreed_notice: String::new(),
            dismissed_update: String::new(),
            migrating: None,
        }
    }
}

/// How many site names `promo_seen` keeps (spec §8.1.4).
///
/// `settings.json` is rewritten whole, and the UI may write it as often as every
/// 250 ms, so neither promo list may grow with every site the user ever visits.
/// At a daily cap of five cards, 512 names take over a hundred days to wrap
/// around; a site that falls off the end simply earns the chance of one more
/// card, which is the forgiving direction to be wrong in. Eviction is FIFO —
/// [`Settings::mark_promo_seen`] appends.
pub const PROMO_SEEN_MAX: usize = 512;

impl Settings {
    /// Record `host` as having shown a card: no duplicates, first-seen order
    /// kept, and the oldest forgotten past [`PROMO_SEEN_MAX`] (spec §8.1.4).
    /// Returns whether the list changed.
    ///
    /// The key is whatever the caller passes. Turning a URL into its eTLD+1
    /// is `pageprobe::root_host_of` (or its thin `promo::root_host` wrapper) —
    /// the public suffix list lives in `pageprobe`, not here; this holds the
    /// invariant that one domain costs one entry. An empty host —
    /// what a dirty URL can leave — is not a domain and is not stored. The
    /// ceiling is here, not at the call sites, so no caller can grow the list
    /// by pushing into the field itself.
    pub fn mark_promo_seen(&mut self, host: &str) -> bool {
        if host.is_empty() || self.promo_seen.iter().any(|seen| seen == host) {
            return false;
        }
        self.promo_seen.push(host.to_string());
        while self.promo_seen.len() > PROMO_SEEN_MAX {
            // Pushed, so index 0 is the oldest card this install ever showed.
            self.promo_seen.remove(0);
        }
        true
    }

    /// Remember that the「媒体」badge on `host` was pressed: no duplicates,
    /// insertion order kept, an empty host not stored — the same shape as
    /// [`Settings::mark_promo_seen`] (spec §8.1.7).
    ///
    /// Membership means "this site's badge has had its press", so
    /// `promo::nudge` stops offering it. The list is not capped here: the
    /// budget is a promo rule (`promo::consume_badge` trims it), and a settings
    /// type should not grow a policy it cannot test.
    pub fn mark_nudged(&mut self, host: &str) -> bool {
        if host.is_empty() || self.nudged.iter().any(|nudged| nudged == host) {
            return false;
        }
        self.nudged.push(host.to_string());
        true
    }

    /// Drop the badge marker for `host`: the press produced no card, so the
    /// site's badge is armed again (spec §8.1.7). Returns whether the entry was
    /// there to remove.
    pub fn clear_nudged(&mut self, host: &str) -> bool {
        match self.nudged.iter().position(|nudged| nudged == host) {
            Some(at) => {
                self.nudged.remove(at);
                true
            }
            None => false,
        }
    }
}

/// The settings in `dir` — the app's data directory at run time — rolled to
/// `today`, or the defaults when there is no readable file (spec §6.2).
///
/// `dir` is a parameter on purpose: `nsh_core::data_dir()` answers only on the
/// engine thread, so the UI tasks pass it in and `cargo test` passes a temp
/// directory.
pub fn load(dir: &Path, today: &str) -> Settings {
    let mut settings: Settings = store::read_json(dir, SETTINGS_FILE).unwrap_or_default();
    settings.promo_day.roll(today);
    settings
}

/// Write `settings` back to `dir`, atomically (spec §6.2). `migrating` is not
/// on disk, so what a later `load` reads is what `save` was given less that
/// one field.
pub fn save(dir: &Path, settings: &Settings) -> io::Result<()> {
    store::write_json_atomic(dir, SETTINGS_FILE, settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const TODAY: &str = "2026-12-12";

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "medioloader-settings-{}-{}-{}",
            tag,
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn a_first_run_starts_from_the_plan_defaults() {
        let dir = temp_dir("defaults");
        let st = load(&dir, TODAY);
        assert_eq!(st.search_engine, SearchEngine::Google);
        assert!(st.download_subtitles);
        assert!(st.auto_sniff);
        assert_eq!(st.theme, ThemeMode::Light, "the first run is light");
        assert_eq!(st.locale, None, "None follows the system language");
        assert!(st.promo_seen.is_empty());
        assert_eq!(st.promo_day.date, TODAY);
        assert_eq!(st.promo_day.count, 0);
        assert!(st.agreed_notice.is_empty(), "nothing agreed to yet");
        assert!(
            st.dismissed_update.is_empty(),
            "no update notice dismissed yet"
        );
        assert_eq!(st.migrating, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_changed_file_reads_back_identical() {
        let dir = temp_dir("roundtrip");
        let mut st = Settings {
            search_engine: SearchEngine::Qwant,
            download_subtitles: false,
            auto_sniff: false,
            theme: ThemeMode::Dark,
            locale: Some("zh-CN".into()),
            promo_seen: vec!["x.com".into(), "example.org".into()],
            promo_day: DayCount::new(TODAY),
            agreed_notice: "1".into(),
            dismissed_update: "0.2.0".into(),
            ..Default::default()
        };
        st.promo_day.bump();
        save(&dir, &st).unwrap();
        assert_eq!(load(&dir, TODAY), st);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_truncated_file_falls_back_to_defaults_without_panicking() {
        let dir = temp_dir("truncated");
        std::fs::write(dir.join(SETTINGS_FILE), r#"{"theme": "da"#).unwrap();
        let clean = temp_dir("truncated-clean");
        let st = load(&dir, TODAY);
        assert_eq!(st, load(&clean, TODAY));
        assert_eq!(st.theme, ThemeMode::Light);
        assert_eq!(st.promo_day.date, TODAY);
        // The bytes are kept for the issue report, so the fallback is not a
        // silent rewrite of the user's choices.
        assert!(dir.join("settings.json.corrupt").exists());
        std::fs::remove_dir_all(&clean).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_from_the_future_keeps_known_fields_and_ignores_new_ones() {
        let dir = temp_dir("unknown");
        std::fs::write(
            dir.join(SETTINGS_FILE),
            r#"{
                "theme": "light",
                "auto_sniff": false,
                "promo_seen": ["twitch.tv"],
                "promo_day": { "date": "2026-12-12", "count": 3 },
                "future_field": { "nested": [1, 2, 3] },
                "agreed_notice": "1"
            }"#,
        )
        .unwrap();
        let st = load(&dir, TODAY);
        assert_eq!(st.theme, ThemeMode::Light);
        assert!(!st.auto_sniff);
        assert_eq!(st.promo_seen, vec!["twitch.tv".to_string()]);
        assert_eq!(st.promo_day.count, 3);
        assert_eq!(st.agreed_notice, "1");
        // Absent keys still come from `Default`, not from thin air.
        assert!(st.download_subtitles);
        assert_eq!(st.locale, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn enums_are_written_as_lowercase_words() {
        // The file is user-visible and gets pasted into issues: keep it
        // readable rather than serde's variant default of `{"Google": null}`.
        let dir = temp_dir("shape");
        let st = Settings {
            theme: ThemeMode::Dark,
            search_engine: SearchEngine::DuckDuckGo,
            ..Default::default()
        };
        save(&dir, &st).unwrap();
        let text = std::fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap();
        assert!(text.contains(r#""theme":"dark""#), "{text}");
        assert!(text.contains(r#""search_engine":"duckduckgo""#), "{text}");
        assert!(text.contains(r#""locale":null"#), "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_migration_in_flight_is_never_written_to_disk() {
        let dir = temp_dir("migration");
        let st = Settings {
            migrating: Some(Migration {
                from: PathBuf::from("/Users/snack/MedioLoader Lite"),
                to: PathBuf::from("/Volumes/Big/MedioLoader Lite"),
                total_files: 40,
                done_files: 12,
            }),
            ..Default::default()
        };
        save(&dir, &st).unwrap();
        let text = std::fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap();
        assert!(!text.contains("migrating"), "{text}");
        let read = load(&dir, TODAY);
        assert_eq!(read.migrating, None);
        assert_eq!(read.promo_day.date, TODAY);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_migration_reports_its_percentage() {
        let m = Migration {
            from: PathBuf::from("/a"),
            to: PathBuf::from("/b"),
            total_files: 8,
            done_files: 1,
        };
        assert_eq!(m.percent(), 12);
        let empty = Migration {
            from: PathBuf::from("/a"),
            to: PathBuf::from("/b"),
            total_files: 0,
            done_files: 0,
        };
        assert_eq!(
            empty.percent(),
            0,
            "an empty directory is not a divide-by-zero"
        );
    }

    #[test]
    fn promo_seen_never_duplicates_and_never_reorders() {
        let mut st = Settings::default();
        assert!(st.mark_promo_seen("x.com"));
        assert!(st.mark_promo_seen("a.example"));
        assert!(st.mark_promo_seen("co.uk"));
        assert!(
            !st.mark_promo_seen("x.com"),
            "a second card is not a second entry"
        );
        assert_eq!(
            st.promo_seen,
            vec![
                "x.com".to_string(),
                "a.example".to_string(),
                "co.uk".to_string()
            ]
        );
    }

    #[test]
    fn an_empty_host_is_not_a_domain_and_is_not_stored() {
        // Task 13's `root_host` answers "" for a URL it cannot parse. That is
        // not a registrable domain: storing it would be one permanent entry
        // no card ever matches again.
        let mut st = Settings::default();
        assert!(!st.mark_promo_seen(""), "an empty host is not a domain");
        assert!(st.promo_seen.is_empty());
    }

    #[test]
    fn the_seen_list_is_capped_and_forgets_the_oldest_site() {
        // `settings.json` is rewritten whole, so this list must not grow with
        // every site the user ever visits — 512 names is over a hundred days of
        // five cards a day, and a forgotten site only earns another chance.
        let mut st = Settings::default();
        for index in 0..PROMO_SEEN_MAX + 8 {
            assert!(
                st.mark_promo_seen(&format!("site{index}.example")),
                "site{index}"
            );
        }
        assert_eq!(st.promo_seen.len(), PROMO_SEEN_MAX);
        assert!(
            !st.promo_seen.iter().any(|host| host == "site0.example"),
            "the oldest entry is the one forgotten"
        );
        let newest = format!("site{}.example", PROMO_SEEN_MAX + 7);
        assert_eq!(st.promo_seen.last(), Some(&newest));
        // Capping forgets a name; it never touches the day's books.
        assert_eq!(st.promo_day, DayCount::default());
        // A fallen-off site is a new entry again, not a duplicate.
        assert!(st.mark_promo_seen("site0.example"));
        assert_eq!(st.promo_seen.len(), PROMO_SEEN_MAX);
        assert_eq!(st.promo_seen.last(), Some(&"site0.example".to_string()));
    }

    #[test]
    fn the_daily_count_resets_when_the_day_changes() {
        let mut day = DayCount::new(TODAY);
        day.bump();
        day.bump();
        assert_eq!(day.count, 2);
        assert!(!day.roll(TODAY), "the same day does not reset");
        assert_eq!(day.count, 2);
        assert!(day.roll("2026-12-13"));
        assert_eq!(day.count, 0);
        assert_eq!(day.date, "2026-12-13");
        // A hand-edited or rolled-back clock is just another day.
        let mut odd = DayCount {
            date: "not-a-date".into(),
            count: 200,
        };
        assert!(odd.roll(TODAY));
        assert_eq!(odd.count, 0);
        assert!(!odd.is_today("2020-01-01"));
        assert!(odd.is_today(TODAY));
    }

    #[test]
    fn loading_a_stale_file_rolls_the_count() {
        let dir = temp_dir("stale");
        std::fs::write(
            dir.join(SETTINGS_FILE),
            r#"{"promo_day": { "date": "2026-12-11", "count": 5 }}"#,
        )
        .unwrap();
        let st = load(&dir, TODAY);
        assert_eq!(st.promo_day.date, TODAY);
        assert_eq!(st.promo_day.count, 0);
        // Today's count survives.
        std::fs::write(
            dir.join(SETTINGS_FILE),
            format!(r#"{{"promo_day": {{ "date": "{TODAY}", "count": 4 }}}}"#),
        )
        .unwrap();
        assert_eq!(load(&dir, TODAY).promo_day.count, 4);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_daily_count_saturates_instead_of_wrapping() {
        let mut day = DayCount::new(TODAY);
        for _ in 0..300 {
            day.bump();
        }
        assert_eq!(day.count, u8::MAX);
    }

    #[test]
    fn every_engine_builds_a_search_url_with_the_query_encoded() {
        let cases = [
            (SearchEngine::Google, "https://www.google.com/search?q="),
            (SearchEngine::Bing, "https://www.bing.com/search?q="),
            (SearchEngine::DuckDuckGo, "https://duckduckgo.com/?q="),
            (SearchEngine::Yandex, "https://yandex.com/search/?text="),
            (SearchEngine::Ecosia, "https://www.ecosia.org/search?q="),
            (SearchEngine::Qwant, "https://www.qwant.com/?q="),
        ];
        for (engine, prefix) in cases {
            let url = engine.search_url("cat video");
            assert_eq!(url, format!("{prefix}cat%20video"), "{engine:?}");
            assert!(url.starts_with("https://"));
        }
    }

    #[test]
    fn a_query_carrying_url_punctuation_stays_one_value() {
        let url = SearchEngine::Google.search_url("a+b&c=d?e/f#g");
        assert_eq!(
            url,
            "https://www.google.com/search?q=a%2Bb%26c%3Dd%3Fe%2Ff%23g"
        );
    }

    #[test]
    fn a_query_outside_ascii_is_encoded_as_utf8() {
        assert_eq!(
            SearchEngine::Bing.search_url("中文"),
            "https://www.bing.com/search?q=%E4%B8%AD%E6%96%87"
        );
        assert_eq!(
            SearchEngine::Bing.search_url(""),
            "https://www.bing.com/search?q="
        );
        assert_eq!(
            SearchEngine::Bing.search_url("quote\"and'quote"),
            "https://www.bing.com/search?q=quote%22and%27quote"
        );
    }
}
