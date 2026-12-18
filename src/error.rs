// SPDX-License-Identifier: GPL-3.0-only
//! The user-facing error kinds (spec §7.4): every failure the downloader or
//! the sniffer can hit collapses into one of five sentences, so the panel and
//! the sidebar never show a tool name.

use std::fmt;

/// One of the five sentences spec §7.4 allows. Task 9's `user_error_text` maps
/// a raw failure here, Task 15's panel renders `t!(kind.t_key())`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// The request never reached the site (DNS, offline, reset, timeout).
    Network,
    /// This one video wants an account (often YouTube's bot check).
    NeedsLogin,
    /// The whole site or this kind of page wants an account
    /// (Instagram and X most often).
    SiteLoginRequired,
    /// The bundled media library is too old for the site's current format;
    /// the panel offers its in-place update action (spec §9).
    LibOutdated,
    /// Anything we did not recognise: shown as the last-resort sentence.
    Unknown,
}

impl ErrorKind {
    /// The `t!` key the UI takes the sentence from. All five exist in
    /// `locales/en.yml` and `locales/zh-CN.yml` (pinned by the test below), and
    /// Task 19's parity test keeps the two catalogues together.
    pub fn t_key(self) -> &'static str {
        match self {
            ErrorKind::Network => "error.network",
            ErrorKind::NeedsLogin => "error.needs_login",
            ErrorKind::SiteLoginRequired => "error.site_login_required",
            ErrorKind::LibOutdated => "error.lib_outdated",
            ErrorKind::Unknown => "error.unknown",
        }
    }
}

impl fmt::Display for ErrorKind {
    /// English fallback text for logs and for the rare place with no
    /// translation loaded. The UI must prefer `t!(kind.t_key())` (spec §11).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ErrorKind::Network => "Network problem, check your connection and try again.",
            ErrorKind::NeedsLogin => "This video needs you to sign in.",
            ErrorKind::SiteLoginRequired => "This site or this page needs you to sign in.",
            ErrorKind::LibOutdated => "The media library is out of date, update it and try again.",
            ErrorKind::Unknown => "Something went wrong, try again.",
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn kinds_map_to_distinct_translation_keys() {
        let all = [
            ErrorKind::Network,
            ErrorKind::NeedsLogin,
            ErrorKind::SiteLoginRequired,
            ErrorKind::LibOutdated,
            ErrorKind::Unknown,
        ];
        let keys: HashSet<&'static str> = all.iter().map(|kind| kind.t_key()).collect();
        assert_eq!(keys.len(), all.len());
        for key in keys {
            assert!(key.starts_with("error."), "{key}");
        }
    }

    #[test]
    fn display_never_names_a_bundled_tool() {
        for kind in [
            ErrorKind::Network,
            ErrorKind::NeedsLogin,
            ErrorKind::SiteLoginRequired,
            ErrorKind::LibOutdated,
            ErrorKind::Unknown,
        ] {
            let text = kind.to_string();
            assert!(!text.is_empty());
            for tool in ["yt-dlp", "ffmpeg", "qjs", "deno"] {
                assert!(!text.contains(tool), "{text}");
            }
        }
    }

    #[test]
    fn every_kind_has_a_sentence_in_both_catalogues() {
        fn error_keys(yaml: &str) -> HashSet<&str> {
            let mut found = HashSet::new();
            let mut inside = false;
            for line in yaml.lines() {
                if !line.starts_with(' ') {
                    inside = line.trim_end() == "error:";
                    continue;
                }
                if inside
                    && let Some((key, value)) = line.trim().split_once(':')
                    && !value.trim().is_empty()
                {
                    found.insert(key.trim());
                }
            }
            found
        }

        let catalogues = [
            include_str!("../locales/en.yml"),
            include_str!("../locales/zh-CN.yml"),
        ];
        for yaml in catalogues {
            let keys = error_keys(yaml);
            for kind in [
                ErrorKind::Network,
                ErrorKind::NeedsLogin,
                ErrorKind::SiteLoginRequired,
                ErrorKind::LibOutdated,
                ErrorKind::Unknown,
            ] {
                let leaf = kind.t_key().strip_prefix("error.").expect("an error.* key");
                assert!(keys.contains(leaf), "{} has no text", kind.t_key());
            }
        }
    }
}
