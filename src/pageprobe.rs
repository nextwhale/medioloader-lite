// SPDX-License-Identifier: GPL-3.0-only
//! The page media probe: the script injected into every tab, and the Rust side
//! of its counting rule (spec §8.1.2, plan Task 12).
//!
//! The number on the promo card has to be honest, so there is exactly one
//! counting rule, in [`distinct_keys`]: a stream is a `registrable domain + path`
//! pair (query, fragment and port stripped) whose last path segment ends in one
//! of the container extensions spec §8.1.2 lists, and the pieces of an adaptive
//! title — one `init.mp4` per representation, one level playlist per rendition —
//! fold onto the manifest that owns their directory ([`fold_manifests`]). Without
//! the fold a **single** DASH video counts as four and the threshold stops
//! meaning "more than one title". `assets/probe.js` collects candidates and
//! dedups them by exact origin+path only to stay memory-bounded; the
//! registrable-domain collapse and the fold happen here, with `psl` — the same
//! key spec §8.1.4 counts a promo seen against, which is why
//! [`root_host_of`] is public: a page must not be able to spend its daily budget
//! under one name and be marked seen under another. The script has no public
//! suffix list and must not fake one; two approximations of "close enough" is
//! how the card's number stops agreeing with `promoSeen`.
//!
//! Nothing leaves the machine. The script reads only what the page itself can see
//! — media elements, the resource timeline — and posts one JSON string to
//! `window.nsh` (spec §8.4). It **replaces no page function**: the probe is
//! observation only, because a `Proxy` over a native function is still a
//! distinguishable object and on JavaScriptCore `String(proxy)` answers
//! `function ProxyObject() { [native code] }` — the engine's internal class name,
//! a stronger fingerprint than the missing name it degrades to in V8. There is no
//! way to look like a native function from inside a page, so the probe does not
//! try; it does not need to be disguised, only absent, and it is absent from
//! every property a site can read.
//!
//! It also runs **only in the top frame** (`if (W.top !== W) return;`). nsh's
//! injection scope differs per platform — macOS `forMainFrameOnly: YES`, Linux
//! `UserContentInjectedFrames::TopFrame`, Windows `AddScriptToExecuteOnDocument-
//! Created` which reaches subframes too — and the payload carries no frame
//! identity, so an unguarded script would let a subframe's empty snapshot replace
//! the main frame's count on Windows. That is the cross-platform consistency
//! precondition for everything in this module: one document, one report stream,
//! the frame the user is looking at.
//!
//! A player that mounts its MediaSource only when the user presses play never
//! produces a new candidate URL, so the MSE signal itself has to re-trigger the
//! report; see the `probe-lazy.html` fixture, which pins the second snapshot.

use serde::Deserialize;

/// The script, injected twice: before any page content runs, so it is watching
/// when the page asks for its first manifest, and again once the page has
/// loaded.
///
/// It is idempotent and phase-aware (it keeps its state on `window` under a
/// non-enumerable symbol and reads `document.readyState`), which is why one
/// source covers both nsh slots — `injected_java_script_before_content` and
/// `injected_java_script`. It installs no replacements at all, only listeners
/// and one observer, so a second pass cannot double-wrap anything and there is
/// nothing for a site to detect.
///
/// Turning the probe off is the caller's decision, not the script's: pass an
/// empty string to both slots (Task 14/15) and nothing runs. There is deliberately
/// no in-page kill switch — a flag on `window` would be exactly the marker an
/// anti-bot script looks for, and it would let a page silence the probe that is
/// telling Rust whether to show it a card.
pub const INJECT_BEFORE: &str = include_str!("../assets/probe.js");

/// The after-content slot's script: the same text. On a fast page the `load`
/// event is already behind it by the time this pass runs, and the script
/// reports immediately rather than waiting for an event that will never come.
pub const INJECT_AFTER: &str = INJECT_BEFORE;

/// The two injected scripts, in the order the webview slots want them:
/// `(before_content, after_load)`. **This is the only injection exit callers use**
/// (Task 14/15): both are empty when `cfg::PAGE_PROBE_ENABLED` is off, which is the
/// only way that switch has an effect — an empty script is nothing to execute, and
/// the page is left exactly as its site shipped it.
///
/// A shell that reads [`INJECT_BEFORE`] / [`INJECT_AFTER`] directly has no off
/// position, so the constants stay module-internal documentation of what `injection`
/// returns when the probe is on.
pub fn injection() -> (&'static str, &'static str) {
    injection_for(crate::cfg::PAGE_PROBE_ENABLED)
}

/// The switch split out from the constant so both positions are testable:
/// `PAGE_PROBE_ENABLED` is `pub const`, and an `if` no test can flip is a claim
/// rather than a capability.
fn injection_for(enabled: bool) -> (&'static str, &'static str) {
    if enabled {
        (INJECT_BEFORE, INJECT_AFTER)
    } else {
        ("", "")
    }
}

/// How many distinct candidates one page may contribute. The script stops
/// adding past this and says so; Rust applies the same ceiling to a page that
/// ignores it. Both are bounds on the **candidate list**, not on `streams`:
/// after the fold, a page that saturated the list can hold two titles.
///
/// 500 because the decision it feeds is `streams >= 3`: a page with 500
/// container-level media URLs is already past any doubt, and 500 short URL
/// strings are a few tens of kilobytes of JSON per report — while the set is
/// what bounds memory on a tab left open for a day of SPA navigation, where
/// the *real* number of requests (hundreds of segment fetches per video) is
/// unbounded.
pub const MAX_CANDIDATES: usize = 500;

/// How many sample paths a report keeps, for logs and for the S7 calibration
/// notes (plan Task 12 Step 3).
pub const MAX_SAMPLES: usize = 5;

/// The containers and manifests that mean "there is a stream here"
/// (spec §8.1.2). Deliberately a whitelist: `.ts`, `.m4s` and friends are
/// HLS/DASH *segments*, and one title fetches 40+ of them, so counting them
/// would read "detected 200 videos" on every site and make the card's number
/// meaningless. A blacklist of segment names could never catch up with every
/// sharding scheme; an unlisted extension is simply not a stream.
const MEDIA_EXTENSIONS: &[&str] = &[
    "m3u8", "mpd", "mp4", "webm", "mkv", "mov", "flv", "m4a", "mp3", "aac", "opus",
];

/// Longest candidate worth parsing. Real media URLs run to a few hundred
/// bytes; the ceiling keeps a hostile page from turning the report path into
/// a scan over megabytes.
const MAX_ENTRY_BYTES: usize = 4096;

