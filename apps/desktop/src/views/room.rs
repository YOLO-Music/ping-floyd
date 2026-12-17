//! The room view: channels, the open channel (its header, messages and the message box), and who is here.
use gpui::{
    Context, Focusable, InteractiveElement, IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement,
    Styled, Window, div, px, rgb,
};
use pf_core::{Command, Phase};

use super::{ERROR, PANEL, Shell, button};
use crate::update::update_box;
use crate::widgets::list;

impl Shell {
    #[allow(clippy::too_many_lines)] // one flat element tree; splitting it only moves the lines
    pub(super) fn render_room(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let reconnecting = matches!(self.room.phase, Phase::Reconnecting { .. });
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
        let people: Vec<SharedString> = self
            .people
            .members
            .iter()
            .map(|p| {
                let you = if p.is_me { " (you)" } else { "" };
                let away = if p.ghost { " (gone)" } else { "" };
                format!("{}{you}{away}", p.name).into()
            })
            .collect();
        let open = self.chat.channels.get(self.channel);
        let title = open.map_or(String::new(), |c| format!("# {}", c.name));
        let topic = open.map_or(String::new(), |c| c.topic.clone());

        let t = this.clone();
        let channel_list = list(
            "channels",
            "Channels",
            &channels,
            Some(self.channel),
            move |i, _, cx| {
                t.update(cx, |s, cx| {
                    s.voice_ui.show_chat = true;
                    s.open_channel(i, cx);
                })
                .ok();
            },
        );
        let people_list = list("people", "People", &people, None, |_, _, _| {});

        let voice = self.render_voice_bar(cx);
        let grid = self.render_call_grid();
        let t = this.clone();
        let leave = button("leave", "Leave this room").on_click(move |_, _, cx| {
            t.update(cx, |s, cx| {
                s.send_command(Command::Leave);
                cx.notify();
            })
            .ok();
        });

        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().font_weight(gpui::FontWeight::BOLD).child(title))
            .child(
                div()
                    .id("topic")
                    .flex_1()
                    .text_color(rgb(0x00a6_adc8))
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
        let mut main = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .child(header)
            .children(grid)
            .children(self.render_stage(cx))
            .child(div().flex_1().min_h(px(0.)).flex().flex_col().child(messages));
        if let Some(n) = &self.notice {
            main = main.child(
                div()
                    .id("notice")
                    .role(gpui::Role::Status)
                    .text_color(rgb(ERROR))
                    .child(n.clone()),
            );
        }
        main = main.child(self.message.clone());
        let main = self.render_call(cx).map_or(main, |c| c.flex_1().min_w(px(0.)));

        let mut side = div()
            .id("sidebar")
            .overflow_y_scroll() // in voice it outgrows a 600 px window: Jam room and Leave were off screen
            .w(px(200.))
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .bg(rgb(PANEL))
            .child("Channels")
            .child(channel_list)
            .child("People")
            .child(people_list)
            .child(voice)
            .child(button("mixer", "Mixer").on_click(cx.listener(|s, _, _, cx| s.toggle_mixer(cx))))
            .child(self.render_share_buttons(cx))
            .child(self.render_voice_list(cx))
            .child(
                button(
                    "jam-room",
                    if self.pane == super::Pane::Jam {
                        "Back to chat"
                    } else {
                        "Jam room"
                    },
                )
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
                })),
            )
            .child(leave);
        let t = this.clone();
        side = side.child(update_box(&self.update, move |_, cx| {
            t.update(cx, |s, _| s.press_update()).ok();
        }));
        if reconnecting {
            side = side.child(div().id("reconnecting").role(gpui::Role::Status).child("Reconnecting…"));
        }
        let main = if self.pane == super::Pane::Jam {
            div().flex_1().min_w(px(0.)).child(self.jam.clone())
        } else {
            main
        };
        let dialogs = self.render_share_dialogs(cx);
        div()
            .size_full()
            .relative()
            .flex()
            .child(side)
            .child(main)
            .children(dialogs)
    }
}
