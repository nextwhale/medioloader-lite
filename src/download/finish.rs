// SPDX-License-Identifier: GPL-3.0-only
//! What happens to a finished download's name: sanitized and unique before the
//! library runs, corrected to the suffix its own bytes demand after it ran,
//! and the "your player will not open this" notice that stands in for the
//! transcoding this build does not do (spec §7.3–§7.4, Review Focus 3).

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::sniff::MediaFormat;

/// How many bytes of a finished file the container check reads. An MP4
/// `ftyp` box is the first box of a well-formed file, but `free`/`wide`
/// fillers appear ahead of it in the wild; the header walk below follows box
/// sizes through this window without reading the file body.
const HEAD_BYTES: usize = 512;

/// A name for the file that no existing entry in `dir` occupies:
/// `stem.ext`, then `stem (1).ext`, `stem (2).ext`, ...
///
/// The name is settled **before** the download is queued, not after the file
/// lands. Measured on the library (R8): when the destination already exists,
/// a second run with the same `-o` prints `has already been downloaded`,
/// exits 0 and writes nothing — so a collision is not a file that can be
/// renamed afterwards, it is a download that never happens (spec §7.4). This
/// is why `DownloadSpec::out_stem` carries the unique stem (Task 8) instead
/// of letting `%(title)s` name the file.
///
/// **This function only reads the directory: it reserves nothing, and a batch
/// has to be allocated serially by its caller.** Two calls made before either
/// download has written a byte both see the same free name. Task 10's queue
/// owns that claim set (`reserved_stems`, commit `6525820`), which is why this
/// signature stays three-argument instead of taking `taken`.
///
/// Two rules follow for that claim set, and both live here rather than in the
/// queue because this module owns the name:
///
/// - claim the **sanitized** stem. The queue's dedupe key is a lowercase
///   filename (spec §7.5), so a claim on the raw title would reserve `10/20`
///   while the file goes out as `10⧸20`.
/// - append the collision suffix **after** truncation, never before. Stems are
///   capped at [`MAX_STEM_BYTES`], so a caller that numbers the raw title and
///   sanitizes afterwards watches ` (1)` get cut off, and a fixpoint loop on
///   that pair never converges. `unique_path` numbers the already-capped stem,
///   which is why the suffix always survives.
///
/// `title` is the raw title — sanitized here, do not pre-sanitize it — and
/// collision-numbered, so `path.file_stem()` is exactly what belongs in
/// `DownloadSpec::out_stem` (with `ext` non-empty, which it must be for
/// `%(ext)s` to land on a real suffix).
///
/// Every existing extension of the stem counts, not just `ext`: `-o` ends in
/// `%(ext)s`, so the library settles the container *after* this name is
/// chosen (a VP9 pair merges to `mkv`, an audio row is converted to `mp3`).
/// A free `a.mp4` says nothing about an existing `a.mkv`, and the library's
/// "already been downloaded" check is about the path it actually writes.
pub fn unique_path(dir: &Path, title: &str, ext: &str) -> PathBuf {
    numbered_path(dir, &sanitize_stem(title), ext, &HashSet::new())
}

/// The numbering half of [`unique_path`] for a stem that is **already in
/// template form** (sanitized and `%%`-escaped, as `spec.out_stem` and a
/// finished file's own name are). It is not sanitized again: a stem that
/// survived the 200-byte cut must not be cut a second time, or the `(1)` this
/// appends would be truncated away and a caller re-probing would never move.
///
/// `avoid` adds names the caller treats as taken without a file behind them —
/// Task 10's in-memory reservations — as **template-form, lowercased** stems,
/// so one pass numbers against the disk and the queue at once.
pub fn numbered_path(dir: &Path, stem: &str, ext: &str, avoid: &HashSet<String>) -> PathBuf {
    let mut taken = occupied_stems(dir);
    taken.extend(avoid.iter().cloned());
    unique_path_among(dir, stem, ext, &taken)
}

/// The stems already taken in `dir`, extension dropped, percent-escaped and
/// lowercased.
///
/// Escaping is what keeps the comparison honest: the candidate carries `%%`
/// for a literal percent, while the file on disk carries one `%`. Comparing
/// the two unescaped would let `50%(id)s` look free twice in a row.
///
/// In-flight downloads count too. `--continue` resumes from `<name>.<ext>.part`
/// and leaves a sibling `<name>.<ext>.ytdl` holding its fragment state; a crash
/// keeps both, with no task in memory to say who owns them. If `a.mp4.part` did
/// not occupy `a`, a restored queue would hand a fresh task `a.mp4` next to the
/// part file the resuming task still appends to, and the two would fight over
/// one destination — so the temp suffixes are stripped before the stem is
/// taken, and `<name>.part` (no container yet) is read the same way. Exactly
/// one temp suffix comes off and then the **last** extension, so extra dots
/// in the title stay part of the key: `Movie.2024.mp4.part` occupies
/// `movie.2024`, not `movie`, and a neighbour `Movieextra.mp4.part` never
/// collides with `Movie`. The queue's `reserve_path` uses the same split; the
/// two must not drift (R10's M4: a `file_stem` that left `movie.mp4` let a
/// 720p task resume onto a 1080p `.part`).
///
/// A missing or unreadable directory is an empty set: the first download to a
/// fresh folder must not fail because the folder is not there yet (the queue
/// creates it).
fn occupied_stems(dir: &Path) -> HashSet<String> {
    let mut taken = HashSet::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return taken;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let stem = match temp_file_stem(name) {
            Some(stem) => stem,
            None => Path::new(name)
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or(name),
        };
        taken.insert(escape_percents(stem).to_lowercase());
    }
    taken
}

/// The destination stem an in-flight temp name belongs to, or `None` when
/// `name` is not one of the library's temp names.
///
/// The library writes `<dest>.part` while it downloads (`--continue` appends
/// there) and `<dest>.ytdl` for its fragment state. Both belong to the
/// destination, so `Movie.2024.mp4.part` names the stem `Movie.2024` —
/// **not** `Movie` and not `Movie.mp4`. The occupancy check above and the
/// queue's delete path must share this one split: a third copy once made
/// cancelling `Mr` delete the in-flight bytes of `Mr. Robot`.
pub fn temp_file_stem(name: &str) -> Option<&str> {
    let name = name
        .strip_suffix(".part")
        .or_else(|| name.strip_suffix(".ytdl"))?;
    Some(
        Path::new(name)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or(name),
    )
}

/// The pure half of [`unique_path`]: `stem` is already sanitized, and `taken`
/// is the escaped-and-lowercased set from [`occupied_stems`], so a test can
/// say which names are occupied without touching a directory.
fn unique_path_among(dir: &Path, stem: &str, ext: &str, taken: &HashSet<String>) -> PathBuf {
    let mut number = 0u32;
    loop {
        let name = if number == 0 {
            stem.to_string()
        } else {
            format!("{stem} ({number})")
        };
        if !taken.contains(&name.to_lowercase()) {
            return if ext.is_empty() {
                dir.join(name)
            } else {
                dir.join(format!("{name}.{ext}"))
            };
        }
        number += 1;
    }
}

/// The longest stem this module emits, in bytes.
///
/// APFS, ext4 and HFS+ cap one path component at 255 **bytes**; NTFS caps it
/// at 255 UTF-16 units. A CJK or emoji title reaches either ceiling long
/// before 200 characters. 200 leaves the collision suffix (` (12)`), the
/// container the library appends, and the `<stem>.<lang>.srt` sidecar — all
/// of which share the component — inside the ceiling.
///
/// The queue's reservation budget must reference this constant rather than
/// keeping a local copy: a drift between the two turns the numbered-probe
/// loop into a spinner on the engine thread (R10's N11).
pub const MAX_STEM_BYTES: usize = 200;

