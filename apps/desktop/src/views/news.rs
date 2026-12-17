//! The What's new pill after an update (#960).
use gpui::{
    FontWeight, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder as _, rgb,
};

use super::{Shell, pal, quiet};

impl Shell {
    /// The What's new pill after an update: the version and its notes as plain text, until dismissed (#960).
    pub(crate) fn render_whats_new(&mut self, cx: &mut gpui::Context<Self>) -> Option<gpui::AnyElement> {
        let n = self.whats_new.as_ref()?;
        let p = pal();
        let notes: String = n.notes.chars().take(900).collect();
        let t = cx.weak_entity();
        Some(
            div()
                .id("whats-new")
                .role(Role::Group)
                .aria_label("What's new")
                .absolute()
                .bottom_4()
                .left(gpui::rems(88. / 16.))
                .w(gpui::rems(320. / 16.))
                .p_3()
                .flex()
                .flex_col()
                .gap_2()
                .rounded(gpui::rems(8. / 16.))
                .bg(rgb(p.panel))
                .border_1()
                .border_color(rgb(p.row))
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .child(format!("Updated to {}", n.version)),
                )
                .when(!notes.trim().is_empty(), |d| {
                    d.child(div().text_color(rgb(p.muted)).child(notes))
                })
                .child(quiet("whats-new-ok", "Got it").on_click(move |_, _, cx| {
                    t.update(cx, |s, cx| {
                        s.whats_new = None;
                        s.updater.mark_seen(&s.settings);
                        cx.notify();
                    })
                    .ok();
                }))
                .into_any_element(),
        )
    }
}