/// Longest payload worth deserialising at all: [`MAX_CANDIDATES`] entries of
/// [`MAX_ENTRY_BYTES`] plus JSON punctuation, rounded up. `serde_json` allocates
/// the whole array *before* this module sees it, so this is the only ceiling that
/// actually bounds what a page can make the app hold and parse — a 200k-entry
/// payload costs 125 ms of the app's thread if it is let through the door.
///
/// The headroom is measured, not guessed: the largest **honest** report (500
/// entries of 4,092 bytes — [`MAX_ENTRY_BYTES`] minus the scheme, host and
/// extension that make it a URL) is 2,048,912 bytes, so this gate clears it by
/// **15,088 bytes**. That margin is why raising [`MAX_ENTRY_BYTES`] is not a free
/// edit: 31 more bytes per entry would put the honest maximum at the gate, where
/// a legitimate 500-entry page starts being refused.
/// `the_gate_leaves_room_for_an_honest_report` measures the pair.
const MAX_MESSAGE_BYTES: usize = MAX_CANDIDATES * (MAX_ENTRY_BYTES + 32);

/// The two extensions that name a *manifest*: an adaptive title's entry point,
/// and the anchor its init segments and renditions fold onto (see
/// [`fold_manifests`]).
const MANIFEST_EXTENSIONS: &[&str] = &["m3u8", "mpd"];

/// What the page reported. `streams` is the card's number (spec §8.1.2, §8.2);
/// the rest is evidence for the log, for the S7 calibration, and for the shell's
/// own question "which page is this about".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProbeReport {
    /// Distinct media streams the **current view** of the page holds — not the whole
    /// document: the script demotes its candidates when an in-page navigation changes
    /// the address (R14), so numbers measured on one view can never be re-posted as
    /// the answer for the next one.
    pub streams: usize,
    /// Up to [`MAX_SAMPLES`] paths, first-seen order, so a wrong number can be
    /// traced to the URL that produced it.
    pub samples: Vec<String>,
    /// A MediaSource-backed (MSE) player was seen: its video is a `blob:` stream,
    /// which the extension whitelist cannot describe.
    pub has_blob: bool,
    /// The candidate list hit [`MAX_CANDIDATES`]: the page posted more distinct media
    /// URLs than this report carries, and the count stopped moving. It is *not* a
    /// claim that `streams` is a lower bound — after the fold, 500 candidates can be
    /// two titles — and a payload too big to read at all is not reported here either:
    /// [`on_message`] answers `None` for that.
    pub truncated: bool,
    /// `location.href` at the moment the page posted, **verbatim**: not lowercased,
    /// not stripped of query or fragment, not normalised in any way. The shell
    /// compares it against the tab's own url string, so this module must not touch it
    /// — a second, different normalisation is how every honest report ends up looking
    /// like it came from another page.
    pub href: String,
}

/// The schema `assets/probe.js` speaks in its `v` field; **bumped to 2 when the
/// payload gained `href`**.
///
/// Script and Rust ship in the same package, so they move together in normal use.
/// The version exists for the hand-edited or half-merged case: `Wire` is
/// `deny_unknown_fields`, so an old script with a new reader (or the reverse) does not
/// deserialise at all, and [`on_message`] answers `None` — the shell keeps what it had
/// instead of recording a page as "measured, zero streams".
pub const PROBE_VERSION: u8 = 2;

/// The wire format of `assets/probe.js`: `{v, href, candidates, hasBlob, truncated}`.
/// Unknown fields are rejected and missing ones read as empty, so a renamed or
/// foreign payload counts as nothing rather than as something.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
struct Wire {
    v: u8,
    href: String,
    candidates: Vec<String>,
    has_blob: bool,
    truncated: bool,
}

/// Parse one `window.nsh.postMessage` payload, or say that it said nothing.
///
/// `None` is the answer for every input this side cannot read — empty, `null`, not
/// JSON, wrong shapes, a foreign `v`, a list of non-strings, a payload too big to
/// want — and it is deliberately **not** the zero report: the shell writes a tab's
/// badge state only on `Some`, so a page that calls `window.nsh.postMessage("hi")`
/// cannot extinguish its own badge opportunity. Dirty input never panics; this runs on
/// the app's thread over data the page controls.
pub fn on_message(json: &str) -> Option<ProbeReport> {
    // The byte gate is the only ceiling here that bounds *memory*: by the time this
    // function has a `Wire`, `from_str` has allocated the whole array, so size has to
    // be refused at the door. Everything below it bounds counting.
    if json.len() > MAX_MESSAGE_BYTES {
        return None;
    }
    let Ok(wire) = serde_json::from_str::<Wire>(json) else {
        return None;
    };
    if wire.v != PROBE_VERSION {
        return None;
    }
    // `from_str` has already allocated the array, so this slice is a bound on the
    // *work*; the break inside `distinct_keys` is the bound on the count.
    let scanned = &wire.candidates[..wire.candidates.len().min(MAX_CANDIDATES)];
    let streams = distinct_keys(scanned);
    let keys = streams.keys;
    Some(ProbeReport {
        streams: keys.len(),
        samples: keys
            .iter()
            .take(MAX_SAMPLES)
            .map(|key| path_of(key).to_string())
            .collect(),
        has_blob: wire.has_blob || keys.iter().any(|key| key.starts_with("blob:")),
        truncated: wire.truncated
            || wire.candidates.len() > MAX_CANDIDATES
            || streams.candidates >= MAX_CANDIDATES,
        href: wire.href,
    })
}

/// How many distinct streams a page's candidate URLs amount to. The counting
/// rule on its own, so the table in plan Task 12 Step 1 is testable without a
/// webview: entries are the absolute media URLs the script would have posted.
/// Like [`on_message`] it stops at [`MAX_CANDIDATES`], so a caller cannot grow
/// this by handing it a longer list.
pub fn dedup_count(entries: &[String]) -> usize {
    distinct_keys(entries).keys.len()
}

/// The whole rule, in one function on purpose: `on_message` and `dedup_count`
/// must not be able to drift into two answers to "how many streams".
fn distinct_keys(entries: &[String]) -> Streams {
    let mut keys: Vec<String> = Vec::new();
    // A set beside the vector rather than a linear `contains`: 500 candidates of up
    // to [`MAX_ENTRY_BYTES`] is ~125k comparisons of kilobyte strings per message,
    // on the app's thread, and the page decides how many messages to send. The
    // vector keeps first-seen order (`fold_manifests` anchors on it); the set only
    // answers membership.
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for entry in entries {
        if keys.len() >= MAX_CANDIDATES {
            break;
        }
        let Some(key) = dedup_key(entry) else {
            continue;
        };
        if seen.insert(key.clone()) {
            keys.push(key);
        }
    }
    let candidates = keys.len();
    Streams {
        keys: fold_manifests(&keys),
        candidates,
    }
}

/// The counting rule's answer: the folded stream keys, and how many distinct
/// candidates they were folded from. Only the second number can saturate at
/// [`MAX_CANDIDATES`], which is why `ProbeReport::truncated` reads it and not
/// the length of `keys`.
struct Streams {
    keys: Vec<String>,
    candidates: usize,
}

