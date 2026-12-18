// SPDX-License-Identifier: GPL-3.0-only
//! Reading `yt-dlp -J` dumps into the format list the panel offers, plus the
//! page-level cache that keeps a sniff from running twice (spec §7.2, §6.2).

pub mod oembed;

use std::collections::HashMap;
use std::fmt;
use std::path::Path;

use serde_json::Value;

use crate::cfg;
use crate::components::BinPaths;
use crate::error::ErrorKind;
use crate::sites;

/// One row of the panel's format list (spec §6.3, §7.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaFormat {
    /// The library's own format id (`137`, `download`, ...): what a download
    /// task pins and what its dedupe key is built from.
    pub id: String,
    /// What the button says: `1080p` for a video row, `128kbps` for audio.
    pub label: String,
    pub height: Option<u32>,
    /// Frames per second; the panel marks anything above 30 (spec §5.2).
    pub fps: Option<u32>,
    pub ext: String,
    pub vcodec: String,
    pub acodec: String,
    /// `filesize` if the dump gave one, else `filesize_approx`; many of
    /// YouTube's high-bitrate rows carry neither.
    pub approx_size: Option<u64>,
    /// The row has no audio track, so the file only plays after the merge
    /// tool runs (spec §7.3: this is why the merge tool ships).
    pub needs_audio_merge: bool,
    /// An audio-only row: the "audio" section of the panel.
    pub is_audio_only: bool,
    /// Pixels wide: a portrait TikTok row is `1080x1920`, and the label alone
    /// (`1920p`) would misread as a landscape height.
    pub width: Option<u32>,
    /// kbps: `tbr`, falling back to `vbr` for a video row and `abr` for an
    /// audio row.
    pub tbr: Option<u64>,
    /// `SDR`, `HDR10`, `HLG`, ...: without transcoding (spec §7.3) an HDR
    /// download is the second "plays but looks wrong" case after the
    /// container itself.
    pub dynamic_range: Option<String>,
}

/// What one page holds (spec §6.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaInfo {
    /// The whitelist name [`sites::classify`] gives the page, or the
    /// extractor's own name for a host we do not download from.
    pub site: String,
    pub page_url: String,
    pub title: String,
    pub author: String,
    pub thumbnail: Option<String>,
    pub duration_secs: Option<u64>,
    /// Video rows, deduped by `height-fps-ext`, sorted height then fps down.
    pub formats: Vec<MediaFormat>,
    /// Audio rows, deduped by `acodec-abr-ext`, sorted by bitrate down.
    pub audio_formats: Vec<MediaFormat>,
    /// When the dump was read. [`parse_dump`] leaves `0`;
    /// [`SniffCache::put`] stamps the clock it is given.
    pub fetched_at_ms: u64,
}

/// Why a sniff produced nothing (spec §7.2, §7.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SniffError {
    /// The dump read fine but listed no downloadable row.
    NoFormats,
    /// The page is a collection rather than one item. `--no-playlist` only
    /// protects YouTube: a Reddit post with two videos, an Instagram `/p`
    /// carousel and a Vimeo `/album` still return a playlist (spec §7.1), and
    /// the panel must not offer to download all of them.
    NotASingleVideo,
    /// A wall we can name: the bot check, a login, an outdated library.
    Kind(ErrorKind),
    /// The library did not answer before the deadline
    /// (`proc::ProcError::Timeout`).
    Timeout,
    /// Output we could not read at all; the text belongs in the task detail.
    Parse(String),
}

impl fmt::Display for SniffError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SniffError::NoFormats => f.write_str("no formats in the dump"),
            SniffError::NotASingleVideo => f.write_str("the page is a collection, not one item"),
            SniffError::Kind(kind) => write!(f, "{kind}"),
            SniffError::Timeout => f.write_str("the media library did not answer in time"),
            SniffError::Parse(text) => write!(f, "unreadable dump: {text}"),
        }
    }
}

impl std::error::Error for SniffError {}

/// The argv of a metadata-only read of one page (spec §7.2).
///
/// `-J` (`--dump-single-json`) is the whole point of the call: it prints one
/// JSON blob, which is what [`parse_dump`] can hand to `from_str`. Lowercase
/// `-j` prints one object per video, so two entries would arrive as two
/// concatenated documents and parse as neither.
///
/// `--playlist-items 1` is not decoration: among the whitelisted extractors
/// the `noplaylist` flag is only honoured by YouTube. Reddit's post with two
/// videos builds a playlist (`yt_dlp/extractor/reddit.py:371-391`), Instagram
/// `/p/<code>` carousels and Vimeo `/album|showcase/<id>` pages do the same,
/// so the dump is capped at its first item here — and [`parse_dump`] still
/// refuses a playlist result. The download path (Task 8, Task 10) must pass
/// the same pair, and reject a multi-entry result.
///
/// `--no-warnings` is deliberately **not** passed: the library's "older than
/// 90 days" notice goes through `report_warning` (`yt_dlp/update.py`), which
/// is silent under `--no-warnings`, and that sentence is spec §7.4's fourth
/// one — the panel's in-place "update" button. Warnings land on stderr, which
/// never reaches `parse_dump` (`proc` keeps the two streams apart); scan them
/// with [`user_error_kind`].
pub fn dump_json_args(page_url: &str, bins: &BinPaths, cookies: Option<&Path>) -> Vec<String> {
    let mut args = vec![
        "-J".to_string(),
        "--ignore-config".to_string(),
        "--skip-download".to_string(),
        "--no-playlist".to_string(),
        "--playlist-items".to_string(),
        "1".to_string(),
        "--no-check-formats".to_string(),
        "--newline".to_string(),
        "--js-runtimes".to_string(),
        format!("quickjs:{}", bins.qjs.display()),
    ];
    // Spec §7.2 puts `--no-check-certificates` on the metadata read so a site with
    // a broken chain still yields its format list. That tolerance has a price: it
    // makes the connection impersonable. Sending the imported sign-in over such a
    // connection hands the cookies to whoever is listening, and the same attacker
    // then authors the "formats" the panel shows — so the two never combine. With
    // cookies the certificate must verify; without them the read stays tolerant.
    if cookies.is_none() {
        args.push("--no-check-certificates".to_string());
    }
    if let Some(cookies) = cookies {
        args.push("--cookies".to_string());
        args.push(cookies.display().to_string());
    }
    args.push(page_url.to_string());
    args
}

