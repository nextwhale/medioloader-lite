// SPDX-License-Identifier: GPL-3.0-only
//! The first-run notice and the appearance restored before the first frame
//! (spec §11, §14; plan Task 19).
//!
//! # The notice
//!
//! [`should_show_notice`] is the whole rule: the value a user agreed to
//! lives in `Settings::agreed_notice`, so changing [`NOTICE_VERSION`] makes
//! the card appear again on the next launch — no second file, no timestamp,
//! no "seen" flag. The card is an ordinary view drawn over the shell in the
//! same frame (never an engine dialog): the first screen paints while it is
//! up, and once agreed it is dismissed for that version.
//!
//! # Startup appearance and language
//!
//! [`apply_startup`] must run in `App`'s component body, before the window's
//! content is built. `set_color_scheme` is an `act()` call
//! (`nsh_core/src/element/ambient.rs:1468-1470`), and `act()` reaches
//! `executor()` (`ambient.rs:338-340`), which only exists while the engine
//! runs a component — off it (a worker thread, `main` before the engine, a
//! plain `cargo test`) it panics. Both calls land in the engine's next
//! update: the appearance becomes a `MountItem` of that mount batch
//! (`nsh_core/src/core/classes.rs:387-398`) and the locale becomes the
//! engine's `locale_request` (`core/components.rs:8280`, taken at
//! `components.rs:2065`). Calling them after the first paint would therefore
//! draw one frame in the system's theme and language and then repaint every
//! text run in the chosen one; in `App`'s body they are part of the first
//! frame.

use std::rc::Rc;

use nsh_base::theme;
use nsh_core::platform::{Appearance, Locale};
use nsh_core::prelude::*;

use crate::settings::Settings;
use crate::ui::settings::appearance_for;

/// The first-run notice's version: what `Settings::agreed_notice` holds once
/// the card is accepted. Bump it whenever the notice's content changes and
/// every install is told again (spec §14.1).
pub const NOTICE_VERSION: &str = "2";

/// This build's notice version (plan Task 19's
/// `notice_key_for_current_build`): the string `agreed_notice` must equal for
/// the card to stay away. It is not a locale key.
pub fn notice_key_for_current_build() -> &'static str {
    NOTICE_VERSION
}

/// Whether this build still has to tell the user what the app does. An empty
/// `agreed_notice` (a first run) and any older version both answer yes.
pub fn should_show_notice(settings: &Settings) -> bool {
    settings.agreed_notice != notice_key_for_current_build()
}

/// The theme the user chose, as the appearance the engine applies (spec §11:
/// two independent three-state enums, so the mapping is a match, never a
/// cast).
pub fn theme_mode_from(settings: &Settings) -> Appearance {
    appearance_for(settings.theme)
}

/// The language the user chose, as the engine's locale. `None` follows the
/// system; a hand-edited tag `Locale::parse` cannot read does too rather than
/// blanking the interface (`Locale::parse` accepts `en_US`/`zh_CN` and
/// normalizes them).
pub fn locale_from(settings: &Settings) -> Option<Locale> {
    settings.locale.as_deref().and_then(Locale::parse)
}

/// Apply the saved theme and language, once, from `App`'s body (the module
/// docs explain why here and not later).
pub fn apply_startup(settings: &Settings) {
    set_color_scheme(theme_mode_from(settings));
    set_locale(locale_from(settings));
}

/// The first-run card (spec §14.1): four short lines and one button, drawn
/// over the shell in the same frame. It does not take a dialog and it does
/// not cover the window, so the browser behind it is painted and usable.
///
/// `settings` is the App's own signal: agreeing writes through the same
/// debounced saver as every other setting, so a quit straight after the
/// press still keeps the answer (`SettingsState::agree_notice`).
pub fn notice_view(settings: Signal<Settings>, on_agree: Rc<dyn Fn()>) -> AnyElement {
    when(
        move || should_show_notice(&settings.get()),
        move || {
            let agree = Rc::clone(&on_agree);
            view()
                .test_id("first-run-notice")
                .absolute()
                .top(px(56.0))
                .left(px(16.0))
                .w(px(480.0))
                .flex_col()
                .gap(px(8.0))
                .p(px(16.0))
                .rounded(move || theme().radius)
                .bg(move || theme().card)
                .text_color(move || theme().card_foreground)
                .child(
                    text(move || t!("notice.title").to_string())
                        .text_size(px(15.0))
                        .text_color(move || theme().card_foreground),
                )
                .child(notice_line("notice.rights"))
                .child(notice_line("notice.transcode"))
                .child(notice_line("notice.privacy"))
                .child(notice_line("notice.sites"))
                .child(
                    view().flex_row().child(
                        view()
                            .test_id("first-run-agree")
                            .px(px(12.0))
                            .py(px(6.0))
                            .rounded(move || theme().radius)
                            .bg(move || theme().primary)
                            .window_drag(false)
                            .on_press(move || agree())
                            .child(
                                text(move || t!("notice.agree").to_string())
                                    .text_size(px(12.0))
                                    .text_color(move || theme().primary_foreground),
                            ),
                    ),
                )
        },
    )
    .into_element()
}

/// One sentence of the notice, at the card's secondary size.
fn notice_line(key: &'static str) -> AnyElement {
    text(move || t!(key).to_string())
        .text_size(px(12.0))
        .text_color(move || theme().muted_foreground)
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::ThemeMode;

    fn settings(agreed: &str) -> Settings {
        Settings {
            agreed_notice: agreed.to_string(),
            ..Settings::default()
        }
    }

    #[test]
    fn a_first_run_and_an_older_notice_both_ask_again() {
        assert!(should_show_notice(&settings("")));
        assert!(should_show_notice(&settings("0")));
        assert!(!should_show_notice(&settings(NOTICE_VERSION)));
        assert_eq!(notice_key_for_current_build(), NOTICE_VERSION);
    }

    #[test]
    fn the_saved_theme_maps_to_the_engines_appearance() {
        assert_eq!(
            theme_mode_from(&settings("")),
            Appearance::Light,
            "the first run is light, not the system's scheme"
        );
        for (mode, appearance) in [
            (ThemeMode::System, Appearance::System),
            (ThemeMode::Light, Appearance::Light),
            (ThemeMode::Dark, Appearance::Dark),
        ] {
            let settings = Settings {
                theme: mode,
                ..Settings::default()
            };
            assert_eq!(theme_mode_from(&settings), appearance);
        }
    }

    #[test]
    fn the_saved_language_is_parsed_and_unknown_tags_follow_the_system() {
        let with = |tag: Option<&str>| Settings {
            locale: tag.map(str::to_string),
            ..Settings::default()
        };
        assert_eq!(locale_from(&with(None)), None, "None follows the system");
        assert_eq!(
            locale_from(&with(Some("zh-CN"))).map(|l| l.to_string()),
            Some("zh-CN".to_string())
        );
        assert_eq!(
            locale_from(&with(Some("zh_CN"))).map(|l| l.to_string()),
            Some("zh-CN".to_string()),
            "Locale::parse normalizes the underscore form the file may hold"
        );
        assert_eq!(
            locale_from(&with(Some("english"))),
            None,
            "a tag that is not a language must not blank the interface"
        );
    }
}