/// Fold an adaptive title's pieces onto its manifest (spec §8.1.2).
///
/// Why this exists: one DASH video is a `.mpd` plus **one `init.mp4` per
/// representation**, and those inits sit in directories *below* the manifest
/// (`/streams/9/video/init.mp4`, `/streams/9/audio/init.mp4`), so they are
/// descendants rather than siblings of it. The extension whitelist cannot tell
/// an init segment from a progressive file, so without this fold a **single**
/// video counts as four and `cfg::PROMO_MIN_STREAMS` stops meaning "more than
/// one title" — a blog that embeds one dash.js player would open a card.
/// Measured: dash-single 4 → 2, twenty representations 22 → 2, hls.js level
/// playlists 4 → 2.
///
/// The rule, in the order it is applied:
/// 1. every manifest ([`MANIFEST_EXTENSIONS`]) is a title of its own;
/// 2. anything else joins a manifest whose **directory is a prefix** of its
///    path, within the same registrable domain;
/// 3. a manifest nested *under* another manifest's directory joins it — that is
///    what an hls.js level playlist is;
/// 4. **sibling manifests in one directory stay separate titles**: three
///    `.m3u8` files in one folder are three videos, which is the plan's
///    `three_m3u8_paths_are_three_streams` row, and the reason "the whole domain
///    is one stream" is not an acceptable shortcut for rule 2;
/// 5. a `blob:` is never folded: it is the MediaSource a manifest is *played
///    through*, not a file in a directory layout, and the fixture numbers are
///    calibrated with it counted.
///
/// Two consequences worth stating because they are the rule, not accidents:
///
/// - Init segments served from a **different registrable domain** than their
///   manifest (a CDN split) stay over-counted. Merging across domains by path
///   prefix would fuse two unrelated sites whose layouts happen to match, which
///   is the worse error. Listed in the notes as the residual to watch on real
///   sites.
/// - A manifest at the **root** of a host anchors `/`, which is a prefix of
///   every path there, so it absorbs that domain's other files. Pinned by the
///   `root-anchor` row of the acceptance table; if a real site ever shows that
///   to be wrong, the fix is to require a non-root directory, not to loosen
///   rules 2 to 4.
fn fold_manifests(keys: &[String]) -> Vec<String> {
    // (host, directory, is a manifest) for every key, in first-seen order.
    let parts: Vec<(&str, &str, bool)> = keys
        .iter()
        .map(|key| {
            let slash = key.find('/').unwrap_or(key.len());
            let (host, path) = (&key[..slash], &key[slash..]);
            let directory = match path.rfind('/') {
                Some(deeper) => &path[..=deeper],
                None => "/",
            };
            (
                host,
                directory,
                !host.starts_with("blob:") && is_manifest(path),
            )
        })
        .collect();
    if !parts.iter().any(|(_, _, manifest)| *manifest) {
        return keys.to_vec();
    }
    let mut kept: Vec<String> = Vec::with_capacity(keys.len());
    for (index, (host, directory, is_title)) in parts.iter().enumerate() {
        let folded = !host.starts_with("blob:")
            && parts
                .iter()
                .enumerate()
                .any(|(here, (anchor, anchor_dir, manifest))| {
                    *manifest
                        && here != index
                        && anchor == host
                        && directory.starts_with(anchor_dir)
                        && !(*is_title && directory == anchor_dir)
                });
        if !folded {
            kept.push(keys[index].clone());
        }
    }
    kept
}

/// The key two candidate URLs share when they are the same stream:
/// `registrable domain + path`, query and fragment stripped, `blob:` marked
/// so an MSE stream never merges with a fetched file of the same name.
/// `None` for anything that is not a stream signal.
fn dedup_key(entry: &str) -> Option<String> {
    let entry = entry.trim();
    // A control character survives neither a URL nor a log line: the report
    // path is the only place a page can put text into this app's output, so a
    // candidate carrying one is a page trying to forge a sample, not a stream.
    if entry.is_empty() || entry.len() > MAX_ENTRY_BYTES || entry.chars().any(char::is_control) {
        return None;
    }
    if let Some(inner) = entry.strip_prefix("blob:") {
        return blob_key(inner.trim());
    }
    let (host, path) = split_url(entry)?;
    if !has_media_extension(path) {
        return None;
    }
    Some(format!("{}{}", registrable(host), path))
}

/// A `blob:` URL is a MediaSource, and one MediaSource is one stream
/// (spec §8.1.2). There is no extension to match — the identity is the
/// origin plus the uuid.
fn blob_key(inner: &str) -> Option<String> {
    match split_url(inner) {
        Some((host, path)) => Some(format!("blob:{}{}", registrable(host), path)),
        // `blob:null/<uuid>` from a sandboxed frame: no origin to peel, but
        // the uuid is unique per MediaSource, and dropping these would hide
        // every stream behind an opaque origin.
        None if inner.contains('/') => Some(format!("blob:{inner}")),
        None => None,
    }
}

/// `host` lowercased and collapsed to its registrable domain (eTLD+1), falling
/// back to the whole host where the public suffix list has nothing to peel (an
/// IP literal, `localhost`, a bare suffix).
///
/// **The argument must be a bare hostname**: not a URL, and not an authority —
/// `example.com:8080`, `user@example.com` and `https://example.com` are all
/// answers to a different question and this function returns them unchanged,
/// which would seed `promoSeen` with an entry no card ever matches. Callers
/// holding a URL want [`root_host_of`], which slices first.
///
/// Public because it is the one place this app speaks to the public suffix
/// list: the dedup key of a stream and the `promoSeen` entry of a page must be
/// the same string, or a site spends its daily budget under one name and is
/// marked seen under another (spec §8.1.4).
pub fn registrable(host: &str) -> String {
    let host = host.to_ascii_lowercase();
    if is_ip_literal(&host) {
        return host;
    }
    match psl::domain_str(&host) {
        Some(domain) => domain.to_string(),
        None => host,
    }
}

/// The page URL's host name, **un-folded**: scheme, userinfo, port, query and
/// fragment stripped and the host lowercased — the first half of [`root_host_of`],
/// before the public-suffix step. `None` for anything without an http(s) authority,
/// which includes a `blob:` URL and anything that is not a URL at all.
///
/// Task 13 needs this because its deny list carries host rows as well as
/// registrable-domain rows, and asking only the eTLD+1 can never answer a host row:
/// `apps.apple.com` has to close the App Store page while `tv.apple.com` and
/// `music.apple.com` stay eligible. The host slicing lives here, in one place, so a
/// parser cannot drift from the key `promoSeen` is written under (spec §8.1.4).
pub fn host_of(url: &str) -> Option<String> {
    let (host, _path) = split_url(url.trim())?;
    // The root FQDN dot is trimmed, not kept: `sites::parse` and
    // `DenyList::contains` both trim it, and `psl` returns `example.com.` for it,
    // so leaving it would give one site two `promo_seen` keys, two budget slots,
    // and a card the seen list refuses under only one of the spellings
    // (spec §8.1.4).
    let host = host.to_ascii_lowercase();
    let host = host.trim_end_matches('.');
    if host.is_empty() {
        return None;
    }
    Some(host.to_owned())
}

