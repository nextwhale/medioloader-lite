// SPDX-License-Identifier: GPL-3.0-only
//! The two catalogues, and the keys the source really asks for (plan Task 19).
//!
//! Three separate questions, because answering only the first hides bugs:
//!
//! 1. Do `locales/en.yml` and `locales/zh-CN.yml` carry the same keys? (One
//!    catalogue drifting is the most common translation bug.)
//! 2. Do the keys **the code** names exist in both? This scans `src/**` for
//!    `t!("…")` calls and for the literals dynamic call sites use
//!    (`label_key()`, `t_key()`, and the helpers that take a key as an
//!    argument), so a new screen's keys cannot be added to one catalogue only
//!    — or not at all.
//! 3. Do the two texts of a key interpolate the same placeholders? A key
//!    translated as `Found %{count}` on one side and `发现条目` on the other
//!    silently drops the number.
//!
//! The catalogues are parsed with `rust-i18n-support`'s own reader (the one
//! `nsh` builds with), not with a second YAML implementation: a file the test
//! accepts is a file the app can load.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// The languages the app ships (spec §11).
const LANGUAGES: [&str; 12] = [
    "en", "zh-CN", "zh-Hans", "fr", "pt", "es", "ja", "ko", "ar", "hi", "vi", "id",
];

/// The first path segment of every top-level section the catalogues have.
/// A string literal that starts with one of these and has the key shape is a
/// translation key, wherever it sits in the source.
const SECTIONS: [&str; 13] = [
    "app",
    "common",
    "panel",
    "promo",
    "error",
    "settings",
    "account",
    "sidebar",
    "player",
    "shell",
    "update",
    "notice",
    "components",
];

/// Literals that start with a section word but are file names or test data,
/// not keys. Matching is by whole name or by `name.` prefix.
const NOT_KEYS: [&str; 6] = [
    "settings.json",
    "settings.tmp",
    "update.json",
    "tasks.json",
    "app.py",
    "sidebar.rs",
];

type Catalogue = BTreeMap<String, BTreeMap<String, String>>;

fn locales_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("locales")
}

fn catalogues() -> Catalogue {
    let dir = locales_dir();
    let loaded = rust_i18n_support::try_load_locales(&dir.to_string_lossy(), |_| false, true)
        .unwrap_or_else(|error| panic!("{} does not parse: {error}", dir.display()));
    for language in LANGUAGES {
        assert!(
            loaded.contains_key(language),
            "locales/{language}.yml is missing or empty"
        );
    }
    loaded
}

/// The leaf keys, without the `_version` marker rust-i18n keeps as a key.
fn keys_of(catalogue: &BTreeMap<String, String>) -> BTreeSet<&str> {
    catalogue
        .keys()
        .map(String::as_str)
        .filter(|key| !key.starts_with('_'))
        .collect()
}

fn placeholders(text: &str) -> BTreeSet<&str> {
    let mut found = BTreeSet::new();
    let mut rest = text;
    while let Some(start) = rest.find("%{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            break;
        };
        found.insert(&after[..end]);
        rest = &after[end + 1..];
    }
    found
}

/// Every `.rs` file under `dir`, sorted so a failure names a stable path.
fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("{}: {error}", dir.display()))
        .map(|entry| entry.expect("a readable directory entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// The source with comments replaced by spaces, string contents kept: a key
/// named in a comment is documentation, not a reference, while the literal in
/// `t!("…")` must survive to be read.
fn without_comments(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                out.push(b'"');
                i += 1;
                while i < bytes.len() {
                    out.push(bytes[i]);
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        out.push(bytes[i + 1]);
                        i += 2;
                        continue;
                    }
                    i += 1;
                    if bytes[i - 1] == b'"' {
                        break;
                    }
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    out.push(b' ');
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let mut depth = 0usize;
                while i < bytes.len() {
                    if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        out.extend_from_slice(b"  ");
                        i += 2;
                    } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        out.extend_from_slice(b"  ");
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        out.push(if bytes[i] == b'\n' { b'\n' } else { b' ' });
                        i += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(out).expect("source is UTF-8")
}

/// The literal keys of every `t!("…")` call, however the call is spaced.
fn t_literal_keys(code: &str) -> BTreeSet<String> {
    let bytes = code.as_bytes();
    let mut keys = BTreeSet::new();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if &bytes[i..i + 2] == b"t!"
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let mut j = i + 2;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if bytes.get(j) == Some(&b'(') {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if bytes.get(j) == Some(&b'"') {
                    let start = j + 1;
                    let mut end = start;
                    while end < bytes.len() && bytes[end] != b'"' {
                        end += if bytes[end] == b'\\' { 2 } else { 1 };
                    }
                    if end < bytes.len() {
                        keys.insert(code[start..end].to_string());
                    }
                    i = end;
                }
            }
        }
        i += 1;
    }
    keys
}

/// Whether `literal` has the shape of a key and starts with a shipped
/// section, so the scan catches keys handed to helpers (`soft_button("…")`,
/// `label_key()`'s match arms) as well as those next to a `t!`.
fn looks_like_a_key(literal: &str) -> bool {
    let mut parts = literal.split('.');
    let Some(section) = parts.next() else {
        return false;
    };
    if !SECTIONS.contains(&section) {
        return false;
    }
    let mut rest = parts.peekable();
    if rest.peek().is_none() {
        return false;
    }
    if NOT_KEYS
        .iter()
        .any(|name| literal == *name || literal.starts_with(&format!("{name}.")))
    {
        return false;
    }
    rest.all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    })
}

