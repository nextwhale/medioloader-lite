// SPDX-License-Identifier: GPL-3.0-only
//! The seven sites this app knows, and the shape of a page on them: one
//! item, a list, or nothing we handle (spec §7.1, §7.6, §8.1). Three of
//! the seven ([`Site::FREE`]) download on this build; the other four are
//! the pro version's, recognised only so the promo card can name them as
//! a pro offer, never as a download target.

use std::fmt;

/// One of the seven recognised sites. Only [`Site::FREE`] members are
/// downloadable here (spec §7.1); nothing outside the three is, however
/// many media streams a page shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Site {
    Youtube,
    Tiktok,
    Twitter,
    Instagram,
    Twitch,
    Vimeo,
    Reddit,
}

impl Site {
    /// Every recognised site, in the README's order (spec §21): the grid's
    /// seven marks, three of them locked.
    pub const ALL: [Site; 7] = [
        Site::Youtube,
        Site::Tiktok,
        Site::Twitter,
        Site::Instagram,
        Site::Twitch,
        Site::Vimeo,
        Site::Reddit,
    ];

    /// The free whitelist: the three sites this build downloads. The rest
    /// of [`Site::ALL`] exists for the pro offer's marks and labels.
    pub const FREE: [Site; 3] = [Site::Youtube, Site::Tiktok, Site::Twitter];

    /// Whether a page on this site is downloadable here, or belongs to the
    /// pro version's B card (and the new tab page's 🔒 tile).
    pub fn is_free(self) -> bool {
        matches!(self, Site::Youtube | Site::Tiktok | Site::Twitter)
    }

    /// The site's registrable domain: the README's list and the anchor a
    /// host is matched against ([`single_selector_hosts`]). `youtu.be`
    /// and `twitter.com` are aliases of a site, not sites of their own.
    pub fn domain(self) -> &'static str {
        match self {
            Site::Youtube => "youtube.com",
            Site::Tiktok => "tiktok.com",
            Site::Twitter => "x.com",
            Site::Instagram => "instagram.com",
            Site::Twitch => "twitch.tv",
            Site::Vimeo => "vimeo.com",
            Site::Reddit => "reddit.com",
        }
    }

    /// The site's own front page: the URL a new tab tile opens (spec §5.1). Built
    /// from [`Site::domain`], so the grid can only ever name a host the whitelist
    /// already knows — a second list of site URLs is the thing that drifts when a
    /// site is added or moved.
    pub fn home_url(self) -> String {
        format!("https://{}", self.domain())
    }
}

impl fmt::Display for Site {
    /// The stable lowercase name used in logs and by the README.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Site::Youtube => "youtube",
            Site::Tiktok => "tiktok",
            Site::Twitter => "twitter",
            Site::Instagram => "instagram",
            Site::Twitch => "twitch",
            Site::Vimeo => "vimeo",
            Site::Reddit => "reddit",
        })
    }
}

/// How much of a site a URL addresses (spec §7.1's hard boundary).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageKind {
    /// One video/post: the download panel (spec §7).
    Single,
    /// A page of many items: only the A-type promo card (spec §8.1).
    List,
}

/// What a URL is: its site and whether it is one item or a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SiteHit {
    pub site: Site,
    pub kind: PageKind,
}

/// A host matches a domain when it is that domain or a subdomain of it,
/// so `www.` / `m.` / `music.youtube.com` / `clips.twitch.tv` all count
/// while `notyoutube.com` and `youtube.com.evil.example` do not.
const ALIASES: &[(&str, Site)] = &[
    ("youtube.com", Site::Youtube),
    ("youtu.be", Site::Youtube),
    ("tiktok.com", Site::Tiktok),
    ("x.com", Site::Twitter),
    ("twitter.com", Site::Twitter),
    ("instagram.com", Site::Instagram),
    ("twitch.tv", Site::Twitch),
    ("vimeo.com", Site::Vimeo),
    ("reddit.com", Site::Reddit),
];

/// YouTube paths that are site chrome rather than a video id, for the
/// bare `youtu.be/<id>` short form.
const YOUTUBE_NON_ID: &[&str] = &[
    "watch",
    "playlist",
    "embed",
    "shorts",
    "live",
    "v",
    "videoseries",
];