/// Turn the stdout of a `-J` run into the panel's data. Stderr is prose: give
/// it to [`user_error_kind`] instead. (Text that is not JSON is still scanned
/// for the walls of spec §7.4, so a caller that merged the two streams works.)
///
/// Only the fields the panel and the downloader need are read: `formats[]`,
/// `title`, `uploader`/`channel`, `thumbnail`, `duration` and `extractor`.
pub fn parse_dump(json: &str, page_url: &str) -> Result<MediaInfo, SniffError> {
    let dump: Value = match serde_json::from_str(json) {
        Ok(dump) => dump,
        Err(error) => return Err(fallback_error(json, &error.to_string())),
    };
    if !dump.is_object() {
        return Err(fallback_error(json, "the dump was not a JSON object"));
    }
    if is_playlist(&dump) {
        return Err(SniffError::NotASingleVideo);
    }

    // A broadcast in progress is not a finished video either. The URL alone cannot
    // tell them apart — a live stream is watched at `watch?v=…` just like a VOD — so
    // the dump is the only place that knows, and this is the only guard that catches
    // both spellings. `was_live` is deliberately not matched: a finished stream has
    // a real file to download (spec §2/G12, README's "No live recording").
    if dump
        .get("is_live")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || matches!(
            dump.get("live_status").and_then(Value::as_str),
            Some("is_live")
        )
    {
        return Err(SniffError::NotASingleVideo);
    }
    // A dump that parsed but named no row — missing key, empty array, or
    // nothing but storyboard placeholders — means the library answered and
    // had nothing to offer. Unreadable output is `Parse`, above.
    let rows = match dump.get("formats").and_then(Value::as_array) {
        Some(rows) if !rows.is_empty() => rows,
        _ => return Err(no_rows(json)),
    };

    let mut video: Vec<Row> = Vec::new();
    let mut audio: Vec<Row> = Vec::new();
    for row in rows {
        let vcodec = codec(row, "vcodec");
        let acodec = codec(row, "acodec");
        let has_video = vcodec != NONE;
        let has_audio = acodec != NONE;
        // Storyboards and the `ext: mhtml` placeholder rows carry no codec at
        // all; they are not media a user could download.
        if !has_video && !has_audio {
            continue;
        }
        let height = whole(row, "height");
        let note = text(row, "format_note");
        let size_exact = big(row, "filesize");
        let size_approx = big(row, "filesize_approx");
        // One bitrate per row: it decides between two rows that share a key,
        // it is stored as `tbr`, and for an audio row it is also what the label
        // says. They must be the same number — the library writes `abr` only
        // for ISM and USP manifests (`yt_dlp/extractor/common.py`), never for
        // MPD, so grouping on the raw `abr` would collapse every DASH audio
        // track of Reddit or Twitch into one button.
        let bitrate = bitrate(
            row,
            if has_video {
                ["tbr", "vbr"]
            } else {
                ["abr", "tbr"]
            },
        );
        let format = MediaFormat {
            id: text(row, "format_id").unwrap_or_default(),
            label: if has_video {
                video_label(height, note.as_deref())
            } else {
                audio_label(bitrate)
            },
            height,
            fps: whole(row, "fps"),
            ext: text(row, "ext").unwrap_or_default(),
            vcodec: vcodec.clone(),
            acodec,
            approx_size: size_exact.or(size_approx),
            needs_audio_merge: has_video && !has_audio,
            is_audio_only: !has_video,
            width: whole(row, "width"),
            tbr: bitrate,
            dynamic_range: high_dynamic_range(row),
        };
        let entry = Row {
            family: vcodec_family(&vcodec),
            bitrate: bitrate.unwrap_or(0),
            size_exact,
            size_approx,
            format,
        };
        if entry.format.is_audio_only {
            audio.push(entry);
        } else {
            video.push(entry);
        }
    }
    if video.is_empty() && audio.is_empty() {
        return Err(no_rows(json));
    }

    Ok(MediaInfo {
        site: sites::classify(page_url)
            .map(|hit| hit.site.to_string())
            .or_else(|| text(&dump, "extractor"))
            .unwrap_or_default(),
        page_url: page_url.to_string(),
        title: text(&dump, "title")
            .or_else(|| text(&dump, "fulltitle"))
            .unwrap_or_default(),
        author: text(&dump, "uploader")
            .or_else(|| text(&dump, "channel"))
            .unwrap_or_default(),
        thumbnail: text(&dump, "thumbnail"),
        duration_secs: big(&dump, "duration"),
        formats: dedupe_video(video),
        audio_formats: dedupe_audio(audio),
        fetched_at_ms: 0,
    })
}

/// A dump row that survived classification, with the numbers the dedupe needs
/// but the panel does not show.
struct Row {
    format: MediaFormat,
    /// The normalised codec family; part of a video row's key.
    family: String,
    /// kbps: what decides between two rows with the same key, what the audio
    /// label is built from, and the scale factor for a borrowed size.
    bitrate: u64,
    /// The row's exact and approximate sizes, kept apart so a group can lend
    /// its winner a size the winner itself lacks.
    size_exact: Option<u64>,
    size_approx: Option<u64>,
}

/// A size some row of the group knew, with that row's bitrate. The winner is
/// always the group's highest-bitrate row, so handing its size over untouched
/// understates the file by the bitrate ratio — measured 35-54% on YouTube's
/// lengthless itags, which is exactly the number a user picks a row by.
#[derive(Clone, Copy)]
struct Donor {
    size: u64,
    bitrate: u64,
}

/// One dedupe group: the surviving row plus, separately, the best exact and
/// the best approximate size any member knew.
struct Bucket {
    winner: Row,
    exact: Option<Donor>,
    approx: Option<Donor>,
}

/// Collapse rows sharing `height-fps-ext-codec`, keeping the highest bitrate;
/// equal bitrates keep the row the library listed first, which is its own
/// order of preference.
///
/// The codec family is in the key because "no transcoding" leaves the user to
/// pick the H.264 row by hand (spec §7.3): a 1080p mp4 that holds both avc1
/// and av01 is two real choices, not one.
fn dedupe_video(rows: Vec<Row>) -> Vec<MediaFormat> {
    let mut buckets = gather(rows, |a, b| {
        a.format.height == b.format.height
            && a.format.fps == b.format.fps
            && a.format.ext == b.format.ext
            && a.family == b.family
    });
    for bucket in &mut buckets {
        backfill_size(bucket);
    }
    distinguish(&mut buckets);

    // Height then fps down; at the same size the row that plays everywhere
    // goes first (spec §7.3), then the highest bitrate.
    buckets.sort_by(|a, b| {
        let a = &a.winner;
        let b = &b.winner;
        (b.format.height.unwrap_or(0), b.format.fps.unwrap_or(0))
            .cmp(&(a.format.height.unwrap_or(0), a.format.fps.unwrap_or(0)))
            .then_with(|| playability(&a.family).cmp(&playability(&b.family)))
            .then_with(|| b.bitrate.cmp(&a.bitrate))
    });
    buckets
        .into_iter()
        .map(|bucket| bucket.winner.format)
        .collect()
}

