//! The room view, as today's app lays it out: the rooms rail, the sidebar, the main column (the open channel, or the call
//! while we're in voice and haven't picked a text channel), and the member list.
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, div, px, rgb,
};

use super::{Shell, pal};

impl Shell {
    pub(super) fn render_room(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal();
        let open = self.chat.channels.get(self.channel);
        let title = open.map_or(String::new(), |c| c.name.clone());
        let topic = open.map_or(String::new(), |c| c.topic.clone());
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_4()
            .min_h(gpui::rems(48. / 16.))
            .border_b_1()
            .border_color(rgb(p.deep))
            .child(crate::widgets::icon("hash", 22., rgb(p.muted)))
            .child(div().font_weight(gpui::FontWeight::BOLD).child(title))
            .child(
                div()
                    .id("topic")
                    .flex_1()
                    .min_w(gpui::rems(6.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(rgb(p.muted))
                    .aria_label(SharedString::from(format!("Topic: {topic}")))
                    .child(topic),
            )
            .child(
                super::frame::icon_btn("pins-btn", "pin", "Pinned messages", None)
                    .on_click(cx.listener(|s, _, w, cx| s.pins_dialog(w, cx))),
            )
            .children(self.room.schedule.known.then(|| {
                super::frame::icon_btn("events-btn", "calendar-days", "Scheduled jams", None)
                    .on_click(cx.listener(|s, _, w, cx| s.events_dialog(w, cx)))
            }))
            .child(self.render_header_tools(cx));
        let messages = self.render_messages(cx);
        let mut chat = div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .children(self.render_stage(window, cx))
            .child(div().flex_1().min_h(px(0.)).flex().flex_col().child(messages));
        if let Some(n) = &self.notice {
            chat = chat.child(
                div()
                    .id("notice")
                    .role(Role::Status)
                    .px_4()
                    .text_color(rgb(p.error))
                    .child(n.clone()),
            );
        }
        chat = chat.child(
            div()
                .px_4()
                .pb(gpui::rems(20. / 16.))
                .child(self.render_composer(window, cx)),
        );
        let dm = self
            .people_ui
            .dm
            .as_ref()
            .and_then(|w| self.chat.dms.iter().find(|d| &d.with == w))
            .cloned();
        self.read_dm_if_seen(window);
        self.events_if_wanted(window, cx);
        let chat = match dm {
            Some(d) => self.render_dm(&d, cx).into_any_element(),
            None => chat.into_any_element(),
        };
        // the call or the chat, as in Discord; the jam room takes the column when it is open
        // one view in one window: while the song is in its own, the room shows the chat
        let main = if self.pane == super::Pane::Jam && self.jam_window.is_none() {
            div().size_full().child(self.jam.clone()).into_any_element()
        } else {
            self.render_call(window, cx).map_or(chat, IntoElement::into_any_element)
        };
        let narrow = window.viewport_size().width < window.rem_size() * 64.;
        let sidebar = self.render_sidebar(cx);
        let sidebar = if narrow { sidebar.w(gpui::rems(11.)) } else { sidebar };
        // the jam room keeps the width for the timeline (#1147)
        // under ~64 rems the chat would be squeezed: the people list waits for a wider window
        let members = (!narrow && (self.pane != super::Pane::Jam || self.jam_window.is_some()))
            .then(|| self.render_member_column(cx));
        let keys = cx.listener(|s, e, _, cx| s.notify_key(e, cx));
        let card = self.render_people_overlays(window, cx);
        let dialogs = self.render_share_dialogs(cx);
        div()
            .size_full()
            .relative()
            .flex()
            .on_key_down(keys)
            .bg(rgb(p.bg))
            .child(sidebar)
            .child(div().flex_1().min_w(px(0.)).h_full().child(main))
            .children(members)
            .children(dialogs)
            .children(card)
    }
}
