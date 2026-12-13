// SPDX-License-Identifier: Apache-2.0
//! The argv of one download (spec §7.3). Nothing here shells out: the result
//! is a `Vec<String>` the caller hands to `proc::spawn`, so a path with spaces
//! or Chinese characters stays one argument and is never quoted (spec §3.3).
//!
//! `build` answers two questions the plan's table fixes: which selector pins
//! the row the user clicked, and whether to ask for subtitles at all. The
//! system language arrives on [`DownloadSpec::sys_lang`] instead of being read
//! here — `nsh_core::platform` answers only inside the engine, and an injected
//! language is the one that can be tested (the lesson Task 5 learned about the
//! clock).
//!
//! What the argv never does is touch a video or audio stream: no remux, no
//! re-encode, no `--embed-subs` (spec §7.3). The merge tool, pointed at with
//! `--ffmpeg-location`, is used only for the two post-processing steps §7.3
//! keeps by design: converting a subtitle container (`--convert-subs srt`) and
//! extracting the audio track as mp3 — the latter is a lossy re-encode of the
//! audio, and it happens only on an audio-only row.

use std::path::{Path, PathBuf};

use crate::components::{BinPaths, js_runtime_arg};
use crate::settings::Settings;
use crate::sniff::MediaFormat;

/// The row the user picked, plus where its file goes and the two languages
/// the subtitle rule compares.
#[derive(Debug, Clone)]
pub struct DownloadSpec {
    /// The single-item page URL, and always the last argv entry.
    pub page_url: String,
    /// The format row clicked in the panel (Task 6).
    pub format: MediaFormat,
    /// The finished file's directory: the fixed `Downloads/MedioLoader Lite/`
    /// the caller resolved (spec §6.2).
    pub out_dir: PathBuf,
    /// The file's name without its extension, already made unique (collision
    /// suffix applied) and **sanitised** by the caller: no path separators (a
    /// `/` would make the library create a subdirectory), not absolute (it
    /// would replace `out_dir` in the join), and `%` escaped for the template
    /// (`%` → `%%`) so a title containing `%(id)s` is not substituted.
    /// `out_stem` rather than `%(title)s` on purpose: a second download of the
    /// same title makes the library print "has already been downloaded" and
    /// exit 0 without producing anything, so the unique name has to be settled
    /// before the run (Task 10/11).
    pub out_stem: String,
    /// The page title, kept for the task row and the filename dedupe key
    /// (spec §7.5); the file itself is named from [`DownloadSpec::out_stem`].
    pub title: String,
    /// The whitelist host, for the filename dedupe key (spec §7.5).
    pub source_host: String,
    /// The page's own language, if the caller knows it (a dump's `language`,
    /// or `None`). Subtitles are only worth fetching in a language the video
    /// is not already spoken in (spec §7.3).
    pub video_lang: Option<String>,
    /// The **system** language, resolved by the caller (spec §11) — not
    /// `settings.locale`, which is the interface language the user forced and
    /// would make subtitles appear and vanish with a UI setting. `None` means
    /// unknown, which asks for no subtitles rather than for every track.
    pub sys_lang: Option<String>,
}

/// An audio row: the library's own best-sounding stream, then the mp3 the
/// panel's "音频" section promises (spec §7.3: the merge tool's second job).
const AUDIO_SELECTOR: &str = "bestaudio";

/// Nothing was known about the row, so ask for the most playable pair and
/// name the container, or a VP9 pair would land in an mkv.
const FALLBACK_SELECTOR: &str =
    "bestvideo[ext=mp4][vcodec^=avc1]+bestaudio[ext=m4a]/bestvideo+bestaudio/best";

