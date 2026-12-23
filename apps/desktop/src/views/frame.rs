//! The window's frame, as today's app draws it (renderer/style.css `.app`): the sidebar (room name, channels, the voice panel
//! and your row) and the member list. The rooms rail is `rail.rs`; the main column is the chat or the call (`room.rs`).
use gpui::{
    Context, Focusable as _, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled,
    div, prelude::FluentBuilder as _, px, rgb, rgba,
};
use pf_core::Command;

use super::{Shell, pal};
use crate::palette::{AMBER, RED, brightness};
use crate::settings_nav::Section;
use crate::widgets::a11y::focus_ring;
use crate::widgets::button::face_btn;
pub(super) use crate::widgets::button::icon_btn;
use crate::widgets::motion::{Eased, T_2};
use crate::widgets::{Enter, Motion, icon, tokens as t};

thread_local!(static TOUCH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

/// While it lives, rows and headings built here are a phone's 44 px touch targets (today's 700 px block).
pub(super) struct TouchScope(bool);

impl Drop for TouchScope {
    fn drop(&mut self) {
        TOUCH.set(self.0);
    }
}

pub(super) fn touch_scope(on: bool) -> TouchScope {
    TouchScope(TOUCH.replace(on))
}

pub(super) fn touch() -> bool {
    TOUCH.get()
}

/// A sidebar section's caps heading (today's `h2`: 12 px bold muted, margin 16 8 4; the sidebar pads the 8, and the
/// rows' own 1 px margins come after it).
pub(super) fn heading(text: &'static str) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .pt(t::S_4)
        .pb(t::u(5.))
        .text_size(t::FS_SM)
        .line_height(gpui::relative(t::LH_TIGHT))
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(rgb(pal().muted))
        .when(touch(), |d| d.min_h(t::u(44.)))
        .child(crate::widgets::lettering::spaced(text.to_uppercase(), t::LS_CAPS))
}

/// Today's `.head-add`: a section heading's +, at its right edge.
fn head_add(
    id: &'static str,
    label: &'static str,
    on: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Div {
    let muted = rgb(pal().muted);
    div().flex().flex_1().justify_end().child(
        face_btn(id, label, false)
            .tooltip(crate::widgets::tooltip::tip(label))
            .size(t::u(22.))
            .my(t::u(-4.))
            .mr(t::u(-4.))
            .rounded(t::R_XS)
            .on_click(on)
            .child(icon("plus", 16., muted)),
    )
}

/// A sidebar row (today's `.channel`): padding 6 8, radius 6, the raised wash easing in under the pointer.
pub(super) fn channel_row(id: impl Into<gpui::ElementId>, on: bool) -> Eased {
    let p = pal();
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(t::u(6.))
        .px(t::S_2)
        .py(t::u(6.))
        .rounded(t::R_SM)
        .cursor_pointer()
        .group("channel-row") // its icon and badge brighten with it (`row_icon`)
        .when(touch(), |d| d.min_h(t::u(44.)))
        .when(on, |d| d.bg(rgb(p.row)))
        // today's `button:hover { filter: brightness(1.1) }` on top of `.channel:hover`
        .hover_ease(move |s| {
            let bg = brightness(if on { p.row } else { p.raised }, 1.1);
            s.bg(rgb(bg)).text_color(rgb(brightness(p.text, 1.1)))
        })
}

/// An icon in a [`channel_row`]: today's filter on the hovered row brightens it too.
pub(super) fn row_icon(name: &'static str, px: f32, color: u32) -> gpui::Svg {
    icon(name, px, rgb(color)).group_hover("channel-row", move |s| s.text_color(rgb(brightness(color, 1.1))))
}

/// A pill `h` tall on a panel's left edge, its right corners `r` round (today's 4 px wide ones: GPUI caps a corner at
/// half the width, so it is the right half of one 8 px wide).
pub(super) fn edge_pill(h: f32, r: f32) -> gpui::Div {
    let body = div().absolute().right_0().top_0().w(t::u(8.)).h(t::u(h));
    let body = body.rounded(t::u(r)).bg(rgb(pal().hi_line));
    div().absolute().w(t::u(4.)).h(t::u(h)).overflow_hidden().child(body)
}

/// A red count pill (unread mentions), as today's `.badge`.
pub(super) fn badge(n: u32) -> gpui::Div {
    div()
        .flex_none()
        .min_w(t::u(18.))
        .h(t::u(16.))
        .px(t::u(5.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(RED))
        .text_color(rgb(pal().on_accent))
        .group_hover("channel-row", |s| {
            s.bg(rgb(brightness(RED, 1.1)))
                .text_color(rgb(brightness(pal().on_accent, 1.1)))
        })
        .text_size(t::FS_XS)
        .font_weight(gpui::FontWeight::BOLD)
        .child(n.to_string())
}

/// A call control beside the status or your name (today's `.call-btn`): the text's colour, a red tint while pressed.
fn call_btn(id: &'static str, glyph: &'static str, label: &'static str, pressed: bool) -> Eased {
    let p = pal();
    let color = if pressed { p.error } else { p.text };
    let b = face_btn(id, label, false)
        .press_scale(0.94)
        .child(icon(glyph, 20., rgb(color)));
    if pressed { b.bg(rgba((RED << 8) | 0x26)) } else { b }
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
        // Aubergine's sidebar is dark in a light theme
        let _side = crate::palette::side_scope();
        let phone = self.phone.narrow;
        let _touch = touch_scope(phone);
        let p = pal();
        let room = self.shown_room().unwrap_or_default().to_owned();
        let title = self.saved.title(&room);
        let pic = self.saved.pic(&room).and_then(super::people::pic_image);
        // one row, as today's `.server-name`: the name gets the ellipsis, never the buttons a second line
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .pl(t::S_4)
            .pr_2()
            .py_2()
            .min_h(t::u(if phone { 52. } else { 48. }))
            .bg(rgb(p.panel)) // a box-shadow with no fill of its own shows through it
            .shadow(t::hair())
            .children(pic.map(|i| gpui::img(i).flex_none().size(gpui::rems(28. / 16.)).rounded(t::R_MD)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(rgb(p.header()))
                    .child(title),
            )
            .children(self.am_admin().then(|| {
                icon_btn("room-settings", "settings", "Room settings", None)
                    .on_click(cx.listener(|s, _, _, cx| s.open_settings_menu(Section::Channels, cx)))
            }))
            .children((self.room.schedule.known && !phone).then(|| {
                icon_btn("events-btn", "calendar", "Scheduled jams", None)
                    .on_click(cx.listener(|s, _, w, cx| s.events_dialog(w, cx)))
            }))
            .child({
                let r = room.clone();
                icon_btn("invite", "user-plus", "Copy invite link", None)
                    .on_click(cx.listener(move |s, _, _, cx| s.copy_invite(&r, cx)))
            })
            .child(
                icon_btn("leave-room", "log-out", "Leave this room", None)
                    .on_click(cx.listener(|s, _, _, cx| s.leave_room(cx))),
            );

        let channel_list = self.render_channels(cx);
        let voice_list = self.render_voice_list(cx);
        let jams = self.render_jams(window, cx);
        let add = self.am_admin().then(|| {
            let typed = cx.listener(|s, _, w, cx| s.type_command("/newchannel ", w, cx));
            head_add("add-channel", "New channel", typed)
        });
        let scroll = div()
            .id("sidebar-scroll")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .px_2()
            .child(heading("Text channels").children(add))
            .child(div().pb(t::u(1.)).child(channel_list))
            .child(voice_list)
            .child(jams);
        let me_panel = self.render_me_panel(cx);
        div()
            .w(gpui::rems(260. / 16.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(p.panel))
            .text_color(rgb(p.text))
            .child(header)
            .children(self.host_box())
            .child(crate::widgets::scroll("sidebar-bar", scroll))
            .children((!phone).then_some(me_panel))
    }

    /// The sidebar's Jams section (the phone's Jams tab): the jam room's row and the songs.
    pub(super) fn render_jams(&mut self, window: &gpui::Window, cx: &mut Context<Self>) -> gpui::Div {
        let _touch = touch_scope(self.phone.narrow);
        let p = pal();
        let jam_on = self.pane == super::Pane::Jam && self.jam_window.is_none(); // popped out: the row brings that window up
        // today's Jams list's song look, on the one row (a muted song chat never: paint_unread tells the jam room)
        let (songs_new, song_mentions) = self.jam.read(cx).songs_look();
        // each song listed under the row shows its own count: the row counts only while none is listed
        let songs = self.render_songs(window, cx);
        let no_songs = songs.is_none();
        let song_mentions = if no_songs { song_mentions } else { 0 };
        let jam_name = match (jam_on, song_mentions, songs_new) {
            (true, ..) => "Back to chat".to_owned(),
            (false, 0, false) => "Jam room".to_owned(),
            (false, 0, true) => "Jam room, unread".to_owned(),
            (false, m, _) => format!("Jam room, {m} mentioning you"),
        };
        let jam_picked = jam_on && self.open_song_shown(cx).is_none();
        let jam_row = focus_ring(channel_row("jam-room", jam_picked))
            .role(Role::Button)
            .aria_label(jam_name)
            .focusable()
            .tab_stop(true)
            .text_color(rgb(if jam_on || songs_new { p.text } else { p.channel_name() }))
            .when(songs_new && !jam_on, |d| {
                // today's song rows: bold and bright with the pill at the sidebar's edge
                d.relative()
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(edge_pill(8., 4.).left(gpui::rems(-8. / 16.)).top(gpui::rems(12. / 16.)))
            })
            .child(row_icon(if jam_on { "arrow-left" } else { "guitar" }, 18., p.muted))
            .child(div().flex_1().child(if jam_on { "Back to chat" } else { "Jam room" }))
            .when(song_mentions > 0 && !jam_on, |d| d.child(badge(song_mentions)))
            .on_click(cx.listener(|s, _, window, cx| {
                // the song is in its own window: bring that forward instead
                if s.front_jam_window(cx) {
                    return;
                }
                s.phone.went();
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
        div()
            .flex()
            .flex_col()
            .child(if self.phone.narrow && !self.phone.drawer_open() {
                // today's Jams tab heading: "Songs" and the Experimental chip
                heading("Songs").child(
                    div()
                        .flex()
                        .items_center()
                        .gap(t::u(4.))
                        .px(t::S_2)
                        .rounded_full()
                        .bg(rgba((AMBER << 8) | 0x29))
                        .text_color(rgb(AMBER))
                        .child(icon("flask-conical", 12., rgb(AMBER)))
                        .child("Experimental"),
                )
            } else {
                let new = cx.listener(|s, _, _, cx| s.new_song(cx));
                heading("Jams")
                    .child(icon("flask-conical", 14., rgb(p.amber())))
                    .child(head_add("add-jam", "New song", new))
            })
            .child(jam_row)
            .children(no_songs.then(|| Self::no_songs(cx)))
            .children(songs)
    }

    /// Today's `.jam-empty`: the heading's + is easy to miss.
    fn no_songs(cx: &mut Context<Self>) -> gpui::Div {
        let p = pal();
        let new = focus_ring(div().id("jam-empty-new"))
            .role(Role::Button)
            .aria_label("Start a new song")
            .tooltip(crate::widgets::tooltip::tip("Start a new song"))
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(t::S_1)
            .px(t::S_2)
            .py(t::S_1)
            .rounded(t::R_SM)
            .text_size(t::FS_SM)
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .hover_ease(|s| s.bg(rgba(pal().line_2)).text_color(rgb(pal().text)))
            .on_click(cx.listener(|s, _, _, cx| s.new_song(cx)))
            .child(icon("plus", 14., rgb(p.muted)))
            .child("New song");
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(t::S_2)
            .min_h(t::u(32.))
            // today's 16 and 8 from the sidebar's edge, which already pads 8: the song rows' name and count columns
            .pl(t::S_2)
            .text_size(t::FS_MD)
            .text_color(rgb(p.muted))
            .child("No songs yet.")
            .child(new)
    }

    /// Today's + on Jams: a new song, at 120 BPM.
    fn new_song(&mut self, cx: &mut Context<Self>) {
        self.send_command(Command::Jam(pf_core::jam::state::JamCmd::New {
            name: Some("New song".into()),
            bpm: Some(120.),
            beats: None,
        }));
        cx.notify();
    }

    /// Today's `typeCommand`: the chat, with the command typed in the message box.
    fn type_command(&mut self, text: &str, window: &mut gpui::Window, cx: &mut Context<Self>) {
        self.show_channel(self.channel, cx);
        self.message.update(cx, |e, cx| e.set_text(text, cx));
        self.focus = Some(super::Focus::Message);
        window.refresh();
    }

    /// Today's `.update` in the panel: what an update is doing, its button the width of it (not on phones).
    fn sidebar_update(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        use crate::update::UpdateState::{Downloading, Ready};
        if self.phone.narrow || !matches!(self.update, Ready { .. } | Downloading { .. }) {
            return None;
        }
        let this = cx.weak_entity();
        let update = crate::update::update_box(&self.update, move |_, cx| {
            this.update(cx, Self::press_update).ok();
        });
        Some(update.mb_2().text_size(t::FS_SM).text_color(rgb(pal().muted)))
    }

    /// Under the sidebar (above the phone's tabs): the voice panel while in voice, and your row.
    pub(super) fn render_me_panel(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let p = pal();
        let mut me_panel = div().flex().flex_col().p_2().bg(rgb(p.panel_2));
        if self.phone.narrow {
            me_panel = me_panel.px(t::S_4).py(t::S_3).bg(rgb(p.panel));
        }
        // the dock has every call control: while it shows, this keeps the status only
        let dock = self.call_shown();
        // today's phone People tab: your row alone (the call's controls are the bar at the bottom)
        let alone = self.phone.narrow && !self.phone.drawer_open();
        if let Some(channel) = self.me_in_voice().filter(|_| !alone) {
            let mut head = div().flex().items_center().gap_1().child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(self.render_voice_where(&channel, cx)),
            );
            if !dock {
                head = head
                    .child(
                        call_btn("mixer", "sliders-vertical", "Mixer", false)
                            .debug_selector(|| "mixer-button".into())
                            .on_click(cx.listener(|s, _, _, cx| s.toggle_mixer(cx))),
                    )
                    .child(
                        face_btn("leave-voice", "Leave voice", false)
                            .press_scale(0.94)
                            .hover_ease(move |s| s.bg(rgba((RED << 8) | 0x26)))
                            .child(icon("phone-off", 20., rgb(p.error)))
                            .on_click(cx.listener(|s, _, _, _| s.send_command(Command::SetVoice(None)))),
                    );
            }
            me_panel = me_panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .pb_2()
                    .mb(t::u(6.))
                    .border_b_1()
                    .border_color(rgb(p.deep))
                    .child(head)
                    .children((!dock).then(|| self.render_share_buttons(cx))),
            );
        }
        let (muted, deafened) = (self.room.call.muted, self.room.call.deafened);
        let muted = muted || deafened; // Mute shows lit while deafened, as today
        me_panel = me_panel.children(self.sidebar_update(cx));
        let mut row = div()
            .flex()
            .items_center()
            .gap(t::u(2.))
            .child(div().flex_1().min_w(px(0.)).child(self.render_me_row(cx)));
        // today's: a quiet pill over your row after an update, never a popup
        let pill = self.whats_new_pill(cx);
        if self.room.call.voice.is_some() && !dock && !alone {
            row = row
                .child(
                    call_btn(
                        "mute",
                        if muted { "mic-off" } else { "mic" },
                        if muted { "Unmute" } else { "Mute" },
                        muted,
                    )
                    .aria_toggled(muted.into())
                    .on_click(cx.listener(|s, _, _, _| s.toggle_mute())),
                )
                .child(
                    call_btn(
                        "deafen",
                        if deafened { "headphone-off" } else { "headphones" },
                        if deafened { "Undeafen" } else { "Deafen" },
                        deafened,
                    )
                    .aria_toggled(deafened.into())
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
        } else if self.room.call.voice.is_none() && !alone {
            // out of voice the mixer is opened from here (in voice, from the voice panel above or the dock)
            row = row.child(
                icon_btn("mixer", "sliders-vertical", "Mixer", None)
                    .debug_selector(|| "mixer-button".into())
                    .on_click(cx.listener(|s, _, _, cx| s.toggle_mixer(cx))),
            );
        }
        row = row.child(
            icon_btn("user-settings", "settings", "User settings", None)
                .on_click(cx.listener(|s, _, _, cx| s.open_settings_menu(Section::Profile, cx))),
        );
        me_panel = me_panel.children(pill).child(row);
        me_panel
    }

    /// The member list (the right column): theirs groups Online, Guests and Offline (people.rs).
    pub(super) fn render_member_column(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("members-column")
            .w(gpui::rems(220. / 16.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(pal().panel))
            .p_2()
            .child(self.render_members(cx))
            .enter(Enter::FADE, T_2)
    }
}
