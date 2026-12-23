//! A share or camera in a window of its own.
use super::{
    AnyElement, App, Context, InteractiveElement, IntoElement, MemberId, ObjectFit, ParentElement, Preview, Render,
    Role, ShareCommand, SharedString, Shell, StatefulInteractiveElement, Styled, StyledImage, VideoKind, Window,
    button, div, img, mpsc, pal, px, rgb,
};

/// A click handler that opens a friend's share or camera in its own window, or full screen.
pub(super) fn open_friend(
    id: &MemberId,
    kind: VideoKind,
    full: bool,
    cx: &mut Context<Shell>,
) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + use<> {
    let (id, this) = (id.clone(), cx.weak_entity());
    move |_, _, cx| {
        this.update(cx, |s, cx| s.open_friend_win(Some(id.clone()), kind, full, cx))
            .ok();
    }
}

/// A video picture, or what to say instead.
pub(super) fn video(p: &Preview, instead: &'static str) -> AnyElement {
    match p {
        // absolute: a percent height in a plain div follows the picture's own aspect and spills out of its box
        Some(i) => img(i.clone())
            .absolute()
            .inset_0()
            .size_full()
            .object_fit(ObjectFit::Contain)
            .into_any_element(),
        None => div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(instead)
            .into_any_element(),
    }
}

/// Your share in its own window; its × puts it back.
pub(in crate::views) struct PopOut {
    pub(super) picture: Preview,
    pub(super) tx: mpsc::UnboundedSender<ShareCommand>,
    pub(super) title: SharedString,
}

impl Render for PopOut {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let tx = self.tx.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x0011_111b))
            .text_color(rgb(pal().text))
            .child(crate::widgets::title_bar::title_bar(self.title.clone(), window))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .child(video(&self.picture, "Starting your share…")),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .p_2()
                    .child(button("put-back", "Put back").on_click(move |_, _, _| {
                        let _ = tx.send(ShareCommand::PopOut(false));
                    })),
            )
    }
}

/// A friend's share in its own window (or full screen), with its picture; Put back closes it.
pub(in crate::views) struct FriendWin {
    pub(super) picture: Preview,
    pub(super) title: SharedString,
    pub(super) shell: gpui::WeakEntity<Shell>,
    /// Takes Escape.
    pub(super) focus: gpui::FocusHandle,
    /// Opened full screen: today's Escape ends it, not just the full screen.
    pub(super) only_full: bool,
}

impl Render for FriendWin {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let shell = self.shell.clone();
        let full = window.is_fullscreen();
        // today's full screen is the video alone on black, until Escape
        if self.only_full {
            return div()
                .id("full-video")
                .role(Role::Image)
                .aria_label(self.title.clone())
                .track_focus(&self.focus)
                .on_key_down(move |e, _, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        shell.update(cx, crate::views::Shell::close_friend_win).ok();
                    }
                })
                .relative()
                .size_full()
                .bg(rgb(0))
                .text_color(rgb(0x00ff_ffff))
                .child(video(&self.picture, "Waiting for their picture…"))
                .into_any_element();
        }
        div()
            .track_focus(&self.focus)
            .on_key_down(|e, w, cx| {
                if e.keystroke.key == "escape" && w.is_fullscreen() {
                    cx.stop_propagation();
                    w.toggle_fullscreen();
                }
            })
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x0011_111b))
            .text_color(rgb(pal().text))
            .child(crate::widgets::title_bar::title_bar(self.title.clone(), window))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .child(video(&self.picture, "Waiting for their picture…")),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .p_2()
                    .child(
                        button("friend-win-full", if full { "Exit full screen" } else { "Full screen" })
                            .on_click(|_, w, _| w.toggle_fullscreen()),
                    )
                    .child(button("friend-win-back", "Put back").on_click(move |_, _, cx| {
                        shell.update(cx, crate::views::Shell::close_friend_win).ok();
                    })),
            )
            .into_any_element()
    }
}