/// Collapse rows sharing `acodec-bitrate-ext`, then sort by bitrate down. The
/// key is the same kbps number the label prints, so two tracks that would show
/// the same button are one row and two that differ never are. A row without a
/// height still sorts: it lands at the bottom, behind every measured row.
fn dedupe_audio(rows: Vec<Row>) -> Vec<MediaFormat> {
    let mut buckets = gather(rows, |a, b| {
        a.format.acodec == b.format.acodec && a.bitrate == b.bitrate && a.format.ext == b.format.ext
    });
    for bucket in &mut buckets {
        backfill_size(bucket);
    }
    buckets.sort_by_key(|bucket| std::cmp::Reverse(bucket.winner.bitrate));
    buckets
        .into_iter()
        .map(|bucket| bucket.winner.format)
        .collect()
}

fn gather(rows: Vec<Row>, same_key: impl Fn(&Row, &Row) -> bool) -> Vec<Bucket> {
    let mut buckets: Vec<Bucket> = Vec::new();
    for row in rows {
        let donor = |size: Option<u64>| {
            size.map(|size| Donor {
                size,
                bitrate: row.bitrate,
            })
        };
        let (exact, approx) = (donor(row.size_exact), donor(row.size_approx));
        match buckets
            .iter_mut()
            .find(|bucket| same_key(&bucket.winner, &row))
        {
            Some(bucket) => {
                bucket.exact = best(bucket.exact, exact);
                bucket.approx = best(bucket.approx, approx);
                if row.bitrate > bucket.winner.bitrate {
                    bucket.winner = row;
                }
            }
            None => buckets.push(Bucket {
                winner: row,
                exact,
                approx,
            }),
        }
    }
    buckets
}

/// The donor closest to the winner's bitrate: the nearer the two rows are, the
/// less the scaling below has to stretch.
fn best(held: Option<Donor>, candidate: Option<Donor>) -> Option<Donor> {
    match (held, candidate) {
        (Some(held), Some(candidate)) => Some(if candidate.bitrate > held.bitrate {
            candidate
        } else {
            held
        }),
        (held @ Some(_), None) => held,
        (None, candidate) => candidate,
    }
}

/// Give a row that states no size the group's, scaled by the bitrate ratio, so
/// the printed `≈ size` matches the file the user is about to download. An
/// exact `filesize` beats an approximation, and a row with no size of its own
/// in a group that has none stays empty rather than borrowing across codecs.
fn backfill_size(bucket: &mut Bucket) {
    if bucket.winner.format.approx_size.is_some() {
        return;
    }
    let donor = match bucket.exact.or(bucket.approx) {
        Some(donor) => donor,
        None => return,
    };
    let winner = bucket.winner.bitrate;
    bucket.winner.format.approx_size = Some(if donor.bitrate == 0 || winner == 0 {
        donor.size
    } else {
        donor.size.saturating_mul(winner) / donor.bitrate
    });
}

/// What a button reads: label, container, and whether the >30fps badge lights.
fn identity(bucket: &Bucket) -> (String, String, bool) {
    let format = &bucket.winner.format;
    (
        format.label.clone(),
        format.ext.clone(),
        format.fps.unwrap_or(0) > 30,
    )
}

/// Two buttons that read the same are a bug the user cannot work around, so
/// rows sharing a visible identity are pulled apart:
///
/// 1. rows that differ by codec: every one but the H.264 row carries its codec
///    (`1080p · AV1`). H.264 is what the system player opens, and choosing it
///    by hand is the whole compensation for not transcoding (spec §7.3) —
///    YouTube really does list VP9 144p next to H.264 144p in one mp4 group.
/// 2. rows still colliding afterwards: same codec, different frame rate, and
///    neither rate trips the badge (144p VP9 at 13 and at 25fps) carry their
///    rate.
fn distinguish(buckets: &mut [Bucket]) {
    // Decisions come from a snapshot: one row's suffix must not hide the clash
    // that earns another row its own (144p VP9 exists at both 13 and 25fps).
    let before: Vec<(String, String, bool)> = buckets.iter().map(identity).collect();
    for index in 0..buckets.len() {
        let family = buckets[index].winner.family.clone();
        let clash = (0..buckets.len()).any(|other| {
            other != index
                && before[other] == before[index]
                && buckets[other].winner.family != family
        });
        if clash && family != "avc" {
            let label = buckets[index].winner.format.label.clone();
            buckets[index].winner.format.label = format!("{label} · {}", family.to_uppercase());
        }
    }

    let labelled: Vec<(String, String, bool)> = buckets.iter().map(identity).collect();
    let rates: Vec<Option<u32>> = buckets
        .iter()
        .map(|bucket| bucket.winner.format.fps)
        .collect();
    for index in 0..buckets.len() {
        let clash = (0..buckets.len()).any(|other| {
            other != index && labelled[other] == labelled[index] && rates[other] != rates[index]
        });
        if clash && let Some(fps) = rates[index] {
            let label = buckets[index].winner.format.label.clone();
            buckets[index].winner.format.label = format!("{label} · {fps}fps");
        }
    }
}

/// The one place in this crate that folds a codec string into a family: the
/// dedupe key, the label suffix and Task 11's "will this play" hint all read
/// it, because upstream spells the same codec three different ways —
///
/// - YouTube writes a profile-qualified fourcc (`avc1.4d4015`, `vp09.00.40.08`,
///   `av01.0.12M.08`);
/// - TikTok writes the bare literal `h264` (`yt_dlp/extractor/tiktok.py:465,474,570`);
/// - `avc3` reaches us only through HLS's `parse_codecs`
///   (`yt_dlp/utils/_utils.py:3069`);
/// - Dolby Vision (`dvh1`, `dvhe`) is HEVC to a user, not a fifth button.
///
/// Case-folded, so `H264` and `h264` land in one family. This is **not** the
/// same question as `download::args::is_avc1`: the selector there matches
/// `avc1.*` only, because it is handed to the library as a match pattern and a
/// `h264` or `avc3` row has to be pinned by format id instead. The two readings
/// differ on purpose — nobody should "unify" one with the other.
///
/// One split Task 11 still has to make below this fold: QuickTime opens `hvc1`
/// but not `hev1`, so inside `hevc` it must look at the raw `vcodec`.
pub fn vcodec_family(vcodec: &str) -> String {
    let head = vcodec
        .split('.')
        .next()
        .unwrap_or(vcodec)
        .to_ascii_lowercase();
    match head.as_str() {
        "avc1" | "avc3" | "h264" => "avc".to_string(),
        "vp09" => "vp9".to_string(),
        "av01" => "av1".to_string(),
        "hvc1" | "hev1" | "hvc3" | "hev2" | "hevc" | "dvh1" | "dvhe" => "hevc".to_string(),
        other => other.to_string(),
    }
}

/// 0 for the codec the system player can open, 1 for the rest.
fn playability(family: &str) -> u8 {
    if family == "avc" { 0 } else { 1 }
}