/// The argv for one download: [`DownloadSpec`] rendered against the installed
/// binaries, the user's settings, and the imported cookie file if there is one
/// (spec §7.3, §12.2).
///
/// [`DownloadSpec::out_stem`] is trusted as an already-sanitised unique name;
/// producing it belongs to the caller (Task 11's `unique_path`), which owns
/// uniqueness. This function only joins it under `out_dir`.
pub fn build(
    spec: &DownloadSpec,
    bins: &BinPaths,
    st: &Settings,
    cookies: Option<&Path>,
) -> Vec<String> {
    let mut args: Vec<String> = Vec::with_capacity(24);

    // The common block, spec §7.3. `--no-playlist` alone is not enough: the
    // Vimeo `/album`, Reddit multi-video post and Instagram `/p` carousel
    // extractors ignore `noplaylist` outright, so the item count is capped
    // here too (Global Constraints). `--no-warnings` is deliberately absent:
    // the library routes its "older than 90 days" notice through
    // `report_warning`, which `no_warnings` silences, and that line is what
    // `user_error_text` maps to the "update the resolver" branch (spec §7.4).
    // Warnings therefore land on stderr; the caller parses stdout as JSON and
    // keeps stderr for the error text.
    for flag in [
        "--ignore-config",
        "--newline",
        "--progress",
        "--continue",
        "--no-playlist",
    ] {
        args.push((*flag).to_string());
    }
    push_pair(&mut args, "--playlist-items", "1");
    args.extend(js_runtime_arg(bins));
    push_pair(
        &mut args,
        "--ffmpeg-location",
        &bins.ffmpeg.display().to_string(),
    );
    if let Some(cookies) = cookies {
        push_pair(&mut args, "--cookies", &cookies.display().to_string());
    }

    push_format(&mut args, &spec.format);

    // One argument, quoting left to whoever execs the vector: a stem with
    // spaces, Chinese characters or a `%` is not re-quoted or escaped here.
    let template = spec.out_dir.join(format!("{}.%(ext)s", spec.out_stem));
    push_pair(&mut args, "-o", &template.display().to_string());

    if let Some(lang) = subtitle_lang(st, spec) {
        // A locale tag is not a track code: sites write `en`, `zh-Hans` ...,
        // so the flag carries the candidates that tag can stand for.
        let candidates = subtitle_candidates(lang).join(",");
        args.push("--write-subs".to_string());
        args.push("--write-auto-subs".to_string());
        push_pair(&mut args, "--sub-langs", &candidates);
        push_pair(&mut args, "--sub-format", "srt/best");
        push_pair(&mut args, "--convert-subs", "srt");
    }

    args.push(spec.page_url.clone());
    args
}

fn push_pair(args: &mut Vec<String>, flag: &str, value: &str) {
    args.push(flag.to_string());
    args.push(value.to_string());
}

/// The `-f` block for one panel row, in the order spec §7.3's table gives.
fn push_format(args: &mut Vec<String>, format: &MediaFormat) {
    if format.is_audio_only {
        push_pair(args, "-f", AUDIO_SELECTOR);
        args.push("--extract-audio".to_string());
        push_pair(args, "--audio-format", "mp3");
        push_pair(args, "--audio-quality", "0");
        return;
    }

    // A row that already carries audio is exactly the file the user clicked,
    // so pin it by id. A `/best` behind it would answer an unlisted or stale
    // id by quietly downloading another format than the panel's label and the
    // task's dedupe key describe; the library's own "Requested format is not
    // available" is the failure Task 9 turns into "update the resolver".
    if !format.id.is_empty() && !format.needs_audio_merge {
        push_pair(args, "-f", &format.id);
        return;
    }

    // `Np` + mp4 + `avc1`: a rung of a quality ladder rather than one stream,
    // so the selector re-picks the best H.264 pair at that size (spec §7.3:
    // playability is chosen here because nothing is transcoded). Two guards:
    // the number comes from `MediaFormat::height` — a crowded row's label is
    // `1080p · AV1` (Task 6), and splicing that in would ask for
    // `height<=1080p · AV1`; and the row's own codec must be exactly the
    // `avc1` spelling the selector can name, or a VP9 row in an mp4 would be
    // answered with another codec at another size.
    let resolution_row = format.ext.eq_ignore_ascii_case("mp4")
        && is_plain_resolution(&format.label)
        && is_avc1(&format.vcodec);
    if let Some(height) = format.height.filter(|height| *height > 0 && resolution_row) {
        push_pair(args, "-f", &height_selector(height));
        return;
    }

    // A specific row with no audio track: pin that row and give it audio.
    if !format.id.is_empty() {
        push_pair(
            args,
            "-f",
            &format!("{}+bestaudio[ext=m4a]/bestaudio/best", format.id),
        );
        return;
    }

    push_pair(args, "-f", FALLBACK_SELECTOR);
    push_pair(args, "--merge-output-format", "mp4");
}

