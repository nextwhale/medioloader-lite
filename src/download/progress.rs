// SPDX-License-Identifier: GPL-3.0-only
//! One line of the media library's output, turned into something the queue can
//! use (spec §7.4). The progress bar, the destination path, the merge and audio
//! extraction notices all arrive as text; nothing here shells out or touches a
//! file, so every rule is testable against captured lines.
//!
//! A line that is not one of the recognised shapes returns `None` rather than
//! guessing: the library also prints `[info]`, `[youtube]` and warning lines,
//! and Task 10 keeps those verbatim for the "last 20 lines" drawer.
//!
//! The four sentences of spec §7.4 live in [`crate::error::ErrorKind`];
//! [`user_error_text`] only classifies. It strips the bundled tools' names
//! before matching, because the UI must never echo them (spec §7.2).

use std::path::PathBuf;

use crate::error::ErrorKind;

/// The longest line [`parse_line`] will look at. The reader should cap a line
/// at the same size when reading the child; this early exit is the last line
/// of defence against a runaway child writing a multi-megabyte line (debug
/// builds otherwise spend seconds per such line).
pub const MAX_LINE_BYTES: usize = 64 * 1024;

/// One thing a line of the media library's output means.
#[derive(Debug, Clone, PartialEq)]
pub enum ProgressEvent {
    /// A progress bar update.
    ///
    /// `total == None` means the size is unknown (HLS, live, or a server with
    /// no `Content-Length`): `pct` is then meaningless and must be rendered as
    /// "unknown size" with `done` bytes and `speed`, never as `0%`.
    Percent {
        pct: f32,
        total: Option<u64>,
        done: Option<u64>,
        speed: Option<u64>,
        eta: Option<u32>,
        /// `total` was printed after `~`: the library's estimate, not an exact
        /// `Content-Length`.
        approx: bool,
        /// The trailing `(frag 170/340)` of a fragmented (HLS/DASH) download.
        fragments: Option<(u32, u32)>,
    },
    /// Where the download is being written.
    Destination(PathBuf),
    /// The file was already there and nothing was fetched.
    AlreadyDownloaded(PathBuf),
    /// The final muxed file.
    Merged(PathBuf),
    /// The mp3 the merge tool produced.
    AudioExtracted(PathBuf),
}

/// Parse one line of output. `None` means "not a progress line".
///
/// The summary line a finished download prints (`[download] 100% of 967.79KiB
/// in 00:00:01 at 847.86KiB/s`) arrives as a `Percent` too, with no `eta`. A
/// queue folding these events must therefore be idempotent: keeping the
/// largest percentage seen and keeping the last one both survive it.
///
/// Lines longer than [`MAX_LINE_BYTES`] are rejected before any scanning; the
/// reader should cap a line at the same size so a child cannot make the reader
/// allocate without bound.
pub fn parse_line(line: &str) -> Option<ProgressEvent> {
    if line.len() > MAX_LINE_BYTES {
        return None;
    }
    let line = line.trim_end();
    if let Some(rest) = line.strip_prefix("[Merger] ") {
        return rest
            .strip_prefix("Merging formats into ")
            .and_then(quoted_path)
            .map(ProgressEvent::Merged);
    }
    if let Some(rest) = line.strip_prefix("[ExtractAudio] ") {
        return rest
            .strip_prefix("Destination: ")
            .and_then(path_tail)
            .map(ProgressEvent::AudioExtracted);
    }
    let rest = line.strip_prefix("[download]")?.trim_start();
    if let Some(path) = rest.strip_prefix("Destination: ").and_then(path_tail) {
        return Some(ProgressEvent::Destination(path));
    }
    if let Some(path) = rest
        .strip_suffix(" has already been downloaded")
        .and_then(path_tail)
        // `[download] The file has already been downloaded` is a fixed
        // sentence (`YoutubeDL.py`), not a path; taking it as one would send
        // Task 10 looking for a file named "The file".
        .filter(|path| path.to_str() != Some("The file"))
    {
        return Some(ProgressEvent::AlreadyDownloaded(path));
    }
    parse_percent(rest)
}

/// The path after a marker, or `None` when the marker had nothing after it.
fn path_tail(text: &str) -> Option<PathBuf> {
    let text = text.trim();
    (!text.is_empty()).then(|| PathBuf::from(text))
}

