//! The window's frame, as today's app draws it (renderer/style.css `.app`): the sidebar (room name, channels, the voice panel
//! and your row) and the member list. The rooms rail is `rail.rs`; the main column is the chat or the call (`room.rs`).
use gpui::{
    Context, Focusable as _, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px, rgb,
};
use pf_core::Command;

use super::{Shell, pal};
use crate::palette::{AMBER, GREEN, RED};
use crate::settings_nav::Section;
use crate::widgets::icon;

/// A small square icon button (a Lucide icon; its label is the name a screen reader reads). Pressed (Mute, Deafen) draws
/// it red, as today's `.call-btn[aria-pressed]`.
pub(super) fn icon_btn(
    id: &'static str,
    name: &'static str,
    label: &'static str,
    pressed: Option<bool>,
) -> gpui::Stateful<gpui::Div> {
    let p = pal();
    let color = if pressed == Some(true) { RED } else { p.muted };
    let mut b = crate::widgets::a11y::focus_ring(div().id(id))
        .role(Role::Button)
        .aria_label(label)
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .size(px(32.))
        .flex_none()
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .hover(move |s| s.bg(rgb(p.row)))
        .child(icon(name, 20., rgb(color)));
    if let Some(on) = pressed {
        b = b.aria_toggled(on.into());
    }
    b
}

/// A sidebar section's caps heading (today's `h2`: 12 px, bold, muted).
fn heading(text: &'static str) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .pt_4()
        .pb_1()
        .text_size(px(12.))
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(rgb(pal().muted))
        .child(text.to_uppercase())
}

