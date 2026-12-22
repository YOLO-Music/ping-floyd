//! The window's frame, as today's app draws it (renderer/style.css `.app`): the sidebar (room name, channels, the voice panel
//! and your row) and the member list. The rooms rail is `rail.rs`; the main column is the chat or the call (`room.rs`).
use gpui::{
    Context, Focusable as _, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled,
    div, prelude::FluentBuilder as _, px, rgb,
};
use pf_core::Command;

use super::{Shell, pal};
use crate::palette::{AMBER, RED};
use crate::settings_nav::Section;
pub(super) use crate::widgets::button::icon_btn;
use crate::widgets::icon;

/// A sidebar section's caps heading (today's `h2`: 12 px, bold, muted).
pub(super) fn heading(text: &'static str) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .pt_4()
        .pb_1()
        .text_size(gpui::rems(12. / 16.))
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(rgb(pal().muted))
        .child(text.to_uppercase())
}

/// A red count pill (unread mentions), as today's `.badge`.
pub(super) fn badge(n: u32) -> gpui::Div {
    div()
        .flex_none()
        .min_w(gpui::rems(1.))
        .h(gpui::rems(1.))
        .px(gpui::rems(4. / 16.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(RED))
        .text_color(rgb(0x00ff_ffff))
        .text_size(gpui::rems(11. / 16.))
        .font_weight(gpui::FontWeight::BOLD)
        .child(n.to_string())
}

impl Shell {
    /// Whether we are an admin of the room we're in.
    pub(super) fn me_in_voice(&self) -> Option<String> {
        self.room.call.voice.clone()
    }

    fn set_mic(&mut self, muted: bool, deafened: bool) {
        self.send_command(Command::SetMic { muted, deafened });
    }

    /// Mute or Unmute (here and in the tray); Deafen stays as it is.
    pub(super) fn toggle_mute(&mut self) {
        self.send_command(self.room.call.toggle_mute());
    }

    /// Deafen or Undeafen (here and in the tray).
    pub(super) fn toggle_deafen(&mut self) {
        let (muted, deafened) = (self.room.call.muted, self.room.call.deafened);
        self.set_mic(muted, !deafened);
    }

    /// The sidebar: room name and its buttons, channels, voice channels, then the voice panel and your row.
    #[allow(clippy::too_many_lines)]
    pub(super) fn render_sidebar(&mut self, window: &gpui::Window, cx: &mut Context<Self>) -> gpui::Div {
        let p = pal();
        let this = cx.weak_entity();
        let room = self.current.clone().unwrap_or_default();
        let t = |cx: &Context<Self>| cx.weak_entity();
        let title = self.saved.title(&room);
        let pic = self.saved.pic(&room).and_then(super::people::pic_image);
        let header = div()
            .flex()
            .items_center()
            .gap_1()
            .pl_4()
            .pr_2()
            .h(gpui::rems(48. / 16.))
            .border_b_1()
            .border_color(rgb(p.deep))
            .children(pic.map(|i| {
                gpui::img(i)
                    .flex_none()
                    .size(gpui::rems(28. / 16.))
                    .rounded(gpui::rems(0.5))
            }))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(title),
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

        let channel_list = self.render_channels(cx);
        let voice_list = self.render_voice_list(cx);
        let jam_on = self.pane == super::Pane::Jam && self.jam_window.is_none(); // popped out: the row brings that window up
        // today's Jams list's song look, on the one row (a muted song chat never: paint_unread tells the jam room)
        let (songs_new, song_mentions) = self.jam.read(cx).songs_look();
        // each song listed under the row shows its own count: the row counts only while none is listed
        let songs = self.render_songs(window, cx);
        let song_mentions = if songs.is_none() { song_mentions } else { 0 };
        let jam_name = match (jam_on, song_mentions, songs_new) {
            (true, ..) => "Back to chat".to_owned(),
            (false, 0, false) => "Jam room".to_owned(),
            (false, 0, true) => "Jam room, unread".to_owned(),
            (false, m, _) => format!("Jam room, {m} mentioning you"),
        };
        let jam_row = crate::widgets::a11y::focus_ring(div().id("jam-room"))
            .role(Role::Button)
            .aria_label(jam_name)
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(gpui::rems(6. / 16.))
            .px_2()
            .py(gpui::rems(5. / 16.))
            .rounded(gpui::rems(4. / 16.))
            .when(jam_on, |d| d.bg(rgb(p.row)))
            .hover(move |s| s.bg(rgb(p.row)))
            .text_color(rgb(if jam_on || songs_new { p.text } else { p.muted }))
            .when(songs_new && !jam_on, |d| {
                // today's song rows: bold and bright with the pill at the sidebar's edge
                d.relative().font_weight(gpui::FontWeight::BOLD).child(
                    div()
                        .absolute()
                        .left(gpui::rems(-8. / 16.))
                        .top(gpui::rems(12. / 16.))
                        .w(gpui::rems(4. / 16.))
                        .h(gpui::rems(8. / 16.))
                        .rounded_r(gpui::rems(4. / 16.))
                        .bg(rgb(p.text)),
                )
            })
            .child(icon(if jam_on { "arrow-left" } else { "guitar" }, 18., rgb(p.muted)))
            .child(div().flex_1().child(if jam_on { "Back to chat" } else { "Jam room" }))
            .when(song_mentions > 0 && !jam_on, |d| d.child(badge(song_mentions)))
            .on_click(cx.listener(|s, _, window, cx| {
                // the song is in its own window: bring that forward instead
                if s.front_jam_window(cx) {
                    return;
                }
                s.pane = if s.pane == super::Pane::Jam {
                    super::Pane::Chat
                } else {
                    super::Pane::Jam
                };
                if s.pane == super::Pane::Jam {
                    window.focus(&s.jam.focus_handle(cx), cx);
                    // a song that opened quietly now shows where Settings says
                    s.jam.update(cx, |j, cx| {
                        if let Some(id) = j.open_id() {
                            j.show(Some(&id), cx);
                        }
                    });
                } else {
                    s.focus = Some(super::Focus::Message);
                }
                cx.notify();
            }));
        let scroll = div()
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
            .child(jam_row)
            .children(songs);
        let t2 = this.clone();
        let update_wanted = matches!(
            self.update,
            crate::update::UpdateState::Ready { .. } | crate::update::UpdateState::Downloading { .. }
        );
        let update = crate::update::update_box(&self.update, move |_, cx| {
            t2.update(cx, Self::press_update).ok();
        });

        let update = update.items_center();
        let mut me_panel = div().flex().flex_col().bg(rgb(p.deep));
        // the dock has every call control: while it shows, this keeps the status only
        let dock = self.call_shown();
        // the connection's state stays put above your row, never scrolled away under the channel list
        if self.room.phase != pf_core::Phase::Joined {
            me_panel = me_panel.child(crate::widgets::notice::line("reconnecting", "Reconnecting…".into()).p_2());
        }
        if let Some(channel) = self.me_in_voice() {
            let channel = self.voice_name(channel);
            let mixer_btn = icon_btn("mixer", "sliders-vertical", "Mixer", None)
                .debug_selector(|| "mixer-button".into())
                .on_click(cx.listener(|s, _, _, cx| s.toggle_mixer(cx)));
            let leave_btn = icon_btn("leave-voice", "phone-off", "Leave voice", Some(true))
                .on_click(cx.listener(|s, _, _, _| s.send_command(Command::SetVoice(None))));
            let controls = (!dock).then(|| {
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().child(self.render_share_buttons(cx)))
                    .child(mixer_btn)
                    .child(leave_btn)
            });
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
                            .child(icon("signal", 18., rgb(p.positive)))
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
                                            .text_color(rgb(p.positive))
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .truncate()
                                            .child("Voice connected"),
                                    )
                                    .child(
                                        div()
                                            .text_size(gpui::rems(12. / 16.))
                                            .text_color(rgb(p.muted))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .child(channel),
                                    ),
                            ),
                    )
                    .children(controls),
            );
        }
        let (muted, deafened) = (self.room.call.muted, self.room.call.deafened);
        let muted = muted || deafened; // Mute shows lit while deafened, as today
        let mut row = div()
            .flex()
            .items_center()
            .gap_2()
            .p_1()
            .child(div().flex_1().min_w(px(0.)).child(self.render_me_row(cx)));
        if self.room.call.voice.is_some() && !dock {
            row = row
                .child(
                    icon_btn(
                        "mute",
                        if muted { "mic-off" } else { "mic" },
                        if muted { "Unmute" } else { "Mute" },
                        Some(muted),
                    )
                    .on_click(cx.listener(|s, _, _, _| s.toggle_mute())),
                )
                .child(
                    icon_btn(
                        "deafen",
                        if deafened { "headphone-off" } else { "headphones" },
                        if deafened { "Undeafen" } else { "Deafen" },
                        Some(deafened),
                    )
                    .on_click(cx.listener(|s, _, _, _| s.toggle_deafen()))
                    .on_mouse_down(gpui::MouseButton::Right, {
                        let s = cx.weak_entity();
                        move |e, w, cx| {
                            w.prevent_default(); // else the button takes the focus back from the menu
                            s.update(cx, |s, cx| s.output_menu(e.position, w, cx)).ok();
                        }
                    }),
                )
                .child(crate::views::call_view::output_arrow().on_click(cx.listener(
                    |s, e: &gpui::ClickEvent, w, cx| {
                        s.output_menu(e.position(), w, cx);
                    },
                )));
        } else if self.room.call.voice.is_none() {
            // out of voice the mixer is opened from here (in voice, from the voice panel above or the dock)
            row = row.child(
                icon_btn("mixer", "sliders-vertical", "Mixer", None)
                    .debug_selector(|| "mixer-button".into())
                    .on_click(cx.listener(|s, _, _, cx| s.toggle_mixer(cx))),
            );
        }
        row = row.child(
            icon_btn("user-settings", "settings", "User settings", None)
                .on_click(cx.listener(|s, _, _, cx| s.open_settings(Section::Appearance, cx))),
        );
        me_panel = me_panel.child(row);
        div()
            .w(gpui::rems(260. / 16.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(p.panel))
            .child(header)
            .child(crate::widgets::scroll("sidebar-bar", scroll))
            .children(update_wanted.then(|| div().px_2().child(update)))
            .child(me_panel)
    }

    /// The member list (the right column): theirs groups Online, Guests and Offline (people.rs).
    pub(super) fn render_member_column(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .w(gpui::rems(220. / 16.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(pal().panel))
            .p_2()
            .child(self.render_members(cx))
    }
}