/// Twitter/X first path segments that are site pages, not profiles.
const TWITTER_NON_USER: &[&str] = &[
    "home",
    "explore",
    "search",
    "i",
    "notifications",
    "messages",
    "settings",
    "hashtag",
    "intent",
    "share",
    "login",
    "logout",
    "signup",
    "about",
    "tos",
    "privacy",
    "compose",
    "lists",
    "communities",
    "jobs",
    "verified",
    "premium",
];

/// Instagram first path segments that are site pages, not profiles.
const INSTAGRAM_NON_USER: &[&str] = &[
    "p",
    "reel",
    "reels",
    "tv",
    "stories",
    "explore",
    "accounts",
    "direct",
    "about",
    "developer",
    "developers",
    "legal",
    "api",
    "oauth",
    "emoji",
    "web",
    "challenge",
    "session",
    "privacy",
    "terms",
    "directory",
    "s",
    "share",
    "press",
    "jobs",
    "locations",
    "topics",
];

/// Instagram audio pages (`/reels/audio/<id>`) that look like a reel at
/// a glance; they are a list of reels, not one reel.
const INSTAGRAM_AUDIO: &[&str] = &["audio", "audio_id", "originalaudio"];

/// Vimeo's collection words. Source: `VimeoAlbumIE._VALID_URL` matches
/// `vimeo.com/(album|showcase)/<id>` and returns a playlist
/// (`yt_dlp/extractor/vimeo.py:1527`), `showcase` being the current name
/// of an album. Read a site's page words out of its extractor's
/// `_VALID_URL` the same way, never from what the UI calls them.
const VIMEO_COLLECTIONS: &[&str] = &["album", "showcase"];

/// Vimeo's channel-like page words: `VimeoChannelIE`
/// (`vimeo.com/channels/<id>`, `vimeo.py:1447`) and `VimeoGroupsIE`
/// (`vimeo.com/groups/<id>`, :1661) both return a playlist, and their
/// slug may be all digits — so these first segments must be settled
/// before the numeric-id rule in [`vimeo`].
const VIMEO_PAGES: &[&str] = &["channels", "groups"];

/// What a free-whitelisted URL addresses, or `None` for everything this
/// app does not download: other hosts, the four pro sites, playlists,
/// channels, profiles, tags, live pages, home pages, and any malformed
/// URL (spec §7.1).
pub fn classify(url: &str) -> Option<SiteHit> {
    let parsed = Parsed::new(url)?;
    let site = site_of_host(parsed.host)?;
    // The pro sites keep their shape rules below (the fixture table proves
    // them) but never answer a download here: the B card is their whole UI.
    if !site.is_free() {
        return None;
    }
    let kind = match site {
        Site::Youtube => youtube(&parsed),
        Site::Tiktok => tiktok(&parsed),
        Site::Twitter => twitter(&parsed),
        Site::Instagram => instagram(&parsed),
        Site::Twitch => twitch(&parsed),
        Site::Vimeo => vimeo(&parsed),
        Site::Reddit => reddit(&parsed),
    }?;
    Some(SiteHit { site, kind })
}

/// The whitelisted site a URL belongs to, whatever the page kind. The
/// A/B card split (spec §8.1) needs this: a whitelisted playlist page is
/// not an outside site, even though [`classify`] does not download it.
pub fn site_for_url(url: &str) -> Option<Site> {
    site_of_host(Parsed::new(url)?.host)
}

/// The oEmbed endpoint of the four sites that have one (spec §7.2), with
/// a `{url}` placeholder. The caller must substitute the page URL
/// **percent-encoded**: an unencoded URL in the query string would cut
/// the request at its first `&` and fail at both endpoints.
pub fn oembed_template(site: Site) -> Option<&'static str> {
    match site {
        Site::Youtube => Some("https://www.youtube.com/oembed?url={url}&format=json"),
        Site::Tiktok => Some("https://www.tiktok.com/oembed?url={url}"),
        Site::Twitter => Some("https://publish.twitter.com/oembed?url={url}"),
        Site::Vimeo => Some("https://vimeo.com/api/oembed.json?url={url}"),
        Site::Instagram | Site::Twitch | Site::Reddit => None,
    }
}

/// One canonical domain per free site, in [`Site::FREE`] order: the
/// three-site list the README shows (spec §21). This is a display list,
/// not the whitelist test: aliases such as `youtu.be`, `m.youtube.com`
/// and `twitter.com` are not repeated here, so the A/B card split must
/// use [`site_for_url`], never a suffix match on these domains.
pub fn single_selector_hosts() -> Vec<&'static str> {
    Site::FREE.iter().map(|site| site.domain()).collect()
}

