// SPDX-License-Identifier: GPL-3.0-only
//! The passive update notice (spec §10; plan Task 19).
//!
//! The quiet startup check reports a newer release through
//! [`updater::start`](crate::updater::start), and the About page is not where
//! a user looks on launch. This notice is the light line that says so: a
//! dismissible strip, at most one per release, **never** a restart prompt —
//! installing stays one of the About page's explicit actions.
//!
//! # What counts as "a newer release"
//!
//! The updater's own state file (`update.json`) keeps the `available` version
//! between runs, so the notice survives a restart like the About page's
//! sentence. [`is_newer_version`] is a **display gate only** — it keeps an
//! older cached version from being announced after a manual update; the
//! security decision (manifest signature, platform asset) belongs to the
//! updater runtime and is never made here.
//!
//! [`update_notice_version`] is the whole visibility rule: a non-empty
//! version, newer than the running build, that the user has not dismissed.
//! `Settings::dismissed_update` remembers the dismissal, so one version's
//! notice never comes back — a later release is a new notice.

use std::rc::Rc;

use nsh_base::theme;
use nsh_core::prelude::*;

use crate::settings::Settings;
use crate::updater::APP_VERSION;

/// Whether `candidate` is a later release than `current`.
///
/// Both are dotted numeric versions (`0.1.0`, `0.2.0`, the packaged
/// `0.1.0`); a leading `v` and a pre-release/build suffix are ignored because
/// the manifests this app publishes carry plain `MAJOR.MINOR.PATCH`. Compared
/// component by component, numerically — `0.10.0` is newer than `0.9.9`.
///
/// Display only (see the module docs): never a security check.
pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    let mut candidate = components(candidate);
    let mut current = components(current);
    loop {
        match (candidate.next(), current.next()) {
            (Some(left), Some(right)) if left == right => {}
            (Some(left), Some(right)) => return left > right,
            // `1.2.1` is newer than `1.2`; `1.2.0` is not.
            (Some(left), None) => return left > 0,
            (None, _) => return false,
        }
    }
}

/// `0.2.0` → `0`, `2`, `0`, with a leading `v` and any `-rc1`/`+build`
/// suffix dropped. A component that is not a number reads as zero, which is
/// the quiet direction for a version we cannot compare.
fn components(version: &str) -> impl Iterator<Item = u64> + '_ {
    let version = version.trim().trim_start_matches(['v', 'V']);
    version.split('.').map(|part| {
        let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().unwrap_or(0)
    })
}

/// The version this build's notice may announce, or `None` when there is
/// nothing to say.
///
/// `dismissed` is `Settings::dismissed_update`; `current` is the running
/// version. A cached release that is not newer (the user updated by hand) and
/// a dismissed one both stay silent.
pub fn update_notice_version(
    available: Option<&str>,
    dismissed: &str,
    current: &str,
) -> Option<String> {
    let version = available?.trim();
    if version.is_empty() || version == dismissed || !is_newer_version(version, current) {
        return None;
    }
    Some(version.to_string())
}