/// The path inside the library's double quotes, verbatim.
///
/// Upstream prints the raw filename with no escaping (`ffmpeg.py`:
/// `f'Merging formats into "{filename}"'`), so a Windows UNC path keeps both
/// leading backslashes, a trailing `\` stays part of the name, and a quote
/// inside the name survives as an inner character. Undoing `\"` here would
/// corrupt real paths.
fn quoted_path(text: &str) -> Option<PathBuf> {
    let text = text.trim();
    path_tail(text.strip_prefix('"')?.strip_suffix('"')?)
}

/// A bar line: `42.3% of ~ 12.34MiB ...`, `1.00MiB of 2.00MiB ...`, or a
/// download of unknown size, `1.00MiB at 1.20MiB/s (00:00:10)`.
fn parse_percent(rest: &str) -> Option<ProgressEvent> {
    if let Some(pct_end) = rest.find('%') {
        let pct: f32 = rest[..pct_end].trim().parse().ok()?;
        if !pct.is_finite() {
            return None;
        }
        let pct = pct.clamp(0.0, 100.0);
        let tail = &rest[pct_end + 1..];
        let (total, approx) = size_fields(tail).unwrap_or((None, false));
        let done = total.map(|bytes| bytes_of_percent(bytes, pct));
        return Some(ProgressEvent::Percent {
            pct,
            total,
            done,
            speed: speed_from(tail),
            eta: eta_from(tail),
            approx,
            fragments: fragments_from(tail),
        });
    }

    if let Some(of) = rest.find(" of ") {
        let done = parse_size(rest[..of].trim())?;
        let tail = &rest[of..];
        let (total, approx) = size_fields(tail)?;
        let total = total?;
        let pct = if total == 0 {
            0.0
        } else {
            (done as f64 / total as f64 * 100.0).clamp(0.0, 100.0) as f32
        };
        return Some(ProgressEvent::Percent {
            pct,
            total: Some(total),
            done: Some(done.min(total)),
            speed: speed_from(tail),
            eta: eta_from(tail),
            approx,
            fragments: fragments_from(tail),
        });
    }

    // `total_bytes` and `total_bytes_estimate` both missing: the bar is
    // `%(_downloaded_bytes_str)s at %(_speed_str)s (%(_elapsed_str)s)`
    // (`downloader/common.py`); the parenthesised time is elapsed, not an ETA.
    let at = rest.find(" at ")?;
    let done = parse_size(rest[..at].trim())?;
    Some(ProgressEvent::Percent {
        pct: 0.0,
        total: None,
        done: Some(done),
        speed: speed_from(rest),
        eta: None,
        approx: false,
        fragments: fragments_from(rest),
    })
}

/// The size after `of`, and whether the library marked it approximate (`~`).
fn size_fields(tail: &str) -> Option<(Option<u64>, bool)> {
    let after_of = tail.trim_start().strip_prefix("of")?.trim_start();
    let (after_tilde, approx) = match after_of.strip_prefix('~') {
        Some(rest) => (rest.trim_start(), true),
        None => (after_of, false),
    };
    let token = after_tilde.split_whitespace().next()?;
    let total = if token.eq_ignore_ascii_case("unknown") {
        None
    } else {
        parse_size(token)
    };
    Some((total, approx))
}

/// The byte count of `pct` of `total`, rounded like the library's own math.
fn bytes_of_percent(total: u64, pct: f32) -> u64 {
    (total as f64 * pct as f64 / 100.0).round() as u64
}

/// `(frag 170/340)` appended to a bar line: the only fragment shape upstream
/// prints (the old `[download] N/M fragments` line does not exist).
fn fragments_from(line: &str) -> Option<(u32, u32)> {
    let marker = "(frag ";
    let start = line.find(marker)? + marker.len();
    let rest = &line[start..];
    let end = rest.find(')')?;
    let (done, total) = rest[..end].split_once('/')?;
    Some((done.trim().parse().ok()?, total.trim().parse().ok()?))
}