/// What a title with nothing writable in it becomes; an empty stem would ask
/// the library to write `.<ext>`, a hidden file the user cannot see.
const FALLBACK_STEM: &str = "video";

/// `/` rendered as U+29F8 and `\` as U+29F9, `:` `<>` `|` `?` `*` as their
/// fullwidth forms: the library's own mapping, not a private invention.
/// Measured with the shipped binary (`--print filename`) on the title
/// `10/20 测试 A\\B end: <>|?*` → `10⧸20 测试 A⧹B end： ＜＞｜？＊.mp4`.
const SANITIZE: &[(char, char)] = &[
    ('/', '\u{29F8}'),
    ('\\', '\u{29F9}'),
    (':', '\u{FF1A}'),
    ('<', '\u{FF1C}'),
    ('>', '\u{FF1E}'),
    ('|', '\u{FF5C}'),
    ('?', '\u{FF1F}'),
    ('*', '\u{FF0A}'),
];

/// Turn a page title into an output-template stem.
///
/// `-o` used to be `%(title)s.%(ext)s`, where the library sanitized the title
/// for us. With a stem the app supplies (Task 8's `out_stem`) three hazards are
/// ours. The first two were measured with the shipped binary
/// (`build/bin/yt-dlp-macos-x86_64`, `2026.12.10.232943`, `--skip-download
/// --print filename`), the third is plain `Path::join` semantics:
///
/// - **`%` is template syntax.** `-o '…/50%(id)s.%(ext)s'` printed
///   `502034.mp4` — the video id substituted into the name — while
///   `50%%(id)s` printed `50%(id)s`. Hence [`escape_percents`] on every stem.
/// - **`/` is a directory.** `-o '…/out/10/20 测试.%(ext)s'` printed
///   `…/out/10/20 测试.mp4`: one level below the download folder, which the
///   library then creates. `\` is the separator on Windows. Both map to the
///   library's own big solidi, the same pair `%(title)s` produced above.
/// - **an absolute stem drops the folder.** `dir.join("/etc/passwd")` returns
///   `/etc/passwd`, so the download lands outside the user's folder. With no
///   separator left in a stem, that shape cannot be written.
///
/// [`unique_path`] calls this, so a caller that goes through it must **not**
/// sanitize first: `%%` would become `%%%%` and print as a doubled percent.
///
/// On top of the library's mapping this adds what a *download folder* needs,
/// because the file has to survive being moved or synced to another OS: the
/// Windows-illegal set (the fullwidth forms above already cover `<>:"|?*`),
/// control characters (C0, DEL, C1 — the library strips C0 and DEL and leaves
/// C1), and the bidi controls (U+200E–F, U+202A–E, U+2066–9) that reorder a
/// name's rendering and can hide its extension in Finder or Explorer. Emoji
/// and other real characters are kept: a filename is not where a title gets
/// censored. A leading `.` would hide the file and a trailing `.` or space is
/// refused by Windows, so both ends are fixed up after truncation.
pub fn sanitize_stem(title: &str) -> String {
    let mut name = String::with_capacity(title.len());
    for ch in title.chars() {
        match SANITIZE.iter().find(|(from, _)| *from == ch) {
            Some((_, to)) => name.push(*to),
            None if ch == '%' => name.push_str("%%"),
            None if matches!(ch, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}') => {}
            None if matches!(ch, '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') =>
                {}
            None => name.push(ch),
        }
    }

    if name.len() > MAX_STEM_BYTES {
        let mut end = MAX_STEM_BYTES;
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        name.truncate(end);
        // A cut through a `%%` pair would leave one `%` and re-open the
        // template hazard the escaping closed.
        if name.chars().rev().take_while(|ch| *ch == '%').count() % 2 == 1 {
            name.pop();
        }
    }

    while name.ends_with(['.', ' ']) {
        name.pop();
    }
    if name.starts_with('.') {
        name.replace_range(..1, "_");
    }
    if is_device_name(&name) {
        // `CreateFile` fails on `CON.mp4` exactly as it does on `CON`, so one
        // leading `_` is the difference between a download and an error.
        name.insert(0, '_');
    }
    if name.is_empty() {
        FALLBACK_STEM.to_string()
    } else {
        name
    }
}

/// Windows refuses these as file names whatever the extension (`CON`,
/// `con.txt`, `COM1.mp4` all fail to open); `COM`/`LPT` are reserved only with
/// a single digit `1`–`9`, and `CLOCK$` is the legacy console device. Matched
/// case-insensitively on the part before the first dot, which is how Windows
/// sees the name.
const DEVICE_NAMES: &[&str] = &["CON", "PRN", "AUX", "NUL", "CLOCK$"];

fn is_device_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let head = upper.split('.').next().unwrap_or(&upper);
    if DEVICE_NAMES.contains(&head) {
        return true;
    }
    let digits = head
        .strip_prefix("COM")
        .or_else(|| head.strip_prefix("LPT"));
    matches!(
        digits,
        Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
    )
}

/// Double every `%` so the library reads it as a literal.
fn escape_percents(name: &str) -> String {
    if !name.contains('%') {
        return name.to_string();
    }
    name.replace('%', "%%")
}

/// The path with the suffix the file's own bytes demand, or `None` when the
/// suffix already describes the container or the bytes are not a container
/// this module can name.
///
/// **Pure with respect to the folder**: it answers what the bytes want, never
/// whether that name is free. The caller must not rename onto an existing path
/// (`fs::rename` replaces on Unix, silently); [`numbered_path`] is how it gets
/// a free one. Refusing here instead would leave `Mr.mp4` holding WebM bytes —
/// a suffix that lies, which the "mkv/webm does not pretend to be mp4" rule
/// forbids — and the correct answer to a taken name is a rebooked one
/// (`Mr (1).webm`), not an uncorrected file.
///
/// `fmt` belongs to the call site but is deliberately **not** consulted: the
/// dump's `ext` is the label the library attached to the stream, and a WebM
/// file that arrived as `x.mp4` is exactly the case this function exists to
/// fix. Only the header decides (EBML magic `1A 45 DF A3` for WebM/Matroska,
/// an `ftyp` box for the ISO-BMFF family).
///
/// Renaming is the caller's job: the queue owns the task's `save_path` and
/// moves [`sidecar_files`] along with it.
pub fn correct_extension(path: &Path, _fmt: &MediaFormat) -> Option<PathBuf> {
    let head = read_head(path)?;
    let real = RealContainer::of(&head)?;
    let current = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if real.accepts(current) {
        return None;
    }
    Some(path.with_extension(real.canonical_ext()?))
}

fn read_head(path: &Path) -> Option<Vec<u8>> {
    let mut head = Vec::with_capacity(HEAD_BYTES);
    File::open(path)
        .ok()?
        .take(HEAD_BYTES as u64)
        .read_to_end(&mut head)
        .ok()?;
    Some(head)
}

/// Every subtitle sidecar the library wrote beside `stem`, in name order.
///
/// `--sub-langs` is an OR list, so one finished task can own any number of
/// sidecars (Task 8's review measured `pt-BR,pt` landing both `x.pt-br.srt` and
/// `x.pt.srt`). Anything that renames or deletes the media file has to take the
/// whole set, never one file, and never a name it invented: the tag belongs to
/// the library, so this collects `<stem>.<tag>.srt` and leaves the tag be.
///
/// Two rules, both behavioural: the stem is compared as a **literal prefix** and
/// never as a glob (`[`, `]`, `{` and `}` are legal title characters, and a
/// pattern would read `a[b]` as the class `a`+`b`), and the tag is a
/// **whitelist** of `[A-Za-z0-9-]`, not "anything after a dot".
pub fn sidecar_files(dir: &Path, stem: &str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_sidecar_of(stem, path))
        .collect();
    files.sort();
    files
}

