// SPDX-License-Identifier: GPL-3.0-only
//! The pro-version confirmation (spec §5.2's free tier, §8.3's link rules).
//!
//! One small modal, mounted by `App` over the shell like [`crate::ui::first_run`]'s
//! notice: a view, not an engine dialog, so the browser keeps painting behind it.
//! It answers the two presses this build cannot honour — a format row above the
//! free resolution ceiling, and a locked tile or pro-gated site — with one
//! question and two buttons: 取消 leaves, 确定 opens the pro site in the system
//! browser (never the app's own web view). The decision, the copy and the link
//! all live here; the callers only set the signal.

use std::rc::Rc;

use nsh_base::theme;
use nsh_core::prelude::*;

/// What the user pressed that only the pro version can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProPrompt {
    /// A grid row above `cfg::FREE_MAX_HEIGHT`: 「该分辨率仅专业版支持下载…」
    Resolution,
    /// A tile or site outside the three-site free whitelist: 「该站点仅专业版支持…」
    Site,
}

impl ProPrompt {
    /// The sentence the prompt asks.
    pub fn message_key(self) -> &'static str {
        match self {
            ProPrompt::Resolution => "pro.prompt.resolution",
            ProPrompt::Site => "pro.prompt.site",
        }
    }

    /// The `utm_medium` of the link 确定 opens (spec §8.3's campaign shape).
    pub fn utm_medium(self) -> &'static str {
        match self {
            ProPrompt::Resolution => "resolution-lock",
            ProPrompt::Site => "site-lock",
        }
    }
}

/// The prompt box, mounted by `App`: visible while the signal holds a case.
///
/// `on_ok` opens the pro site for the shown kind and clears the signal;
/// `on_cancel` (also a press on the scrim) clears it alone. Neither downloads
/// anything: the pro build is fetched from its own site, the same rule the
/// promo card's CTA follows (spec §8.3).
pub fn prompt_view(
    prompt: Signal<Option<ProPrompt>>,
    on_ok: Rc<dyn Fn()>,
    on_cancel: Rc<dyn Fn()>,
) -> AnyElement {
    when(
        move || prompt.get().is_some(),
        move || {
            let kind = prompt.get().unwrap_or(ProPrompt::Site);
            let message = crate::ui::panel::CopyLine::of(kind.message_key());
            // Cloned per frame: the `when` closure is `Fn`, the builders eat
            // their handles.
            let ok = Rc::clone(&on_ok);
            let scrim_cancel = Rc::clone(&on_cancel);
            let card_cancel = Rc::clone(&on_cancel);
            view()
                .test_id("pro-prompt")
                .absolute()
                .inset(px(0.0))
                .z_index(20)
                .flex_col()
                .items_center()
                .justify_center()
                // The scrim: one dark wash over the shell, its alpha in the
                // color (a view `opacity` would fade the card with it); a
                // press on it is a refusal, the same answer as 取消.
                .bg(move || AdaptiveColor::rgb(0x000000, 0x000000).opacity(0.45))
                .window_drag(false)
                .on_press(move || scrim_cancel())
                .child(prompt_card(message, ok, card_cancel))
        },
    )
    .into_element()
}

/// The card: the question and the two answers. A press inside it is not a
/// press on the scrim, so the card swallows one itself.
fn prompt_card(
    message: crate::ui::panel::CopyLine,
    on_ok: Rc<dyn Fn()>,
    on_cancel: Rc<dyn Fn()>,
) -> AnyElement {
    view()
        .test_id("pro-prompt-card")
        .w(px(360.0))
        .flex_col()
        .gap(px(16.0))
        .p(px(16.0))
        .rounded(move || theme().radius)
        .bg(move || theme().card)
        .text_color(move || theme().card_foreground)
        .window_drag(false)
        .on_press(|| {})
        .child(
            text(move || t!("pro.prompt.title").to_string())
                .text_size(px(14.0))
                .text_color(move || theme().card_foreground),
        )
        .child(
            text(move || message.text())
                .text_size(px(12.0))
                .text_color(move || theme().muted_foreground),
        )
        .child(
            view()
                .flex_row()
                .justify_end()
                .gap(px(8.0))
                .child(prompt_button(
                    "pro-prompt-cancel",
                    "common.cancel",
                    false,
                    on_cancel,
                ))
                .child(prompt_button("pro-prompt-ok", "common.ok", true, on_ok))
                .into_element(),
        )
        .into_element()
}

/// One of the two buttons. (`primary` is the inverted fill, the same shape
/// as the panel's「下载」row.)
fn prompt_button(
    id: &'static str,
    label_key: &'static str,
    primary: bool,
    action: Rc<dyn Fn()>,
) -> AnyElement {
    view()
        .test_id(id)
        .px(px(12.0))
        .py(px(6.0))
        .rounded(move || theme().radius)
        .bg(move || {
            if primary {
                theme().primary
            } else {
                theme().muted
            }
        })
        .window_drag(false)
        .on_press(move || action())
        .child(
            text(move || t!(label_key).to_string())
                .text_size(px(12.0))
                .text_color(move || {
                    if primary {
                        theme().primary_foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_case_names_its_own_sentence_and_link() {
        assert_eq!(ProPrompt::Resolution.message_key(), "pro.prompt.resolution");
        assert_eq!(ProPrompt::Site.message_key(), "pro.prompt.site");
        assert_eq!(ProPrompt::Resolution.utm_medium(), "resolution-lock");
        assert_eq!(ProPrompt::Site.utm_medium(), "site-lock");
    }
}
