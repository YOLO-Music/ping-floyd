//! The room view: channels, messages, the message box, and who is here.
use gpui::{
    Context, Focusable, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, div, px, rgb,
};
use pf_core::{Command, Phase};

use super::{ERROR, PANEL, Shell, button};
use crate::update::update_box;
use crate::widgets::{list, virtual_list};

impl Shell {
    #[allow(clippy::too_many_lines)] // one flat element tree; splitting it only moves the lines
    pub(super) fn render_room(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let reconnecting = matches!(self.room.phase, Phase::Reconnecting { .. });
        let channels: Vec<SharedString> = self.chat.iter().map(|c| format!("# {}", c.name).into()).collect();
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
        let open = self.chat.get(self.channel);
        let (topic, count) = open.map_or((String::new(), 0), |c| (c.topic.clone(), c.keys.len()));
        let labels = open.map_or_default(|c| c.labels.clone());
        let selected = self.selected();

        let t = this.clone();
        let channel_list = list(
            "channels",
            "Channels",
            &channels,
            Some(self.channel),
            move |i, _, cx| {
                t.update(cx, |s, cx| {
                    s.channel = i;
                    s.selected_key = None;
                    if let Some(n) = s.chat.get(i).map(|c| c.keys.len()).filter(|n| *n > 0) {
                        s.scroll.scroll_to_item(n - 1, gpui::ScrollStrategy::Bottom);
                    }
                    cx.notify();
                })
                .ok();
            },
        );
        let people_list = list("people", "People", &people, None, |_, _, _| {});
        let t = this.clone();
        let messages = virtual_list(
            "messages",
            "Messages",
            count,
            &self.scroll,
            selected,
            move |i| labels.get(i).cloned().unwrap_or_default(),
            move |i, _, cx| {
                t.update(cx, |s, cx| {
                    s.selected_key = s.chat.get(s.channel).and_then(|c| c.keys.get(i).cloned());
                    cx.notify();
                })
                .ok();
            },
        );

        let failed = open
            .zip(selected)
            .filter(|(c, i)| c.failed.get(*i).copied().unwrap_or(false))
            .map(|(c, i)| (c.name.clone(), c.keys[i].clone()));

        let t = this.clone();
        let leave = button("leave", "Leave this room").on_click(move |_, _, cx| {
            t.update(cx, |s, cx| {
                s.send_command(Command::Leave);
                cx.notify();
            })
            .ok();
        });

        let mut main = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .child(div().child(format!(
                "{}{}",
                open.map_or(String::new(), |c| format!("# {}", c.name)),
                if topic.is_empty() {
                    String::new()
                } else {
                    format!(" — {topic}")
                }
            )))
            .child(div().flex_1().min_h(px(0.)).child(messages));
        if let Some((channel, key)) = failed {
            let t = this.clone();
            main = main.child(button("retry", "Retry").on_click(move |_, _, cx| {
                t.update(cx, |s, _| {
                    s.send_command(Command::Retry {
                        channel: channel.clone(),
                        key: key.clone(),
                    });
                })
                .ok();
            }));
        }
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

        let mut side = div()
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
            .child(
                button("jam-room", if self.show_jam { "Back to chat" } else { "Jam room" }).on_click(cx.listener(
                    |s, _, window, cx| {
                        s.show_jam = !s.show_jam;
                        if s.show_jam {
                            window.focus(&s.jam.focus_handle(cx), cx);
                        } else {
                            s.focus = Some(super::Focus::Message);
                        }
                        cx.notify();
                    },
                )),
            )
            .child(leave);
        let t = this.clone();
        side = side.child(update_box(&self.update, move |_, cx| {
            t.update(cx, |s, _| s.press_update()).ok();
        }));
        if reconnecting {
            side = side.child(div().id("reconnecting").role(gpui::Role::Status).child("Reconnecting…"));
        }
        let main = if self.show_jam {
            div().flex_1().min_w(px(0.)).child(self.jam.clone())
        } else {
            main
        };
        div().size_full().flex().child(side).child(main)
    }
}
