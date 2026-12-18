// SPDX-License-Identifier: GPL-3.0-only
//! First-screen metadata, before the media library has said anything
//! (spec §7.2 step 1): the panel's title, author and thumbnail in well under
//! a second, so the user never faces an empty panel while `-J` takes its
//! 5–20 s.
//!
//! Only the four sites with an oEmbed endpoint ([`sites::oembed_template`])
//! are asked; Instagram, Twitch and Reddit have none and settle at once on
//! [`fallback_header`] with the page's `<title>`. The request carries nothing
//! but the page URL to the provider's own endpoint — no backend, no
//! telemetry (spec §8.4) — and every failure is silent: the panel keeps its
//! fallback and waits for `-J` (spec §7.2 step 2), with no retry and no
//! dialog.
//!
//! [`oembed_request`] percent-encodes the whole page URL once into the
//! template's `{url}` slot. Without that, a watch URL's `&list=…` would be
//! read as a parameter of the oEmbed endpoint itself, and the request would
//! be about `?v=<id>` alone.
//!
//! # Waiting and unavailable are different types of state
//!
//! [`OEmbedAnswer`] carries which: [`OEmbedAnswer::Pending`] means "an
//! answer may still come", [`OEmbedAnswer::Answered`] and
//! [`OEmbedAnswer::Unavailable`] are terminal. The `Pending` value is sealed
//! ([`Waiting`]), so a caller cannot name it: it paints the in-flight frame
//! with [`pending_header`], and hands the panel a terminal one from
//! [`header_from`], [`fallback_header`] or [`fetch`]'s callback.
//!
//! [`FirstScreen`] is the rule those calls follow: it settles **once**. The
//! first terminal write is the panel's header, and anything after it — an
//! answer that arrives late, a second deadline, a retried failure — returns
//! `None` and cannot rewrite the header. Without that rule a panel whose
//! oEmbed timed out *and* whose `-J` failed or whose page was judged a
//! collection ([`crate::sniff::SniffError::NotASingleVideo`]) would sit on
//! "解析中…" until it was closed.
//!
//! # What Task 15 shows (measured 2026-12-12, do not expect more)
//!
//! - YouTube: `title`, `author_name`, `thumbnail_url` — a full first screen.
//! - X: `author_name` **only**: no `title`, no `thumbnail_url` (and
//!   `publish.twitter.com` answers with a 301 to `publish.x.com`, so the
//!   request must follow redirects, which [`UrlSpec::http_request`] keeps
//!   on). Its header is the page's `<title>` plus the account name; its
//!   `html` carries the tweet's text in a `<blockquote><p>`, so a future
//!   first screen could show it by stripping tags — not done here.
//! - TikTok: the live endpoint answered with the embed HTML only — no
//!   `title`, `author_name` or `thumbnail_url`, on every video tried. A
//!   logged-out TikTok page's `<title>` is the marketing string
//!   "TikTok - Make Your Day", so TikTok's first screen is effectively just
//!   the site name and the real title comes from `-J`.
//! - Instagram, Twitch, Reddit: no endpoint at all.
//!
//! So the header is never blank, but it is not always the video's name:
//! `page_title` is whatever the webview renders (`document.title`, not the
//! HTML the browser first received), and only `ready == true` means the
//! panel may stop labelling the header as a wait.
//!
//! [`PanelHeader`]'s fields, and what to do when one is empty:
//!
//! - `title`: never empty (oEmbed title → page title → [`site_label`]).
//! - `author`: `None` means nobody named one (X and the live TikTok
//!   endpoint do not): **hide the row**, do not paint an empty string and
//!   never fill it with a tool name (spec §7.2). `crate::sniff::MediaInfo`
//!   keeps `author: String`, so mapping a `-J` result here turns `""` into
//!   `None`.
//! - `thumbnail`: `None` → keep the panel's 64×48 placeholder instead of an
//!   image with no source.
//! - `subtitle`: the site's display name, always present: the row under the
//!   title when there is no author (`header.author.unwrap_or(header.subtitle)`).
//! - `ready`: `false` only while this site's oEmbed is in flight. `true`
//!   means the header is final for the first screen, until `-J` replaces it.
//!   A header is a snapshot of one page view: show it now, and do not cache
//!   it as the page's metadata for a later tab.
//!
//! # Field names, and where each came from
//!
//! - YouTube: `title` / `author_name` / `thumbnail_url` — measured live.
//! - Vimeo: the same three — measured live. `user_name` / `thumbnail_large`
//!   are Vimeo's older v2 video API names, read only as fallbacks.
//! - X: `author_name` — measured live, with no title or thumbnail.
//! - TikTok: `title` / `author_name` / `thumbnail_url` are the names its
//!   oEmbed documentation lists; the live endpoint measured none of them, so
//!   parsing accepts either shape.