fn shaped_key_literals(code: &str) -> BTreeSet<String> {
    let bytes = code.as_bytes();
    let mut keys = BTreeSet::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && bytes[end] != b'"' {
                end += if bytes[end] == b'\\' { 2 } else { 1 };
            }
            if end < bytes.len() {
                let literal = &code[start..end];
                if looks_like_a_key(literal) {
                    keys.insert(literal.to_string());
                }
            }
            i = end;
        }
        i += 1;
    }
    keys
}

#[test]
fn both_catalogues_have_the_same_keys_and_placeholders() {
    let catalogues = catalogues();
    let en = &catalogues["en"];
    let zh = &catalogues["zh-CN"];
    let en_keys = keys_of(en);
    let zh_keys = keys_of(zh);

    assert_eq!(
        en_keys.len(),
        zh_keys.len(),
        "the catalogues hold a different number of keys"
    );
    assert_eq!(en_keys, zh_keys, "one catalogue has keys the other lacks");
    assert_eq!(en.get("_version"), zh.get("_version"));

    for key in &en_keys {
        assert!(!en[*key].trim().is_empty(), "{key} is empty in en");
        assert!(!zh[*key].trim().is_empty(), "{key} is empty in zh-CN");
        assert_eq!(
            placeholders(&en[*key]),
            placeholders(&zh[*key]),
            "{key} interpolates different values in the two languages"
        );
    }
}

#[test]
fn every_key_the_source_names_exists_in_both_catalogues() {
    let catalogues = catalogues();
    let mut sources = Vec::new();
    rust_sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut sources,
    );
    assert!(!sources.is_empty(), "no Rust sources were found");

    let mut used = BTreeSet::new();
    for path in &sources {
        let code = without_comments(&fs::read_to_string(path).expect("readable source"));
        used.extend(t_literal_keys(&code));
        used.extend(shaped_key_literals(&code));
    }

    // The scan is broad, so a broken scanner would make this test pass
    // silently: pin that it found the calls and the helpers.
    assert!(
        used.len() > 60,
        "only {} keys were found in src/; the scan is not reading calls",
        used.len()
    );

    for language in LANGUAGES {
        let catalogue = &catalogues[language];
        let keys = keys_of(catalogue);
        for key in &used {
            assert!(
                keys.contains(key.as_str()),
                "{language} has no text for `{key}`, which src/ names"
            );
        }
    }
}

#[test]
fn the_playback_notices_keep_the_owners_wording_and_their_links_direction() {
    let catalogues = catalogues();
    for language in LANGUAGES {
        let catalogue = &catalogues[language];
        for platform in ["mac", "win", "linux"] {
            let key = format!("player.unsupported.{platform}");
            let text = &catalogue[&key];
            assert_eq!(
                placeholders(text),
                BTreeSet::from(["format"]),
                "{key} must interpolate exactly one format"
            );
        }
    }

    // Linux has no pro build (spec §13.4): its sentence must not offer one.
    assert!(!catalogues["zh-CN"]["player.unsupported.linux"].contains("专业版"));
    assert!(!catalogues["en"]["player.unsupported.linux"].contains("Pro"));

    // Owner's sentence for the shared card copy (spec §8.2).
    assert_eq!(
        catalogues["zh-CN"]["promo.line"],
        "这个站点的视频，用 %{pro} 专业版可免费下载。"
    );
}

#[test]
fn no_catalogue_sentence_names_a_bundled_tool() {
    // The interface must say what it does, not what runs underneath
    // (spec §7.2's prohibited words).
    for catalogue in catalogues().values() {
        for (key, text) in catalogue {
            let lower = text.to_lowercase();
            for tool in ["yt-dlp", "ffmpeg", "qjs", "deno", "python"] {
                assert!(!lower.contains(tool), "{key} names `{tool}`: {text}");
            }
        }
    }
}

/// `zh-Hans` exists because macOS and iOS report Simplified Chinese as
/// `zh-Hans-*` (a machine here is `zh-Hans-VN`), which no amount of tag
/// shortening turns into `zh-CN`: without this file those users get English.
/// The two catalogues must never drift.
#[test]
fn the_two_simplified_chinese_catalogues_are_the_same_text() {
    let cn = std::fs::read_to_string("locales/zh-CN.yml").expect("zh-CN.yml");
    let hans = std::fs::read_to_string("locales/zh-Hans.yml").expect("zh-Hans.yml");
    assert_eq!(
        cn, hans,
        "locales/zh-Hans.yml must stay a copy of locales/zh-CN.yml"
    );

    let catalogues = catalogues();
    let zh = &catalogues["zh-CN"];
    let hans_map = &catalogues["zh-Hans"];
    assert_eq!(keys_of(zh), keys_of(hans_map), "key sets drifted");
    for key in keys_of(zh) {
        assert_eq!(zh[key], hans_map[key], "{key} drifted between the two");
    }
}