/// A URL split into the pieces classification needs. Borrowed from the
/// caller's string; the segments are the non-empty path parts.
struct Parsed<'a> {
    host: &'a str,
    query: &'a str,
    segs: Vec<&'a str>,
}

impl<'a> Parsed<'a> {
    fn new(raw: &'a str) -> Option<Self> {
        let raw = raw.trim();
        // Browsers read a backslash in an http(s) URL as a path separator;
        // we refuse it rather than guess which side a host is on.
        if raw.contains('\\') {
            return None;
        }
        let (scheme, rest) = raw.split_once("://")?;
        if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
            return None;
        }
        let rest = rest.split('#').next().unwrap_or("");
        let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        let tail = &rest[authority_end..];
        let (path, query) = match tail.split_once('?') {
            Some((path, query)) => (path, query),
            None => (tail, ""),
        };
        // Credentials are ignored: the host is what follows the last `@`,
        // so `youtube.com@evil.example` is evil.example.
        let host_port = authority
            .rsplit_once('@')
            .map_or(authority, |(_, host)| host);
        if host_port.starts_with('[') {
            return None; // an IPv6 literal is never a whitelisted site
        }
        let host = match host_port.rsplit_once(':') {
            Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => {
                host
            }
            Some(_) => return None, // "host:abc" or a dangling ':' is not a host
            None => host_port,
        };
        let host = host.trim_end_matches('.');
        if host.is_empty() || !host.is_ascii() {
            return None; // an internationalised host stays unrecognised
        }
        let path = if path.is_empty() { "/" } else { path };
        let segs = path.split('/').filter(|seg| !seg.is_empty()).collect();
        Some(Self { host, query, segs })
    }
}

fn site_of_host(host: &str) -> Option<Site> {
    ALIASES
        .iter()
        .find_map(|&(domain, site)| is_host(host, domain).then_some(site))
}

fn is_host(host: &str, domain: &str) -> bool {
    if host.len() == domain.len() {
        return host.eq_ignore_ascii_case(domain);
    }
    host.len() > domain.len()
        && host.as_bytes()[host.len() - domain.len() - 1] == b'.'
        && host[host.len() - domain.len()..].eq_ignore_ascii_case(domain)
}

/// A case-insensitive compare against a structural path word. Media ids
/// keep their case; only the words around them are matched this way.
fn is(seg: &str, word: &str) -> bool {
    seg.eq_ignore_ascii_case(word)
}

/// A case-insensitive match against any of a site's structural words.
fn is_any(seg: &str, words: &[&str]) -> bool {
    words.iter().any(|word| is(seg, word))
}

fn is_digits(seg: &str) -> bool {
    !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_digit())
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        is(name, key).then_some(value)
    })
}

fn youtube(parsed: &Parsed<'_>) -> Option<PageKind> {
    let segs = &parsed.segs;
    if is_host(parsed.host, "youtu.be") {
        if segs.len() == 1 {
            let id = segs[0];
            if !id.is_empty() && !id.starts_with('@') && !is_any(id, YOUTUBE_NON_ID) {
                return Some(PageKind::Single);
            }
        }
        return None;
    }
    let first = segs.first().copied().unwrap_or("");
    if is(first, "watch") {
        return query_param(parsed.query, "v")
            .filter(|id| !id.is_empty())
            .map(|_| PageKind::Single);
    }
    // A film's page (`/movie?movie_id=…`, the Movies storefront): one title,
    // not a channel — the A card's batch offer would describe the wrong thing.
    // Without the id it is a storefront page, not a video.
    if is(first, "movie") {
        return query_param(parsed.query, "movie_id")
            .filter(|id| !id.is_empty())
            .map(|_| PageKind::Single);
    }
    // Any non-empty second segment is taken as the id, including
    // `shorts/browse/all`: known and deliberately accepted (S8), not a
    // batch hole. `shorts`/`live` are in yt-dlp's `_RESERVED_NAMES` only
    // for `YoutubeTabIE`'s direct branch (`youtube/_base.py:472-476`,
    // used at `_tab.py:1088`), so such a URL is read as a video id by both
    // layers and fails cleanly — it never becomes a playlist. Do not
    // "fix" this by validating ids: no playlist or channel page sneaks
    // in through it.
    // `/embed/videoseries?list=…` is an embedded playlist, not a video
    // (yt-dlp's own YoutubeIE excludes it from video ids).
    // `/live/<id>` is deliberately absent from the shapes below: a broadcast is one
    // item but not a finished one, and this build records nothing (spec §2/G12,
    // README's "No live recording"). A live URL is therefore not a download target;
    // `/watch?v=<id>` on a live video is caught later, where the dump's own
    // `is_live` says so (`sniff::parse_dump`).
    if segs.len() >= 2
        && !segs[1].is_empty()
        && !is(segs[1], "videoseries")
        && (is(first, "shorts") || is(first, "embed") || is(first, "v"))
    {
        return Some(PageKind::Single);
    }
    // A channel's videos tab is a list page; a bare channel page is the
    // channel's home and is neither downloadable nor a card target.
    if segs.len() == 2 && first.starts_with('@') && first.len() > 1 && is(segs[1], "videos") {
        return Some(PageKind::List);
    }
    if segs.len() == 3
        && (is(first, "channel") || is(first, "c") || is(first, "user"))
        && !segs[1].is_empty()
        && is(segs[2], "videos")
    {
        return Some(PageKind::List);
    }
    None
}