use std::task::Poll;
use std::time::Duration;

use nsh_core::element::{Spawned, fetch as http_fetch, set_timeout, spawn, timer};
use nsh_core::platform::{HttpHead, HttpRequest};
use serde_json::{Map, Value};

use crate::sites::{self, Site};

/// How long the first screen waits for an oEmbed answer, kept in one place:
/// spec §7.2 step 1 wants the frame at once and Task 7 Step 2 bounds the wait
/// at 10 s, so no caller invents its own number and no request outlives the
/// frame it was meant to fill.
pub const FIRST_SCREEN_DEADLINE: Duration = Duration::from_secs(10);

/// The largest body an oEmbed answer can be and still be parsed. The documented
/// responses are well under 4 KiB; this is a ceiling, not an expectation.
const MAX_OEMBED_BYTES: usize = 64 * 1024;

/// Endpoints whose answer is measured to arrive from another registrable domain,
/// so the final-host check must allow it (spec §7.2's Task 7 note: X's
/// `publish.twitter.com` answers 301 from `publish.x.com`). One entry, one hop,
/// verified 2026-12-13; anything else that redirects off its endpoint is refused.
const ALLOWED_REDIRECTS: &[(&str, &[&str])] = &[("publish.twitter.com", &["publish.x.com"])];

/// Whether the response really came back from the endpoint that was asked.
///
/// The request URL is built from `sites::oembed_template` (a constant), so the only
/// way off it is a redirect — and an unchecked redirect lets a compromised or
/// on-path endpoint hand the app JSON from any host, whose `thumbnail_url` the panel
/// then *loads* (see `ui::panel::remote_image`).
fn stays_on_endpoint(asked: &str, head: &HttpHead) -> bool {
    let Some(wanted) = crate::pageprobe::host_of(asked) else {
        return false;
    };
    if !head.redirected {
        return true;
    }
    match crate::pageprobe::host_of(&head.url) {
        Some(got) => {
            got == wanted
                || ALLOWED_REDIRECTS
                    .iter()
                    .any(|(from, to)| *from == wanted && to.contains(&got.as_str()))
        }
        None => false,
    }
}

/// The request that asks one provider's oEmbed endpoint about one page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlSpec {
    /// Absolute endpoint URL, with the page URL already percent-encoded into
    /// its `url=` parameter.
    pub url: String,
    /// Request headers, in order.
    pub headers: Vec<(String, String)>,
}

impl UrlSpec {
    /// The engine request for `nsh_core::element::fetch`. Redirects stay on:
    /// X's endpoint answers with a 301 to `publish.x.com`, and a request that
    /// does not follow it never sees the JSON.
    #[must_use]
    pub fn http_request(&self) -> HttpRequest {
        let mut request = HttpRequest::get(self.url.clone());
        for (name, value) in &self.headers {
            request = request.header(name.clone(), value.clone());
        }
        request
    }
}

/// What an oEmbed response says about one page. Empty fields mean the
/// provider did not say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OEmbed {
    /// The page's title, trimmed; empty when the response carried none (X
    /// never does, and the live TikTok endpoint measured on 2026-12-12 did
    /// not either).
    pub title: String,
    /// The uploader or channel: `author_name`, or Vimeo's legacy `user_name`.
    pub author: Option<String>,
    /// The preview image's absolute URL: `thumbnail_url`, or Vimeo's legacy
    /// `thumbnail_large`.
    pub thumbnail: Option<String>,
}

/// The token that makes [`OEmbedAnswer::Pending`] unconstructible outside
/// this module: a caller cannot put the panel back into a wait it already
/// ended, and cannot mistake a wait for an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Waiting(());

/// Where the first screen stands for one page: still waiting, or settled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OEmbedAnswer {
    /// The request is on the wire and an answer may still come. Sealed:
    /// only [`FirstScreen`] and [`pending_header`] name it, and only for a
    /// site that has an endpoint.
    Pending(Waiting),
    /// The endpoint answered. Every field may still be empty (TikTok live).
    Answered(OEmbed),
    /// No answer is coming: the site has no endpoint, or the request failed,
    /// was refused, answered a non-2xx, or ran past [`FIRST_SCREEN_DEADLINE`].
    Unavailable,
}

/// The panel header (spec §5.2): what the first screen shows, and what a
/// `-J` result later confirms or corrects. See the module documentation for
/// what each field means on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelHeader {
    pub title: String,
    pub author: Option<String>,
    pub thumbnail: Option<String>,
    pub subtitle: String,
    pub ready: bool,
}

/// The oEmbed request for `page_url` on `site`, or `None` for a site without
/// an oEmbed endpoint (Instagram, Twitch, Reddit).
#[must_use]
pub fn oembed_request(site: Site, page_url: &str) -> Option<UrlSpec> {
    let template = sites::oembed_template(site)?;
    Some(UrlSpec {
        url: template.replace("{url}", &encode_query_value(page_url)),
        headers: vec![("Accept".to_string(), "application/json".to_string())],
    })
}

