//! The app's own links in a message: a message, a spot in a song, a channel.
use gpui::{Context, Window};
use pf_proto::MsgId;

use super::super::{Pane, Shell};

impl Shell {
    /// A `pf:<channel>/<id>` link: its channel opens and the message is selected (or a notice says it isn't loaded).
    pub(in crate::views) fn open_message_link(&mut self, c: &str, id: &MsgId, cx: &mut Context<Self>) {
        if self.open_channel_link(c, cx) {
            self.jump_to(id, cx);
        }
    }

    /// A `jam:<song>@<bar>` link (Share this spot): the jam room opens that song at the bar.
    pub(in crate::views) fn open_song_link(&mut self, id: &str, bar: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.phone.went();
        let id = id.to_owned();
        self.jam.update(cx, |j, cx| j.open_at(&id, bar, cx));
        if !self.front_jam_window(cx) {
            self.pane = Pane::Jam;
            window.focus(&gpui::Focusable::focus_handle(&self.jam, cx), cx);
        }
        cx.notify();
    }

    /// A `pf:<name>` link opens that channel; false (with a notice) when the room has none.
    pub(in crate::views) fn open_channel_link(&mut self, c: &str, cx: &mut Context<Self>) -> bool {
        let Some(i) = self.chat.channels.iter().position(|x| x.name == c) else {
            self.notice = Some(format!("There's no #{c} in this room."));
            cx.notify();
            return false;
        };
        // the same channel under a conversation or the jam room still has to be shown
        if i != self.channel || !self.channel_shown() {
            self.show_channel(i, cx);
        }
        true
    }
}