/// The registrable domain of a page or media URL: [`host_of`], then
/// [`registrable`]. `None` for anything without an http(s) authority.
///
/// This is the entry point Task 13's `promo::root_host(input.url)` calls: handing
/// `registrable` a whole URL is how `promoSeen` ends up with a port, a username or
/// an entire URL in it, and a site gets a fresh budget slot per edge box
/// (spec §8.1.4).
pub fn root_host_of(url: &str) -> Option<String> {
    host_of(url).map(|host| registrable(&host))
}

/// Whether a *bare hostname* is an IP literal rather than a name.
///
/// A bracketed form (`[::1]`) and an all-digit dotted form are the only two a
/// URL authority can carry: an IPv6 address in a URL is always bracketed, so a
/// colon anywhere else means the caller handed over an authority with its port
/// still attached — not an IP, and not a hostname either. Media served straight
/// from a NAS, a camera or a dev server is the case this is here for: the
/// public suffix list's catch-all `*` rule reads `192.168.1.10` as a domain
/// under the suffix `10` and answers `1.10`, which is also its answer for
/// `10.20.1.10`.
pub fn is_ip_literal(host: &str) -> bool {
    host.starts_with('[')
        || host
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
}

/// `(host, path)` of an absolute http(s) URL, with the query and the
/// fragment already cut. Anything else — a schemeless, hostless or
/// non-HTTP URL — is not a media signal.
///
/// Hand-rolled on purpose: the `url` crate is not a dependency of this app,
/// and the input is a URL `assets/probe.js` normalised through the browser's
/// own `URL` parser, so all that is left is slicing an authority off a path.
fn split_url(url: &str) -> Option<(&str, &str)> {
    let sep = url.find("://")?;
    if !url[..sep].eq_ignore_ascii_case("http") && !url[..sep].eq_ignore_ascii_case("https") {
        return None;
    }
    let rest = &url[sep + 3..];
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let tail = &rest[end..];
    let hash = tail.find('#').unwrap_or(tail.len());
    let query = tail[..hash].find('?').unwrap_or(hash);
    let path = if tail[..query].is_empty() {
        "/"
    } else {
        &tail[..query]
    };
    let userinfo = match authority.rfind('@') {
        Some(at) => &authority[at + 1..],
        None => authority,
    };
    let host = if userinfo.starts_with('[') {
        let close = userinfo.find(']')?;
        &userinfo[..=close]
    } else {
        match userinfo.rfind(':') {
            Some(colon) => &userinfo[..colon],
            None => userinfo,
        }
    };
    if host.is_empty() {
        return None;
    }
    Some((host, path))
}

/// The extension of a path's last segment, lowercased comparison aside: only
/// the last segment counts, so `/a.mp4/poster.jpg` is an image, and a name that
/// *is* the dot-extension (`/.mp4`, a hidden file, not a container) has none.
/// The script's `MEDIA_EXT` regex in `assets/probe.js` is the same rule, and the
/// fixtures only look the same on the surface as long as both hold it.
fn path_extension(path: &str) -> Option<&str> {
    let name = path.rsplit('/').next()?;
    let dot = name.rfind('.').filter(|at| *at > 0)?;
    let ext = &name[dot + 1..];
    (!ext.is_empty()).then_some(ext)
}