fn tiktok(parsed: &Parsed<'_>) -> Option<PageKind> {
    let segs = &parsed.segs;
    let handle = segs
        .first()
        .copied()
        .is_some_and(|seg| seg.starts_with('@') && seg.len() > 1);
    // Share links and the extractor's documented shapes: `/@user/video/<id>`,
    // `/share/video/<id>`, and the `vm.`/`vt.` short-link hosts that carry one
    // id and nothing else. `/video/<id>` is not a real TikTok link.
    if handle && segs.len() >= 3 && is(segs[1], "video") && !segs[2].is_empty() {
        return Some(PageKind::Single);
    }
    if segs.len() >= 3 && is(segs[0], "share") && is(segs[1], "video") && !segs[2].is_empty() {
        return Some(PageKind::Single);
    }
    if (is_host(parsed.host, "vm.tiktok.com") || is_host(parsed.host, "vt.tiktok.com"))
        && segs.first().is_some_and(|code| !code.is_empty())
    {
        return Some(PageKind::Single);
    }
    // `/v/<digits>` names one item too. The extractor does not document this
    // shape, so a download may fail — but it must fail in the panel, not be
    // sold as a profile to batch.
    if segs.len() >= 2 && is(segs[0], "v") && is_digits(segs[1]) {
        return Some(PageKind::Single);
    }
    // A profile is a list page: the A-type card's batch offer (spec §8.1).
    if handle && segs.len() == 1 {
        return Some(PageKind::List);
    }
    None
}

fn twitter(parsed: &Parsed<'_>) -> Option<PageKind> {
    let segs = &parsed.segs;
    if let Some(at) = segs.iter().position(|seg| is(seg, "status")) {
        let prefix_ok = match at {
            1 => is(segs[0], "i") || !is_any(segs[0], TWITTER_NON_USER),
            2 => is(segs[0], "i") && is(segs[1], "web"),
            _ => false,
        };
        return (prefix_ok && segs.get(at + 1).is_some_and(|id| !id.is_empty()))
            .then_some(PageKind::Single);
    }
    // A Space (`/i/spaces/<id>`) is a live audio room, so it is not a download
    // target for a build that records nothing (spec §2/G12): it falls through to
    // `None` and takes the card like any other non-single page of a whitelisted
    // site, instead of a panel that can only ever fail.

    // A profile is a list page: the A-type card's batch offer (spec §8.1).
    if segs.len() == 1 && !is_any(segs[0], TWITTER_NON_USER) {
        return Some(PageKind::List);
    }
    None
}