/// Percent-encodes `input` as one query-string value (RFC 3986): every byte
/// outside `A-Z a-z 0-9 - . _ ~` becomes `%XX`, UTF-8 byte by byte.
fn encode_query_value(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(input.len());
    for &byte in input.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push('%');
            encoded.push(HEX[usize::from(byte >> 4)] as char);
            encoded.push(HEX[usize::from(byte & 0x0f)] as char);
        }
    }
    encoded
}

/// Reads one oEmbed JSON body. Unreadable input, a non-object and fields of
/// the wrong type all yield empty fields — the same answer as a response
/// that said nothing, which the caller already handles.
#[must_use]
pub fn parse_oembed(json: &str) -> OEmbed {
    let object = match serde_json::from_str::<Value>(json) {
        Ok(Value::Object(object)) => object,
        _ => return OEmbed::default(),
    };
    OEmbed {
        title: field(&object, "title"),
        author: non_empty(field(&object, "author_name"))
            .or_else(|| non_empty(field(&object, "user_name"))),
        thumbnail: non_empty(field(&object, "thumbnail_url"))
            .or_else(|| non_empty(field(&object, "thumbnail_large"))),
    }
}

/// One trimmed string field; empty when missing or not a string.
fn field(object: &Map<String, Value>, key: &str) -> String {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_string()
}

/// A trimmed field as `Some`, or `None` when it is empty.
fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

/// The panel header for `site` at one point of its first screen.
///
/// `title` falls back from the oEmbed title to the page title to the site's
/// display name, so it is never empty; `ready` is `false` only for
/// [`OEmbedAnswer::Pending`] on a site that has an endpoint, the one state
/// where an answer can still arrive. Callers cannot name that state: use
/// [`pending_header`] for the in-flight frame, and a terminal answer here.
#[must_use]
pub fn header_from(answer: OEmbedAnswer, page_title: String, site: Site) -> PanelHeader {
    let label = site_label(site);
    let waiting = matches!(answer, OEmbedAnswer::Pending(_));
    let title = first_non_empty([
        match &answer {
            OEmbedAnswer::Answered(oembed) => oembed.title.as_str(),
            _ => "",
        },
        page_title.as_str(),
        label,
    ]);
    let (author, thumbnail) = match answer {
        OEmbedAnswer::Answered(oembed) => (oembed.author, oembed.thumbnail),
        _ => (None, None),
    };
    PanelHeader {
        title,
        author,
        thumbnail,
        subtitle: label.to_string(),
        // Only a request that is still on the wire leaves the panel
        // waiting: a terminal answer, a failure and a site with no endpoint
        // at all are all final for the first screen.
        ready: !waiting || sites::oembed_template(site).is_none(),
    }
}

/// The frame the panel paints while `site`'s request is on the wire: the
/// page title (or the site name when there is none yet), with the second row
/// and the thumbnail still absent. For a site with no endpoint this is
/// already the final header.
#[must_use]
pub fn pending_header(site: Site, page_title: String) -> PanelHeader {
    header_from(OEmbedAnswer::Pending(Waiting(())), page_title, site)
}

/// The header for a page whose oEmbed answer is unavailable — failed, timed
/// out, or never asked: site display name plus page title, settled.
#[must_use]
pub fn fallback_header(site: Site, page_title: String) -> PanelHeader {
    header_from(OEmbedAnswer::Unavailable, page_title, site)
}

/// The site's display name: the panel's subtitle row and the last resort for
/// its title.
///
/// This is a proper noun, **not a translation key**: never pass it to `t!`
/// (`t!(site_label(site))` looks plausible and is wrong). Localized wording
/// goes in a `site.*` locale key with this as its fallback text.
#[must_use]
pub fn site_label(site: Site) -> &'static str {
    match site {
        Site::Youtube => "YouTube",
        Site::Tiktok => "TikTok",
        Site::Twitter => "X",
        Site::Instagram => "Instagram",
        Site::Twitch => "Twitch",
        Site::Vimeo => "Vimeo",
        Site::Reddit => "Reddit",
    }
}

/// The first candidate that is not blank after trimming; empty only when
/// every candidate is.
fn first_non_empty<const N: usize>(candidates: [&str; N]) -> String {
    candidates
        .into_iter()
        .map(str::trim)
        .find(|candidate| !candidate.is_empty())
        .unwrap_or_default()
        .to_string()
}

/// One page's first screen, with the settle-once rule that keeps a late
/// answer from rewriting a header the panel has already moved on from.
///
/// It is engine-free on purpose: [`fetch`] is its only production user, and
/// the deadline rules below are what a test can hold still.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstScreen {
    site: Site,
    page_title: String,
    header: PanelHeader,
    settled: bool,
}