/// Whether a path names one of the [`MEDIA_EXTENSIONS`] containers: a stream.
fn has_media_extension(path: &str) -> bool {
    path_extension(path).is_some_and(|ext| {
        MEDIA_EXTENSIONS
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

/// Whether a path names a *manifest* rather than a file of media, which is the
/// difference between a title and one piece of a title ([`fold_manifests`]).
fn is_manifest(path: &str) -> bool {
    path_extension(path).is_some_and(|ext| {
        MANIFEST_EXTENSIONS
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

/// The path part of a dedup key, for [`ProbeReport::samples`].
fn path_of(key: &str) -> &str {
    match key.find('/') {
        Some(slash) => &key[slash..],
        None => key,
    }
}
#[cfg(test)]
mod tests {
    use super::{
        MAX_CANDIDATES, MAX_ENTRY_BYTES, MAX_MESSAGE_BYTES, MAX_SAMPLES, PROBE_VERSION,
        ProbeReport, dedup_count, host_of, is_ip_literal, on_message, registrable, root_host_of,
    };

    /// The plan Task 12 Step 1 table takes a list of media URLs.
    fn list(urls: &[&str]) -> Vec<String> {
        urls.iter().map(|u| u.to_string()).collect()
    }

    fn count(urls: &[&str]) -> usize {
        dedup_count(&list(urls))
    }

    /// A payload this side is expected to read. `None` is the answer for dirty input,
    /// and those cases assert on [`on_message`] directly.
    fn parsed(json: &str) -> ProbeReport {
        on_message(json).expect("a well-formed payload must be read")
    }

    /// A candidate list exactly as the script would post it: the media URLs a page
    /// asked for, plus the `blob:` URLs its players mint at runtime.
    fn count_with(urls: &[&str], blobs: &[&str]) -> usize {
        let mut entries = list(urls);
        entries.extend(blobs.iter().map(|blob| blob.to_string()));
        dedup_count(&entries)
    }

    // --- the counting table (plan Task 12 Step 1; spec §8.1.2) ---

    #[test]
    fn three_m3u8_paths_are_three_streams() {
        assert_eq!(
            count(&[
                "https://cdn.example.com/v/1/master.m3u8",
                "https://cdn.example.com/v/2/master.m3u8",
                "https://cdn.example.com/v/3/master.m3u8",
            ]),
            3
        );
    }

    #[test]
    fn one_signed_m3u8_requested_five_times_is_one_stream() {
        assert_eq!(
            count(&[
                "https://cdn.example.com/v/1/master.m3u8?token=a",
                "https://cdn.example.com/v/1/master.m3u8?token=b",
                "https://cdn.example.com/v/1/master.m3u8?token=c",
                "https://cdn.example.com/v/1/master.m3u8?token=d",
                "https://cdn.example.com/v/1/master.m3u8?token=e",
            ]),
            1,
            "a refreshed signing token is not a new video"
        );
    }

    #[test]
    fn an_mpd_and_its_ts_segments_are_one_stream() {
        let mut urls = vec!["https://cdn.example.com/dash/manifest.mpd".to_string()];
        for i in 0..40 {
            urls.push(format!(
                "https://cdn.example.com/dash/seg-{i:04}.ts?sig={i}"
            ));
        }
        assert_eq!(
            dedup_count(&urls),
            1,
            "one HLS/DASH title is 40+ segment requests; counting them would \
             turn every site into \"detected 200 videos\""
        );
    }

    #[test]
    fn m4s_segments_are_not_streams() {
        let mut urls: Vec<String> = (0..60)
            .map(|i| format!("https://cdn.example.com/frag/{i}.m4s"))
            .collect();
        urls.push("https://cdn.example.com/movie.mp4".to_string());
        assert_eq!(dedup_count(&urls), 1);
    }

    #[test]
    fn one_blob_url_is_one_stream() {
        assert_eq!(
            count(&[
                "blob:https://player.example.com/6b1c-2f3d",
                "blob:https://player.example.com/6b1c-2f3d",
                "blob:https://player.example.com/6b1c-2f3d",
            ]),
            1,
            "the same MediaSource read through three signals is one stream"
        );
    }

    #[test]
    fn cdn_subdomains_sharing_a_path_are_one_stream() {
        assert_eq!(
            count(&[
                "https://a.cdn.example.com/movie.mp4",
                "https://b.cdn.example.com/movie.mp4",
            ]),
            1,
            "edge boxes are one host once collapsed to the registrable domain \
             (the same key §8.1.4 counts a promo seen against)"
        );
    }

    #[test]
    fn images_styles_and_scripts_are_not_streams() {
        assert_eq!(
            count(&[
                "https://static.example.com/logo.jpg",
                "https://static.example.com/cover.jpeg",
                "https://static.example.com/app.css",
                "https://static.example.com/app.js",
                "https://static.example.com/font.woff2",
                "https://static.example.com/data.json",
            ]),
            0
        );
    }

    #[test]
    fn empty_null_and_broken_json_report_zero() {
        for dirty in [
            "",
            "null",
            "0",
            "\"https://x/a.mp4\"",
            "[1,2]",
            "{",
            "{\"candidates\":null}",
            "{\"candidates\":\"https://x/a.mp4\"}",
            "{\"candidates\":[1,2]}",
            "{}",
            "[]",
        ] {
            assert!(
                on_message(dirty).is_none(),
                "{dirty:?} is not a report; it must be None, not panic and not a zero report"
            );
        }
    }

    // --- the dedup key, in detail ---

    #[test]
    fn query_and_fragment_are_not_part_of_a_stream() {
        assert_eq!(
            count(&[
                "https://cdn.example.com/v/a.mp4?x=1#t=10",
                "https://cdn.example.com/v/a.mp4#t=20",
                "https://cdn.example.com/v/a.mp4",
            ]),
            1
        );
    }

    #[test]
    fn the_registrable_domain_is_the_key_task_13_needs_to_share() {
        assert_eq!(registrable("a.cdn.Example.COM"), "example.com");
        assert_eq!(registrable("edge-1.a.example.co.uk"), "example.co.uk");
        assert_eq!(registrable("localhost"), "localhost");
        assert_eq!(registrable("127.0.0.1"), "127.0.0.1");
        assert_eq!(registrable("[::1]"), "[::1]");
    }

    #[test]
    fn two_ip_hosts_are_two_streams() {
        // Asked for a registrable domain, the public suffix list's catch-all
        // rule answers `1.10` for both hosts below (it reads the last label as
        // the suffix): a NAS and a camera collapsed into one site, and one
        // promo-seen entry spent for both.
        assert_eq!(
            count(&[
                "http://192.168.1.10/video/a.mp4",
                "http://10.20.1.10/video/a.mp4",
            ]),
            2
        );
    }

    #[test]
    fn the_key_uses_the_public_suffix_not_the_last_two_labels() {
        // A hand-rolled "last two labels" shortcut reads `co.uk` as the
        // registrable domain of both hosts below and would call this one
        // stream. `psl` is the point of the dependency.
        assert_eq!(
            count(&[
                "https://video.a.example.co.uk/x.mp4",
                "https://video.b.other.co.uk/x.mp4",
            ]),
            2,
            "two organisations under one public suffix are two sites"
        );
        assert_eq!(
            count(&[
                "https://edge-1.a.example.co.uk/x.mp4",
                "https://edge-2.a.example.co.uk/x.mp4",
            ]),
            1
        );
    }

    #[test]
    fn a_port_or_userinfo_does_not_split_a_stream() {
        assert_eq!(
            count(&[
                "https://cdn.example.com:8443/v/a.mp4",
                "https://user:pw@cdn.example.com/v/a.mp4",
                "https://cdn.example.com/v/a.mp4",
            ]),
            1
        );
    }

    #[test]
    fn the_host_is_case_insensitive_and_the_path_is_not() {
        assert_eq!(
            count(&[
                "https://CDN.Example.COM/V/A.M3U8",
                "https://cdn.example.com/V/A.M3U8",
            ]),
            1,
            "hosts fold, paths do not"
        );
        assert_eq!(
            count(&[
                "https://cdn.example.com/v/a.mp4",
                "https://cdn.example.com/v/A.mp4",
            ]),
            2,
            "a path is case-sensitive: these are two files"
        );
    }

    #[test]
    fn the_extension_whitelist_is_exactly_the_specs_list() {
        // spec §8.1.2: eleven container/manifest extensions, nothing else.
        for ext in [
            "m3u8", "mpd", "mp4", "webm", "mkv", "mov", "flv", "m4a", "mp3", "aac", "opus",
        ] {
            assert_eq!(
                count(&[&format!("https://cdn.example.com/v/a.{ext}")]),
                1,
                ".{ext} is on the whitelist"
            );
        }
        // Segments and near-misses are not: one HLS title emits 40+ of them.
        for ext in [
            "ts", "m4s", "ogg-seg", "m4v", "mp2t", "m3u8x", "avi", "wmv", "mpd.json", "jpg",
        ] {
            assert_eq!(
                count(&[&format!("https://cdn.example.com/v/a.{ext}")]),
                0,
                ".{ext} is not on the whitelist"
            );
        }
    }

    #[test]
    fn an_extension_only_directory_or_no_extension_is_not_a_stream() {
        assert_eq!(
            count(&[
                "https://cdn.example.com/v/a.mp4/thumbnail.jpg",
                "https://cdn.example.com/play/123456",
                "https://cdn.example.com/videoplayback",
                "https://cdn.example.com/.mp4",
            ]),
            0,
            "extensionless streaming endpoints are not counted; that is the \
             cost of a whitelist with no site table (spec §8.1.2)"
        );
    }

    #[test]
    fn dirty_candidates_are_skipped_not_panicked() {
        assert_eq!(
            count(&[
                "",
                "   ",
                "not a url",
                "https://",
                "https:///a.mp4",
                "ftp://cdn.example.com/a.mp4",
                "data:video/mp4;base64,AAAA",
                "javascript:void(0)",
                "//cdn.example.com/a.mp4",
                "\u{1f300}.mp4",
                &format!("https://cdn.example.com/{}.mp4", "a".repeat(9000)),
            ]),
            0,
            "a page can post anything through window.nsh; nothing but a real \
             http(s) media URL becomes a stream"
        );
    }

    #[test]
    fn a_blob_without_an_origin_still_counts() {
        // Sandboxed frames get `blob:null/<uuid>`; dropping them would hide
        // the whole page behind an opaque origin.
        assert_eq!(
            count(&[
                "blob:null/6b1c-2f3d",
                "blob:null/6b1c-2f3d",
                "blob:null/9a8b-1111",
            ]),
            2
        );
        assert!(parsed(&message(&["blob:null/6b1c-2f3d"])).has_blob);
    }

    // --- the report ---

    fn message(candidates: &[&str]) -> String {
        let owned: Vec<String> = candidates.iter().map(|c| c.to_string()).collect();
        payload(&owned)
    }

    /// A payload shaped exactly like the one `assets/probe.js` posts.
    fn payload(candidates: &[String]) -> String {
        serde_json::json!({ "v": PROBE_VERSION, "candidates": candidates }).to_string()
    }

    #[test]
    fn samples_are_at_most_five_paths_in_first_seen_order() {
        let urls: Vec<String> = (0..9)
            .map(|i| format!("https://cdn.example.com/v/{i}/master.m3u8?sig={i}"))
            .collect();
        let report = parsed(&payload(&urls));
        assert_eq!(report.streams, 9);
        assert_eq!(
            report.samples,
            vec![
                "/v/0/master.m3u8".to_string(),
                "/v/1/master.m3u8".to_string(),
                "/v/2/master.m3u8".to_string(),
                "/v/3/master.m3u8".to_string(),
                "/v/4/master.m3u8".to_string(),
            ],
            "the card shows the number, the log shows where it came from"
        );
        assert_eq!(MAX_SAMPLES, report.samples.len());
    }

    #[test]
    fn a_second_identical_report_does_not_add_streams() {
        // The script posts a full snapshot of the page lifetime every time;
        // Rust replaces, never sums. Summing is what would make three videos
        // watched in one SPA session read as 100+ streams.
        let json = message(&[
            "https://cdn.example.com/v/1/master.m3u8",
            "https://cdn.example.com/v/2/master.m3u8",
        ]);
        let once = parsed(&json);
        let twice = parsed(&json);
        assert_eq!(once, twice);
        assert_eq!(twice.streams, 2);
        assert_eq!(parsed(&message(&[])).streams, 0);
    }

    #[test]
    fn a_page_cannot_blow_the_candidate_cap() {
        let urls: Vec<String> = (0..(MAX_CANDIDATES + 500))
            .map(|i| format!("https://cdn.example.com/v/{i}.mp4"))
            .collect();
        let report = parsed(&payload(&urls));
        assert_eq!(
            report.streams, MAX_CANDIDATES,
            "the count is capped, so a page cannot grow this vector"
        );
        assert!(report.truncated, "and the cap says so");
    }

    #[test]
    fn dedup_count_itself_stops_at_the_ceiling() {
        // The rule Task 13 tests with is the one that is capped; an uncapped
        // twin would be a second counting rule.
        let urls: Vec<String> = (0..(MAX_CANDIDATES * 2))
            .map(|i| format!("https://cdn.example.com/v/{i}.mp4"))
            .collect();
        assert_eq!(dedup_count(&urls), MAX_CANDIDATES);
        assert_eq!(dedup_count(&urls[..3]), 3);
    }

    #[test]
    fn has_blob_comes_from_the_page_or_from_the_urls() {
        let from_page = parsed(
            &serde_json::json!({
                "v": PROBE_VERSION,
                "candidates": ["https://cdn.example.com/a.m3u8"],
                "hasBlob": true,
            })
            .to_string(),
        );
        assert!(
            from_page.has_blob,
            "the page's own MSE flag is a signal on its own"
        );
        let from_urls = parsed(&message(&["blob:https://p.example.com/uuid"]));
        assert!(from_urls.has_blob);
        let none = parsed(&message(&["https://cdn.example.com/a.mp4"]));
        assert!(!none.has_blob);
    }

    #[test]
    fn a_report_with_no_streams_is_the_zero_value() {
        assert_eq!(
            parsed(&message(&["https://cdn.example.com/app.js"])),
            ProbeReport {
                streams: 0,
                samples: vec![],
                has_blob: false,
                truncated: false,
                href: String::new(),
            }
        );
    }

    #[test]
    fn the_report_carries_the_pages_address_verbatim() {
        // Task 14 compares this against the tab's own url string, so normalising
        // here (lowercasing, stripping the query or the fragment) would make every
        // honest report look like it came from another page — and the shell would
        // drop all of them.
        let json = serde_json::json!({
            "v": PROBE_VERSION,
            "href": "https://WWW.Example.COM:8443/Watch?v=AbC&t=1#frag",
            "candidates": ["https://cdn.example.com/a.mp4"],
        });
        let addressed = parsed(&json.to_string());
        assert_eq!(
            addressed.href, "https://WWW.Example.COM:8443/Watch?v=AbC&t=1#frag",
            "not lowercased, not stripped, not re-encoded"
        );
        assert_eq!(addressed.streams, 1, "and the rest still reads");
        // A payload with no address is still a report; this module does not invent
        // one, and the shell's comparison drops it.
        assert_eq!(parsed(&message(&[])).href, "");
    }

    #[test]
    fn a_payload_from_another_schema_is_no_media() {
        for v in [0, 1, 255] {
            let json =
                serde_json::json!({ "v": v, "candidates": ["https://cdn.example.com/a.mp4"] });
            assert!(
                on_message(&json.to_string()).is_none(),
                "schema {v} is not the one this side reads"
            );
        }
        let renamed = serde_json::json!({
            "v": PROBE_VERSION,
            "streams": ["https://cdn.example.com/a.mp4"],
        });
        assert!(
            on_message(&renamed.to_string()).is_none(),
            "a field this side does not know is not silently ignored"
        );
    }

    // --- the fixture pages (plan Task 12 Step 3, S7) ---
    //
    // The fixtures are the pages a real browser is pointed at; these tests pin
    // what the counting rule must make of their URLs. `scripts/probe-parity.mjs`
    // measures the same pages through `assets/probe.js` itself and prints the
    // candidate list; the two halves must agree, which is what "the number is
    // honest" means here.

    const HLS_SITE: &str = include_str!("../tests/fixtures/probe-hls.html");
    const BLOG: &str = include_str!("../tests/fixtures/probe-blog.html");
    const MSE_PLAYER: &str = include_str!("../tests/fixtures/probe-mse.html");

    /// Every absolute URL the fixture text mentions. A browser reaches some
    /// through attributes and some through `fetch`/`XMLHttpRequest`; the rule
    /// does not care which, and template-literal bases (a segment prefix with
    /// no file name) fall out as extensionless URLs.
    fn fixture_urls(html: &str) -> Vec<String> {
        let mut urls = Vec::new();
        let mut rest = html;
        while let Some(at) = rest.find("https://") {
            rest = &rest[at..];
            let end = rest
                .find(|c: char| c.is_whitespace() || "'\"<>()`".contains(c))
                .unwrap_or(rest.len());
            urls.push(rest[..end].to_string());
            rest = &rest[end..];
        }
        urls
    }

    /// What the page amounts to: its URLs, plus the `blob:` URLs its player
    /// creates at runtime. A fixture never contains a blob literal.
    fn fixture_streams(html: &str, blobs: &[&str]) -> usize {
        let mut urls = fixture_urls(html);
        urls.extend(blobs.iter().map(|blob| blob.to_string()));
        dedup_count(&urls)
    }

    #[test]
    fn the_hls_watch_page_is_a_four_stream_page() {
        // One MSE blob, the title's master manifest (fetched twice with a
        // rotated token), an ad spot and the preloaded next episode. The forty
        // `.ts` segments and the page's css/js/images do not count.
        assert_eq!(
            fixture_streams(HLS_SITE, &["blob:https://vod.example.com/mse-1"]),
            4
        );
        let html =
            HLS_SITE.to_string() + "\nhttps://vod.example.com/hls/movie-42/master.m3u8?token=e2f6";
        assert_eq!(
            fixture_streams(&html, &["blob:https://vod.example.com/mse-1"]),
            4,
            "a third token is still the same title"
        );
    }

    #[test]
    fn the_blog_with_one_clip_is_a_one_stream_page() {
        // Review Focus 1: 1–2 streams must stay below PROMO_MIN_STREAMS, so a
        // post with one embedded video never opens a card by itself.
        assert_eq!(fixture_streams(BLOG, &[]), 1);
        assert!(fixture_streams(BLOG, &[]) < crate::cfg::PROMO_MIN_STREAMS);
    }

    #[test]
    fn one_mse_title_folds_to_two_streams_and_stays_under_the_gate() {
        // Four candidates on the page — the blob, the `.mpd`, and one
        // `init.mp4` per representation — are **one** title played through one
        // MediaSource: the fold reads 2. The `.m4s` fragments and the subtitle
        // track were never candidates. 2 is below `PROMO_MIN_STREAMS`, which is
        // the whole point of folding: without it a blog that embeds one dash.js
        // player opens a card by itself.
        let streams = fixture_streams(MSE_PLAYER, &["blob:https://dash.example.net/mse-1"]);
        assert_eq!(streams, 2);
        assert!(
            streams < crate::cfg::PROMO_MIN_STREAMS,
            "{streams} is one video, and one video must not open a card"
        );
    }

    #[test]
    fn a_page_with_three_titles_still_clears_the_gate() {
        // The other side of the same rule, and the reason the fold is keyed on
        // directories rather than on hosts: the watch page's master, the
        // preloaded next episode, the ad on a different domain and the player's
        // own blob are four things, not one.
        let streams = fixture_streams(HLS_SITE, &["blob:https://vod.example.com/mse-1"]);
        assert_eq!(streams, 4);
        assert!(
            streams >= crate::cfg::PROMO_MIN_STREAMS,
            "{streams} would not open the card on a site that has this much on it"
        );
    }

    #[test]
    fn the_fold_matches_the_acceptance_table() {
        // The page shapes the fold exists for. The names are the reviewer's, and
        // three of them are there specifically to catch a fold that is too
        // greedy or too literal:
        //   `siblings`   — a whole-domain fold would answer 1 and quietly eat the
        //                  plan's `three_m3u8_paths_are_three_streams` row;
        //   `hls-levels` — "a manifest is always its own title", the most natural
        //                  reading, answers 4 for one hls.js video and makes the
        //                  fold pointless;
        //   `cross-cdn`  — the over-count this rule deliberately keeps, because
        //                  folding across registrable domains by path prefix
        //                  would fuse unrelated sites with matching layouts.
        let table: &[(&str, &[&str], &[&str], usize)] = &[
            (
                "dash-single",
                &[
                    "https://dash.example.net/streams/9/manifest.mpd",
                    "https://dash.example.net/streams/9/video/init.mp4",
                    "https://dash.example.net/streams/9/audio/init.mp4",
                ],
                &["blob:https://dash.example.net/mse-1"],
                2,
            ),
            (
                "flat-dash",
                &[
                    "https://c.example.com/dash/manifest.mpd",
                    "https://c.example.com/dash/init-video.mp4",
                    "https://c.example.com/dash/init-audio.mp4",
                ],
                &["blob:https://c.example.com/u1"],
                2,
            ),
            (
                "hls-levels",
                &[
                    "https://c.example.com/hls/t1/master.m3u8",
                    "https://c.example.com/hls/t1/720/index.m3u8",
                    "https://c.example.com/hls/t1/1080/index.m3u8",
                    "https://c.example.com/hls/t1/audio/index.m3u8",
                ],
                &["blob:https://c.example.com/u1"],
                2,
            ),
            (
                "siblings",
                &[
                    "https://c.example.com/hls/1.m3u8",
                    "https://c.example.com/hls/2.m3u8",
                    "https://c.example.com/hls/3.m3u8",
                ],
                &[],
                3,
            ),
            (
                "cross-cdn",
                &[
                    "https://a.example.net/dash/9/manifest.mpd",
                    "https://b.other.net/dash/9/video/init.mp4",
                    "https://b.other.net/dash/9/audio/init.mp4",
                ],
                &["blob:https://a.example.net/u1"],
                4,
            ),
            (
                "dash-noblob",
                &[
                    "https://dash.example.net/streams/9/manifest.mpd",
                    "https://dash.example.net/streams/9/video/init.mp4",
                    "https://dash.example.net/streams/9/audio/init.mp4",
                ],
                &[],
                1,
            ),
            (
                // Rule 2 stated rather than hidden: a manifest at the root of a
                // host anchors `/`, which prefixes every path there, so it
                // absorbs that host's loose files. If a real site shows this to
                // be wrong the fix is a non-root directory requirement, not a
                // looser rule 2 to 4.
                "root-anchor",
                &[
                    "https://c.example.com/master.m3u8",
                    "https://c.example.com/trailer.mp4",
                ],
                &[],
                1,
            ),
            (
                // And the blob stays outside it even there: a MediaSource is a
                // stream, not a file in the host's layout, so rule 5 survives
                // the one rule that folds everything else on the domain.
                "root-anchor-blob",
                &["https://c.example.com/master.m3u8"],
                &["blob:https://c.example.com/u1"],
                2,
            ),
        ];
        for (name, urls, blobs, want) in table {
            assert_eq!(count_with(urls, blobs), *want, "{name}");
        }
    }

    #[test]
    fn twenty_representations_are_still_one_title() {
        let mut urls: Vec<String> = vec!["https://c.example.com/s/9/manifest.mpd".to_string()];
        for i in 0..20 {
            urls.push(format!("https://c.example.com/s/9/r{i}/init.mp4"));
        }
        urls.push("blob:https://c.example.com/u1".to_string());
        assert_eq!(dedup_count(&urls), 2);
    }

    #[test]
    fn folding_leaves_truncated_talking_about_candidates() {
        // Five hundred distinct candidates that fold to two titles: the flag
        // says the list was cut short, and the count is the count.
        let mut urls: Vec<String> = vec!["https://c.example.com/s/9/manifest.mpd".to_string()];
        for i in 0..MAX_CANDIDATES {
            urls.push(format!("https://c.example.com/s/9/r{i}/init.mp4"));
        }
        let report = parsed(&payload(&urls));
        assert!(report.truncated, "the candidate list was cut short");
        assert_eq!(report.streams, 1, "and what is left is one title");
    }

    // --- the host contract Task 13 shares (spec §8.1.4) ---

    #[test]
    fn root_host_of_wants_a_url_and_returns_a_site() {
        assert_eq!(
            root_host_of("https://a.cdn.Example.com:8443/watch?v=1"),
            Some("example.com".to_string())
        );
        assert_eq!(
            root_host_of("https://user:pw@media.example.co.uk/x.m3u8"),
            Some("example.co.uk".to_string())
        );
        assert_eq!(
            root_host_of("http://localhost:3000/x"),
            Some("localhost".to_string())
        );
        // A root FQDN dot is the same site, not a fresh budget slot (spec §8.1.4):
        // `psl` would otherwise hand back `example.com.` as its own key.
        assert_eq!(
            root_host_of("https://www.example.com./watch"),
            Some("example.com".to_string()),
            "the trailing dot must not become a second promo_seen key"
        );
        for junk in [
            "",
            "not a url",
            "example.com",
            "https://",
            "https:///x.mp4",
            "blob:https://example.com/uuid",
            "javascript:alert(1)",
        ] {
            assert_eq!(root_host_of(junk), None, "{junk:?} names no site");
        }
    }

    #[test]
    fn host_of_is_the_unfolded_half_of_root_host_of() {
        // Task 13's deny list has host rows, which a registrable domain can never
        // answer: `apps.apple.com` closes the App Store page only.
        assert_eq!(
            host_of("https://Apps.Apple.com:443/x?a=1#b"),
            Some("apps.apple.com".to_string()),
            "lowercased, port and query gone, subdomain kept"
        );
        assert_eq!(
            host_of("https://user:pw@Tv.Apple.com/watch"),
            Some("tv.apple.com".to_string())
        );
        assert_eq!(
            host_of("http://192.168.1.10:9000/a.mp4"),
            Some("192.168.1.10".to_string())
        );
        assert_eq!(host_of("http://[::1]:3000/y"), Some("[::1]".to_string()));
        assert_eq!(
            host_of("https://EXAMPLE.COM./x"),
            Some("example.com".to_string()),
            "the dot is trimmed after lowercasing, the way sites::parse and DenyList read it"
        );
        assert_eq!(host_of("https://./x"), None, "a bare dot names no host");
        for junk in [
            "",
            "not a url",
            "example.com",
            "https://",
            "blob:https://x/y",
        ] {
            assert_eq!(host_of(junk), None, "{junk:?} names no host");
        }
        // The two answers cannot drift: folding the host *is* the registrable domain.
        for url in [
            "https://a.cdn.example.com:8443/x.mp4",
            "https://media.example.co.uk/a",
            "http://localhost:3000/x",
        ] {
            assert_eq!(
                host_of(url).map(|host| registrable(&host)),
                root_host_of(url)
            );
        }
    }

    #[test]
    fn registrable_is_only_for_bare_hostnames() {
        // The contract, pinned: handing it an authority or a whole URL is how
        // `promoSeen` ends up with a port in it. `root_host_of` is the URL door.
        assert_eq!(registrable("a.cdn.example.com"), "example.com");
        assert_eq!(registrable("example.com:8080"), "example.com:8080");
        assert_eq!(
            root_host_of("https://example.com:8080/a.mp4"),
            Some("example.com".to_string())
        );
    }

    #[test]
    fn a_host_with_a_port_is_not_an_ip_literal() {
        // With the loose "contains a colon" test, `example.com:8080` looked like
        // IPv6 and was handed back whole — two budget slots for one site.
        assert!(!is_ip_literal("example.com:8080"));
        assert!(is_ip_literal("192.168.1.10"));
        assert!(is_ip_literal("[::1]"));
        assert!(!is_ip_literal("example.com"));
        assert_eq!(registrable("127.0.0.1"), "127.0.0.1");
        assert_eq!(registrable("[::1]"), "[::1]");
    }

    // --- the report is page-controlled data ---

    #[test]
    fn a_candidate_with_a_control_character_is_not_a_stream() {
        // The report path is the only way a page puts text into this app's logs;
        // a newline in a "URL" is a forged log line, not media.
        assert_eq!(count(&["https://cdn.example.com/a.mp4\nFAKE 1.mp4"]), 0);
        assert_eq!(count(&["https://cdn.example.com/a.mp4\u{7}"]), 0);
        let report = parsed(&message(&["https://cdn.example.com/a.mp4\r\nINFO forged"]));
        assert_eq!(report, ProbeReport::default());
        // Legitimate paths are untouched.
        assert_eq!(count(&["https://cdn.example.com/a%20b.mp4"]), 1);
    }

    #[test]
    fn an_oversized_payload_is_refused_and_says_so() {
        // R12 measured a 200k-candidate payload at 6.8 MB and 125 ms of the app's
        // thread. The old comment claimed the entry slice bounded that work;
        // `from_str` had already allocated the array by then, so size is refused at
        // the door instead — and this payload is *valid* JSON, so the refusal
        // cannot be the parser's doing.
        let entries = vec!["\"https://cdn.example.com/a.mp4\""; 80_000].join(",");
        let json = format!("{{\"v\":{},\"candidates\":[{entries}]}}", PROBE_VERSION);
        assert!(json.len() > MAX_MESSAGE_BYTES, "test payload is oversized");
        assert!(
            on_message(&json).is_none(),
            "an unreadable payload is None, not a page measured at zero"
        );
    }

    #[test]
    fn the_gate_leaves_room_for_an_honest_report() {
        // The largest payload `assets/probe.js` can legitimately post: every
        // [`MAX_CANDIDATES`] slot filled with an entry one byte under the per-entry
        // ceiling. Measured, not asserted in prose — the margin over
        // `MAX_MESSAGE_BYTES` is what would quietly vanish if someone raised
        // `MAX_ENTRY_BYTES`, and this test is where that coupling lives.
        let body = "x".repeat(MAX_ENTRY_BYTES - 34);
        let entries: Vec<String> = (0..MAX_CANDIDATES)
            .map(|i| format!("https://cdn.example.com/v/{i}{body}.mp4"))
            .collect();
        let json = payload(&entries);
        assert!(
            json.len() < MAX_MESSAGE_BYTES,
            "honest maximum is {} bytes, gate is {MAX_MESSAGE_BYTES}",
            json.len()
        );
        let report = parsed(&json);
        assert_eq!(report.streams, MAX_CANDIDATES, "and it still counts");
        // Just under the candidate ceiling it is not even truncated.
        let under: Vec<String> = (0..499)
            .map(|i| format!("https://cdn.example.com/v/{i}.mp4"))
            .collect();
        let counted = parsed(&payload(&under));
        assert_eq!(counted.streams, 499);
        assert!(!counted.truncated, "499 is under MAX_CANDIDATES too");
    }

    #[test]
    fn the_probe_has_one_named_exit_that_can_be_switched_off() {
        // Task 14 wires `injection` and nothing else; without this test "the probe
        // can be turned off" is a convention rather than a capability.
        let (before, after) = super::injection();
        assert!(
            !before.is_empty() && !after.is_empty(),
            "this build ships the probe, so both slots carry it"
        );
        assert_eq!(before, after, "one idempotent script fills both slots");
        let off = super::injection_for(false);
        assert_eq!(off.0, "", "off means there is nothing to execute");
        assert_eq!(off.1, "");
        assert_eq!(
            super::injection_for(true),
            (before, after),
            "and on means exactly the two constants"
        );
    }
}
