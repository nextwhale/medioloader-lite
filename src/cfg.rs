// SPDX-License-Identifier: GPL-3.0-only
//! The app's single-point constants (spec §17, §8.2, §7.5, §7.2).
//!
//! Anything the product might want to change without a code search lives
//! here: the professional-site URL, the updater repository, the promo
//! thresholds and the queue's numbers.

/// The application id: the directory of its data, and what the platform
/// knows it by (`nsh.json` `"id"`).
pub const APP_ID: &str = "com.medioloader.lite";

/// The product's name, as the window title, the About panel's heading and
/// the folder finished downloads land in: the system's Downloads under this
/// name — `~/Downloads/{AppName}/`, and `%USERPROFILE%\Downloads\{AppName}\`
/// on Windows (spec §6.2). A test keeps it equal to `nsh.json`'s `"name"`,
/// so the folder follows a rename.
pub const APP_NAME: &str = "MedioLoader Lite";

/// The professional site's URL, without a trailing slash: every link built
/// from it appends its own `/?utm_...` (spec §8.3, §8.5). A placeholder
/// until the owner settles the domain (spec §17.2).
pub const PRO_SITE_URL: &str = "https://www.medioloader-pro.com";

/// The number of sites the promo card claims, as one text so it can be
/// changed in a single place (spec §8.2, §17.4). Matches the new tab
/// page's "更多网站 2000+" tile.
pub const SITES_CLAIM: &str = "2000";

/// The free build's video ceiling, in lines of vertical resolution: rows
/// above it (1080p, 4K, …) draw locked and hand the download to the pro
/// version, while 720p and below download free. Audio rows have no height
/// and are never gated by it.
pub const FREE_MAX_HEIGHT: u32 = 720;

/// The GitHub repository the app updates itself from (`nsh.json`
/// `"updater": { "github": ... }`, spec §10).
pub const UPDATER_REPO: &str = "nextwhale/medioloader-lite";

/// Distinct media streams a page must show before the promo card opens by
/// itself (spec §8.1.2; calibrated by §15-S7).
pub const PROMO_MIN_STREAMS: usize = 3;

/// How many times a card may open in one local day (spec §8.1.5).
pub const PROMO_DAILY_CAP: u8 = 5;

pub const PAGE_PROBE_ENABLED: bool = true; // inject the page media probe; off ⇒ two empty scripts

/// Downloads running at once (spec §7.5).
pub const MAX_CONCURRENT: usize = 3;

/// Retries per download task before it fails (spec §7.5).
pub const MAX_RETRIES: u8 = 3;

/// How often a task's progress is pushed to the UI, merged (spec §7.5).
pub const PROGRESS_FLUSH_MS: u64 = 250;

/// How long a page's sniffed media stays cached (spec §6.1).
pub const SNIFF_CACHE_TTL_SECS: u64 = 600;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_name_is_the_manifest_name() {
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../nsh.json")).expect("nsh.json parses");
        assert_eq!(manifest["name"].as_str(), Some(APP_NAME));
    }

    #[test]
    fn pro_site_url_is_https_and_has_no_trailing_slash() {
        assert!(PRO_SITE_URL.starts_with("https://"));
        assert!(!PRO_SITE_URL.ends_with('/'));
    }

    #[test]
    fn updater_repo_is_owner_slash_repo() {
        assert_eq!(UPDATER_REPO.matches('/').count(), 1);
        assert!(!UPDATER_REPO.contains(' '));
        assert!(!UPDATER_REPO.starts_with('/'));
        assert!(!UPDATER_REPO.ends_with('/'));
    }

    #[test]
    fn promo_threshold_is_three_distinct_streams() {
        assert_eq!(PROMO_MIN_STREAMS, 3);
    }
}