/// The notice itself, or nothing while [`update_notice_version`] says so.
///
/// `floating` is the platform's placement ([`crate::ui::shell::PanelLayout`]):
/// the fixed float in the content area's top-left where nsh draws above the
/// page (macOS/Linux), a row the content column narrows under where it does
/// not (Windows). The same box either way.
///
/// The only action is [`on_dismiss`]: no download starts and no restart is
/// asked for, so a running download is never interrupted (spec §10).
pub fn update_notice_view(
    version: Signal<Option<String>>,
    settings: Signal<Settings>,
    on_dismiss: Rc<dyn Fn()>,
    floating: bool,
) -> AnyElement {
    let shown = move || {
        let available = version.get();
        let dismissed = settings.with(|settings| settings.dismissed_update.clone());
        update_notice_version(available.as_deref(), &dismissed, APP_VERSION)
    };
    when(
        move || shown().is_some(),
        move || {
            let dismiss = Rc::clone(&on_dismiss);
            let card = view()
                .test_id("update-notice")
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .px(px(8.0))
                .py(px(6.0))
                .rounded(move || theme().radius)
                .bg(move || theme().muted)
                .window_drag(false)
                .child(
                    text(move || {
                        shown()
                            .map(|version| t!("update.available", version = version))
                            .unwrap_or_default()
                    })
                    .flex_1()
                    .text_size(px(11.0))
                    .number_of_lines(1)
                    .text_color(move || theme().foreground),
                )
                .child(
                    text("✕")
                        .test_id("update-dismiss")
                        .px(px(4.0))
                        .text_size(px(11.0))
                        .text_color(move || theme().muted_foreground)
                        .label(move || t!("update.dismiss").to_string())
                        .on_press(move || dismiss()),
                );
            if floating {
                view()
                    .absolute()
                    .top(px(8.0))
                    .left(px(8.0))
                    .w(px(crate::ui::shell::PANEL_COLUMN_WIDTH))
                    .child(card)
                    .into_element()
            } else {
                card.into_element()
            }
        },
    )
    .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_numerically() {
        for (candidate, current) in [
            ("0.2.0", "0.1.0"),
            ("0.1.1", "0.1.0"),
            ("0.10.0", "0.9.9"),
            ("v0.2.0", "0.1.9"),
            ("1.2.1", "1.2"),
            ("2.0.0-rc1", "1.9.9"),
        ] {
            assert!(
                is_newer_version(candidate, current),
                "{candidate} should be newer than {current}"
            );
        }
        for (candidate, current) in [
            ("0.1.0", "0.1.0"),
            ("0.1.0", "0.2.0"),
            ("1.2.0", "1.2"),
            ("0.0.9", "1.0.0"),
        ] {
            assert!(
                !is_newer_version(candidate, current),
                "{candidate} should not be newer than {current}"
            );
        }
    }

    #[test]
    fn a_dismissed_or_stale_version_is_not_announced() {
        assert_eq!(
            update_notice_version(Some("0.2.0"), "", "0.1.0"),
            Some("0.2.0".to_string())
        );
        assert_eq!(
            update_notice_version(Some("0.2.0"), "0.2.0", "0.1.0"),
            None,
            "the user dismissed this version"
        );
        assert_eq!(
            update_notice_version(Some("0.1.0"), "", "0.1.0"),
            None,
            "the running build is that version"
        );
        assert_eq!(
            update_notice_version(Some("0.0.9"), "", "0.1.0"),
            None,
            "an older cached release must not be announced"
        );
        assert_eq!(update_notice_version(None, "", "0.1.0"), None);
        assert_eq!(update_notice_version(Some(" "), "", "0.1.0"), None);
    }

    /// The notice paints, the ✕ hides it, and the only side effect is the
    /// dismissal callback (spec §10: no restart, no download).
    #[test]
    fn the_notice_dismisses_without_touching_the_update() {
        let dir =
            std::env::temp_dir().join(format!("medioloader-update-notice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut config = nsh_engine::EngineConfig::new(nsh_core::element::Root::of::<NoticeHost>());
        config.clock = nsh_core::time::Clock::manual(std::time::SystemTime::now());
        config.data_dir = Some(dir.clone());
        let mut app = nsh_testing::Headless::start(config).expect("headless engine starts");

        app.run_for(std::time::Duration::from_millis(16))
            .expect("mount");
        assert!(
            app.screen().matches("id:update-notice").unwrap(),
            "a newer cached version shows the strip"
        );
        assert!(
            app.screen().matches("id:update-dismiss").unwrap(),
            "the notice has a close control"
        );

        app.press("id:update-dismiss")
            .expect("the close control takes a press");
        app.run_for(std::time::Duration::from_millis(16))
            .expect("render");
        assert!(
            !app.screen().matches("id:update-notice").unwrap(),
            "the ✕ removes the notice"
        );
        assert!(
            app.screen().matches("id:dismissed").unwrap(),
            "the dismiss callback ran"
        );
        assert!(
            app.screen()
                .commands()
                .iter()
                .all(|(_, command)| !format!("{command:?}").to_lowercase().contains("restart")),
            "a dismiss never restarts the app"
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The smallest host that owns the notice's two signals.
    #[component]
    fn NoticeHost() -> impl IntoElement {
        let version = signal(Some("0.2.0".to_string()));
        let settings = signal(Settings::default());
        let dismissed = signal(false);
        let on_dismiss: Rc<dyn Fn()> = Rc::new(move || {
            dismissed.set(true);
            version.set(None);
        });
        view()
            .size_full()
            .bg(move || theme().background)
            .child(update_notice_view(version, settings, on_dismiss, true))
            .child(when(
                move || dismissed.get(),
                move || text("dismissed").test_id("dismissed"),
            ))
            .into_element()
    }
}