/// A carousel post (`/p/<code>`) can hold several videos; `--no-playlist`
/// does not apply to the Instagram extractor, so the downloader must pass
/// `--playlist-items 1` or reject a multi-entry result (spec §7.1: no
/// gallery batches). The URL alone cannot say whether it is a carousel.
fn instagram(parsed: &Parsed<'_>) -> Option<PageKind> {
    let segs = &parsed.segs;
    if segs.len() >= 2 && is(segs[0], "reels") && is_any(segs[1], INSTAGRAM_AUDIO) {
        return None; // an audio page lists many reels
    }
    if segs.len() >= 2 {
        let single_first = ["p", "reel", "reels", "tv"]
            .iter()
            .any(|kind| is(segs[0], kind));
        if single_first && !segs[1].is_empty() {
            return Some(PageKind::Single);
        }
    }
    // A story item (`/stories/<user>/<id>/`, or a highlight's item) is one
    // thing to look at; without the id it is a reel of stories and stays out.
    if segs.len() >= 3 && is(segs[0], "stories") && !segs[2].is_empty() {
        return Some(PageKind::Single);
    }
    // A profile is a list page: the A-type card's batch offer (spec §8.1).
    if segs.len() == 1 && !is_any(segs[0], INSTAGRAM_NON_USER) {
        return Some(PageKind::List);
    }
    None
}

fn twitch(parsed: &Parsed<'_>) -> Option<PageKind> {
    let segs = &parsed.segs;
    if is_host(parsed.host, "clips.twitch.tv") {
        return (segs.len() == 1 && !segs[0].is_empty() && !is(segs[0], "embed"))
            .then_some(PageKind::Single);
    }
    // A VOD, and nothing else under /videos: the directory is not a video.
    if segs.len() >= 2 && is(segs[0], "videos") && is_digits(segs[1]) {
        return Some(PageKind::Single);
    }
    if segs.len() >= 3 && is(segs[1], "clip") && !segs[2].is_empty() {
        return Some(PageKind::Single);
    }
    if segs.len() >= 2 && is(segs[0], "clip") && !segs[1].is_empty() {
        return Some(PageKind::Single);
    }
    // `/foo` is a live channel or its profile: never a download, and
    // never a batch offer (live is outside the product, spec §7.1).
    None
}

fn vimeo(parsed: &Parsed<'_>) -> Option<PageKind> {
    let segs = &parsed.segs;
    // A two-segment path under a collection word is that collection, and
    // under a channel/group word is that page: a numeric slug there is
    // still not a video (`groups/123` is a group, not video 123).
    if segs.len() == 2 {
        if is_any(segs[0], VIMEO_COLLECTIONS) {
            return Some(PageKind::List);
        }
        if is_any(segs[0], VIMEO_PAGES) {
            return None;
        }
    }
    // Otherwise a numeric last segment is a video id, wherever it sits
    // (`/76979871`, `/staff/76979871`, `/channels/staffpicks/76979871`,
    // `/groups/staffpicks/videos/123456`): VimeoIE's own pattern admits
    // these and excludes only the bare two-segment pages above.
    if segs.last().is_some_and(|seg| is_digits(seg)) {
        return Some(PageKind::Single);
    }
    // User pages (`/<user>`, `/<user>/videos`, `/<user>/likes`) and
    // `/watchlater` are playlists as well; they stay out of the panel.
    None
}