/// Whether `label` says nothing but a resolution (`1080p`), which is what
/// makes a row a quality choice rather than one stream.
fn is_plain_resolution(label: &str) -> bool {
    label.strip_suffix(['p', 'P']).is_some_and(|digits| {
        !digits.is_empty()
            && digits.bytes().all(|byte| byte.is_ascii_digit())
            && digits.parse::<u32>().is_ok_and(|value| value > 0)
    })
}

/// `bestvideo[height<=N][ext=mp4][vcodec^=avc1]+bestaudio[ext=m4a]/
/// bestvideo[height<=N]+bestaudio/best`
fn height_selector(height: u32) -> String {
    format!(
        "bestvideo[height<={height}][ext=mp4][vcodec^=avc1]+bestaudio[ext=m4a]/bestvideo[height<={height}]+bestaudio/best"
    )
}

/// The language to fetch subtitles in, or `None` for no subtitle flags
/// (spec §7.3: only in a language other than the system's).
fn subtitle_lang<'a>(st: &Settings, spec: &'a DownloadSpec) -> Option<&'a str> {
    if !st.download_subtitles {
        return None;
    }
    // With no system language there is nothing to ask for: a bare `--sub-langs`
    // would pull every track on the page.
    let sys = named(spec.sys_lang.as_deref())?;
    match named(spec.video_lang.as_deref()) {
        Some(video) if primary(video).eq_ignore_ascii_case(primary(sys)) => None,
        _ => Some(sys),
    }
}

fn named(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// The base language of a tag: `zh-CN` and `zh` name the same one, and the
/// panel would not thank us for downloading the user's own audio track back
/// at them as subtitles.
fn primary(tag: &str) -> &str {
    tag.split(['-', '_']).next().unwrap_or(tag)
}

/// The track codes `tag` can stand for (spec §7.3's `<code>`).
///
/// `--sub-langs` is an **OR**: every code in the list that matches a track is
/// downloaded, not just the first one. The list is a set of alternatives, not
/// a preference order, so the caller must collect whatever landed instead of
/// assuming one sidecar: `sys_lang = pt-BR` yields `pt-BR,pt`, and a video
/// carrying both codes produces two files (`x.pt-br.srt` and `x.pt.srt`); a
/// bare `zh` yields `zh,zh-Hans,zh-Hant`, so a video with both Chinese scripts
/// writes both. Downstream collects `<stem>.*.srt`.
///
/// Matching is a full-match regular expression, not string equality; the tags
/// built here only contain `[A-Za-z0-9-]`, so no metacharacter reaches the
/// flag. A locale tag alone matches nothing (`--sub-langs en-US` reports "no
/// subtitles for the requested languages") because tracks are coded `en`, and
/// Chinese is coded by script (`zh-Hans`, `zh-Hant`), never by region.
fn subtitle_candidates(tag: &str) -> Vec<String> {
    let base = primary(tag);
    let mut codes = vec![tag.to_string()];
    if base.eq_ignore_ascii_case("zh") {
        match chinese_script(tag) {
            Some(true) => push_code(&mut codes, "zh-Hans"),
            Some(false) => push_code(&mut codes, "zh-Hant"),
            // `zh` with no region or script: the reader could be either.
            None => {
                push_code(&mut codes, "zh-Hans");
                push_code(&mut codes, "zh-Hant");
            }
        }
    }
    if !base.eq_ignore_ascii_case(tag) {
        push_code(&mut codes, base);
    }
    codes
}

/// Whether a Chinese tag means simplified, from its script or region subtag.
fn chinese_script(tag: &str) -> Option<bool> {
    let subtags: Vec<String> = tag
        .split(['-', '_'])
        .skip(1)
        .map(|subtag| subtag.to_ascii_lowercase())
        .collect();
    if subtags.iter().any(|subtag| subtag == "hans") {
        Some(true)
    } else if subtags.iter().any(|subtag| subtag == "hant") {
        Some(false)
    } else if subtags
        .iter()
        .any(|subtag| matches!(subtag.as_str(), "cn" | "sg" | "my"))
    {
        Some(true)
    } else if subtags
        .iter()
        .any(|subtag| matches!(subtag.as_str(), "tw" | "hk" | "mo"))
    {
        Some(false)
    } else {
        None
    }
}

fn push_code(codes: &mut Vec<String>, code: &str) {
    if !codes
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(code))
    {
        codes.push(code.to_string());
    }
}