/// `<stem>.<tag>.srt` with a **non-empty** `[A-Za-z0-9-]` tag — the shape
/// `--convert-subs srt` writes (`en`, `pt-BR`, `zh-Hans`).
///
/// The whitelist, not the leading dot, is the guard. A dot alone lets the
/// neighbour `Mr. Robot.en.srt` be claimed by the stem `Mr` (its remainder is
/// `". Robot.en.srt"`), and that is not a missed file but two wrong ones:
/// deleting `Mr` would remove another task's finished subtitle, and the rename
/// path would carry it over under `Mr`'s new name, leaving subtitles that do not
/// belong to the video with no error anywhere. `Mr..srt` (no tag), `Mr.srt`
/// (no dot-separated tag) and `.SRT` (this build always converts to lowercase
/// srt) are therefore not collected either.
fn is_sidecar_of(stem: &str, path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let Some(rest) = name.strip_prefix(stem) else {
        return false;
    };
    let Some(tag) = rest
        .strip_prefix('.')
        .and_then(|body| body.strip_suffix(".srt"))
    else {
        return false;
    };
    !tag.is_empty()
        && tag
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
}

/// What the first bytes say the file is, independent of its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RealContainer {
    Webm,
    Matroska,
    Iso(IsoBrand),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IsoBrand {
    Mp4,
    Mov,
    M4a,
    /// An ISO-BMFF brand outside the suffix set this module is willing to
    /// write (`3gp4`, `heic`, `mif1`, ...): the bytes say "ISO box", not which
    /// of those names the file should carry, so it is never renamed.
    Unknown,
}

impl RealContainer {
    fn of(head: &[u8]) -> Option<Self> {
        const EBML: [u8; 4] = [0x1A, 0x45, 0xDF, 0xA3];
        if head.starts_with(&EBML) {
            return Some(match ebml_doc_type(head).as_deref() {
                Some("webm") => RealContainer::Webm,
                // Matroska's own DocType, or an EBML header whose DocType this
                // short parser did not reach: `mkv` is the generic name for
                // the family, and neither is an MP4.
                _ => RealContainer::Matroska,
            });
        }
        find_ftyp(head).map(RealContainer::Iso)
    }

    /// The suffixes that honestly describe this container. WebM and Matroska
    /// stay separate (a `.webm` promise is narrower than a `.mkv` one), and
    /// the ISO-BMFF family accepts the audio/video spellings of the same box
    /// layout rather than renaming `x.m4a` to `x.mp4` on every finish.
    fn accepts(self, ext: &str) -> bool {
        let ext = ext.to_ascii_lowercase();
        match self {
            RealContainer::Webm => ext == "webm",
            RealContainer::Matroska => ext == "mkv",
            RealContainer::Iso(_) => {
                matches!(ext.as_str(), "mp4" | "m4v" | "m4a" | "m4b" | "m4p" | "mov")
            }
        }
    }

    /// `None` for a brand whose right suffix this module cannot name; the
    /// caller then leaves the file alone (see [`correct_extension`]).
    fn canonical_ext(self) -> Option<&'static str> {
        Some(match self {
            RealContainer::Webm => "webm",
            RealContainer::Matroska => "mkv",
            RealContainer::Iso(IsoBrand::Mov) => "mov",
            RealContainer::Iso(IsoBrand::M4a) => "m4a",
            RealContainer::Iso(IsoBrand::Mp4) => "mp4",
            RealContainer::Iso(IsoBrand::Unknown) => return None,
        })
    }
}

/// Walk the top-level box headers and read the major brand of the first
/// `ftyp`. A well-formed ISO file starts with it, but `free`/`wide` fillers
/// turn up ahead of it in the wild, so the offset is not assumed.
fn find_ftyp(head: &[u8]) -> Option<IsoBrand> {
    let mut at = 0usize;
    while at + 12 <= head.len() {
        let size = u32::from_be_bytes(head[at..at + 4].try_into().ok()?) as usize;
        // 0 means "to end of file" and 1 means a 64-bit size follows; neither
        // can be followed here, and `size < 8` is a malformed header.
        if size < 8 {
            return None;
        }
        if head[at + 4..at + 8] == *b"ftyp" {
            let brand: [u8; 4] = head.get(at + 8..at + 12)?.try_into().ok()?;
            return Some(match &brand {
                b"qt  " => IsoBrand::Mov,
                b"M4A " | b"M4B " | b"M4P " => IsoBrand::M4a,
                b"isom" | b"iso2" | b"iso3" | b"iso4" | b"iso5" | b"iso6" | b"mp41" | b"mp42"
                | b"mp4v" | b"M4V " | b"avc1" | b"dash" | b"MSNV" | b"NDAS" | b"mmp4" => {
                    IsoBrand::Mp4
                }
                // `3gp4`, `heic`, `mif1`, ...: an ISO box whose proper
                // suffix this module does not own, so no rename is planned.
                _ => IsoBrand::Unknown,
            });
        }
        at += size;
    }
    None
}

/// The EBML `DocType` string, lowercased. The element (`42 82`) is mandatory
/// and sits in the EBML header near the front; its size is a short vint, so
/// one size byte is enough for `webm`/`matroska`.
fn ebml_doc_type(head: &[u8]) -> Option<String> {
    let at = head
        .windows(2)
        .take(64)
        .position(|pair| pair[0] == 0x42 && pair[1] == 0x82)?;
    let size = *head.get(at + 2)?;
    if size & 0x80 == 0 {
        return None;
    }
    let len = usize::from(size & 0x7F);
    let bytes = head.get(at + 3..at + 3 + len)?;
    std::str::from_utf8(bytes).ok().map(str::to_ascii_lowercase)
}

/// The player the notice is written for (spec §7.3, §13.4). Injected into
/// [`playback_hint`] instead of being read from the build target so the three
/// platforms' wording and link rules are testable on any one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Mac,
    Windows,
    Linux,
}

impl Os {
    /// The host, in the one place that names a build target. Everything that
    /// decides *what* to say takes an [`Os`].
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Os::Mac
        } else if cfg!(target_os = "windows") {
            Os::Windows
        } else {
            Os::Linux
        }
    }
}

/// One `player.unsupported.*` line, ready for `t!(hint.key, format = hint.format)`.
///
/// `key` is a locale key (Task 19 owns the YAML); `format` is the `%{format}`
/// value in the owner's sentence, chosen in the vocabulary the format button
/// already shows; `links_pro` is false on Linux because the pro build has no
/// Linux package (spec §13.4) and offering it would be a dead link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HintKey {
    pub key: &'static str,
    pub format: String,
    pub links_pro: bool,
}