/// `1.20MiB/s` after `at`, `None` for `Unknown B/s` and `unknown speed`.
/// A trailing `(HH:MM:SS)` is elapsed time, never an ETA.
fn speed_from(tail: &str) -> Option<u64> {
    let idx = tail.find(" at ")?;
    let mut text = &tail[idx + 4..];
    for marker in [" ETA ", " ("] {
        if let Some(end) = text.find(marker) {
            text = &text[..end];
        }
    }
    let text = text.trim();
    let text = text.strip_suffix("/s").unwrap_or(text).trim();
    if text.is_empty()
        || text
            .split_whitespace()
            .next()?
            .eq_ignore_ascii_case("unknown")
    {
        return None;
    }
    parse_size(text)
}

/// `ETA 00:10`, `ETA 00:00:10`, or `None` for `ETA Unknown`.
fn eta_from(tail: &str) -> Option<u32> {
    let idx = tail.find(" ETA ")?;
    let mut text = &tail[idx + 5..];
    if let Some(end) = text.find(" (") {
        text = &text[..end];
    }
    parse_eta(text)
}

fn parse_eta(text: &str) -> Option<u32> {
    let text = text.trim();
    if text.is_empty() || text.eq_ignore_ascii_case("unknown") {
        return None;
    }
    let mut seconds: u32 = 0;
    let mut parts = 0;
    for part in text.split(':') {
        let value: u32 = part.trim().parse().ok()?;
        seconds = seconds.checked_mul(60)?.checked_add(value)?;
        parts += 1;
        if parts > 3 {
            return None;
        }
    }
    (parts > 0).then_some(seconds)
}

/// `967.79KiB` / `12.34 MiB` into bytes. The library's `format_bytes` always
/// prints binary prefixes, so `KiB/MiB/GiB` are the only ones it produces; the
/// decimal `KB/MB/GB` arms are defensive only.
fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim().trim_start_matches('~').trim();
    let split = text.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let (number, unit) = text.split_at(split);
    let value: f64 = number.parse().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let multiplier = match unit.trim().to_ascii_uppercase().as_str() {
        "B" | "" => 1.0,
        "KIB" => 1024.0,
        "MIB" => 1_048_576.0,
        "GIB" => 1_073_741_824.0,
        "TIB" => 1_099_511_627_776.0,
        "KB" => 1_000.0,
        "MB" => 1_000_000.0,
        "GB" => 1_000_000_000.0,
        "TB" => 1_000_000_000_000.0,
        _ => return None,
    };
    let scaled = value * multiplier;
    if !scaled.is_finite() || scaled < 0.0 || scaled > u64::MAX as f64 {
        return None;
    }
    Some(scaled.round() as u64)
}

/// Map a raw failure line to the one sentence the UI may show (spec §7.4).
/// Login walls are checked before connectivity so an offline-looking
/// `Unable to download ... 403` still offers the sign-in action.
pub fn user_error_text(raw: &str) -> ErrorKind {
    let lower = normalized_for_matching(raw);
    if lower.contains("sign in to confirm") || lower.contains("not a bot") {
        ErrorKind::NeedsLogin
    } else if lower.contains("private video")
        || lower.contains("403")
        // Instagram's `You need to log in to access this content` and X's
        // `NSFW tweet requires authentication`; `raise_login_required` only
        // appends the cookie hint and contains neither `403` nor a download
        // error.
        || lower.contains("login required")
        || lower.contains("requires authentication")
        || lower.contains("need to log in")
    {
        ErrorKind::SiteLoginRequired
    } else if lower.contains("requested format is not available")
        || lower.contains("older than 90 days")
    {
        ErrorKind::LibOutdated
    } else if lower.contains("getaddrinfo")
        || lower.contains("unable to download")
        || lower.contains("nodename nor servname")
        || lower.contains("name or service not known")
    {
        ErrorKind::Network
    } else {
        ErrorKind::Unknown
    }
}

/// The bundled binaries whose names must never reach the UI (spec §7.2).
/// [`scrub_tool_names`] reads this table and nothing else lists the names, so
/// adding a tool is a one-line change that every check follows.
pub const TOOL_NAMES: [&str; 6] = ["yt-dlp", "yt_dlp", "ffmpeg", "ffprobe", "qjs", "deno"];