impl FirstScreen {
    /// Starts the screen for one page view: the waiting frame, already
    /// settled for a site with no endpoint.
    #[must_use]
    pub fn new(site: Site, page_title: String) -> Self {
        let header = pending_header(site, page_title.clone());
        let settled = header.ready;
        Self {
            site,
            page_title,
            header,
            settled,
        }
    }

    /// What the panel shows right now.
    #[must_use]
    pub fn header(&self) -> &PanelHeader {
        &self.header
    }

    /// Whether another write is possible: `false` only while an endpoint
    /// request is on the wire.
    #[must_use]
    pub fn is_settled(&self) -> bool {
        self.settled
    }

    /// Takes the endpoint's answer. `Some` when this was the terminal write,
    /// `None` when the screen had already settled, so a response that
    /// arrives after its deadline stays out of the panel.
    pub fn answer(&mut self, oembed: OEmbed) -> Option<&PanelHeader> {
        self.write(OEmbedAnswer::Answered(oembed))
    }

    /// Ends the wait without an answer: a failed request, or the deadline
    /// coming due. `None` when the screen had already settled.
    pub fn unavailable(&mut self) -> Option<&PanelHeader> {
        self.write(OEmbedAnswer::Unavailable)
    }

    fn write(&mut self, answer: OEmbedAnswer) -> Option<&PanelHeader> {
        if self.settled {
            return None;
        }
        self.settled = true;
        self.header = header_from(answer, self.page_title.clone(), self.site);
        Some(&self.header)
    }
}

/// Polls `request` until `deadline` comes due first: its answer, or `None`
/// when the wait won. Losing drops the request, so no connection is left
/// running behind a header that has moved on.
///
/// The shape is nsh's own host-call timeout (`host_call_with` in
/// `nsh_core::element::ambient`): the framework gives the mechanism and no
/// per-request timeout field on [`HttpRequest`].
async fn within<T>(
    request: impl Future<Output = T>,
    deadline: impl Future<Output = ()>,
) -> Option<T> {
    let mut request = std::pin::pin!(request);
    let mut deadline = std::pin::pin!(deadline);
    std::future::poll_fn(|cx| {
        if let Poll::Ready(value) = request.as_mut().poll(cx) {
            return Poll::Ready(Some(value));
        }
        if deadline.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        Poll::Pending
    })
    .await
}

/// Asks `site`'s endpoint about `page_url` and calls `on_header` **once**
/// with the terminal header, always within [`FIRST_SCREEN_DEADLINE`]: the
/// answer when it arrives, [`OEmbedAnswer::Unavailable`]'s header when the
/// request fails, is refused, is not a 2xx, or runs out of time. A site with
/// no endpoint is called back on the next tick with the same fallback, so a
/// caller handles one shape.
///
/// Two rules the caller owns:
///
/// - Call it under a component (an effect, an event, a task): `spawn` and
///   `set_timeout` need the engine and its owner, which a plain unit test
///   has none of — that is why the deadline rules live in [`FirstScreen`]
///   and only this wrapper is untested here.
/// - Holding the handle is a lifetime marker, not a stop button: nsh 0.9's `spawn`
///   detaches its task (`element/task.rs:1172`), so **dropping the handle does not
///   cancel the request** — `Spawned::cancel()` does. A caller that must not apply
///   a late reply either cancels, or guards the callback by page (what
///   `PanelOwner::begin_first_screen` does).
#[must_use = "an unheld task cannot be cancelled later, leaving a reply for a panel that moved on"]
pub fn fetch(
    site: Site,
    page_url: &str,
    page_title: String,
    on_header: impl Fn(PanelHeader) + 'static,
) -> Spawned<()> {
    let mut screen = FirstScreen::new(site, page_title);
    let Some(spec) = oembed_request(site, page_url) else {
        let header = screen.header().clone();
        return set_timeout(Duration::ZERO, move || on_header(header));
    };
    let asked = spec.url.clone();
    let request = http_fetch(spec.http_request());
    spawn(async move {
        let header = match within(request, timer(FIRST_SCREEN_DEADLINE)).await {
            // Status, provenance and size, all three: the endpoint is a constant,
            // but a redirect can land anywhere and an answer of any length is
            // buffered whole (`HttpResponse.body`), so a runaway response would be
            // copied and parsed on the engine thread.
            Some(Ok(response))
                if response.ok()
                    && stays_on_endpoint(&asked, &response.head)
                    && response.body.len() <= MAX_OEMBED_BYTES =>
            {
                screen.answer(parse_oembed(&String::from_utf8_lossy(&response.body)))
            }
            _ => screen.unavailable(),
        };
        if let Some(header) = header {
            on_header(header.clone());
        }
    })
}