/// A red count pill (unread mentions), as today's `.badge`.
pub(super) fn badge(n: u32) -> gpui::Div {
    div()
        .flex_none()
        .min_w(px(16.))
        .h(px(16.))
        .px(px(4.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(RED))
        .text_color(rgb(0x00ff_ffff))
        .text_size(px(11.))
        .font_weight(gpui::FontWeight::BOLD)
        .child(n.to_string())
}

/// The unread pill on the sidebar's left edge (today's `.channel.unread::before`), for a row inside the list's padding.
pub(super) fn unread_pill() -> gpui::Div {
    div()
        .absolute()
        .left(px(-16.))
        .top(px(12.))
        .w(px(4.))
        .h(px(8.))
        .rounded_r(px(4.))
        .bg(rgb(pal().text))
}

impl Shell {
    /// Whether we are an admin of the room we're in.
    pub(super) fn me_in_voice(&self) -> Option<String> {
        self.room.call.voice.clone()
    }

    fn set_mic(&mut self, muted: bool, deafened: bool) {
        self.send_command(Command::SetMic { muted, deafened });
    }

    /// The sidebar: room name and its buttons, channels, voice channels, then the voice panel and your row.
    #[allow(clippy::too_many_lines)]
    pub(super) fn render_sidebar(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let p = pal();
        let this = cx.weak_entity();
        let room = self.current.clone().unwrap_or_default();
        let t = |cx: &Context<Self>| cx.weak_entity();
        let header = div()
            .flex()
            .items_center()
            .gap_1()
            .pl_4()
            .pr_2()
            .h(px(48.))
            .border_b_1()
            .border_color(rgb(p.deep))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(room.clone()),
            )
            .child({
                let t = t(cx);
                let r = room.clone();
                icon_btn("invite", "link", "Copy invite link", None).on_click(move |_, _, cx| {
                    t.update(cx, |s, cx| s.copy_invite(&r, cx)).ok();
                })
            })
            .child({
                let t = t(cx);
                icon_btn("room-settings", "settings", "Room settings", None).on_click(move |_, _, cx| {
                    t.update(cx, |s, cx| {
                        let to = if s.am_admin() {
                            Section::Channels
                        } else {
                            Section::Appearance
                        };
                        s.open_settings(to, cx);
                    })
                    .ok();
                })
            })
            .child({
                let t = t(cx);
                icon_btn("leave-room", "log-out", "Leave this room", None).on_click(move |_, _, cx| {
                    t.update(cx, Shell::leave_room).ok();
                })
            });

        // like Discord: unread names bright and bold with a pill on the edge, mentions a red count, a draft a pencil
        let channels: Vec<(SharedString, gpui::AnyElement)> = self
            .chat
            .channels
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let draft = self.has_draft(&c.name);
                let pencil = if draft { " ✎" } else { "" };
                let label = match (c.mentions, c.unread) {
                    (0, 0) => format!("# {}{pencil}", c.name),
                    (0, _) => format!("# {}{pencil} •", c.name),
                    (n, _) => format!("# {}{pencil} ({n})", c.name),
                };
                let unread = (c.unread > 0 || c.mentions > 0) && i != self.channel;
                let bright = unread || i == self.channel;
                let row = div()
                    .relative()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .py(px(5.))
                    .when(unread, |d| d.child(unread_pill()))
                    .child(icon("hash", 18., rgb(p.muted)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_color(rgb(if bright { p.text } else { p.muted }))
                            .when(unread, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                            .child(c.name.clone()),
                    )
                    .when(draft, |d| d.child(icon("pencil", 14., rgb(p.muted))))
                    .when(c.mentions > 0, |d| d.child(badge(c.mentions)));
                (SharedString::from(label), row.into_any_element())
            })
            .collect();
        let tc = this.clone();
        let channel_list =
            crate::widgets::list_rich("channels", "Channels", channels, Some(self.channel), move |i, _, cx| {
                tc.update(cx, |s, cx| {
                    s.people_ui.dm = None;
                    s.voice_ui.show_chat = true;
                    s.pane = super::Pane::Chat;
                    s.open_channel(i, cx);
                })
                .ok();
            });
        let voice_list = self.render_voice_list(cx);
        let jam_on = self.pane == super::Pane::Jam;
        let jam_row = crate::widgets::a11y::focus_ring(div().id("jam-room"))
            .role(Role::Button)
            .aria_label(if jam_on { "Back to chat" } else { "Jam room" })
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(6.))
            .px_2()
            .py(px(5.))
            .rounded(px(4.))
            .when(jam_on, |d| d.bg(rgb(p.row)))
            .hover(move |s| s.bg(rgb(p.row)))
            .text_color(rgb(if jam_on { p.text } else { p.muted }))
            .child(icon(if jam_on { "arrow-left" } else { "guitar" }, 18., rgb(p.muted)))
            .child(if jam_on { "Back to chat" } else { "Jam room" })
            .on_click(cx.listener(|s, _, window, cx| {
                s.pane = if s.pane == super::Pane::Jam {
                    super::Pane::Chat
                } else {
                    super::Pane::Jam
                };
                if s.pane == super::Pane::Jam {
                    window.focus(&s.jam.focus_handle(cx), cx);
                } else {
                    s.focus = Some(super::Focus::Message);
                }
                cx.notify();
            }));
        let mut scroll = div()
            .id("sidebar-scroll")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .px_2()
            .child(heading("Text channels"))
            .child(channel_list)
            .children(self.render_dm_rows(cx))
            .child(voice_list)
            .child(heading("Jams").child(icon("flask-conical", 14., rgb(AMBER))))
            .child(jam_row);
        if self.room.phase != pf_core::Phase::Joined {
            scroll = scroll.child(div().id("reconnecting").role(Role::Status).p_2().child("Reconnecting…"));
        }
        let t2 = this.clone();
        let update_wanted = matches!(
            self.update,
            crate::update::UpdateState::Ready { .. } | crate::update::UpdateState::Downloading { .. }
        );
        let update = crate::update::update_box(&self.update, move |_, cx| {
            t2.update(cx, |s, _| s.press_update()).ok();
        });

        let mut me_panel = div().flex().flex_col().bg(rgb(p.deep));
        if let Some(channel) = self.me_in_voice() {
            let mixer_btn = icon_btn("mixer", "sliders-vertical", "Mixer", None)
                .on_click(cx.listener(|s, _, _, cx| s.toggle_mixer(cx)));
            let leave_btn = icon_btn("leave-voice", "phone-off", "Leave voice", Some(true))
                .on_click(cx.listener(|s, _, _, _| s.send_command(Command::SetVoice(None))));
            let share = self.render_share_buttons(cx);
            me_panel = me_panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .border_b_1()
                    .border_color(rgb(p.panel))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(icon("signal", 18., rgb(GREEN)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .id("voice-state")
                                            .role(Role::Status)
                                            .text_color(rgb(GREEN))
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .child("Voice connected"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(rgb(p.muted))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .child(channel),
                                    ),
                            )
                            .child(mixer_btn)
                            .child(leave_btn),
                    )
                    .child(share),
            );
        }
        let (muted, deafened) = (self.room.call.muted, self.room.call.deafened);
        let mut row = div()
            .flex()
            .items_center()
            .gap_2()
            .p_1()
            .child(div().flex_1().min_w(px(0.)).child(self.render_me_row(cx)));
        if self.room.call.voice.is_some() {
            row = row
                .child(
                    icon_btn(
                        "mute",
                        if muted { "mic-off" } else { "mic" },
                        if muted { "Unmute" } else { "Mute" },
                        Some(muted),
                    )
                    .on_click(cx.listener(
                        move |s, _, _, _| s.set_mic(!muted, deafened && !muted), // unmuting also undeafens, as today
                    )),
                )
                .child(
                    icon_btn(
                        "deafen",
                        if deafened { "headphone-off" } else { "headphones" },
                        if deafened { "Undeafen" } else { "Deafen" },
                        Some(deafened),
                    )
                    .on_click(cx.listener(move |s, _, _, _| s.set_mic(muted, !deafened))),
                );
        }
        row = row.child(
            icon_btn("user-settings", "settings", "User settings", None)
                .on_click(cx.listener(|s, _, _, cx| s.open_settings(Section::Appearance, cx))),
        );
        me_panel = me_panel.child(row);
        div()
            .w(px(260.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(p.panel))
            .child(header)
            .child(scroll)
            .children(update_wanted.then(|| div().px_2().child(update)))
            .child(me_panel)
    }

    /// The member list (the right column): theirs groups Online, Guests and Offline (people.rs).
    pub(super) fn render_member_column(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .w(px(220.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(pal().panel))
            .p_2()
            .child(self.render_members(cx))
    }
}
