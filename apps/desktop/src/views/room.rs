//! The room view, as today's app lays it out: the rooms rail, the sidebar, the main column (the open channel, or the call
//! while we're in voice and haven't picked a text channel), and the member list.
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
    div, px, rgb,
};

use super::{Shell, pal};
use crate::widgets::motion::T_2;
use crate::widgets::{Enter, Motion as _, tokens as t};

impl Shell {
    pub(super) fn render_room(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal();
        let open = self.chat.channels.get(self.channel);
        let title = open.map_or(String::new(), |c| c.name.clone());
        let topic = open.map_or(String::new(), |c| c.topic.clone());
        // today's `.chat-head`: "# name" as text, the topic, the tools; one row at any zoom
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(gpui::rems(2. / 16.))
            .pr_2()
            .min_h(gpui::rems(46. / 16.))
            .bg(rgb(p.bg))
            .shadow(t::hair())
            .children(self.phone.narrow.then(|| self.menu_button(cx)))
            .child(
                div()
                    .min_w(px(0.))
                    .truncate()
                    .px_4()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(p.header()))
                    .child(format!("# {title}")),
            )
            .child(
                div()
                    .id("topic")
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .pr_2()
                    .text_size(gpui::rems(13. / 16.))
                    .text_color(rgb(p.muted))
                    .aria_label(SharedString::from(format!("Topic: {topic}")))
                    // today's `title`: the whole line, however much of it fits
                    .when(!topic.is_empty(), |d| {
                        d.tooltip(crate::widgets::tooltip::tip(topic.clone()))
                    })
                    .child(topic),
            )
            .child(self.render_header_tools(cx));
        let messages = self.render_messages(cx);
        let mut chat = div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            // today's computer chat view has no stage (LIVE on their row leads to it); the phone's chat tab does
            .children(self.phone.narrow.then(|| self.render_stage(window, cx)).flatten())
            .child(div().flex_1().min_h(px(0.)).flex().flex_col().child(messages));
        chat = chat.child(
            div()
                .px_4()
                .pb(gpui::rems(20. / 16.))
                .child(self.render_composer(window, cx)),
        );
        self.read_dm_if_seen(window);
        self.events_if_wanted(window, cx);
        let main = self.main_column(chat, window, cx);
        let pops = self.voice_pops(cx);
        // today's `.reconnecting`: a pill over the top of the window, dropping in ("Connecting to …" wears it while
        // switching rooms, so never both)
        let joined = self.room.phase == pf_core::Phase::Joined;
        let reconnecting =
            (!joined && self.switching.is_none()).then(|| top_pill("reconnecting", "Reconnecting…".into()));
        if self.phone.narrow {
            let keys = cx.listener(|s, e, _, cx| s.notify_key(e, cx));
            let escape = cx.listener(|s, e: &gpui::KeyDownEvent, _, cx| {
                // a menu or a dialog over the drawer takes its own Escape first
                if e.keystroke.key == "escape" && s.menu.is_none() && s.modal.is_none() && s.phone.escape() {
                    cx.stop_propagation();
                    cx.notify();
                }
            });
            let phone = self.render_phone(main, window, cx).children(reconnecting).child(pops);
            return phone.capture_key_down(escape).on_key_down(keys).bg(rgb(p.bg));
        }
        let sidebar = self.render_sidebar(window, cx);
        // the jam room keeps the width for the timeline (#1147)
        let members = (!self.call_shown() && (self.pane != super::Pane::Jam || self.jam_window.is_some()))
            .then(|| self.render_member_column(cx));
        let keys = cx.listener(|s, e, _, cx| s.notify_key(e, cx));
        div()
            .size_full()
            .relative()
            .flex()
            .on_key_down(keys)
            .bg(rgb(p.bg))
            .child(sidebar)
            .child(div().flex_1().min_w(px(0.)).h_full().child(main))
            .children(members)
            .children(reconnecting)
            .child(pops)
    }

    /// What the middle column shows: the chat, a DM, the call or the jam room. The message box draws the riff bar;
    /// every other view gets it at the bottom, so a recording is never unseen.
    fn main_column(&mut self, chat: gpui::Div, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut in_chat = !self.inbox.shown;
        let chat = if in_chat {
            chat.into_any_element()
        } else {
            self.render_inbox(window, cx).into_any_element()
        };
        // the call or the chat, as in Discord; the jam room takes the column when it is open
        // one view in one window: while the song is in its own, the room shows the chat
        let main = if self.pane == super::Pane::Jam && self.jam_window.is_none() {
            in_chat = false;
            div().size_full().child(self.jam.clone()).into_any_element()
        } else if let Some(call) = self.render_call(window, cx) {
            in_chat = false;
            call.into_any_element()
        } else {
            chat
        };
        match (!in_chat).then(|| self.riff_bar(cx)).flatten() {
            Some(bar) => div()
                .size_full()
                .flex()
                .flex_col()
                .child(div().flex_1().min_h(px(0.)).child(main))
                .child(bar)
                .into_any_element(),
            None => main,
        }
    }
}

/// Today's `.reconnecting`: a pill over the top of the window, dropping in ("Connecting to …" wears it too).
pub(super) fn top_pill(id: &'static str, text: SharedString) -> gpui::Div {
    let p = pal();
    div()
        .debug_selector(move || id.into())
        .absolute()
        .top(t::S_2)
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .id(id)
                .px(t::S_4)
                .py(t::u(6.))
                .rounded_full()
                .bg(rgb(p.raised))
                .text_color(rgb(p.text))
                .shadow(t::elev_2())
                .text_size(t::FS_MD)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .role(gpui::Role::Status)
                .aria_label(text.clone())
                .child(text)
                .enter(Enter::DROP, T_2),
        )
}