/// The repo's one and only tool-name stripper: **any** subprocess text that is
/// about to be shown — the failed task's last 20 lines, a postprocessing
/// error, a log drawer — goes through here, because a second list somewhere
/// else drifts and spec §7.2's ban leaks.
///
/// Whole words only, so `denoted` and `ffmpeg2` survive; everything else,
/// including a path's own spacing, is kept byte for byte. That can leave a
/// double space where a name was — the cost of not rewriting the line.
pub fn scrub_tool_names(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut copied = 0usize;
    let mut i = 0usize;
    while i < lower.len() {
        let hit = TOOL_NAMES.iter().find_map(|name| {
            let end = i + name.len();
            (end <= lower.len()
                && &lower_bytes[i..end] == name.as_bytes()
                && (i == 0 || !lower_bytes[i - 1].is_ascii_alphanumeric())
                && (end == lower.len() || !lower_bytes[end].is_ascii_alphanumeric()))
            .then_some(end)
        });
        match hit {
            Some(end) => {
                out.push_str(&raw[copied..i]);
                i = end;
                copied = end;
            }
            None => {
                i += raw[i..].chars().next().map(char::len_utf8).unwrap_or(1);
            }
        }
    }
    out.push_str(&raw[copied..]);
    out
}

/// [`scrub_tool_names`] folded to single spaces, for keyword matching only: a
/// name printed in the middle of a keyword must not hide it.
fn normalized_for_matching(raw: &str) -> String {
    scrub_tool_names(raw)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq)]
    struct Pct {
        pct: f32,
        total: Option<u64>,
        done: Option<u64>,
        speed: Option<u64>,
        eta: Option<u32>,
        approx: bool,
        fragments: Option<(u32, u32)>,
    }

    fn percent(line: &str) -> Pct {
        match parse_line(line) {
            Some(ProgressEvent::Percent {
                pct,
                total,
                done,
                speed,
                eta,
                approx,
                fragments,
            }) => Pct {
                pct,
                total,
                done,
                speed,
                eta,
                approx,
                fragments,
            },
            other => panic!("expected Percent, got {other:?}"),
        }
    }

    #[test]
    fn parses_the_plans_binary_progress_sample() {
        let p = percent("[download]  42.3% of ~  12.34MiB at    1.20MiB/s ETA 00:10");
        assert_eq!(p.pct, 42.3);
        assert_eq!(p.total, Some(12_939_428));
        assert_eq!(p.speed, Some(1_258_291));
        assert_eq!(p.eta, Some(10));
        assert!(p.approx);
        let done = p.done.expect("a byte count derived from the percentage");
        assert!((done as i64 - 5_473_378).abs() <= 1, "{done}");
    }

    #[test]
    fn binary_and_decimal_unit_multipliers_are_distinct() {
        let p = percent("[download] 100% of 1.00KiB at 1.00KiB/s");
        assert_eq!(p.total, Some(1024));
        assert_eq!(p.speed, Some(1024));

        // The assignment's exact sample: 100%, a binary size, a binary speed.
        let p = percent("[download] 100% of 1.00KiB at 500.00KiB/s ETA 00:00");
        assert_eq!(p.pct, 100.0);
        assert_eq!(p.total, Some(1024));
        assert_eq!(p.done, Some(1024));
        assert_eq!(p.speed, Some(512_000));
        assert_eq!(p.eta, Some(0));

        let p = percent("[download] 100% of 1.00MiB at 1.00MiB/s");
        assert_eq!(p.total, Some(1_048_576));
        assert_eq!(p.speed, Some(1_048_576));

        let p = percent("[download] 100% of 1.00GiB at 500.00KiB/s");
        assert_eq!(p.total, Some(1_073_741_824));
        assert_eq!(p.speed, Some(512_000));

        // Defensive only: the library always prints binary prefixes.
        let p = percent("[download] 100% of 1.00KB at 1.00KB/s");
        assert_eq!(p.total, Some(1_000));
        assert_eq!(p.speed, Some(1_000));

        let p = percent("[download]  50.0% of 2.00MB at 10.00MB/s ETA 00:01");
        assert_eq!(p.total, Some(2_000_000));
        assert_eq!(p.speed, Some(10_000_000));
        assert_eq!(p.eta, Some(1));

        let p = percent("[download] 100% of 1.00GB at 500.00KB/s");
        assert_eq!(p.total, Some(1_000_000_000));
        assert_eq!(p.speed, Some(500_000));
    }

    #[test]
    fn approx_flag_tracks_the_tilde() {
        assert!(percent("[download]  10.0% of ~ 12.34MiB at 1.00MiB/s").approx);
        assert!(!percent("[download]  10.0% of 12.34MiB at 1.00MiB/s").approx);
    }

    #[test]
    fn tilde_and_unknown_speed_do_not_lose_the_rest_of_the_line() {
        let p = percent("[download]  42.3% of ~  12.34MiB at unknown speed");
        assert_eq!(p.pct, 42.3);
        assert_eq!(p.total, Some(12_939_428));
        assert_eq!(p.speed, None);
        assert_eq!(p.eta, None);

        // Captured from the bundled binary: the first bar line.
        let p = percent("[download]   0.1% of  967.79KiB at  Unknown B/s ETA Unknown");
        assert_eq!(p.pct, 0.1);
        assert_eq!(p.total, Some(991_017));
        assert_eq!(p.speed, None);
        assert_eq!(p.eta, None);
        assert!(!p.approx);
    }

    #[test]
    fn unknown_total_progress_keeps_bytes_and_speed() {
        // `downloader/common.py`: no total_bytes and no estimate.
        let p = percent("[download]    1.00MiB at    1.20MiB/s (00:00:10)");
        assert_eq!(p.pct, 0.0);
        assert_eq!(p.total, None);
        assert_eq!(p.done, Some(1_048_576));
        assert_eq!(p.speed, Some(1_258_291));
        // The parenthesised time is elapsed, not an ETA.
        assert_eq!(p.eta, None);
        assert!(!p.approx);
        assert_eq!(p.fragments, None);
    }

    #[test]
    fn eta_accepts_two_and_three_part_times() {
        let p = percent("[download]  1.0% of 10.00MiB at 1.00MiB/s ETA 00:00:10");
        assert_eq!(p.eta, Some(10));

        let p = percent("[download]  1.0% of 10.00MiB at 1.00MiB/s ETA 1:02:03");
        assert_eq!(p.eta, Some(3723));
    }

    #[test]
    fn percentages_are_clamped_against_dirty_input() {
        assert_eq!(
            percent("[download] 1000% of  1.00KiB at unknown speed").pct,
            100.0
        );
        assert_eq!(
            percent("[download] -12.5% of  1.00KiB at unknown speed").pct,
            0.0
        );
        assert!(parse_line("[download] NaN% of 1.00KiB").is_none());
    }

    #[test]
    fn done_of_total_progress_is_understood() {
        let p = percent("[download] 1.00MiB of 2.00MiB at 1.00MiB/s ETA 00:01");
        assert_eq!(p.pct, 50.0);
        assert_eq!(p.total, Some(2_097_152));
        assert_eq!(p.done, Some(1_048_576));
        assert_eq!(p.speed, Some(1_048_576));
        assert_eq!(p.eta, Some(1));
        assert!(!p.approx);
    }

    #[test]
    fn parses_destinations_and_finished_paths() {
        assert_eq!(
            parse_line("[download] Destination: /x/Some Video [abc].webm"),
            Some(ProgressEvent::Destination(PathBuf::from(
                "/x/Some Video [abc].webm"
            )))
        );
        assert_eq!(
            parse_line("[download] /x/a.mp4 has already been downloaded"),
            Some(ProgressEvent::AlreadyDownloaded(PathBuf::from("/x/a.mp4")))
        );
        assert_eq!(
            parse_line("[Merger] Merging formats into \"/x/Some Video [abc].mp4\""),
            Some(ProgressEvent::Merged(PathBuf::from(
                "/x/Some Video [abc].mp4"
            )))
        );
        assert_eq!(
            parse_line("[Merger] Merging formats into \"/x/带 空格 与 引号.mp4\""),
            Some(ProgressEvent::Merged(PathBuf::from(
                "/x/带 空格 与 引号.mp4"
            )))
        );
        assert_eq!(
            parse_line("[ExtractAudio] Destination: /x/Some Video [abc].mp3"),
            Some(ProgressEvent::AudioExtracted(PathBuf::from(
                "/x/Some Video [abc].mp3"
            )))
        );
    }

    #[test]
    fn merger_paths_are_taken_verbatim() {
        // A UNC path keeps both leading backslashes.
        assert_eq!(
            parse_line(r#"[Merger] Merging formats into "\\nas\media\a.mp4""#),
            Some(ProgressEvent::Merged(PathBuf::from(r"\\nas\media\a.mp4")))
        );
        // A trailing backslash is part of the name, not an escape.
        assert_eq!(
            parse_line(r#"[Merger] Merging formats into "C:\dir\""#),
            Some(ProgressEvent::Merged(PathBuf::from(r"C:\dir\")))
        );
        // A quote inside the filename survives; the last quote is the closer.
        assert_eq!(
            parse_line(r#"[Merger] Merging formats into "/x/a"b.mp4""#),
            Some(ProgressEvent::Merged(PathBuf::from(r#"/x/a"b.mp4"#)))
        );
    }

    #[test]
    fn fragment_counts_ride_on_the_percentage_line() {
        let p = percent("[download] 100.0% of 1.00MiB at 1.00MiB/s ETA 00:00 (frag 170/340)");
        assert_eq!(p.pct, 100.0);
        assert_eq!(p.total, Some(1_048_576));
        assert_eq!(p.eta, Some(0));
        assert_eq!(p.fragments, Some((170, 340)));

        assert_eq!(percent("[download] 100% of 1.00KiB").fragments, None);
        // Upstream never prints this shape; the parser must not invent it.
        assert!(parse_line("[download]  12/340 fragments").is_none());
    }

    #[test]
    fn the_file_placeholder_is_not_a_path() {
        assert_eq!(
            parse_line("[download] The file has already been downloaded"),
            None
        );
    }

    #[test]
    fn captured_real_lines_parse() {
        let p = percent("[download]   0.3% of  967.79KiB at  367.42KiB/s ETA 00:02");
        assert_eq!(p.pct, 0.3);
        assert_eq!(p.total, Some(991_017));
        assert_eq!(p.speed, Some(376_238));
        assert_eq!(p.eta, Some(2));

        let p = percent("[download] 100.0% of  967.79KiB at    1.39MiB/s ETA 00:00");
        assert_eq!(p.pct, 100.0);
        assert_eq!(p.total, Some(991_017));
        assert_eq!(p.done, Some(991_017));
        assert_eq!(p.speed, Some(1_457_521));
        assert_eq!(p.eta, Some(0));

        // The summary line after a finished download has "in HH:MM:SS", no ETA.
        let p = percent("[download] 100% of  967.79KiB in 00:00:01 at 847.86KiB/s");
        assert_eq!(p.pct, 100.0);
        assert_eq!(p.total, Some(991_017));
        assert_eq!(p.speed, Some(868_209));
        assert_eq!(p.eta, None);

        assert_eq!(
            parse_line("[download] Destination: /tmp/mlprobe/Big_Buck_Bunny_360_10s_1MB.mp4"),
            Some(ProgressEvent::Destination(PathBuf::from(
                "/tmp/mlprobe/Big_Buck_Bunny_360_10s_1MB.mp4"
            )))
        );
    }

    #[test]
    fn non_progress_lines_are_none() {
        for line in [
            "",
            "[info] Big_Buck_Bunny_360_10s_1MB: Downloading 1 format(s): mp4",
            "[debug] Command-line config: ['--newline']",
            "WARNING: [youtube] No title found in player responses",
            "[youtube] jNQXAC9IVRw: Downloading webpage",
            "[hlsnative] Total fragments: 340",
            "[download] junk",
            "[download] useless% of nothing",
            "[download]  Destination:   ",
            "[Merger] Merging formats into \"unterminated",
            "[ExtractAudio] Not converting audio; file is already in target format",
        ] {
            assert!(parse_line(line).is_none(), "{line}");
        }
    }

    #[test]
    fn a_runaway_line_is_rejected_before_parsing() {
        let mut line = String::from("[download] 100% of 1.00KiB");
        line.push_str(&"x".repeat(MAX_LINE_BYTES));
        assert!(line.len() > MAX_LINE_BYTES);
        assert!(parse_line(&line).is_none());

        // A line exactly at the cap is still parsed.
        let mut fits = String::from("[download] 100% of 1.00KiB");
        fits.push_str(&" ".repeat(MAX_LINE_BYTES - fits.len()));
        assert_eq!(fits.len(), MAX_LINE_BYTES);
        assert_eq!(percent(&fits).total, Some(1024));
    }

    #[test]
    fn keyword_table_maps_to_the_four_sentences() {
        let cases = [
            (
                "ERROR: [youtube] x: Sign in to confirm you’re not a bot.",
                ErrorKind::NeedsLogin,
            ),
            (
                "ERROR: [youtube] x: Private video.",
                ErrorKind::SiteLoginRequired,
            ),
            (
                "ERROR: Unable to download JSON metadata: HTTP Error 403: Forbidden",
                ErrorKind::SiteLoginRequired,
            ),
            (
                "ERROR: [instagram] abc: You need to log in to access this content",
                ErrorKind::SiteLoginRequired,
            ),
            (
                "ERROR: [twitter] 123: NSFW tweet requires authentication",
                ErrorKind::SiteLoginRequired,
            ),
            (
                "ERROR: [youtube] x: Login required: use --cookies for authentication",
                ErrorKind::SiteLoginRequired,
            ),
            (
                "ERROR: Requested format is not available",
                ErrorKind::LibOutdated,
            ),
            (
                "ERROR: [youtube] x: Requested format is not available; your yt-dlp is older than 90 days",
                ErrorKind::LibOutdated,
            ),
            ("ERROR: getaddrinfo failed", ErrorKind::Network),
            (
                "ERROR: Unable to download webpage: <urlopen error [Errno 8] nodename nor servname provided, or not known>",
                ErrorKind::Network,
            ),
            ("ERROR: something else entirely", ErrorKind::Unknown),
            (
                "WARNING: [youtube] No title found in player responses",
                ErrorKind::Unknown,
            ),
            ("", ErrorKind::Unknown),
        ];
        for (raw, want) in cases {
            assert_eq!(user_error_text(raw), want, "{raw}");
        }
    }

    #[test]
    fn the_scrub_table_is_the_only_banned_word_list() {
        // Both consumers are asserted against `TOOL_NAMES` itself, so adding a
        // tool (aria2c, phantomjs, …) tightens these checks with no edit here.
        assert!(!TOOL_NAMES.is_empty());
        for raw in [
            "ERROR: yt-dlp exited with code 1",
            "ERROR: [Merger] ffmpeg exited with code 1",
            "ERROR: qjs: SyntaxError: unexpected token",
            "ERROR: deno not found",
            "ERROR: Postprocessing: WARNING: unable to obtain file audio codec with ffprobe",
        ] {
            let kind = user_error_text(raw);
            let sentence = kind.to_string().to_ascii_lowercase();
            let key = kind.t_key().to_ascii_lowercase();
            let shown = scrub_tool_names(raw).to_ascii_lowercase();
            for name in TOOL_NAMES {
                assert!(!sentence.contains(name), "{kind:?} for {raw}");
                assert!(!key.contains(name), "{kind:?} for {raw}");
                assert!(!shown.contains(name), "{raw} -> {shown}");
            }
        }

        // Every name the table knows is scrubbed wherever it was printed.
        for name in TOOL_NAMES {
            let line = format!("ERROR: {name} exited with code 1");
            assert!(
                !scrub_tool_names(&line).to_ascii_lowercase().contains(name),
                "{line}"
            );
            assert_eq!(user_error_text(&line), ErrorKind::Unknown, "{line}");
        }
    }

    #[test]
    fn scrubbing_keeps_the_line_and_drops_names_and_lookalikes() {
        assert_eq!(
            scrub_tool_names("ERROR: yt-dlp and FFmpeg and qjs and deno"),
            "ERROR:  and  and  and "
        );
        assert_eq!(scrub_tool_names("denoted ffmpeg2"), "denoted ffmpeg2");
        assert_eq!(
            scrub_tool_names("/x/带  空格/ffmpeg.mp4"),
            "/x/带  空格/.mp4"
        );
    }

    #[test]
    fn a_tool_name_between_words_does_not_hide_the_keyword() {
        assert_eq!(
            user_error_text("ERROR: Unable to yt-dlp download webpage"),
            ErrorKind::Network
        );
    }
}