/// The notice for a row the system player will probably not open, or `None`
/// when it will.
///
/// The decision table, and why each column is conservative:
///
/// | condition | macOS (QuickTime) | Windows (Media Player) | Linux |
/// |---|---|---|---|
/// | WebM / Matroska container | no demuxer at all | WebM/MKV support depends on the OS build, and VP9/AV1 inside needs an extension | no demuxer is guaranteed across the supported distros |
/// | H.264 + AAC in mp4/mov/m4a | plays | plays | plays |
/// | HEVC `hvc1` in mp4 | plays: `hvc1` is the box Apple's stack accepts | needs the HEVC extension | needs a codec pack |
/// | HEVC `hev1` in mp4 | does not play: Apple requires `hvc1`, and the library does not remux, so `hev1` stays `hev1` | needs the HEVC extension (the box flavour is not the blocker) | needs a codec pack |
/// | VP9 / AV1 in any container | no decoder in QuickTime | the bare OS can only play them with the VP9/AV1 extensions installed | packaging-dependent |
/// | HDR10 / HLG / Dolby Vision | judged separately, see below | same | same |
///
/// A false positive costs one dismissible line; a false negative is the
/// "downloaded, double-clicked, nothing happens" bug of Review Focus 3, so
/// unknown-but-named codecs are reported too.
///
/// The walls are reported in the order the user meets them: **container, then
/// codec, then HDR**. A `.webm` that is also HDR10 still fails at QuickTime's
/// missing demuxer — naming `hdr10` there would point at the second problem.
/// HDR only becomes the answer once the file would otherwise play, and then
/// it is the whole answer: an HDR10 file in an H.264 MP4 passes both
/// playability tests and still looks grey on an SDR display, because nothing
/// tone-maps it without transcoding (spec §7.3).
///
/// `format` is the user-facing word for that first wall: AV1 (the button
/// already carries the `· AV1` badge, Task 6), else the container
/// (`webm`/`mkv`), else the codec (`vp9`/`hevc`), else an HDR display name
/// (`hdr`/`dolby vision`, see [`hdr`]).
///
/// Only the **codec** words have a badge counterpart. Task 15 compares a
/// badge by lowercasing it (`· AV1` → `av1`); `hdr` and `dolby vision` are
/// hint-only words — the panel never badges dynamic range (Task 6 badges only
/// `· VP9`/`· AV1`/`· HEVC` and a `· Nfps` rate), so there is nothing to
/// match them against. Do not uppercase `format` for the comparison:
/// `dolby vision` is a display name, not a codec tag.
pub fn playback_hint(fmt: &MediaFormat, os: Os) -> Option<HintKey> {
    let blocker = blocker(fmt, os)?;
    Some(HintKey {
        key: match os {
            Os::Mac => "player.unsupported.mac",
            Os::Windows => "player.unsupported.win",
            Os::Linux => "player.unsupported.linux",
        },
        format: blocker,
        links_pro: os != Os::Linux,
    })
}

fn blocker(fmt: &MediaFormat, os: Os) -> Option<String> {
    // Every audio row is downloaded as mp3 (`args::push_format` always adds
    // `--extract-audio --audio-format mp3`, args.rs:143-149), and mp3 opens in
    // every targeted system player. Judging the *row* instead would warn
    // "QuickTime does not support webm — download the pro build" about a song
    // the user will receive as `song.mp3` (spec §7.3, the 仅音频 row).
    if fmt.is_audio_only {
        return None;
    }

    let ext = fmt.ext.to_ascii_lowercase();
    let codec = Codec::of(&fmt.vcodec);

    // The container is the first wall: QuickTime has no WebM/Matroska
    // demuxer, so a `.webm` never reaches the codec check on macOS.
    if !container_plays(&ext) {
        return match codec {
            Codec::Av1 => Some("av1".to_string()),
            _ if !ext.is_empty() => Some(ext),
            other => other.name(),
        };
    }

    match codec {
        Codec::Avc | Codec::None => hdr(fmt),
        // `hvc1` is the one HEVC flavour Apple's stack accepts. `hev1` is a
        // different box layout and remains unplayable without a remux, which
        // this build does not do.
        Codec::Hevc { hvc1: true }
            if os == Os::Mac && matches!(ext.as_str(), "mp4" | "m4v" | "mov") =>
        {
            hdr(fmt)
        }
        other => other.name(),
    }
}

/// The HDR word for the notice, or `None` when the row is SDR.
///
/// Task 6 folds `"SDR"` and blanks out of `dynamic_range`, so a `Some` here is
/// a real HDR tag. The upstream vocabulary (`HDR10`, `HDR10+`, `HLG`,
/// `dovi`, `dovi with hdr`, `hdr10+ with dovi`, ...) is not a user word: it
/// would land raw inside the owner's `不支持 %{format} 格式`. Two words are
/// enough, and the second follows the existing panel rule that Dolby Vision
/// is HEVC rather than a fifth button (sniff `vcodec_family`) — it is a
/// display name here, not a codec tag.
fn hdr(fmt: &MediaFormat) -> Option<String> {
    let tag = fmt.dynamic_range.as_deref()?.to_ascii_lowercase();
    let word = if tag.contains("dolby") || tag.contains("dovi") {
        "dolby vision"
    } else {
        "hdr"
    };
    Some(word.to_string())
}