/// A single post can host several videos; `--no-playlist` does not apply
/// to the Reddit extractor, so the downloader must pass
/// `--playlist-items 1` or reject a multi-entry result (spec §7.1).
fn reddit(parsed: &Parsed<'_>) -> Option<PageKind> {
    let segs = &parsed.segs;
    let at = segs.iter().position(|seg| is(seg, "comments"))?;
    segs.get(at + 1)
        .filter(|id| !id.is_empty())
        .map(|_| PageKind::Single)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The acceptance table (plan Task 4 Step 1). Adding a case means
    /// editing the fixture, never this file.
    const CASES: &str = include_str!("../tests/fixtures/site_urls.csv");

    fn site_named(name: &str) -> Option<Site> {
        Site::ALL.into_iter().find(|site| site.to_string() == name)
    }

    fn kind_named(kind: PageKind) -> &'static str {
        match kind {
            PageKind::Single => "single",
            PageKind::List => "list",
        }
    }

    #[test]
    fn fixture_urls_classify_as_expected() {
        let mut checked = 0usize;
        let mut wrong = Vec::new();
        for (line_no, line) in CASES.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let fields: Vec<&str> = line.split(',').map(str::trim).collect();
            if fields.len() == 3 && fields[0].eq_ignore_ascii_case("url") {
                continue; // the header row
            }
            if fields.len() != 3 {
                wrong.push(format!(
                    "line {}: expected `url, expect_site, expect_kind`, got {line:?}",
                    line_no + 1
                ));
                continue;
            }
            checked += 1;
            let (url, want_site, want_kind) = (fields[0], fields[1], fields[2]);
            let got = classify(url);
            let as_expected = match (want_site, want_kind, got) {
                ("none", _, None) => want_kind == "none",
                (site, "none", None) => site_named(site).is_some(),
                (_, _, None) => false,
                ("none", _, Some(_)) => false,
                (site, kind, Some(hit)) => {
                    site_named(site) == Some(hit.site) && kind_named(hit.kind) == kind
                }
            };
            if !as_expected {
                let got = match got {
                    None => "none".to_owned(),
                    Some(hit) => format!("{} {}", hit.site, kind_named(hit.kind)),
                };
                wrong.push(format!(
                    "{url}: expected {want_site} {want_kind}, got {got}"
                ));
            }
        }
        assert!(
            wrong.is_empty(),
            "{} case(s) failed:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
        assert!(checked >= 20, "fixture parse lost rows: only {checked}");
    }

    #[test]
    fn dirty_inputs_stay_safe() {
        for url in [
            "",
            "   ",
            "not a url",
            "file:///Users/me/movie.mp4",
            "data:text/html,<video src=\"x.mp4\">",
            "javascript:alert(1)",
            "//www.youtube.com/watch?v=abc",
            "https://[::1]/watch?v=abc",
            "https://www.youtube。com/watch?v=abc",
            "https://münchen.youtube.com/watch?v=abc",
            "https://www.youtube.com/watch",
            "https://www.youtube.com/watch?v=",
            "https://www.youtube.com:/watch?v=abc",
            "https://www.youtube.com@evil.example/watch?v=abc",
            "https://evil.example/watch?v=abc&next=https://www.youtube.com/watch?v=abc",
            "https://www.youtube.com\\@evil.example/watch?v=abc",
            "https://evil.example\\@www.youtube.com/watch?v=abc",
            "https://youtu.be/",
            "https://youtu.be/@somehandle",
        ] {
            assert_eq!(classify(url), None, "{url:?} must not classify");
        }

        let single_youtube = Some(SiteHit {
            site: Site::Youtube,
            kind: PageKind::Single,
        });
        // Credentials are ignored, and cannot swap the host out.
        assert_eq!(
            classify("https://user:pass@www.youtube.com/watch?v=abc"),
            single_youtube
        );
        // Uppercase host, fragment, surrounding whitespace, explicit port
        // and the root FQDN dot are all normal spellings of the same page.
        for url in [
            "  https://WWW.YOUTUBE.COM/watch?v=abc#t=10  ",
            "http://www.youtube.com:443/watch?v=abc",
            "https://www.youtube.com./watch?v=abc",
        ] {
            assert_eq!(classify(url), single_youtube, "{url:?}");
        }
        // A punycode label is still a www.youtube.com subdomain.
        assert_eq!(
            classify("https://xn--mnchen-3ya.youtube.com/watch?v=abc").map(|hit| hit.site),
            Some(Site::Youtube)
        );
    }

    #[test]
    fn list_and_profile_pages_never_open_the_download_panel() {
        // The plan's guard (Task 4 Step 3): a playlist is not a single
        // item, and neither is a channel, profile, tag or home page.
        for url in [
            "https://www.youtube.com/playlist?list=PL1",
            "https://www.youtube.com/@channel",
            "https://www.youtube.com/channel/UCabc",
            "https://www.youtube.com/",
            "https://www.tiktok.com/tag/cats",
            "https://x.com/home",
            "https://www.instagram.com/explore/tags/cats/",
            // A story *reel* is a list; a specific story item (three path
            // segments) is one thing and is classified as such, so the guard
            // keeps the reel's shape and not the item's.
            "https://www.instagram.com/stories/someuser/",
            "https://www.twitch.tv/foo",
            "https://www.twitch.tv/foo/videos",
            "https://vimeo.com/channels/staffpicks",
            "https://vimeo.com/groups/123",
            "https://vimeo.com/groups/staffpicks",
            "https://vimeo.com/album/12345/embed",
            "https://vimeo.com/staffuser",
            "https://vimeo.com/staffuser/likes",
            "https://vimeo.com/watchlater",
            "https://www.reddit.com/r/rust/",
        ] {
            assert!(
                classify(url).is_none(),
                "{url} must not open the download panel"
            );
            assert!(
                site_for_url(url).is_some(),
                "{url} is still a whitelisted site; only the A-type card may use it"
            );
        }
    }

    #[test]
    fn aliases_resolve_to_one_site() {
        for url in [
            "https://www.youtube.com/watch?v=x",
            "https://m.youtube.com/watch?v=x",
            "https://music.youtube.com/watch?v=x",
            "https://youtu.be/x",
        ] {
            assert_eq!(
                classify(url).map(|hit| hit.site),
                Some(Site::Youtube),
                "{url}"
            );
        }
        for url in [
            "https://x.com/foo/status/1",
            "https://twitter.com/foo/status/1",
            "https://mobile.twitter.com/foo/status/1",
        ] {
            assert_eq!(
                classify(url).map(|hit| hit.site),
                Some(Site::Twitter),
                "{url}"
            );
        }
        // Look-alike domains are not whitelisted (spec §7.1).
        for url in [
            "https://notyoutube.com/watch?v=x",
            "https://youtube.com.evil.example/watch?v=x",
            "https://evil.example/watch?v=x",
        ] {
            assert_eq!(classify(url), None, "{url}");
        }
    }

    #[test]
    fn oembed_templates_cover_only_the_four_endpoint_sites() {
        assert_eq!(
            oembed_template(Site::Youtube),
            Some("https://www.youtube.com/oembed?url={url}&format=json")
        );
        assert_eq!(
            oembed_template(Site::Tiktok),
            Some("https://www.tiktok.com/oembed?url={url}")
        );
        assert_eq!(
            oembed_template(Site::Twitter),
            Some("https://publish.twitter.com/oembed?url={url}")
        );
        assert_eq!(
            oembed_template(Site::Vimeo),
            Some("https://vimeo.com/api/oembed.json?url={url}")
        );
        for site in [Site::Instagram, Site::Twitch, Site::Reddit] {
            assert_eq!(oembed_template(site), None, "{site}");
        }
        for site in Site::ALL {
            if let Some(template) = oembed_template(site) {
                assert!(template.contains("{url}"), "{site} template lost {{url}}");
            }
        }
    }

    #[test]
    fn display_names_are_stable_lowercase() {
        let names = [
            "youtube",
            "tiktok",
            "twitter",
            "instagram",
            "twitch",
            "vimeo",
            "reddit",
        ];
        for (site, name) in Site::ALL.into_iter().zip(names) {
            assert_eq!(site.to_string(), name);
        }
    }

    #[test]
    fn single_selector_hosts_agree_with_the_free_sites() {
        let expected = ["youtube.com", "tiktok.com", "x.com"];
        let hosts = single_selector_hosts();
        assert_eq!(hosts, expected);
        // One canonical domain per free Site: adding a site to the README
        // list without making it free (or the reverse) breaks here.
        assert_eq!(hosts.len(), Site::FREE.len());
        for (host, site) in hosts.iter().zip(Site::FREE) {
            assert_eq!(
                site_for_url(&format!("https://{host}/")),
                Some(site),
                "{host} must resolve back to {site:?}"
            );
            assert_eq!(site.domain(), *host);
        }
        let mut unique = hosts.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), hosts.len(), "selector hosts repeat");
    }

    #[test]
    fn every_site_home_url_resolves_back_to_that_site() {
        for site in Site::ALL {
            let url = site.home_url();
            assert_eq!(
                url,
                format!("https://{}", site.domain()),
                "the home page is the site's own domain"
            );
            assert_eq!(
                site_for_url(&url),
                Some(site),
                "{url} must resolve back to {site:?}"
            );
        }
    }

    #[test]
    fn the_pro_sites_never_classify_and_are_always_recognised() {
        // The four pro sites stay in the table (their marks, their B card)
        // but no page shape on them is a download target here (spec §7.1).
        for site in Site::ALL.into_iter().filter(|site| !site.is_free()) {
            for url in [
                site.home_url(),
                format!("https://{}/watch?v=abc", site.domain()),
                format!("https://{}/123456", site.domain()),
            ] {
                assert_eq!(classify(&url), None, "{url} must not classify");
                assert_eq!(
                    site_for_url(&url),
                    Some(site),
                    "{url} is still a recognised site for the card split"
                );
            }
        }
        assert!(Site::FREE.iter().all(|site| site.is_free()));
        assert_eq!(Site::FREE.len() + 4, Site::ALL.len());
    }
}