/// The walls of spec §7.4, read out of anything the library printed.
///
/// `-J` writes JSON to stdout and complaints to stderr, and `proc` keeps the
/// two streams apart, so the caller hands the stderr lines here and the stdout
/// to [`parse_dump`]. This is why [`dump_json_args`] omits `--no-warnings`:
/// the "older than 90 days" line is a `report_warning`, and silencing warnings
/// silences the fourth sentence for good. The second trigger for
/// [`ErrorKind::LibOutdated`] — the bundled library being over 90 days old by
/// its own version date, which a silent run never mentions — is Task 17's
/// component check; this function is the only sniff-side entry point for it.
pub fn user_error_kind(raw: &str) -> Option<ErrorKind> {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("sign in to confirm") {
        Some(ErrorKind::NeedsLogin)
    } else if lower.contains("private video")
        || lower.contains("error 403")
        || lower.contains("403 forbidden")
    {
        Some(ErrorKind::SiteLoginRequired)
    } else if lower.contains("older than 90 days") {
        Some(ErrorKind::LibOutdated)
    } else {
        None
    }
}

fn fallback_error(raw: &str, reason: &str) -> SniffError {
    user_error_kind(raw)
        .map(SniffError::Kind)
        .unwrap_or_else(|| SniffError::Parse(reason.to_string()))
}

/// A result that holds several items: a playlist, a multi-video post, or any
/// dump carrying a non-empty `entries` array. An empty one is not a
/// collection — it is the library saying there was nothing to list.
fn is_playlist(dump: &Value) -> bool {
    matches!(
        text(dump, "_type").as_deref(),
        Some("playlist") | Some("multi_video")
    ) || matches!(
        text(dump, "type").as_deref(),
        Some("playlist") | Some("multi_video")
    ) || dump
        .get("entries")
        .and_then(Value::as_array)
        .is_some_and(|entries| !entries.is_empty())
}

const NONE: &str = "none";

/// A row's label: a `format_note` shaped like a resolution wins, because that
/// is the name the site gives the format. Prose notes are never shown —
/// `web_viewer`, `Story`, `medium`, `1080p60`, and on DASH sites
/// `DASH video, mp4_dash` all describe something else than a size.
fn video_label(height: Option<u32>, note: Option<&str>) -> String {
    match note.filter(|note| is_resolution(note)) {
        Some(note) => note.to_string(),
        None => match height {
            Some(height) => format!("{height}p"),
            None => "video".to_string(),
        },
    }
}

/// An audio row's label, `128kbps`, from the same kbps number its dedupe key
/// groups by. With no bitrate at all the row reads `audio`; the library's own
/// note (`DASH audio, mp4_dash`) is not something a user can act on.
fn audio_label(bitrate: Option<u64>) -> String {
    match bitrate {
        Some(bitrate) if bitrate > 0 => format!("{bitrate}kbps"),
        _ => "audio".to_string(),
    }
}

/// `SDR` is what everything is by default and tells the panel nothing; only a
/// real HDR tag (`HDR10`, `HLG`, `dvh1`) is kept.
fn high_dynamic_range(row: &Value) -> Option<String> {
    text(row, "dynamic_range").filter(|range| !range.eq_ignore_ascii_case("SDR"))
}

fn is_resolution(note: &str) -> bool {
    note.strip_suffix(['p', 'P'])
        .is_some_and(|digits| !digits.is_empty() && digits.parse::<u32>().is_ok_and(|n| n > 0))
}