/// Containers the built-in player is expected to open on every targeted OS.
/// WebM/MKV are absent on purpose; everything else is judged by its codec.
fn container_plays(ext: &str) -> bool {
    matches!(
        ext,
        "mp4" | "m4v" | "m4a" | "m4b" | "mov" | "mp3" | "aac" | "flac" | "wav"
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Codec {
    None,
    Avc,
    /// `hvc1` is the Apple-compatible box; `hev1` is not.
    Hevc {
        hvc1: bool,
    },
    Vp9,
    Av1,
    Other(String),
}

impl Codec {
    /// The family comes from [`crate::sniff::vcodec_family`] — the one
    /// normalisation table in this tree (Global Constraints), which already
    /// folds `avc1`/`avc3`/`h264` (TikTok writes the literal `h264`,
    /// `extractor/tiktok.py:465,474,570`; `avc3` arrives through the HLS
    /// `CODECS` parser, `utils/_utils.py:3069`), `vp09`, `av01` and the HEVC
    /// spellings. A second table here would drift from the panel's.
    ///
    /// Two things stay local:
    ///
    /// - **`none`/empty is checked before the family call.** A video-only row
    ///   has `vcodec == "none"` and the shared function echoes that string
    ///   back; feeding it into the match below would let a nameless token
    ///   reach the owner's sentence as `不支持 none 格式`.
    /// - **`hvc1` versus `hev1`**, which the family folding merges (right for
    ///   the panel's dedupe, wrong for playability): QuickTime opens `hvc1`
    ///   and refuses `hev1`, whose parameter sets live in the sample. Nothing
    ///   here remuxes or re-encodes, so the box stays as published (spec §7.3).
    fn of(vcodec: &str) -> Self {
        // Trim once, at the boundary: the shared family call is not meant to
        // receive padding, and `head` below must not start with a space.
        let vcodec = vcodec.trim();
        let head = vcodec
            .split('.')
            .next()
            .unwrap_or(vcodec)
            .trim()
            .to_ascii_lowercase();
        if head.is_empty() || head == "none" {
            return Codec::None;
        }
        match crate::sniff::vcodec_family(vcodec).as_str() {
            "avc" => Codec::Avc,
            "hevc" => Codec::Hevc {
                hvc1: head == "hvc1",
            },
            "vp9" => Codec::Vp9,
            "av1" => Codec::Av1,
            other => Codec::Other(display_token(vcodec, other)),
        }
    }

    fn name(&self) -> Option<String> {
        match self {
            Codec::Avc | Codec::None => None,
            Codec::Hevc { .. } => Some("hevc".to_string()),
            Codec::Vp9 => Some("vp9".to_string()),
            Codec::Av1 => Some("av1".to_string()),
            Codec::Other(name) => Some(name.clone()),
        }
    }
}

/// The `%{format}` word for a codec the shared family table does not know.
///
/// The family answers with the first dot-segment, so a human spelling like
/// `H.264` is reduced to `h`; a one-letter or whitespace-bearing token would
/// land in the owner's sentence as `不支持 h 格式`. The library's own spelling
/// is then the honest fallback — trimmed, lowercased, whitespace removed —
/// so ` H.264 ` becomes `h.264`.
fn display_token(raw: &str, family: &str) -> String {
    let token = family.trim();
    let word = if token.chars().count() >= 2 {
        token.to_string()
    } else {
        raw.trim().to_ascii_lowercase()
    };
    word.split_whitespace().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// A throwaway directory that removes itself (the same helper shape the
    /// other modules use; no `tempfile` dependency for a handful of tests).
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock before 1970")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "medioloader-finish-{tag}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn video(ext: &str, vcodec: &str) -> MediaFormat {
        MediaFormat {
            id: "248".to_string(),
            label: "1080p".to_string(),
            height: Some(1080),
            fps: Some(30),
            ext: ext.to_string(),
            vcodec: vcodec.to_string(),
            acodec: "mp4a.40.2".to_string(),
            approx_size: None,
            needs_audio_merge: true,
            is_audio_only: false,
            width: Some(1920),
            tbr: Some(2000),
            dynamic_range: None,
        }
    }

    /// A VC-9 WebM header: EBML magic, the header's size, `DocType = webm`.
    const WEBM_HEAD: [u8; 16] = [
        0x1A, 0x45, 0xDF, 0xA3, 0x9F, 0x42, 0x86, 0x81, 0x01, 0x42, 0x82, 0x84, b'w', b'e', b'b',
        b'm',
    ];

    fn mp4_head() -> Vec<u8> {
        let mut head = vec![0x00, 0x00, 0x00, 0x18];
        head.extend_from_slice(b"ftypmp42");
        head
    }

    /// An audio-only row as the panel offers it (spec §6.3): no video track,
    /// whatever container the site published.
    fn audio(ext: &str, acodec: &str) -> MediaFormat {
        MediaFormat {
            id: "251".to_string(),
            label: "128kbps".to_string(),
            height: None,
            fps: None,
            ext: ext.to_string(),
            vcodec: "none".to_string(),
            acodec: acodec.to_string(),
            approx_size: None,
            needs_audio_merge: false,
            is_audio_only: true,
            width: None,
            tbr: Some(128),
            dynamic_range: None,
        }
    }

    fn iso_head(brand: &[u8; 4]) -> Vec<u8> {
        let mut head = vec![0x00, 0x00, 0x00, 0x18];
        head.extend_from_slice(b"ftyp");
        head.extend_from_slice(brand);
        head
    }

    fn free_then_ftyp() -> Vec<u8> {
        let mut head = vec![0x00, 0x00, 0x00, 0x08, b'f', b'r', b'e', b'e'];
        head.extend_from_slice(&mp4_head());
        head
    }

    #[test]
    fn webm_on_macos_gets_the_quicktime_notice() {
        let mut fmt = video("webm", "vp09.00.41.08");
        fmt.acodec = "opus".to_string();
        let hint = playback_hint(&fmt, Os::Mac).expect("QuickTime has no WebM demuxer");
        assert_eq!(hint.key, "player.unsupported.mac");
        assert_eq!(hint.format, "webm");
        assert!(hint.links_pro);
    }

    #[test]
    fn av1_in_mkv_is_named_as_the_codec() {
        let hint = playback_hint(&video("mkv", "av01.0.12M.08"), Os::Mac)
            .expect("Matroska cannot open in QuickTime");
        assert_eq!(hint.key, "player.unsupported.mac");
        assert_eq!(hint.format, "av1");
        assert!(hint.links_pro);
    }

    #[test]
    fn h264_in_mp4_is_not_nagged_on_macos() {
        assert_eq!(playback_hint(&video("mp4", "avc1.640028"), Os::Mac), None);
    }

    #[test]
    fn an_mkv_behind_an_h264_stream_still_gets_the_container_notice() {
        let hint = playback_hint(&video("mkv", "avc1.640028"), Os::Mac)
            .expect("QuickTime does not open Matroska even when the codec is H.264");
        assert_eq!(hint.format, "mkv");
    }

    #[test]
    fn webm_on_windows_gets_the_windows_notice() {
        let mut fmt = video("webm", "vp09.00.41.08");
        fmt.acodec = "opus".to_string();
        let hint = playback_hint(&fmt, Os::Windows).expect("VP9 in WebM needs extensions");
        assert_eq!(hint.key, "player.unsupported.win");
        assert!(hint.links_pro);
    }

    #[test]
    fn linux_never_offers_the_pro_version() {
        let hint = playback_hint(&video("webm", "vp09.00.41.08"), Os::Linux)
            .expect("no guaranteed demuxer");
        assert_eq!(hint.key, "player.unsupported.linux");
        assert!(!hint.links_pro, "the pro build has no Linux package");
    }

    #[test]
    fn an_audio_row_is_never_warned_whatever_its_container_says() {
        // `args::push_format` adds `--extract-audio --audio-format mp3` to
        // every audio row regardless of its ext (args.rs:143-149), so the file
        // on disk is `song.mp3` — which every targeted player opens. The basis
        // is that unconditional conversion, not "this container happens to be
        // playable": the webm/opus/mka rows are the ones a row-level judgement
        // would warn about. The mp4/m4a rows already return `None` through the
        // playable-container path and are here to pin that they stay silent.
        for ext in ["webm", "opus", "mka", "mp4", "m4a"] {
            let codec = if matches!(ext, "mp4" | "m4a") {
                "mp4a.40.2"
            } else {
                "opus"
            };
            let row = audio(ext, codec);
            for os in [Os::Mac, Os::Windows, Os::Linux] {
                assert_eq!(playback_hint(&row, os), None, "{ext} on {os:?}");
            }
        }
        // And the early return has to sit before the dynamic-range branch: an
        // audio row with a stray HDR tag still lands as mp3.
        let mut tagged = audio("mp4", "mp4a.40.2");
        tagged.dynamic_range = Some("hdr10".to_string());
        assert_eq!(playback_hint(&tagged, Os::Mac), None);
    }

    #[test]
    fn an_hdr_tag_never_preempts_a_broken_container() {
        // QuickTime stops at the demuxer; naming HDR would point at the wrong wall.
        let mut row = video("webm", "vp09.00.41.08");
        row.dynamic_range = Some("HDR10".to_string());
        let hint = playback_hint(&row, Os::Mac).expect("webm alone is a wall");
        assert_eq!(hint.format, "webm");
    }

    #[test]
    fn a_row_with_no_ext_falls_back_to_the_codec_name() {
        // The dump can leave `ext` empty (Task 8's fallback selector): the
        // container then says nothing, so the codec has to answer rather than
        // an empty `%{format}`.
        let av1 = video("", "av01.0.17M.08");
        assert_eq!(
            playback_hint(&av1, Os::Mac).map(|hint| hint.format),
            Some("av1".to_string())
        );
        let vp9 = video("", "vp09.00.10.08");
        assert_eq!(
            playback_hint(&vp9, Os::Windows).map(|hint| hint.format),
            Some("vp9".to_string())
        );
    }

    #[test]
    fn dolby_vision_is_a_user_word_not_an_extractor_token() {
        let mut row = video("mp4", "hvc1.1.6.L93.B0");
        row.dynamic_range = Some("dovi with hdr".to_string());
        assert_eq!(
            playback_hint(&row, Os::Mac)
                .expect("HDR in a playable mp4")
                .format,
            "dolby vision"
        );
        row.dynamic_range = Some("CUVA".to_string());
        assert_eq!(
            playback_hint(&row, Os::Mac)
                .expect("HDR in a playable mp4")
                .format,
            "hdr"
        );
    }

    #[test]
    fn a_row_without_a_video_codec_is_never_named_none() {
        // `vcodec_family("none")` echoes "none"; the guard must run before it,
        // or the sentence reads "QuickTime does not support none format".
        assert_eq!(playback_hint(&video("mp4", "none"), Os::Mac), None);
        assert_eq!(playback_hint(&video("mp4", ""), Os::Mac), None);
    }

    #[test]
    fn hdr_still_warns_inside_a_playable_mp4() {
        let mut fmt = video("mp4", "avc1.640028");
        fmt.dynamic_range = Some("hdr10".to_string());
        let hint = playback_hint(&fmt, Os::Mac)
            .expect("HDR without tone mapping looks grey even when the codecs play");
        assert_eq!(hint.format, "hdr");
    }

    #[test]
    fn hvc1_in_an_mp4_is_playable_on_macos() {
        assert_eq!(
            playback_hint(&video("mp4", "hvc1.1.6.L93.B0"), Os::Mac),
            None,
            "hvc1 is the box Apple's stack accepts"
        );
    }

    #[test]
    fn hev1_in_an_mp4_is_not_playable_on_macos() {
        let hint = playback_hint(&video("mp4", "hev1.1.6.L93.B0"), Os::Mac)
            .expect("hev1 needs a remux this build does not do");
        assert_eq!(hint.format, "hevc");
    }

    #[test]
    fn tiktoks_literal_h264_spelling_is_playable() {
        // `extractor/tiktok.py` writes `h264`, not `avc1.*`: a prefix match on
        // "avc" would nag about every TikTok download.
        assert_eq!(playback_hint(&video("mp4", "h264"), Os::Mac), None);
    }

    #[test]
    fn avc3_from_an_hls_manifest_is_playable() {
        assert_eq!(playback_hint(&video("mp4", "avc3.4D401F"), Os::Mac), None);
    }

    #[test]
    fn a_padded_human_codec_name_is_not_a_one_letter_token() {
        // `%{format}` goes into the owner's Chinese sentence, so it has to be
        // a word: ` H.264 ` must not arrive as ` h` (the family table splits
        // at the first dot) nor as the bare `h` that a trim alone leaves.
        let hint = playback_hint(&video("mp4", " H.264 "), Os::Mac)
            .expect("a codec this module cannot name is still reported");
        assert_eq!(hint.format, "h.264");
        assert!(hint.format.len() > 1 && !hint.format.contains(' '));
    }

    #[test]
    fn a_spelling_this_module_does_not_know_is_reported() {
        let hint = playback_hint(&video("mp4", "mp4v.20"), Os::Mac)
            .expect("an unknown codec in a known container is not assumed playable");
        assert_eq!(hint.format, "mp4v");
    }

    #[test]
    fn hevc_needs_an_extension_on_windows_even_as_hvc1() {
        let hint = playback_hint(&video("mp4", "hvc1.1.6.L93.B0"), Os::Windows)
            .expect("the HEVC extension is not part of the OS");
        assert_eq!(hint.key, "player.unsupported.win");
        assert_eq!(hint.format, "hevc");
    }

    #[test]
    fn vp9_in_an_mp4_is_still_a_vp9_problem_on_macos() {
        let hint = playback_hint(&video("mp4", "vp09.00.41.08"), Os::Mac)
            .expect("QuickTime has no VP9 decoder");
        assert_eq!(hint.format, "vp9");
    }

    #[test]
    fn a_taken_name_moves_to_the_next_number() {
        let dir = TempDir::new("unique");
        fs::write(dir.path().join("a.mp4"), b"x").expect("write a.mp4");
        fs::write(dir.path().join("a (1).mp4"), b"x").expect("write a (1).mp4");
        assert_eq!(
            unique_path(dir.path(), "a", "mp4"),
            dir.path().join("a (2).mp4")
        );
    }

    #[test]
    fn a_sibling_container_occupies_the_stem_too() {
        let dir = TempDir::new("sibling");
        fs::write(dir.path().join("a.mkv"), b"x").expect("write a.mkv");
        assert_eq!(
            unique_path(dir.path(), "a", "mp4"),
            dir.path().join("a (1).mp4"),
            "the library picks the real extension after the name is fixed"
        );
    }

    #[test]
    fn a_missing_extension_leaves_no_trailing_dot() {
        assert_eq!(
            unique_path(Path::new("/downloads"), "a", ""),
            PathBuf::from("/downloads/a")
        );
    }

    #[test]
    fn a_webm_file_named_mp4_is_renamed_from_its_bytes() {
        let dir = TempDir::new("webm-as-mp4");
        let path = dir.path().join("x.mp4");
        fs::write(&path, WEBM_HEAD).expect("write the fake mp4");
        let fixed =
            correct_extension(&path, &video("mp4", "vp09.00.41.08")).expect("the bytes say WebM");
        assert_eq!(fixed, dir.path().join("x.webm"));
    }

    #[test]
    fn an_mp4_file_named_webm_is_renamed_too() {
        let dir = TempDir::new("mp4-as-webm");
        let path = dir.path().join("x.webm");
        fs::write(&path, mp4_head()).expect("write the fake webm");
        let fixed = correct_extension(&path, &video("webm", "vp09.00.41.08"))
            .expect("the bytes say ISO-BMFF");
        assert_eq!(fixed, dir.path().join("x.mp4"));
    }

    #[test]
    fn matching_name_and_bytes_stay_put() {
        let dir = TempDir::new("consistent");
        let path = dir.path().join("x.webm");
        fs::write(&path, WEBM_HEAD).expect("write webm");
        assert_eq!(
            correct_extension(&path, &video("webm", "vp09.00.41.08")),
            None
        );
    }

    #[test]
    fn a_percent_in_a_title_is_not_a_template_field() {
        let dir = TempDir::new("percent");
        let path = unique_path(dir.path(), "50%(id)s", "mp4");
        // Measured against the binary: `-o '50%(id)s.%(ext)s'` wrote `502034.mp4`
        // (the id substituted), while `50%%(id)s` renders as the literal name.
        assert_eq!(path, dir.path().join("50%%(id)s.mp4"));
        let name = path.file_name().unwrap().to_str().unwrap();
        assert_eq!(name.matches('%').count(), 2, "{name} must be one pair");
    }

    #[test]
    fn a_file_under_its_rendered_name_counts_as_taken() {
        let dir = TempDir::new("rendered");
        fs::write(dir.path().join("50%(id)s.mp4"), b"x").expect("write the file");
        assert_eq!(
            unique_path(dir.path(), "50%(id)s", "mp4"),
            dir.path().join("50%%(id)s (1).mp4"),
            "the comparison runs on rendered names, not on escaped ones"
        );
    }

    #[test]
    fn a_slash_in_a_title_stays_inside_the_folder() {
        let dir = TempDir::new("slash");
        let path = unique_path(dir.path(), r"10/20 测试 A\B", "mp4");
        assert_eq!(path.parent(), Some(dir.path()), "no subdirectory");
        assert_eq!(
            path,
            dir.path().join("10\u{29F8}20 测试 A\u{29F9}B.mp4"),
            "the library's own big solidi, not an invented pair"
        );
    }

    #[test]
    fn an_absolute_title_cannot_escape_the_download_dir() {
        let dir = TempDir::new("absolute");
        let path = unique_path(dir.path(), "/etc/passwd", "mp4");
        assert_eq!(path.parent(), Some(dir.path()));
        assert_eq!(path, dir.path().join("\u{29F8}etc\u{29F8}passwd.mp4"));
    }

    #[test]
    fn windows_illegal_characters_and_the_mac_colon_are_gone() {
        let dir = TempDir::new("illegal");
        let path = unique_path(dir.path(), "a:b<>|?*", "mp4");
        let name = path.file_name().unwrap().to_str().unwrap();
        assert_eq!(
            name,
            "a\u{FF1A}b\u{FF1C}\u{FF1E}\u{FF5C}\u{FF1F}\u{FF0A}.mp4"
        );
        assert!(
            ":<>|?*".chars().all(|ch| !name.contains(ch)),
            "{name} still carries a forbidden character"
        );
    }

    #[test]
    fn control_and_bidi_characters_go_but_emoji_stay() {
        let dir = TempDir::new("controls");
        let path = unique_path(
            dir.path(),
            "a\u{1}b\u{7f}\u{9f} \u{202e}mp4\u{200e} \u{2764}",
            "mp4",
        );
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(
            "\u{1}\u{7f}\u{9f}\u{202e}\u{200e}"
                .chars()
                .all(|ch| !name.contains(ch)),
            "{name:?} still carries an invisible control"
        );
        assert!(name.contains("ab"), "{name:?} lost real characters");
        assert!(name.contains('\u{2764}'), "{name:?} censored an emoji");
    }

    #[test]
    fn a_long_title_is_cut_at_the_byte_cap() {
        let dir = TempDir::new("long");
        assert_eq!(
            unique_path(dir.path(), &"a".repeat(300), "mp4"),
            dir.path().join(format!("{}.mp4", "a".repeat(200)))
        );
        // 300 bytes of CJK, and 200 is not a character boundary: the cut lands
        // on the last whole character.
        assert_eq!(
            unique_path(dir.path(), &"视频".repeat(100), "mp4"),
            dir.path().join(format!("{}.mp4", "视频".repeat(33)))
        );
    }

    #[test]
    fn a_cut_through_an_escape_leaves_no_lone_percent() {
        let dir = TempDir::new("cut-percent");
        let title = format!("{}%x", "a".repeat(199));
        assert_eq!(
            unique_path(dir.path(), &title, "mp4"),
            dir.path().join(format!("{}.mp4", "a".repeat(199)))
        );
    }

    #[test]
    fn the_ends_of_a_name_are_made_safe() {
        let dir = TempDir::new("ends");
        assert_eq!(
            unique_path(dir.path(), "name...   ", "mp4"),
            dir.path().join("name.mp4"),
            "Windows refuses a name ending in a dot or a space"
        );
        assert_eq!(
            unique_path(dir.path(), ".hidden", "mp4"),
            dir.path().join("_hidden.mp4"),
            "a leading dot would hide the download in Finder"
        );
        assert_eq!(
            unique_path(dir.path(), "...", "mp4"),
            dir.path().join("video.mp4"),
            "an empty stem would ask the library for a hidden dot-file"
        );
    }

    #[test]
    fn a_bracketed_stem_is_matched_literally_not_as_a_glob() {
        // Titles carry `[`/`]`/`{`/`}` (bracketed episode names are legal in a
        // filename), and those characters must match themselves: a glob would
        // read `a[b]` as a character class and start moving `ab`'s subtitles.
        let dir = TempDir::new("sidecar-glob");
        fs::write(dir.path().join("a[b].en.srt"), b"1").expect("write the own subtitle");
        fs::write(dir.path().join("ab.en.srt"), b"1").expect("write the glob match");
        fs::write(dir.path().join("a{b}.en.srt"), b"1").expect("write the brace sibling");
        assert_eq!(
            sidecar_files(dir.path(), "a[b]"),
            vec![dir.path().join("a[b].en.srt")]
        );
        assert_eq!(
            sidecar_files(dir.path(), "a{b}"),
            vec![dir.path().join("a{b}.en.srt")]
        );
    }

    #[test]
    fn several_sidecars_are_collected_without_guessing_the_language() {
        let dir = TempDir::new("sidecars");
        fs::write(dir.path().join("x.pt.srt"), b"1").expect("write pt");
        fs::write(dir.path().join("x.pt-BR.srt"), b"1").expect("write pt-BR");
        fs::write(dir.path().join("x.mp4"), WEBM_HEAD).expect("write the media file");
        fs::write(dir.path().join("other.en.srt"), b"1").expect("write a neighbour");
        assert_eq!(
            sidecar_files(dir.path(), "x"),
            vec![dir.path().join("x.pt-BR.srt"), dir.path().join("x.pt.srt"),]
        );
    }

    #[test]
    fn a_space_after_the_dot_is_not_a_subtitle_tag() {
        // `Mr. Robot` is a legal title, and its remainder for the stem `Mr`
        // starts with a dot: without the tag whitelist its subtitle is claimed
        // by `Mr` — deleted with it, or moved under its new name.
        let dir = TempDir::new("sidecar-space");
        fs::write(dir.path().join("Mr.en.srt"), b"own").expect("write own");
        fs::write(dir.path().join("Mr. Robot.en.srt"), b"neighbour").expect("write neighbour");
        assert_eq!(
            sidecar_files(dir.path(), "Mr"),
            vec![dir.path().join("Mr.en.srt")]
        );
        assert_eq!(
            sidecar_files(dir.path(), "Mr. Robot"),
            vec![dir.path().join("Mr. Robot.en.srt")],
            "the space-bearing title still owns its own subtitle"
        );
    }

    #[test]
    fn only_the_shapes_the_library_writes_are_collected() {
        let dir = TempDir::new("sidecar-shapes");
        for name in [
            "x.en.srt",
            "x.pt-BR.srt",
            "x.zh-Hans.srt",
            "x..srt",
            "x.srt",
            "x.EN.SRT",
            "x.en.vtt",
            "x.en.srt.bak",
        ] {
            fs::write(dir.path().join(name), b"1").expect("write a sidecar candidate");
        }
        assert_eq!(
            sidecar_files(dir.path(), "x"),
            vec![
                dir.path().join("x.en.srt"),
                dir.path().join("x.pt-BR.srt"),
                dir.path().join("x.zh-Hans.srt"),
            ]
        );
    }

    #[test]
    fn a_rename_carries_only_its_own_subtitles() {
        // The queue's `correct_and_move` takes exactly this set and keeps the
        // tag (`{new_stem}{rest}`), so the pair list is what a rename does to
        // the folder: a neighbour must stay where it is, untouched.
        let dir = TempDir::new("sidecar-rename");
        fs::write(dir.path().join("Mr.en.srt"), b"own").expect("write own");
        fs::write(dir.path().join("Mr.pt-BR.srt"), b"own two").expect("write own two");
        fs::write(dir.path().join("Mr. Robot.en.srt"), b"neighbour").expect("write neighbour");
        let moved: Vec<(PathBuf, PathBuf)> = sidecar_files(dir.path(), "Mr")
            .into_iter()
            .map(|sidecar| {
                let name = sidecar.file_name().unwrap().to_str().unwrap();
                let rest = name.strip_prefix("Mr").unwrap_or(name);
                (sidecar.clone(), dir.path().join(format!("Movie{rest}")))
            })
            .collect();
        assert_eq!(
            moved,
            vec![
                (
                    dir.path().join("Mr.en.srt"),
                    dir.path().join("Movie.en.srt")
                ),
                (
                    dir.path().join("Mr.pt-BR.srt"),
                    dir.path().join("Movie.pt-BR.srt")
                ),
            ]
        );
        assert_eq!(
            fs::read(dir.path().join("Mr. Robot.en.srt")).expect("read neighbour"),
            b"neighbour",
            "the neighbour's subtitle was taken along"
        );
    }

    #[test]
    fn windows_device_names_are_prefixed_so_the_file_can_be_created() {
        let dir = TempDir::new("devices");
        for (title, expected) in [
            ("CON", "_CON.mp4"),
            ("con.txt", "_con.txt.mp4"),
            ("COM1", "_COM1.mp4"),
            ("LPT9", "_LPT9.mp4"),
            ("aux.txt", "_aux.txt.mp4"),
            ("CLOCK$", "_CLOCK$.mp4"),
            ("nul", "_nul.mp4"),
        ] {
            assert_eq!(
                unique_path(dir.path(), title, "mp4"),
                dir.path().join(expected),
                "{title}"
            );
        }
        // Near-misses Windows accepts: only `COM1`–`COM9`/`LPT1`–`LPT9` and
        // the exact device words are reserved.
        for title in ["CONTest", "COM0", "COM10", "NULL", "AUXILIARY"] {
            assert_eq!(
                unique_path(dir.path(), title, "mp4"),
                dir.path().join(format!("{title}.mp4")),
                "{title}"
            );
        }
    }

    #[test]
    fn occupancy_folds_case_on_both_sides() {
        // The candidate side: `A` against `a.MP4` (one file on macOS/Windows).
        let dir = TempDir::new("case-candidate");
        fs::write(dir.path().join("a.MP4"), b"x").expect("write a.MP4");
        assert_eq!(
            unique_path(dir.path(), "A", "mp4"),
            dir.path().join("A (1).mp4")
        );
        // The directory side: `A.MP4` against the title `a`.
        let dir = TempDir::new("case-entry");
        fs::write(dir.path().join("A.MP4"), b"x").expect("write A.MP4");
        assert_eq!(
            unique_path(dir.path(), "a", "mp4"),
            dir.path().join("a (1).mp4")
        );
    }

    #[test]
    fn a_part_file_from_an_interrupted_run_occupies_the_stem() {
        // After a crash only the temp file is left. If it did not occupy `a`,
        // a fresh task would be handed `a.mp4` and the restored task's
        // `--continue` would append to `a.mp4.part` beside it.
        let dir = TempDir::new("part");
        let part = dir.path().join("a.mp4.part");
        fs::write(&part, b"half").expect("write a.mp4.part");
        let next = unique_path(dir.path(), "a", "mp4");
        assert_eq!(next, dir.path().join("a (1).mp4"));
        assert_eq!(
            fs::read(&part).expect("read the part file"),
            b"half",
            "the resuming task keeps its own .part"
        );
        assert!(!dir.path().join("a.mp4").exists(), "nothing renamed it");

        let dir = TempDir::new("ytdl");
        fs::write(dir.path().join("b.mp4.ytdl"), b"{}").expect("write b.mp4.ytdl");
        assert_eq!(
            unique_path(dir.path(), "b", "mp4"),
            dir.path().join("b (1).mp4")
        );
    }

    #[test]
    fn a_part_file_with_extra_dots_keeps_the_stem_before_the_last_extension() {
        // The queue reserves the stem it will hand the library; the key has
        // to be `movie.2024`, not `movie.mp4` (a `file_stem` one level short
        // let a 720p task resume onto a 1080p `.part`, R10's M4) and not
        // `movie` (that would let a neighbour block the wrong task).
        let dir = TempDir::new("part-dots");
        fs::write(dir.path().join("Movie.2024.mp4.part"), b"1080p").expect("write the part");
        assert_eq!(
            unique_path(dir.path(), "Movie.2024", "mp4"),
            dir.path().join("Movie.2024 (1).mp4")
        );
        assert_eq!(
            unique_path(dir.path(), "Movie", "mp4"),
            dir.path().join("Movie.mp4"),
            "a longer neighbour must not occupy the shorter stem"
        );
        // The same split on the `.ytdl` sibling and on a containerless part.
        fs::write(dir.path().join("Clip.2025.mkv.ytdl"), b"{}").expect("write the ytdl");
        assert_eq!(
            unique_path(dir.path(), "Clip.2025", "mkv"),
            dir.path().join("Clip.2025 (1).mkv")
        );
        fs::write(dir.path().join("NoExt.part"), b"x").expect("write the bare part");
        assert_eq!(
            unique_path(dir.path(), "NoExt", "mp4"),
            dir.path().join("NoExt (1).mp4")
        );
    }

    #[test]
    fn a_part_file_with_a_shallow_extension_occupies_its_stem() {
        let dir = TempDir::new("part-shallow");
        fs::write(dir.path().join("Movie.2024.mp4.part"), b"partial").expect("write the part");
        assert_eq!(
            unique_path(dir.path(), "Movie.2024", "mp4"),
            dir.path().join("Movie.2024 (1).mp4")
        );
    }

    #[test]
    fn unique_path_reserves_nothing_so_a_batch_needs_the_callers_claim_set() {
        // The documented boundary with Task 10's `reserved_stems`: this module
        // only reads the disk, so two calls before either write agree.
        let dir = TempDir::new("no-reserve");
        let first = unique_path(dir.path(), "same title", "mp4");
        let second = unique_path(dir.path(), "same title", "mp4");
        assert_eq!(first, second);
        fs::write(&first, b"x").expect("write the first file");
        assert_eq!(
            unique_path(dir.path(), "same title", "mp4"),
            dir.path().join("same title (1).mp4")
        );
    }

    #[test]
    fn the_collision_suffix_survives_a_stem_at_the_byte_cap() {
        let dir = TempDir::new("cap-suffix");
        let stem = "a".repeat(200);
        fs::write(dir.path().join(format!("{stem}.mp4")), b"x").expect("write the capped name");
        fs::write(dir.path().join(format!("{stem} (1).mp4")), b"x")
            .expect("write the capped name, numbered");
        assert_eq!(
            unique_path(dir.path(), &"a".repeat(300), "mp4"),
            dir.path().join(format!("{stem} (2).mp4")),
            "numbering runs after sanitization, or the suffix would be truncated away"
        );
    }

    #[test]
    fn the_requested_format_never_decides_the_suffix() {
        let dir = TempDir::new("fmt-ignored");
        let path = dir.path().join("x.mp4");
        fs::write(&path, WEBM_HEAD).expect("write webm bytes under an mp4 name");
        // `fmt.ext` agrees with the *name*, not the bytes: an implementation
        // that compares against `fmt.ext` would skip the rename.
        assert_eq!(
            correct_extension(&path, &video("webm", "vp09.00.41.08")),
            Some(dir.path().join("x.webm"))
        );
    }

    #[test]
    fn the_iso_family_accepts_its_own_spellings() {
        // One directory per spelling keeps each assertion about the accept
        // rule alone, with no sibling of another spelling in the way.
        for ext in ["mp4", "m4v", "m4a", "m4b", "m4p", "mov"] {
            let dir = TempDir::new("iso-spelling");
            let path = dir.path().join(format!("x.{ext}"));
            fs::write(&path, mp4_head()).expect("write an ISO-BMFF head");
            assert_eq!(
                correct_extension(&path, &video(ext, "avc1")),
                None,
                "{ext} is the same box layout and must not be renamed"
            );
        }
    }

    #[test]
    fn a_free_box_before_ftyp_is_still_recognised() {
        let dir = TempDir::new("free-first");
        let path = dir.path().join("x.mkv");
        fs::write(&path, free_then_ftyp()).expect("write free + ftyp");
        assert_eq!(
            correct_extension(&path, &video("mkv", "avc1")),
            Some(dir.path().join("x.mp4"))
        );
    }

    #[test]
    fn an_unknown_iso_brand_keeps_its_name() {
        // `3gp4`/`heic` are ISO boxes but not suffixes this module can name;
        // renaming them to `.mp4` would be a guess.
        let dir = TempDir::new("unknown-brand");
        for brand in [b"3gp4", b"heic", b"mif1"] {
            let path = dir.path().join("x.mkv");
            fs::write(&path, iso_head(brand)).expect("write an ISO head");
            assert_eq!(
                correct_extension(&path, &video("mkv", "avc1")),
                None,
                "{brand:?}"
            );
        }
    }

    #[test]
    fn ebml_without_a_readable_doctype_falls_back_to_mkv() {
        let dir = TempDir::new("ebml-fallback");
        let path = dir.path().join("x.mp4");
        // EBML magic, then bytes with no `42 82` DocType element at all.
        fs::write(&path, [0x1A, 0x45, 0xDF, 0xA3, 0x9F, 0x01, 0x02, 0x03])
            .expect("write a bare EBML header");
        assert_eq!(
            correct_extension(&path, &video("mp4", "vp09.00.41.08")),
            Some(dir.path().join("x.mkv"))
        );
    }

    #[test]
    fn a_neighbour_whose_name_starts_with_the_stem_is_not_a_sidecar() {
        let dir = TempDir::new("sidecar-boundary");
        fs::write(dir.path().join("Video.en.srt"), b"1").expect("write the own subtitle");
        fs::write(dir.path().join("Videoextra.en.srt"), b"1").expect("write the neighbour");
        assert_eq!(
            sidecar_files(dir.path(), "Video"),
            vec![dir.path().join("Video.en.srt")]
        );
    }
}