#[cfg(test)]
mod tests {
    use std::future;
    use std::task::Poll;

    use nsh_core::platform::HttpHead;

    use super::{
        FirstScreen, OEmbed, OEmbedAnswer, Site, encode_query_value, fallback_header, header_from,
        oembed_request, parse_oembed, pending_header, site_label, stays_on_endpoint, within,
    };

    /// A watch URL with a playlist attached: the `&` is the trap this module
    /// exists to avoid — unencoded, the endpoint reads `url=…?v=<id>` and
    /// everything from `&list=` on belongs to itself, not the page.
    const YOUTUBE_PAGE: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ\
&list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI&index=2";

    #[test]
    fn a_redirect_off_the_endpoint_is_refused() {
        let asked = "https://publish.twitter.com/oembed?url=x";
        let head = |url: &str, redirected: bool| HttpHead {
            status: 200,
            status_text: String::new(),
            url: url.to_string(),
            redirected,
            headers: vec![],
        };
        assert!(stays_on_endpoint(asked, &head(asked, false)));
        // The one hop spec §7.2 records (measured 2026-12-12).
        assert!(stays_on_endpoint(
            asked,
            &head("https://publish.x.com/oembed?url=x", true)
        ));
        for off_site in [
            "https://evil.example/oembed",
            "https://publish.twitter.com.evil.example/oembed",
            "https://x.com/oembed",
        ] {
            assert!(
                !stays_on_endpoint(asked, &head(off_site, true)),
                "{off_site} is not this endpoint"
            );
        }
        assert!(
            !stays_on_endpoint(asked, &head("no-scheme-at-all", true)),
            "an unreadable final host is refused"
        );
    }

    #[test]
    fn youtube_url_encodes_the_whole_page_url() {
        let spec = oembed_request(Site::Youtube, YOUTUBE_PAGE).unwrap();
        assert_eq!(
            spec.url,
            "https://www.youtube.com/oembed?url=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3DdQw4w9WgXcQ%26list%3DPLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI%26index%3D2&format=json"
        );
        // The template's own `&format=json` is the only bare `&` left; a
        // second one means part of the page URL escaped the encoder.
        assert_eq!(spec.url.matches('&').count(), 1, "{}", spec.url);
    }

    #[test]
    fn tiktok_url_encodes_the_whole_page_url() {
        let spec = oembed_request(
            Site::Tiktok,
            "https://www.tiktok.com/@scout2015/video/6718335390845095173?a=b",
        )
        .unwrap();
        assert_eq!(
            spec.url,
            "https://www.tiktok.com/oembed?url=https%3A%2F%2Fwww.tiktok.com%2F%40scout2015%2Fvideo%2F6718335390845095173%3Fa%3Db"
        );
    }

    #[test]
    fn vimeo_url_encodes_the_whole_page_url() {
        let spec = oembed_request(Site::Vimeo, "https://vimeo.com/76979871").unwrap();
        assert_eq!(
            spec.url,
            "https://vimeo.com/api/oembed.json?url=https%3A%2F%2Fvimeo.com%2F76979871"
        );
    }

    #[test]
    fn x_url_encodes_the_whole_page_url() {
        let spec = oembed_request(Site::Twitter, "https://x.com/jack/status/20").unwrap();
        assert_eq!(
            spec.url,
            "https://publish.twitter.com/oembed?url=https%3A%2F%2Fx.com%2Fjack%2Fstatus%2F20"
        );
    }

    #[test]
    fn a_page_url_with_a_chinese_title_encodes_utf8_byte_wise() {
        let spec = oembed_request(
            Site::Tiktok,
            "https://www.tiktok.com/@用户/video/1?title=中文",
        )
        .unwrap();
        assert_eq!(
            spec.url,
            "https://www.tiktok.com/oembed?url=https%3A%2F%2Fwww.tiktok.com%2F%40%E7%94%A8%E6%88%B7%2Fvideo%2F1%3Ftitle%3D%E4%B8%AD%E6%96%87"
        );
    }

    #[test]
    fn encoding_escapes_every_reserved_and_non_ascii_byte() {
        assert_eq!(
            encode_query_value("a b&c=d?e/f:g#h~i.j_k-l%"),
            "a%20b%26c%3Dd%3Fe%2Ff%3Ag%23h~i.j_k-l%25"
        );
    }

    #[test]
    fn sites_without_an_endpoint_have_no_request() {
        for site in [Site::Instagram, Site::Twitch, Site::Reddit] {
            assert_eq!(
                oembed_request(site, "https://www.instagram.com/p/abc/"),
                None,
                "{site}"
            );
        }
    }