fn text(row: &Value, key: &str) -> Option<String> {
    row.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// A codec as the library writes it: absent, empty or `"none"` all mean the
/// row has no such track.
fn codec(row: &Value, key: &str) -> String {
    text(row, key).unwrap_or_else(|| NONE.to_string())
}

/// A whole number the library may print as an integer or as a float
/// (`25` and `25.0` are the same fps).
fn whole(row: &Value, key: &str) -> Option<u32> {
    big(row, key).and_then(|value| u32::try_from(value).ok())
}

fn big(row: &Value, key: &str) -> Option<u64> {
    row.get(key).and_then(number)
}

/// `null`, a non-number and a negative all read as "the dump did not say".
fn number(value: &Value) -> Option<u64> {
    let number = value.as_number()?;
    number.as_u64().or_else(|| {
        number
            .as_f64()
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map(|value| value.round() as u64)
    })
}

/// The first of `keys` that holds a positive bitrate: the library writes `0`
/// for the track a row does not have.
fn bitrate(row: &Value, keys: [&str; 2]) -> Option<u64> {
    keys.into_iter()
        .find_map(|key| big(row, key).filter(|value| *value > 0))
}

/// Text that named no row still gets its wall recognised before it becomes a
/// plain "no formats".
fn no_rows(raw: &str) -> SniffError {
    user_error_kind(raw)
        .map(SniffError::Kind)
        .unwrap_or(SniffError::NoFormats)
}

/// The in-memory page cache (spec §7.2, §6.2): a sniff costs 5-20 s, so
/// reloading a tab or stepping back must not pay for it again. Keyed by the
/// page URL, fresh for [`cfg::SNIFF_CACHE_TTL_SECS`].
///
/// The clock is always the caller's: nothing here reads the wall time, which
/// is what makes the TTL testable.
#[derive(Debug, Default)]
pub struct SniffCache {
    entries: HashMap<String, MediaInfo>,
}

impl SniffCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// The sniff for `url`, or `None` when nothing was cached or the entry is
    /// at least the TTL old; a stale entry is dropped on the way out.
    pub fn get(&mut self, url: &str, now_ms: u64) -> Option<&MediaInfo> {
        let ttl_ms = cfg::SNIFF_CACHE_TTL_SECS * 1_000;
        let info = self.entries.get(url)?;
        if now_ms.saturating_sub(info.fetched_at_ms) >= ttl_ms {
            self.entries.remove(url);
            return None;
        }
        self.entries.get(url)
    }

    /// Store `info` under `url`, stamped with `now_ms`, replacing whatever the
    /// page had.
    pub fn put(&mut self, url: &str, mut info: MediaInfo, now_ms: u64) {
        info.fetched_at_ms = now_ms;
        self.entries.insert(url.to_string(), info);
    }

    /// Drop every entry (the settings page's "free up space", spec §12.3).
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};

    use serde_json::Value;

    use super::*;
    use crate::error::ErrorKind;

    const YOUTUBE_DUMP: &str = include_str!("../../tests/fixtures/ytdlp-youtube.json");
    const TIKTOK_DUMP: &str = include_str!("../../tests/fixtures/ytdlp-tiktok.json");
    const GALLERY_DUMP: &str = include_str!("../../tests/fixtures/ytdlp-reddit-gallery.json");

    const YOUTUBE_URL: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
    const TIKTOK_URL: &str = "https://www.tiktok.com/@user/video/7312345678901";
    const REDDIT_URL: &str =
        "https://www.reddit.com/r/some_subreddit/comments/1ab2c3/two_clips_from_the_game/";

    fn youtube() -> MediaInfo {
        parse_dump(YOUTUBE_DUMP, YOUTUBE_URL).expect("the YouTube fixture parses")
    }

    fn tiktok() -> MediaInfo {
        parse_dump(TIKTOK_DUMP, TIKTOK_URL).expect("the TikTok fixture parses")
    }

    fn row<'a>(info: &'a MediaInfo, id: &str) -> &'a MediaFormat {
        info.formats
            .iter()
            .find(|format| format.id == id)
            .unwrap_or_else(|| panic!("no video format {id}"))
    }

    fn group_ids<'a>(info: &'a MediaInfo, height: u32, fps: u32, ext: &str) -> Vec<&'a str> {
        info.formats
            .iter()
            .filter(|format| {
                format.height == Some(height) && format.fps == Some(fps) && format.ext == ext
            })
            .map(|format| format.id.as_str())
            .collect()
    }

    fn bins() -> BinPaths {
        BinPaths {
            dir: PathBuf::from("/data/bin"),
            ytdlp: PathBuf::from("/data/bin/yt-dlp"),
            qjs: PathBuf::from("/data/bin/qjs"),
            ffmpeg: PathBuf::from("/data/bin/ffmpeg"),
        }
    }

    #[test]
    fn video_rows_dedupe_by_height_fps_ext_and_codec_keeping_the_highest_bitrate() {
        let info = youtube();
        let raw: Value = serde_json::from_str(YOUTUBE_DUMP).unwrap();
        let raw_video_rows = raw["formats"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|format| {
                format["vcodec"]
                    .as_str()
                    .is_some_and(|codec| codec != "none" && !codec.is_empty())
            })
            .count();
        assert!(
            info.formats.len() < raw_video_rows,
            "{} deduped is not below {raw_video_rows} raw rows",
            info.formats.len()
        );
        assert_eq!(info.formats.len(), 34);

        let keys: HashSet<_> = info
            .formats
            .iter()
            .map(|format| {
                (
                    format.height,
                    format.fps,
                    format.ext.clone(),
                    vcodec_family(&format.vcodec),
                )
            })
            .collect();
        assert_eq!(keys.len(), info.formats.len());

        // 144p/25fps/mp4 holds 269 and 160 (avc), 603 (vp9) and 394 (av1):
        // one survivor per codec, avc first, and 269 has the highest tbr
        // (168.13). The 360p group also holds the combined itag 18; the
        // video-only 230 has the higher tbr and drops it.
        assert_eq!(group_ids(&info, 144, 25, "mp4"), ["269", "603", "394"]);
        assert_eq!(row(&info, "230").height, Some(360));
        assert_eq!(row(&info, "270").height, Some(1080));
        assert!(!info.formats.iter().any(|format| format.id == "18"));

        // Task 11's hint needs an H.264 mp4 and a VP9/AV1 high-resolution row.
        assert!(row(&info, "270").vcodec.starts_with("avc1"));
        assert!(info.formats.iter().any(|format| {
            format.height == Some(2160)
                && (format.vcodec.starts_with("vp09") || format.vcodec.starts_with("av01"))
        }));
    }

    #[test]
    fn codec_family_keeps_the_playable_h264_row_beside_vp9_and_av1() {
        let info = youtube();
        // Real 1080p25 mp4 rows: 270 avc1, 614 vp09, 399 av01 — all stay.
        assert_eq!(group_ids(&info, 1080, 25, "mp4"), ["270", "614", "399"]);
        assert_eq!(row(&info, "270").label, "1080p");
        assert_eq!(row(&info, "614").label, "1080p · VP9");
        assert_eq!(row(&info, "399").label, "1080p · AV1");

        // The synthetic 60fps clash follows the same rule.
        assert_eq!(
            group_ids(&info, 1080, 60, "mp4"),
            ["synth-270", "synth-614"]
        );
        assert_eq!(row(&info, "synth-270").label, "1080p");
        assert_eq!(row(&info, "synth-614").label, "1080p · VP9");

        // YouTube has no H.264 at 1440p or 2160p — exactly the rows that
        // need the "plays in VLC" hint — and both VP9 and AV1 stay visible.
        assert_eq!(group_ids(&info, 1440, 25, "mp4"), ["620", "400"]);
        assert_eq!(group_ids(&info, 1440, 60, "webm"), ["synth-308"]);
        assert_eq!(group_ids(&info, 2160, 25, "mp4"), ["625", "401"]);
        // A size with a single codec keeps its plain label.
        assert_eq!(row(&info, "synth-308").label, "1440p");
    }

    #[test]
    fn sizes_prefer_filesize_then_lend_from_the_group_at_the_winners_bitrate() {
        let info = youtube();
        // 248 (1080p webm) carries both numbers; its own exact one wins.
        assert_eq!(row(&info, "248").approx_size, Some(30_846_580));
        let audio = info
            .audio_formats
            .iter()
            .find(|format| format.id == "140")
            .unwrap();
        assert_eq!(audio.approx_size, Some(3_449_447));

        // The survivor 270 states no size and lends 137's 80,911,999 bytes.
        // Printed raw that is a third short of the file the user gets, because
        // the lender is always the lower-bitrate sibling: 4688kbps over 213s is
        // 124,818,000 bytes, and the shown number has to agree with it.
        let implied =
            |format: &MediaFormat| format.tbr.unwrap() * 1_000 / 8 * info.duration_secs.unwrap();
        for id in ["270", "269"] {
            let shown = row(&info, id)
                .approx_size
                .unwrap_or_else(|| panic!("{id} has a size to lend"));
            let truth = implied(row(&info, id));
            assert!(
                shown.abs_diff(truth) * 10 <= truth,
                "{id} shows {shown} bytes, its own bitrate implies {truth}"
            );
        }

        // A group that knows no size says so rather than borrowing across
        // codecs: 625 (2160p vp09) and 620 (1440p vp09) are lengthless, while
        // the av01 sibling's bytes describe a different file.
        assert!(row(&info, "625").approx_size.is_none());
        assert!(row(&info, "620").approx_size.is_none());
        assert!(row(&info, "synth-270").approx_size.is_none());

        // A loser's filesize_approx still reaches the winner that has none,
        // scaled: 123456 bytes at 1000kbps is 246912 at 2000kbps.
        let only_approx = parse_dump(
            r#"{"title":"t","formats":[
                {"format_id":"winner","ext":"mp4","vcodec":"avc1.4D401F","acodec":"none","height":720,"fps":30,"tbr":2000,"filesize":null},
                {"format_id":"loser","ext":"mp4","vcodec":"avc1.4D401F","acodec":"none","height":720,"fps":30,"tbr":1000,"filesize_approx":123456}
            ]}"#,
            YOUTUBE_URL,
        )
        .unwrap();
        assert_eq!(only_approx.formats.len(), 1);
        assert_eq!(only_approx.formats[0].id, "winner");
        assert_eq!(only_approx.formats[0].approx_size, Some(246_912));

        // `ext` is carried through untouched. mkv only appears as a format
        // ext on other sites (on YouTube it is a container yt-dlp picks when
        // merging), so it is pinned here, not in the YouTube fixture.
        let mkv = parse_dump(
            r#"{"title":"t","formats":[{"format_id":"m","ext":"mkv","vcodec":"av01.0.12M.08","acodec":"none","height":1440,"fps":30,"tbr":5000,"dynamic_range":"HDR10"}]}"#,
            YOUTUBE_URL,
        )
        .unwrap();
        assert_eq!(mkv.formats[0].ext, "mkv");
        assert_eq!(mkv.formats[0].dynamic_range.as_deref(), Some("HDR10"));
    }

    #[test]
    fn video_only_rows_ask_for_an_audio_merge() {
        let info = youtube();
        assert!(!info.formats.is_empty());
        for format in &info.formats {
            assert_eq!(format.acodec, "none", "{}", format.id);
            assert!(format.needs_audio_merge, "{}", format.id);
            assert!(!format.is_audio_only);
        }
        for format in &info.audio_formats {
            assert!(format.is_audio_only);
            assert!(!format.needs_audio_merge);
            assert_eq!(format.vcodec, "none");
        }
    }

    #[test]
    fn audio_rows_dedupe_by_codec_bitrate_ext_with_kbps_labels() {
        let info = youtube();
        assert_eq!(info.audio_formats.len(), 5);
        for format in &info.audio_formats {
            assert!(format.label.ends_with("kbps"), "{format:?}");
            assert!(
                format.label[..format.label.len() - 4]
                    .chars()
                    .all(|c| c.is_ascii_digit()),
                "{format:?}"
            );
        }
        let keys: HashSet<_> = info
            .audio_formats
            .iter()
            .map(|format| {
                (
                    format.acodec.clone(),
                    format.label.clone(),
                    format.ext.clone(),
                )
            })
            .collect();
        assert_eq!(keys.len(), info.audio_formats.len());

        // Two rows with the same codec/bitrate/ext are one entry; the lower
        // bitrate is a different key and survives.
        let duplicated = r#"{"title":"t","formats":[
            {"format_id":"a","ext":"m4a","vcodec":"none","acodec":"mp4a.40.2","abr":128.0,"filesize":1},
            {"format_id":"b","ext":"m4a","vcodec":"none","acodec":"mp4a.40.2","abr":128.0,"filesize":2},
            {"format_id":"c","ext":"m4a","vcodec":"none","acodec":"mp4a.40.2","abr":64.0,"filesize":3}
        ]}"#;
        let parsed = parse_dump(duplicated, YOUTUBE_URL).unwrap();
        assert_eq!(parsed.audio_formats.len(), 2);
        assert_eq!(parsed.audio_formats[0].label, "128kbps");
        assert_eq!(parsed.audio_formats[1].label, "64kbps");

        // MPD and HLS audio carry no `abr` at all (the library writes it only
        // for ISM and USP), so the key and the label both come from the row's
        // bitrate: otherwise Reddit and Twitch offer one audio button reading
        // "DASH audio, mp4_dash".
        let dash = parse_dump(
            r#"{"title":"t","formats":[
                {"format_id":"audio-1","ext":"m4a","vcodec":"none","acodec":"mp4a.40.2","tbr":128.0,"format_note":"DASH audio, mp4_dash","filesize":1300000},
                {"format_id":"audio-2","ext":"m4a","vcodec":"none","acodec":"mp4a.40.2","tbr":64.0,"format_note":"DASH audio, mp4_dash","filesize":640000},
                {"format_id":"audio-3","ext":"webm","vcodec":"none","acodec":"opus","tbr":48.0,"format_note":"DASH audio, webm","filesize":480000}
            ]}"#,
            YOUTUBE_URL,
        )
        .unwrap();
        let labels: Vec<&str> = dash
            .audio_formats
            .iter()
            .map(|format| format.label.as_str())
            .collect();
        assert_eq!(labels, ["128kbps", "64kbps", "48kbps"]);
        assert!(
            !dash
                .audio_formats
                .iter()
                .any(|format| format.label.contains("DASH") || format.label.contains("mp4_dash")),
            "{labels:?}"
        );
    }

    #[test]
    fn formats_sort_by_height_then_fps_descending_and_audio_by_bitrate() {
        let info = youtube();
        let order: Vec<(u32, u32)> = info
            .formats
            .iter()
            .map(|format| (format.height.unwrap_or(0), format.fps.unwrap_or(0)))
            .collect();
        assert!(order.windows(2).all(|pair| pair[0] >= pair[1]), "{order:?}");
        assert_eq!(info.formats.first().unwrap().height, Some(2160));

        // 1440p: the 60fps vp9 row outranks the 25fps rows.
        let first_1440 = info
            .formats
            .iter()
            .position(|format| format.height == Some(1440))
            .unwrap();
        assert_eq!(info.formats[first_1440].id, "synth-308");
        assert_eq!(info.formats[first_1440].fps, Some(60));

        // 1080p: the 60fps rows come first, avc ahead of vp9.
        let first_1080 = info
            .formats
            .iter()
            .position(|format| format.height == Some(1080))
            .unwrap();
        assert_eq!(info.formats[first_1080].id, "synth-270");

        // 144p is the bottom group, and inside it 13fps comes last.
        assert_eq!(info.formats.last().unwrap().id, "602");

        let ids: Vec<&str> = info
            .audio_formats
            .iter()
            .map(|format| format.id.as_str())
            .collect();
        assert_eq!(ids, ["140", "251", "250", "139", "249"]);
    }

    #[test]
    fn progressive_tiktok_row_is_a_single_format_without_a_merge() {
        let info = tiktok();
        assert_eq!(info.site, "tiktok");
        assert_eq!(info.page_url, TIKTOK_URL);
        assert_eq!(info.formats.len(), 1);
        let row = &info.formats[0];
        assert!(!row.needs_audio_merge);
        assert!(!row.is_audio_only);
        assert_eq!(row.vcodec, "h264");
        assert_eq!(row.acodec, "aac");
        assert_eq!(row.label, "1920p"); // "play" is not a resolution
        assert_eq!(row.fps, Some(60));
        assert_eq!(row.width, Some(1080));
        assert_eq!(row.tbr, Some(4510));
        // "SDR" is the default and would make every row look like HDR.
        assert!(row.dynamic_range.is_none());
        assert_eq!(row.approx_size, Some(8_456_789));
        assert!(info.audio_formats.is_empty());
    }

    #[test]
    fn labels_use_a_resolution_format_note_and_ignore_other_notes() {
        let info = youtube();
        // format_note "1080p" (248) is used verbatim; a missing note falls
        // back to the height (269 carries no note).
        assert_eq!(row(&info, "248").label, "1080p");
        assert_eq!(row(&info, "269").label, "144p");

        // A note that only looks like a resolution is preferred even when it
        // disagrees with height: it is what the extractor calls the format.
        let noted = parse_dump(
            r#"{"title":"t","formats":[{"format_id":"a","ext":"mp4","vcodec":"avc1","acodec":"none","height":1076,"fps":30,"format_note":"1080p"}]}"#,
            YOUTUBE_URL,
        )
        .unwrap();
        assert_eq!(noted.formats[0].label, "1080p");

        // Notes like "web_viewer", "Story" or "1080p60" are not resolutions.
        for note in ["web_viewer", "Story", "1080p60"] {
            let dump = format!(
                r#"{{"title":"t","formats":[{{"format_id":"a","ext":"mp4","vcodec":"avc1","acodec":"none","height":720,"fps":30,"format_note":"{note}"}}]}}"#
            );
            assert_eq!(
                parse_dump(&dump, YOUTUBE_URL).unwrap().formats[0].label,
                "720p",
                "{note}"
            );
        }
    }

    #[test]
    fn no_two_buttons_read_the_same() {
        let info = youtube();
        let visible: HashSet<_> = info
            .formats
            .iter()
            .map(|format| {
                (
                    format.label.clone(),
                    format.ext.clone(),
                    format.fps.unwrap_or(0) > 30,
                )
            })
            .collect();
        assert_eq!(
            visible.len(),
            info.formats.len(),
            "{:?}",
            info.formats
                .iter()
                .map(|format| (
                    format.id.clone(),
                    format.label.clone(),
                    format.ext.clone(),
                    format.fps
                ))
                .collect::<Vec<_>>()
        );

        // YouTube lists VP9 144p beside H.264 144p in one mp4 group, at 13 and
        // 25fps. If both read "144p" the user cannot pick H.264, and Task 11's
        // hint — which reads the extension, and mp4 is playable — stays silent.
        let p144: Vec<&MediaFormat> = info
            .formats
            .iter()
            .filter(|format| format.height == Some(144) && format.ext == "mp4")
            .collect();
        assert_eq!(p144.len(), 4);
        assert_eq!(row(&info, "269").label, "144p");
        assert_eq!(row(&info, "394").label, "144p · AV1");
        assert_eq!(row(&info, "603").label, "144p · VP9 · 25fps");
        assert_eq!(row(&info, "602").label, "144p · VP9 · 13fps");
    }

    #[test]
    fn codec_families_fold_case_and_dolby_vision_together() {
        let mixed = parse_dump(
            r#"{"title":"t","formats":[
                {"format_id":"upper-h264","ext":"mp4","vcodec":"H264","acodec":"none","height":720,"fps":30,"tbr":900},
                {"format_id":"dotted-avc","ext":"mp4","vcodec":"AVC1.640028","acodec":"none","height":720,"fps":30,"tbr":1200},
                {"format_id":"dovi","ext":"mp4","vcodec":"dvh1.05.06","acodec":"none","height":720,"fps":30,"tbr":1500}
            ]}"#,
            YOUTUBE_URL,
        )
        .unwrap();
        // H264 and AVC1.640028 are the same row, and Dolby Vision is HEVC to
        // the user rather than a fifth button reading "720p · DVH1".
        let ids: Vec<&str> = mixed
            .formats
            .iter()
            .map(|format| format.id.as_str())
            .collect();
        assert_eq!(ids, ["dotted-avc", "dovi"]);
        assert_eq!(mixed.formats[0].label, "720p");
        assert_eq!(mixed.formats[1].label, "720p · HEVC");
    }

    #[test]
    fn family_reads_every_upstream_spelling_of_one_codec() {
        // YouTube's profile-qualified fourcc, TikTok's bare literal and HLS's
        // avc3 all mean H.264; case never changes the answer.
        for spelling in ["h264", "H264", "avc1.4d4015", "AVC1.640028", "avc3"] {
            assert_eq!(vcodec_family(spelling), "avc", "{spelling}");
        }
        for spelling in ["hvc1.2.4.L120.B0", "hev1.1.6.L93.B0", "dvh1.05.06"] {
            assert_eq!(vcodec_family(spelling), "hevc", "{spelling}");
        }
        assert_eq!(vcodec_family("vp09.00.40.08"), "vp9");
        assert_eq!(vcodec_family("av01.0.12M.08"), "av1");
        // Task 11 still has to split hvc1 from hev1 under this fold: QuickTime
        // opens the former and not the latter.
        assert_eq!(vcodec_family("hvc1"), vcodec_family("hev1"));
    }

    #[test]
    fn dump_args_pin_one_item_and_forbid_batch_flags() {
        let page = "https://www.youtube.com/watch?v=x";
        let args = dump_json_args(page, &bins(), None);
        // Without `-J` the run prints a human-readable simulation instead of
        // JSON, and the panel never fills in: the flag must be there.
        assert_eq!(args.first().map(String::as_str), Some("-J"));
        assert!(args.iter().any(|arg| arg == "--skip-download"));
        assert!(args.iter().any(|arg| arg == "--no-playlist"));
        // Warnings stay visible: `--no-warnings` would swallow the "older than
        // 90 days" line that spec §7.4's fourth sentence depends on.
        assert!(!args.iter().any(|arg| arg == "--no-warnings"));
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "--playlist-items" && pair[1] == "1"),
            "{args:?}"
        );
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "--js-runtimes" && pair[1] == "quickjs:/data/bin/qjs"),
            "{args:?}"
        );
        assert_eq!(args.last().map(String::as_str), Some(page));
        assert!(!args.iter().any(|arg| arg == "--embed-subs"));
        assert!(!args.iter().any(|arg| arg == "--yes-playlist"));
        assert!(
            !args
                .iter()
                .any(|arg| arg == "--batch-file" || arg == "-a" || arg.starts_with("--batch"))
        );

        let with_cookies = dump_json_args(page, &bins(), Some(Path::new("/data/cookies.txt")));
        let flag = with_cookies
            .iter()
            .position(|arg| arg == "--cookies")
            .expect("a --cookies flag");
        assert_eq!(with_cookies[flag + 1], "/data/cookies.txt");
        // The two never combine: with the imported sign-in the certificate has to
        // verify, or whoever impersonates the site reads the cookies and authors the
        // format list in the same breath.
        assert!(
            !with_cookies
                .iter()
                .any(|arg| arg == "--no-check-certificates"),
            "{with_cookies:?}"
        );
        assert!(
            args.iter().any(|arg| arg == "--no-check-certificates"),
            "the cookie-less read keeps spec §7.2's tolerance"
        );
    }

    #[test]
    fn output_without_the_json_flag_is_not_silently_empty() {
        // What a run without `-J` really prints. Reading it as "no formats"
        // would hide the missing flag behind an empty panel; it has to be a
        // parse failure the task detail can show.
        let simulated = "[youtube] Extracting URL: https://www.youtube.com/watch?v=x\n\
                         [youtube] x: Downloading webpage\n\
                         [info] x: Downloading 1 format(s): 270+251\n";
        assert!(matches!(
            parse_dump(simulated, YOUTUBE_URL),
            Err(SniffError::Parse(_))
        ));
        // Same for the `null` a failed run leaves on stdout.
        assert!(matches!(
            parse_dump("null\n", YOUTUBE_URL),
            Err(SniffError::Parse(_))
        ));
        // And stderr prose maps to the wall it names (Task 9's download-side
        // equivalent is `user_error_text`).
        assert_eq!(
            user_error_kind("WARNING: Your version of yt-dlp is older than 90 days"),
            Some(ErrorKind::LibOutdated)
        );
    }

    #[test]
    fn dump_errors_map_to_user_facing_kinds() {
        fn kind(text: &str) -> SniffError {
            parse_dump(text, YOUTUBE_URL).unwrap_err()
        }

        assert_eq!(
            kind("ERROR: [youtube] x: Sign in to confirm you're not a bot."),
            SniffError::Kind(ErrorKind::NeedsLogin)
        );
        assert_eq!(
            kind("ERROR: [youtube] x: Private video."),
            SniffError::Kind(ErrorKind::SiteLoginRequired)
        );
        assert_eq!(
            kind("ERROR: Unable to download JSON metadata: HTTP Error 403: Forbidden"),
            SniffError::Kind(ErrorKind::SiteLoginRequired)
        );
        assert_eq!(
            kind(
                "ERROR: [youtube] x: Requested format is not available; your library is older than 90 days"
            ),
            SniffError::Kind(ErrorKind::LibOutdated)
        );
        assert_eq!(kind(r#"{"title":"t","formats":[]}"#), SniffError::NoFormats);
        assert_eq!(kind(r#"{"title":"t"}"#), SniffError::NoFormats);
        // Storyboard placeholders carry no codec and are not media.
        assert_eq!(
            kind(
                r#"{"title":"t","formats":[{"format_id":"sb0","ext":"mhtml","vcodec":"none","acodec":"none"}]}"#
            ),
            SniffError::NoFormats
        );
        assert!(matches!(kind("not json at all"), SniffError::Parse(_)));
    }

    #[test]
    fn a_playlist_dump_is_not_a_single_video() {
        assert_eq!(
            parse_dump(GALLERY_DUMP, REDDIT_URL).unwrap_err(),
            SniffError::NotASingleVideo
        );
        // The `entries` array alone is enough, even without `_type`.
        let no_type = r#"{"title":"t","entries":[{"id":"a","formats":[]}]}"#;
        assert_eq!(
            parse_dump(no_type, REDDIT_URL).unwrap_err(),
            SniffError::NotASingleVideo
        );

        // An empty `entries` array is not a collection, it is nothing to show.
        assert_eq!(
            parse_dump(r#"{"title":"t","entries":[]}"#, REDDIT_URL).unwrap_err(),
            SniffError::NoFormats
        );
    }

    #[test]
    fn a_live_broadcast_is_not_a_download_target() {
        let rows = r#""formats":[{"format_id":"18","ext":"mp4","height":360,"vcodec":"avc1.42001E","acodec":"mp4a.40.2","filesize":10}]"#;
        // The URL cannot tell a live stream from a VOD — both are watched at
        // `watch?v=…` — so the dump is the only place that knows.
        assert_eq!(
            parse_dump(
                &format!(r#"{{"title":"t","is_live":true,{rows}}}"#),
                YOUTUBE_URL
            )
            .unwrap_err(),
            SniffError::NotASingleVideo
        );
        assert_eq!(
            parse_dump(
                &format!(r#"{{"title":"t","live_status":"is_live",{rows}}}"#),
                YOUTUBE_URL
            )
            .unwrap_err(),
            SniffError::NotASingleVideo
        );
        // A stream that has already ended carries a real file: refusing it would
        // throw away the VODs the user can download (spec §7.1).
        let finished = parse_dump(
            &format!(r#"{{"title":"t","live_status":"was_live",{rows}}}"#),
            YOUTUBE_URL,
        )
        .expect("a finished live is downloadable");
        assert_eq!(finished.formats.len(), 1);
    }

    #[test]
    fn metadata_comes_from_the_dump_and_the_page_url_decides_the_site() {
        let info = youtube();
        assert_eq!(info.site, "youtube");
        assert_eq!(info.page_url, YOUTUBE_URL);
        assert_eq!(
            info.title,
            "Rick Astley - Never Gonna Give You Up (Official Video) (4K Remaster)"
        );
        assert_eq!(info.author, "Rick Astley");
        assert_eq!(info.duration_secs, Some(213));
        assert!(
            info.thumbnail
                .as_deref()
                .is_some_and(|thumbnail| thumbnail.starts_with("https://"))
        );

        // A host outside the whitelist falls back to the extractor name.
        let info = parse_dump(TIKTOK_DUMP, "https://example.com/v/1").unwrap();
        assert_eq!(info.site, "tiktok");
    }

    #[test]
    fn cache_hits_within_the_ttl_and_expires_at_it() {
        let ttl_ms = cfg::SNIFF_CACHE_TTL_SECS * 1000;
        let now = 1_700_000_000_000;
        let mut cache = SniffCache::new();
        assert!(cache.get(TIKTOK_URL, now).is_none());

        cache.put(TIKTOK_URL, tiktok(), now);
        let hit = cache.get(TIKTOK_URL, now + 1).expect("a fresh entry");
        assert_eq!(hit.title, "A very short dance clip");
        assert_eq!(hit.fetched_at_ms, now);

        assert!(cache.get(TIKTOK_URL, now + ttl_ms).is_none());
        assert!(cache.is_empty(), "the expired entry is evicted");

        // Re-putting the same URL replaces the entry instead of appending.
        cache.put(TIKTOK_URL, tiktok(), now);
        cache.put(TIKTOK_URL, tiktok(), now + 5);
        assert_eq!(cache.len(), 1);
        assert_eq!(
            cache.get(TIKTOK_URL, now + 6).unwrap().fetched_at_ms,
            now + 5
        );

        cache.put(YOUTUBE_URL, youtube(), now);
        assert_eq!(cache.len(), 2);
        cache.clear();
        assert!(cache.is_empty());
        assert!(cache.get(YOUTUBE_URL, now).is_none());
        assert!(cache.get(TIKTOK_URL, now).is_none());
    }
}
