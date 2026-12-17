//! The window's frame, as today's app draws it (renderer/style.css `.app`): the sidebar (room name, channels, the voice panel
//! and your row) and the member list. The rooms rail is `rail.rs`; the main column is the chat or the call (`room.rs`).
use gpui::{
    Context, Focusable as _, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px, rgb,
};
use pf_core::Command;
use pf_proto::Voice;

use super::call_model::color_of;
use super::call_view::ink_on;
use super::{Shell, pal};
use crate::settings_nav::Section;

/// A round letter avatar (a name's colour, as the call tiles draw it).
pub(super) fn avatar(name: &str, size: f32) -> gpui::Div {
    let c = color_of(name);
    div()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(c))
        .text_color(rgb(ink_on(c)))
        .text_size(px(size * 0.45))
        .font_weight(gpui::FontWeight::BOLD)
        .child(
            name.chars()
                .next()
                .map_or_else(String::new, |c| c.to_uppercase().collect()),
        )
}

/// A small round icon button (a glyph; its label is the name a screen reader reads).
fn icon_btn(
    id: &'static str,
    glyph: &'static str,
    label: &'static str,
    pressed: Option<bool>,
) -> gpui::Stateful<gpui::Div> {
    let p = pal();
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
        .text_color(rgb(if pressed == Some(true) { p.error } else { p.muted }))
        .hover(move |s| s.bg(rgb(p.row)).text_color(rgb(p.text)))
        .child(glyph);
    if let Some(on) = pressed {
        b = b.aria_toggled(on.into());
    }
    b
}

fn heading(text: &'static str) -> gpui::Div {
    div()
        .px_2()
        .pt_3()
        .pb_1()
        .text_size(px(12.))
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(rgb(pal().muted))
        .child(text.to_uppercase())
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
                icon_btn("invite", "🔗", "Copy invite link", None).on_click(move |_, _, cx| {
                    t.update(cx, |s, cx| s.copy_invite(&r, cx)).ok();
                })
            })
            .child({
                let t = t(cx);
                icon_btn("room-settings", "⚙", "Room settings", None).on_click(move |_, _, cx| {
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
                icon_btn("leave-room", "⎋", "Leave this room", None).on_click(move |_, _, cx| {
                    t.update(cx, Shell::leave_room).ok();
                })
            });

        let channels: Vec<SharedString> = self
            .chat
            .channels
            .iter()
            .map(|c| match (c.mentions, c.unread) {
                (0, 0) => format!("# {}", c.name),
                (0, _) => format!("# {} •", c.name),
                (n, _) => format!("# {} ({n})", c.name),
            })
            .map(Into::into)
            .collect();
        let tc = this.clone();
        let channel_list = crate::widgets::list(
            "channels",
            "Channels",
            &channels,
            Some(self.channel),
            move |i, _, cx| {
                tc.update(cx, |s, cx| {
                    s.voice_ui.show_chat = true;
                    s.pane = super::Pane::Chat;
                    s.open_channel(i, cx);
                })
                .ok();
            },
        );
        let voice_list = self.render_voice_list(cx);
        let jam_on = self.pane == super::Pane::Jam;
        let jam_row = crate::widgets::a11y::focus_ring(div().id("jam-room"))
            .role(Role::Button)
            .aria_label(if jam_on { "Back to chat" } else { "Jam room" })
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .mx_2()
            .px_2()
            .py_1()
            .rounded(px(4.))
            .when(jam_on, |d| d.bg(rgb(p.row)))
            .text_color(rgb(if jam_on { p.text } else { p.muted }))
            .child(if jam_on { "← Back to chat" } else { "🎸 Jam room" })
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
            .child(div().mt_3().child(voice_list))
            .child(heading("Jams"))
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
            let mixer_btn =
                icon_btn("mixer", "🎚", "Mixer", None).on_click(cx.listener(|s, _, _, cx| s.toggle_mixer(cx)));
            let leave_btn = icon_btn("leave-voice", "📞", "Leave voice", Some(true))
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
                            .child(div().text_color(rgb(0x0023_a55a)).child("📶"))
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
                                            .text_color(rgb(0x0023_a55a))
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
        let me = self.people.members.iter().find(|m| m.is_me);
        let my_name = me.map_or_else(|| self.saved.name.clone(), |m| m.name.clone());
        let status = match self.room.call.voice.as_ref() {
            Some(c) => format!("In {c}"),
            None => "Online".to_string(),
        };
        let (muted, deafened) = (self.room.call.muted, self.room.call.deafened);
        let mut row = div()
            .flex()
            .items_center()
            .gap_2()
            .p_2()
            .child(avatar(&my_name, 32.))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .child(div().overflow_hidden().whitespace_nowrap().child(my_name))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(p.muted))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(status),
                    ),
            );
        if self.room.call.voice.is_some() {
            row = row
                .child(
                    icon_btn("mute", "🎙", if muted { "Unmute" } else { "Mute" }, Some(muted)).on_click(cx.listener(
                        move |s, _, _, _| s.set_mic(!muted, deafened && !muted), // unmuting also undeafens, as today
                    )),
                )
                .child(
                    icon_btn(
                        "deafen",
                        "🎧",
                        if deafened { "Undeafen" } else { "Deafen" },
                        Some(deafened),
                    )
                    .on_click(cx.listener(move |s, _, _, _| s.set_mic(muted, !deafened))),
                );
        }
        row = row.child(
            icon_btn("user-settings", "⚙", "User settings", None)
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

    /// The member list (the right column): everyone here, then the ones away.
    pub(super) fn render_members(&self) -> impl IntoElement + use<> {
        let p = pal();
        let here: Vec<_> = self.people.members.iter().filter(|m| !m.ghost).collect();
        let mut col = div()
            .id("members")
            .role(Role::List)
            .aria_label("People")
            .w(px(220.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .bg(rgb(p.panel))
            .p_2()
            .child(
                div()
                    .px_2()
                    .pb_1()
                    .text_size(px(12.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(rgb(p.muted))
                    .child(format!("ONLINE — {}", here.len())),
            );
        for m in &self.people.members {
            let (you, away) = (
                if m.is_me { " (you)" } else { "" },
                if m.ghost { " (gone)" } else { "" },
            );
            let label = format!("{}{you}{away}", m.name);
            let mut row = div()
                .id(("member", m.id.0 as usize))
                .role(Role::ListItem)
                .aria_label(label.clone())
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded(px(4.))
                .text_color(rgb(if m.ghost { p.muted } else { p.text }))
                .child(avatar(&m.name, 28.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(m.name.clone()),
                );
            if m.admin {
                row = row.child(div().text_color(rgb(0x00f0_b232)).child("👑"));
            }
            if m.voice != Voice::Out {
                row = row.child(div().text_color(rgb(p.muted)).child("🔊"));
            }
            col = col.child(row);
        }
        col
    }
}