    #[test]
    fn urlspec_becomes_a_get_that_follows_redirects() {
        // `publish.twitter.com` answers with a 301 to `publish.x.com`; a
        // request that does not follow it never sees the JSON.
        let spec = oembed_request(Site::Twitter, "https://x.com/jack/status/20").unwrap();
        let request = spec.http_request();
        assert_eq!(request.method, "GET");
        assert_eq!(request.url, spec.url);
        assert!(request.follow_redirects, "the X endpoint redirects");
        assert_eq!(
            request.headers,
            vec![("Accept".to_string(), "application/json".to_string())]
        );
    }

    /// What YouTube's endpoint answered on 2026-12-12, trimmed.
    const YOUTUBE_JSON: &str = r#"{
        "title": "Rick Astley - Never Gonna Give You Up (Official Video) (4K Remaster)",
        "author_name": "Rick Astley",
        "author_url": "https://www.youtube.com/@RickAstleyYT",
        "type": "video",
        "provider_name": "YouTube",
        "thumbnail_url": "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg",
        "thumbnail_width": 480,
        "thumbnail_height": 360,
        "html": "<iframe width=\"200\" height=\"113\"></iframe>"
    }"#;

    /// What TikTok's documentation lists for a video, trimmed.
    const TIKTOK_JSON: &str = r#"{
        "version": "1.0",
        "type": "video",
        "title": "Scarfing down with @xiaomeng.7007",
        "author_url": "https://www.tiktok.com/@scout2015",
        "author_name": "Scout2015",
        "width": "325",
        "height": "578",
        "html": "<iframe></iframe>",
        "thumbnail_width": 325,
        "thumbnail_height": 578,
        "provider_url": "https://www.tiktok.com/",
        "provider_name": "TikTok",
        "thumbnail_url": "https://p16-sign-va.tiktokcdn.com/obj/example.jpg"
    }"#;

    /// What Vimeo's endpoint answered on 2026-12-12, trimmed.
    const VIMEO_JSON: &str = r#"{
        "type": "video",
        "version": "1.0",
        "provider_name": "Vimeo",
        "provider_url": "https://vimeo.com/",
        "title": "The New Vimeo Player (You Know, For Videos)",
        "author_name": "Vimeo",
        "author_url": "https://vimeo.com/staff",
        "duration": 62,
        "thumbnail_url": "https://i.vimeocdn.com/video/452001751-8216e057-d_295x166?region=us",
        "thumbnail_width": 295,
        "thumbnail_height": 166,
        "video_id": 76979871
    }"#;

    /// What TikTok's endpoint actually answered on 2026-12-12, for every
    /// video tried: the embed, and nothing a panel could say.
    const TIKTOK_LIVE_JSON: &str = r#"{"version":"1.0","type":"video","width":"325","height":"578",
        "html":"<iframe></iframe>","provider_url":"https://www.tiktok.com",
        "provider_name":"TikTok","embed_product_id":"6718335390845095173",
        "embed_type":"video"}"#;

    #[test]
    fn youtube_response_yields_title_author_and_thumbnail() {
        let oembed = parse_oembed(YOUTUBE_JSON);
        assert_eq!(
            oembed.title,
            "Rick Astley - Never Gonna Give You Up (Official Video) (4K Remaster)"
        );
        assert_eq!(oembed.author.as_deref(), Some("Rick Astley"));
        assert_eq!(
            oembed.thumbnail.as_deref(),
            Some("https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg")
        );
    }

    #[test]
    fn tiktok_response_yields_title_author_and_thumbnail() {
        let oembed = parse_oembed(TIKTOK_JSON);
        assert_eq!(oembed.title, "Scarfing down with @xiaomeng.7007");
        assert_eq!(oembed.author.as_deref(), Some("Scout2015"));
        assert_eq!(
            oembed.thumbnail.as_deref(),
            Some("https://p16-sign-va.tiktokcdn.com/obj/example.jpg")
        );
    }

    #[test]
    fn vimeo_response_yields_title_author_and_thumbnail() {
        let oembed = parse_oembed(VIMEO_JSON);
        assert_eq!(oembed.title, "The New Vimeo Player (You Know, For Videos)");
        assert_eq!(oembed.author.as_deref(), Some("Vimeo"));
        assert_eq!(
            oembed.thumbnail.as_deref(),
            Some("https://i.vimeocdn.com/video/452001751-8216e057-d_295x166?region=us")
        );
    }

    #[test]
    fn tiktok_live_response_without_text_fields_does_not_panic() {
        let oembed = parse_oembed(TIKTOK_LIVE_JSON);
        assert!(oembed.title.is_empty());
        assert_eq!(oembed.author, None);
        assert_eq!(oembed.thumbnail, None);
    }

    #[test]
    fn vimeo_legacy_field_names_are_accepted() {
        // Vimeo's older v2 video API named these `user_name` and
        // `thumbnail_large`; its oEmbed endpoint does not, so they stay
        // fallbacks.
        let oembed = parse_oembed(
            r#"{"title":"Legacy clip","user_name":"Someone",
                "thumbnail_large":"https://i.vimeocdn.com/video/1_640.jpg"}"#,
        );
        assert_eq!(oembed.author.as_deref(), Some("Someone"));
        assert_eq!(
            oembed.thumbnail.as_deref(),
            Some("https://i.vimeocdn.com/video/1_640.jpg")
        );
    }

    #[test]
    fn standard_field_names_win_over_legacy_aliases() {
        let oembed = parse_oembed(
            r#"{"title":"t","author_name":"Standard","user_name":"Legacy",
                "thumbnail_url":"https://new/1.jpg","thumbnail_large":"https://old/1.jpg"}"#,
        );
        assert_eq!(oembed.author.as_deref(), Some("Standard"));
        assert_eq!(oembed.thumbnail.as_deref(), Some("https://new/1.jpg"));
    }

    #[test]
    fn missing_author_and_thumbnail_are_none() {
        let oembed = parse_oembed(r#"{"title":"only a title"}"#);
        assert_eq!(oembed.title, "only a title");
        assert_eq!(oembed.author, None);
        assert_eq!(oembed.thumbnail, None);
    }

    #[test]
    fn empty_strings_are_treated_as_absent() {
        let oembed = parse_oembed(
            r#"{"title":"  spaced  ","author_name":"  ","thumbnail_url":"","user_name":""}"#,
        );
        assert_eq!(oembed.title, "spaced");
        assert_eq!(oembed.author, None);
        assert_eq!(oembed.thumbnail, None);
    }

    #[test]
    fn unreadable_input_yields_an_empty_answer() {
        for input in [
            "",
            "   ",
            "<html>not json</html>",
            "null",
            "[]",
            "42",
            r#"{"title":42,"author_name":null,"thumbnail_url":["x"]}"#,
        ] {
            let oembed = parse_oembed(input);
            assert!(oembed.title.is_empty(), "{input:?}");
            assert_eq!(oembed.author, None, "{input:?}");
            assert_eq!(oembed.thumbnail, None, "{input:?}");
        }
    }

    #[test]
    fn header_prefers_oembed_and_marks_the_first_screen_ready() {
        let oembed = OEmbed {
            title: "Clip".to_string(),
            author: Some("A".to_string()),
            thumbnail: Some("https://i/1.jpg".to_string()),
        };
        let header = header_from(
            OEmbedAnswer::Answered(oembed),
            "Browser title".into(),
            Site::Youtube,
        );
        assert_eq!(header.title, "Clip");
        assert_eq!(header.author.as_deref(), Some("A"));
        assert_eq!(header.thumbnail.as_deref(), Some("https://i/1.jpg"));
        assert_eq!(header.subtitle, "YouTube");
        assert!(header.ready);
    }

    #[test]
    fn a_site_without_an_endpoint_is_ready_at_once() {
        let header = header_from(
            OEmbedAnswer::Unavailable,
            "A reddit post".into(),
            Site::Reddit,
        );
        assert_eq!(header.title, "A reddit post");
        assert_eq!(header.author, None);
        assert_eq!(header.thumbnail, None);
        assert_eq!(header.subtitle, "Reddit");
        assert!(header.ready, "nothing is pending for Reddit");
    }

    #[test]
    fn a_waiting_frame_stays_pending_only_where_an_answer_can_arrive() {
        let youtube = pending_header(Site::Youtube, "Watch this".to_string());
        assert_eq!(youtube.title, "Watch this");
        assert!(!youtube.ready, "YouTube's oEmbed is still on the wire");
        assert_eq!(youtube.author, None);
        assert_eq!(youtube.thumbnail, None);

        let instagram = pending_header(Site::Instagram, "A post".to_string());
        assert!(instagram.ready, "Instagram will never answer");
        assert_eq!(
            instagram,
            fallback_header(Site::Instagram, "A post".to_string())
        );
    }

    #[test]
    fn an_empty_oembed_title_falls_back_to_the_page_title() {
        let header = header_from(
            OEmbedAnswer::Answered(OEmbed::default()),
            "Page title".to_string(),
            Site::Vimeo,
        );
        assert_eq!(header.title, "Page title");
        assert!(header.ready);
    }

    #[test]
    fn a_blank_page_title_never_leaves_the_header_blank() {
        let header = header_from(OEmbedAnswer::Unavailable, "   ".to_string(), Site::Reddit);
        assert_eq!(header.title, "Reddit");
        assert_eq!(header.subtitle, "Reddit");

        let header = fallback_header(Site::Twitch, String::new());
        assert_eq!(header.title, "Twitch");
        assert_eq!(header.subtitle, "Twitch");
    }

    #[test]
    fn tiktoks_first_screen_promises_only_the_site_name() {
        // Measured: the endpoint sends no fields, and a logged-out page's
        // title is its marketing string. The header is never blank, but it
        // is not the video's name either: that arrives with `-J`.
        let answer = parse_oembed(TIKTOK_LIVE_JSON);
        let header = header_from(
            OEmbedAnswer::Answered(answer),
            "TikTok - Make Your Day".to_string(),
            Site::Tiktok,
        );
        assert!(header.ready);
        assert_eq!(header.subtitle, "TikTok");
        assert_eq!(header.author, None, "hide the author row");
        assert_eq!(header.thumbnail, None, "keep the placeholder box");
    }

    #[test]
    fn every_site_has_a_display_label() {
        let labels = [
            (Site::Youtube, "YouTube"),
            (Site::Tiktok, "TikTok"),
            (Site::Twitter, "X"),
            (Site::Instagram, "Instagram"),
            (Site::Twitch, "Twitch"),
            (Site::Vimeo, "Vimeo"),
            (Site::Reddit, "Reddit"),
        ];
        for (site, label) in labels {
            assert_eq!(site_label(site), label, "{site}");
        }
    }

    #[test]
    fn the_deadline_ends_the_wait_with_a_terminal_header() {
        let mut screen = FirstScreen::new(Site::Youtube, "Watch this".to_string());
        assert!(!screen.is_settled());
        assert!(!screen.header().ready);

        let header = screen
            .unavailable()
            .expect("the deadline is an answer of its own")
            .clone();
        assert!(header.ready, "the panel must stop waiting");
        assert_eq!(header.title, "Watch this", "and it must still say what");
        assert!(screen.is_settled());
        assert_eq!(screen.header(), &header);
    }

    #[test]
    fn a_late_answer_cannot_rewrite_a_settled_header() {
        let mut screen = FirstScreen::new(Site::Youtube, "Watch this".to_string());
        let terminal = screen.unavailable().unwrap().clone();

        let late = OEmbed {
            title: "Much later".to_string(),
            author: Some("Late".to_string()),
            thumbnail: Some("https://i/late.jpg".to_string()),
        };
        assert_eq!(screen.answer(late), None, "the deadline already spoke");
        assert_eq!(screen.unavailable(), None, "and it settles once");
        assert_eq!(screen.header(), &terminal);
    }

    #[test]
    fn an_answer_before_the_deadline_ends_the_wait() {
        let mut screen = FirstScreen::new(Site::Youtube, "Watch this".to_string());
        let header = screen
            .answer(OEmbed {
                title: "Real title".to_string(),
                author: Some("Channel".to_string()),
                thumbnail: None,
            })
            .unwrap()
            .clone();
        assert!(header.ready);
        assert_eq!(header.title, "Real title");
        assert_eq!(header.author.as_deref(), Some("Channel"));
        assert_eq!(
            screen.unavailable(),
            None,
            "the deadline no longer overwrites a real answer"
        );
        assert_eq!(screen.header(), &header);
    }

    #[test]
    fn a_site_without_an_endpoint_settles_before_anything_is_asked() {
        let mut screen = FirstScreen::new(Site::Reddit, "A reddit post".to_string());
        assert!(screen.is_settled());
        assert!(screen.header().ready);
        assert_eq!(
            screen.header(),
            &fallback_header(Site::Reddit, "A reddit post".to_string())
        );
        assert_eq!(screen.answer(OEmbed::default()), None);
    }

    #[test]
    fn the_deadline_wins_a_request_that_never_answers() {
        assert_eq!(
            poll_once(within(future::pending::<u8>(), future::ready(()))),
            None,
            "the deadline ends the wait without an answer"
        );
    }

    #[test]
    fn an_answer_wins_a_deadline_that_never_comes() {
        assert_eq!(
            poll_once(within(future::ready(7u8), future::pending())),
            Some(7)
        );
    }

    /// Drives a future that settles in one poll, with no engine and no clock
    /// to wait on: what `within` answers the first time it is polled.
    fn poll_once<F: Future>(future: F) -> F::Output {
        let mut future = std::pin::pin!(future);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("the future did not settle in one poll"),
        }
    }

    /// The frame the panel paints while a request is on the wire and the
    /// settled fallback are the same shape apart from `ready`: the pin that
    /// keeps a deadline from being written as `Pending` anywhere.
    #[test]
    fn a_waiting_frame_is_not_a_settled_header() {
        let pending = pending_header(Site::Youtube, "Watch this".to_string());
        let settled = fallback_header(Site::Youtube, "Watch this".to_string());
        assert!(!pending.ready, "an answer can still come");
        assert!(settled.ready, "none will");
        assert_eq!(pending.title, settled.title);
        assert_eq!(pending.subtitle, settled.subtitle);
    }
}