/// Whether a row's codec is `avc1`, the one H.264 spelling the height selector
/// names (`[vcodec^=avc1]`). The guard must match the selector: TikTok's dump
/// writes `h264` literally (`yt_dlp/extractor/tiktok.py`), and an HLS `CODECS`
/// attribute parses to `avc3` (`yt_dlp/utils/_utils.py`'s `parse_codecs`), but
/// `[vcodec^=avc1]` matches neither — those rows pin their id instead of
/// risking the selector's codec-agnostic fallback.
fn is_avc1(vcodec: &str) -> bool {
    vcodec.to_ascii_lowercase().starts_with("avc1")
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use crate::components::{BinPaths, Comp};
    use crate::settings::Settings;
    use crate::sniff::MediaFormat;

    use super::{DownloadSpec, build};

    const AUDIO_SELECTOR: &str = "bestaudio";
    const GENERIC_MP4: &str = "bestvideo[height<=1080][ext=mp4][vcodec^=avc1]+bestaudio[ext=m4a]/bestvideo[height<=1080]+bestaudio/best";
    const FALLBACK: &str =
        "bestvideo[ext=mp4][vcodec^=avc1]+bestaudio[ext=m4a]/bestvideo+bestaudio/best";
    const PAGE: &str = "https://www.youtube.com/watch?v=abc";

    fn bins() -> BinPaths {
        let dir = std::env::temp_dir().join("medioloader-args-bin");
        BinPaths {
            ytdlp: dir.join(Comp::Ytdlp.bin_name()),
            qjs: dir.join(Comp::Qjs.bin_name()),
            ffmpeg: dir.join(Comp::Ffmpeg.bin_name()),
            dir,
        }
    }

    fn video(id: &str, label: &str, height: Option<u32>, ext: &str) -> MediaFormat {
        MediaFormat {
            id: id.to_string(),
            label: label.to_string(),
            height,
            fps: Some(30),
            ext: ext.to_string(),
            vcodec: if ext == "mp4" {
                "avc1.640028".to_string()
            } else {
                "vp9".to_string()
            },
            acodec: "none".to_string(),
            approx_size: None,
            needs_audio_merge: true,
            is_audio_only: false,
            width: None,
            tbr: None,
            dynamic_range: None,
        }
    }

    fn audio() -> MediaFormat {
        MediaFormat {
            id: "140".to_string(),
            label: "128kbps".to_string(),
            height: None,
            fps: None,
            ext: "m4a".to_string(),
            vcodec: "none".to_string(),
            acodec: "mp4a.40.2".to_string(),
            approx_size: None,
            needs_audio_merge: false,
            is_audio_only: true,
            width: None,
            tbr: Some(128),
            dynamic_range: None,
        }
    }

    fn spec(format: MediaFormat) -> DownloadSpec {
        DownloadSpec {
            page_url: PAGE.to_string(),
            format,
            out_dir: PathBuf::from("/tmp/下载 目录"),
            out_stem: "Some Title".to_string(),
            title: "Some Title".to_string(),
            source_host: "youtube.com".to_string(),
            video_lang: None,
            sys_lang: None,
        }
    }

    fn built(format: MediaFormat, st: &Settings, cookies: Option<&Path>) -> Vec<String> {
        build(&spec(format), &bins(), st, cookies)
    }

    fn after<'a>(args: &'a [String], flag: &str) -> &'a str {
        let pos = args
            .iter()
            .position(|arg| arg == flag)
            .unwrap_or_else(|| panic!("{flag} missing from {args:?}"));
        &args[pos + 1]
    }

    fn has_pair(args: &[String], flag: &str, value: &str) -> bool {
        args.windows(2)
            .any(|pair| pair[0] == flag && pair[1] == value)
    }

    fn has_run(args: &[String], run: &[&str]) -> bool {
        args.windows(run.len())
            .any(|window| window.iter().zip(run).all(|(arg, want)| arg == want))
    }

    fn assert_common(args: &[String]) {
        for flag in [
            "--ignore-config",
            "--newline",
            "--progress",
            "--continue",
            "--no-playlist",
        ] {
            assert!(
                args.iter().any(|arg| arg == flag),
                "{flag} missing from {args:?}"
            );
        }
        // Suppressing warnings would also suppress the outdated-library
        // notice that §7.4 maps to its own error (Task 9's user_error_text).
        assert!(
            !args.iter().any(|arg| arg == "--no-warnings"),
            "--no-warnings would hide the warnings errors are mapped from: {args:?}"
        );
        assert!(has_pair(args, "--playlist-items", "1"), "{args:?}");
        assert!(has_pair(
            args,
            "--ffmpeg-location",
            &bins().ffmpeg.display().to_string()
        ));
        let runtime = after(args, "--js-runtimes");
        let qjs = runtime
            .strip_prefix("quickjs:")
            .unwrap_or_else(|| panic!("runtime is not quickjs:<path>: {runtime}"));
        assert!(
            Path::new(qjs).is_absolute(),
            "qjs path is not absolute: {qjs}"
        );
        assert_eq!(
            Path::new(qjs).file_name().unwrap().to_str(),
            Some(Comp::Qjs.bin_name())
        );
        for forbidden in ["--embed-subs", "--yes-playlist", "--batch-file"] {
            assert!(
                !args.iter().any(|arg| arg == forbidden),
                "{forbidden} in {args:?}"
            );
        }
    }

    #[test]
    fn resolution_mp4_uses_the_height_selector() {
        let args = built(
            video("137", "1080p", Some(1080), "mp4"),
            &Settings::default(),
            None,
        );
        assert_eq!(after(&args, "-f"), GENERIC_MP4);
        assert_common(&args);
    }

    #[test]
    fn height_selector_reads_the_height_field_not_the_label() {
        // A dirty dump can label a row `1080p` while its measured height is
        // something else; the selector must follow the number the downloader
        // matches on, not the text.
        let args = built(
            video("137", "1080p", Some(720), "mp4"),
            &Settings::default(),
            None,
        );
        let selector = after(&args, "-f");
        assert!(selector.contains("height<=720"), "{selector}");
        assert!(!selector.contains("height<=1080"), "{selector}");
    }

    #[test]
    fn codec_suffixed_label_is_pinned_by_id_not_treated_as_a_resolution() {
        // Task 6 marks a crowded row `1080p · AV1`. That label is not `Np`,
        // and splicing it into a selector would ask for `height<=1080p · AV1`.
        let mut format = video("399", "1080p · AV1", Some(1080), "mp4");
        format.vcodec = "av01.0.08M.08".to_string();
        let args = built(format, &Settings::default(), None);
        assert_eq!(after(&args, "-f"), "399+bestaudio[ext=m4a]/bestaudio/best");
        assert!(!args.iter().any(|arg| arg.contains(" · AV1")), "{args:?}");
        assert!(!after(&args, "-f").contains("height<="), "{args:?}");
    }

    #[test]
    fn specific_id_without_audio_appends_the_best_audio_track() {
        let args = built(
            video("248", "1080p", Some(1080), "webm"),
            &Settings::default(),
            None,
        );
        assert_eq!(after(&args, "-f"), "248+bestaudio[ext=m4a]/bestaudio/best");
        assert_common(&args);
    }

    #[test]
    fn specific_id_that_already_has_audio_is_pinned_alone() {
        let mut format = video("18", "360p", Some(360), "webm");
        format.acodec = "mp4a.40.2".to_string();
        format.needs_audio_merge = false;
        let args = built(format, &Settings::default(), None);
        // No `/best`: an unlisted id must fail loudly, not download another
        // format than the row the user clicked.
        assert_eq!(after(&args, "-f"), "18");
    }

    #[test]
    fn audio_only_downloads_an_mp3() {
        let args = built(audio(), &Settings::default(), None);
        assert!(has_run(
            &args,
            &[
                "-f",
                AUDIO_SELECTOR,
                "--extract-audio",
                "--audio-format",
                "mp3",
                "--audio-quality",
                "0",
            ]
        ));
        assert_common(&args);
    }

    #[test]
    fn no_format_information_falls_back_to_a_merged_mp4() {
        let mut format = video("", "", None, "");
        format.needs_audio_merge = false;
        let args = built(format, &Settings::default(), None);
        assert_eq!(after(&args, "-f"), FALLBACK);
        assert!(has_pair(&args, "--merge-output-format", "mp4"));
        assert_common(&args);
    }

    #[test]
    fn common_flags_and_selector_all_carry_the_playlist_guard() {
        let cases = [
            video("137", "1080p", Some(1080), "mp4"),
            video("248", "1080p", Some(1080), "webm"),
            audio(),
        ];
        for format in cases {
            let args = built(format, &Settings::default(), None);
            assert_common(&args);
            assert!(has_pair(&args, "--playlist-items", "1"), "{args:?}");
        }
    }

    #[test]
    fn cookies_are_passed_only_when_a_file_exists() {
        let with = built(
            video("137", "1080p", Some(1080), "mp4"),
            &Settings::default(),
            Some(Path::new("/tmp/cookies 文件.txt")),
        );
        assert!(has_pair(&with, "--cookies", "/tmp/cookies 文件.txt"));

        let without = built(
            video("137", "1080p", Some(1080), "mp4"),
            &Settings::default(),
            None,
        );
        assert!(!without.iter().any(|arg| arg == "--cookies"), "{without:?}");
    }

    #[test]
    fn output_template_uses_the_unique_stem_and_the_url_is_last() {
        let mut request = spec(video("137", "1080p", Some(1080), "mp4"));
        request.out_stem = "某标题 50% off (1)".to_string();
        let args = build(&request, &bins(), &Settings::default(), None);
        let template = PathBuf::from("/tmp/下载 目录")
            .join("某标题 50% off (1).%(ext)s")
            .display()
            .to_string();
        assert_eq!(after(&args, "-o"), template);
        assert!(
            args.iter().any(|arg| arg == &template),
            "stem split or escaped: {args:?}"
        );
        assert!(
            !args.iter().any(|arg| arg.contains("%(title)s")),
            "the library must not name the file itself: {args:?}"
        );
        assert!(
            !args.iter().any(|arg| arg.contains("Some Title")),
            "the output name must come from the stem: {args:?}"
        );
        assert_eq!(args.last().map(String::as_str), Some(PAGE));
        assert_eq!(args.iter().filter(|arg| *arg == PAGE).count(), 1);
    }

    #[test]
    fn subtitles_are_written_in_the_system_language() {
        let mut request = spec(video("137", "1080p", Some(1080), "mp4"));
        request.sys_lang = Some("en-US".to_string());
        request.video_lang = Some("ja".to_string());
        let args = build(&request, &bins(), &Settings::default(), None);
        assert!(has_run(
            &args,
            &["--write-subs", "--write-auto-subs", "--sub-langs"]
        ));
        let langs = after(&args, "--sub-langs");
        let codes: Vec<&str> = langs.split(',').collect();
        assert!(codes.contains(&"en"), "no track code in {langs}");
        assert!(codes.contains(&"en-US"), "{langs}");
        assert!(has_pair(&args, "--sub-format", "srt/best"));
        assert!(has_pair(&args, "--convert-subs", "srt"));
        assert!(
            !args.iter().any(|arg| arg.contains("embed-subs")),
            "{args:?}"
        );
        assert_eq!(args.last().map(String::as_str), Some(PAGE));
    }

    #[test]
    fn subtitle_candidates_are_track_codes_a_site_can_match() {
        let compiled = |sys: &str| -> Vec<String> {
            let mut request = spec(video("137", "1080p", Some(1080), "mp4"));
            request.sys_lang = Some(sys.to_string());
            request.video_lang = Some("ja".to_string());
            let args = build(&request, &bins(), &Settings::default(), None);
            after(&args, "--sub-langs")
                .split(',')
                .map(str::to_string)
                .collect()
        };

        let english = compiled("en-US");
        assert!(english.iter().any(|code| code == "en"), "{english:?}");

        let portuguese = compiled("pt-BR");
        // The list is an OR: both codes can match, so both files can land.
        assert_eq!(portuguese, ["pt-BR", "pt"]);

        let simplified = compiled("zh-CN");
        assert!(
            simplified.iter().any(|code| code == "zh-Hans"),
            "{simplified:?}"
        );
        assert!(
            !simplified.iter().any(|code| code == "zh-Hant"),
            "{simplified:?}"
        );

        let traditional = compiled("zh-Hant-TW");
        assert!(
            traditional.iter().any(|code| code == "zh-Hant"),
            "{traditional:?}"
        );
        assert!(
            !traditional.iter().any(|code| code == "zh-Hans"),
            "{traditional:?}"
        );

        let unspecified = compiled("zh");
        assert!(
            unspecified.iter().any(|code| code == "zh-Hans"),
            "{unspecified:?}"
        );
        assert!(
            unspecified.iter().any(|code| code == "zh-Hant"),
            "{unspecified:?}"
        );
    }

    #[test]
    fn plain_label_in_a_non_h264_codec_pins_the_row() {
        // A site can offer 144p as VP9 inside an mp4 while its H.264 ladder
        // stops lower. A height+avc1 selector would silently swap both the
        // codec and the size the user clicked.
        let mut format = video("602", "144p", Some(144), "mp4");
        format.vcodec = "vp09.00.10.08".to_string();
        let args = built(format, &Settings::default(), None);
        assert_eq!(after(&args, "-f"), "602+bestaudio[ext=m4a]/bestaudio/best");
        assert!(!after(&args, "-f").contains("height<="));
    }

    #[test]
    fn non_avc1_h264_spellings_pin_the_row() {
        // The height selector can only name `[vcodec^=avc1]`, while real
        // dumps use other H.264 spellings: TikTok writes `h264`, an HLS
        // CODECS attribute parses to `avc3`. Both pin the row by id rather
        // than falling into the selector's codec-agnostic branch.
        for codec in ["h264", "avc3.4D401E"] {
            let mut format = video("602", "144p", Some(144), "mp4");
            format.vcodec = codec.to_string();
            let args = built(format, &Settings::default(), None);
            assert_eq!(
                after(&args, "-f"),
                "602+bestaudio[ext=m4a]/bestaudio/best",
                "{codec}"
            );
            assert!(!after(&args, "-f").contains("height<="), "{codec}");
        }
    }

    #[test]
    fn subtitles_are_never_embedded() {
        // Embedding is post-processing, which this version does not do
        // (spec §7.3); the block may write and convert, never mux into the
        // video.
        let mut request = spec(video("137", "1080p", Some(1080), "mp4"));
        request.sys_lang = Some("en-US".to_string());
        request.video_lang = Some("ja".to_string());
        let args = build(&request, &bins(), &Settings::default(), None);
        assert!(args.iter().any(|arg| arg == "--write-subs"));
        assert!(
            !args.iter().any(|arg| arg.contains("embed-subs")),
            "{args:?}"
        );
        assert!(
            !args
                .iter()
                .any(|arg| arg.to_ascii_lowercase().contains("mp4compat")),
            "{args:?}"
        );
    }

    #[test]
    fn subtitles_are_skipped_when_the_video_is_in_the_system_language() {
        for (sys, video_lang) in [("zh-CN", "zh"), ("en-US", "en-GB"), ("ja", "JA")] {
            let mut request = spec(video("137", "1080p", Some(1080), "mp4"));
            request.sys_lang = Some(sys.to_string());
            request.video_lang = Some(video_lang.to_string());
            let args = build(&request, &bins(), &Settings::default(), None);
            for flag in [
                "--write-subs",
                "--write-auto-subs",
                "--sub-langs",
                "--convert-subs",
            ] {
                assert!(
                    !args.iter().any(|arg| arg == flag),
                    "{sys}/{video_lang} still carries {flag}: {args:?}"
                );
            }
        }
    }

    #[test]
    fn subtitles_follow_the_setting_and_need_a_system_language() {
        let mut request = spec(video("137", "1080p", Some(1080), "mp4"));
        request.sys_lang = Some("en-US".to_string());
        request.video_lang = Some("ja".to_string());
        let off = Settings {
            download_subtitles: false,
            ..Settings::default()
        };
        let args = build(&request, &bins(), &off, None);
        assert!(!args.iter().any(|arg| arg == "--write-subs"), "{args:?}");

        request.sys_lang = None;
        let args = build(&request, &bins(), &Settings::default(), None);
        assert!(!args.iter().any(|arg| arg == "--write-subs"), "{args:?}");
    }
}
