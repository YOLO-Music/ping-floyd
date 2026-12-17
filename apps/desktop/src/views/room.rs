//! The room view, as today's app lays it out: the rooms rail, the sidebar, the main column (the open channel, or the call
//! while we're in voice and haven't picked a text channel), and the member list.
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, div, px, rgb,
};

use super::{Shell, pal};

impl Shell {
    pub(super) fn render_room(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal();
        let open = self.chat.channels.get(self.channel);
        let title = open.map_or(String::new(), |c| format!("# {}", c.name));
        let topic = open.map_or(String::new(), |c| c.topic.clone());
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .h(px(48.))
            .border_b_1()
            .border_color(rgb(p.deep))
            .child(div().font_weight(gpui::FontWeight::BOLD).child(title))
            .child(
                div()
                    .id("topic")
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(rgb(p.muted))
                    .aria_label(SharedString::from(format!("Topic: {topic}")))
                    .child(topic),
            )
            .child(
                div()
                    .id("pins-btn")
                    .role(Role::Button)
                    .aria_label("Pinned messages")
                    .focusable()
                    .tab_stop(true)
                    .px_2()
                    .child("📌")
                    .on_click(cx.listener(|s, _, w, cx| s.pins_dialog(w, cx))),
            );
        let messages = self.render_messages(cx);
        let mut chat = div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .children(self.render_stage(cx))
            .child(div().flex_1().min_h(px(0.)).px_2().child(messages));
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
        chat = chat.child(div().p_4().child(self.message.clone()));
        // the call or the chat, as in Discord; the jam room takes the column when it is open
        let main = if self.pane == super::Pane::Jam {
            div().size_full().child(self.jam.clone())
        } else {
            self.render_call(cx).unwrap_or(chat)
        };
        let sidebar = self.render_sidebar(cx);
        let members = self.render_members();
        let dialogs = self.render_share_dialogs(cx);
        div()
            .size_full()
            .relative()
            .flex()
            .bg(rgb(p.bg))
            .child(sidebar)
            .child(div().flex_1().min_w(px(0.)).h_full().child(main))
            .child(members)
            .children(dialogs)
    }
}
