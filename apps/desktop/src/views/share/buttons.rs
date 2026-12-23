//! The voice panel's row of Camera, Share screen, Soundboard and More.
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled, Toggled, div,
    rgb,
};

use super::{ShareCommand, Shell, sends};
use crate::widgets::Motion as _;

impl Shell {
    /// Camera, Share screen and Soundboard: today's voice panel row of filled tiles; the toggles say Stop while live.
    pub(in crate::views) fn render_share_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (screen, camera) = (self.share.vm.screen.is_some(), self.share.vm.camera.is_some());
        // wide icon buttons, the label their name (and tooltip)
        let p = crate::views::pal();
        let tile = |id: &'static str, on: bool, label: &'static str, glyph: &'static str| {
            let (bg, over, ink) = if on {
                (p.accent, crate::palette::brightness(p.accent, 1.1), p.on_accent)
            } else {
                (p.raised, p.raised_hover, p.text)
            };
            crate::widgets::a11y::focus_ring(div().id(id))
                .role(Role::Button)
                .aria_label(label)
                .tooltip(crate::views::call_view::tip(label))
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .flex_1()
                .h(gpui::rems(32. / 16.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(crate::widgets::tokens::R_SM)
                .bg(rgb(bg))
                .hover_ease(move |s| s.bg(rgb(over)))
                .child(crate::widgets::icon(glyph, 20., rgb(ink)))
        };
        let toggle = |id, on: bool, label, glyph| {
            tile(id, on, label, glyph).aria_toggled(if on { Toggled::True } else { Toggled::False })
        };
        let share = toggle(
            "share-screen",
            screen,
            if screen { "Stop sharing" } else { "Share screen" },
            if screen { "screen-share-off" } else { "screen-share" },
        )
        .on_click(sends(
            cx,
            if screen {
                ShareCommand::StopShare
            } else {
                ShareCommand::OpenPicker
            },
        ));
        let cam = toggle(
            "camera",
            camera,
            if camera { "Stop camera" } else { "Camera" },
            if camera { "video-off" } else { "video" },
        )
        .on_click(sends(
            cx,
            if camera {
                ShareCommand::StopCamera
            } else {
                ShareCommand::OpenCamera
            },
        ));
        let sound = tile("soundboard", false, "Soundboard", "audio-lines")
            .on_click(cx.listener(|s, _, w, cx| s.open_board(w, cx)));
        // today's chip while the click runs, then ⋯ More
        let click = (self.voice_ui.feed.click).map(|bpm| {
            crate::views::call_view::click_chip(bpm, true, &Self::on_action(cx))
                .h(gpui::rems(2.))
                .flex_1()
        });
        let more = tile("voice-more", false, "More", "ellipsis")
            .on_click(cx.listener(|s, e: &gpui::ClickEvent, w, cx| s.more_menu(e.position(), w, cx)));
        div()
            .flex()
            .gap(gpui::rems(6. / 16.))
            .child(cam)
            .child(share)
            .child(sound)
            .children(click)
            .child(more)
    }
}
