//! Direct messages (#998, dms.ts): a sidebar row per conversation (picture, name, unread, ×), the conversation with its
//! live-only note at the top, and its box, off once they've left. The core keeps them (`ChatVm.dms`, `Command::SendDm`).
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div, img, prelude::*, px, rgb,
};
use pf_core::people::{presence_of, shown_line};
use pf_core::{Command, Delivery, DmVm, MessageVm};
use pf_proto::MemberId;

use super::Shell;
use super::people::{avatar, pic_image, styled_name};
use crate::palette::pal;
use crate::widgets::a11y::focus_ring;

impl Shell {
    /// Opens (or starts) a conversation and shows it, over the call too.
    pub(super) fn open_dm(&mut self, with: &MemberId, cx: &mut Context<Self>) {
        self.close_card(cx);
        self.people_ui.dm = Some(with.clone());
        self.voice_ui.show_chat = true;
        self.pane = super::Pane::Chat;
        self.people_ui.dm_scroll.scroll_to_bottom();
        // starts it when nobody wrote yet; reading follows from what's on screen (`read_dm_if_seen`)
        self.send_command(Command::ReadDm { with: with.clone() });
        cx.notify();
    }

    /// The new chat: a closed conversation is shut; a new message in the open one scrolls it to the bottom.
    pub(super) fn dms_changed(&mut self) {
        let Some(with) = self.people_ui.dm.clone() else { return };
        match self.chat.dms.iter().find(|d| d.with == with) {
            Some(d) if d.messages.len() != self.people_ui.dm_len => {
                self.people_ui.dm_len = d.messages.len();
                self.people_ui.dm_scroll.scroll_to_bottom();
            }
            Some(_) => {}
            None => self.people_ui.dm = None,
        }
    }

    /// The open conversation is read only while you can see it: its pane showing (not the jam room, not the call) in
    /// the active window (dms.ts `dmVisible`).
    pub(super) fn read_dm_if_seen(&self, window: &gpui::Window) {
        let Some(with) = &self.people_ui.dm else { return };
        let seen = self.pane == super::Pane::Chat
            && (self.voice_ui.show_chat || !super::in_voice(&self.people))
            && window.is_window_active();
        if seen && self.chat.dms.iter().any(|d| &d.with == with && d.unread > 0) {
            self.send_command(Command::ReadDm { with: with.clone() });
        }
    }

    pub(super) fn submit_dm(&mut self, cx: &mut Context<Self>) {
        let Some(to) = self.people_ui.dm.clone() else { return };
        let text = self.people_ui.dm_box.read(cx).text().trim().to_string();
        if text.is_empty() || self.chat.dms.iter().any(|d| d.with == to && d.gone) {
            return;
        }
        self.send_command(Command::SendDm {
            to,
            text,
            image: None,
            w: None,
            h: None,
        });
        self.people_ui.dm_box.update(cx, |t, cx| t.set_text("", cx));
        cx.notify();
    }

    /// The sidebar's Direct messages: a row each, with their picture and an ×.
    #[allow(clippy::too_many_lines)]
    pub(super) fn render_dm_rows(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dms = &self.chat.dms;
        if dms.is_empty() {
            return None;
        }
        let rows = dms.iter().map(|d| {
            let person = self.person(&d.with);
            let shown = person.map(|p| presence_of(p.presence.as_ref()));
            let (t1, t2, w1, w2) = (cx.weak_entity(), cx.weak_entity(), d.with.clone(), d.with.clone());
            let open = self.chat_shown() && self.people_ui.dm.as_ref() == Some(&d.with);
            let label = if d.unread > 0 {
                format!("{}, {} unread", d.name, d.unread)
            } else {
                d.name.clone()
            };
            let w3 = d.with.clone();
            div()
                .id(SharedString::from(format!("dm-{}", d.with.0)))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .hover(|s| s.bg(rgb(pal().row)))
                .when(open, |r| r.bg(rgb(pal().row)))
                .when(d.unread > 0, |r| r.font_weight(gpui::FontWeight::BOLD))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |s, e: &gpui::MouseDownEvent, w, cx| s.dm_menu(&w3, e.position, w, cx)),
                )
                .child(
                    focus_ring(
                        div()
                            .id(SharedString::from(format!("dm-open-{}", d.with.0)))
                            .role(Role::Button)
                            .aria_label(label)
                            .focusable()
                            .tab_stop(true),
                    )
                    .on_key_down({
                        let (t, w) = (cx.weak_entity(), d.with.clone());
                        move |e, win, cx| {
                            if crate::widgets::a11y::is_menu_key(e) {
                                let pos = win.mouse_position();
                                t.update(cx, |s, cx| {
                                    s.menu_by_key = true;
                                    s.dm_menu(&w, pos, win, cx);
                                })
                                .ok();
                            }
                        }
                    })
                    .flex()
                    .flex_1()
                    .items_center()
                    .gap_2()
                    .min_w(px(0.))
                    .on_click(move |_, _, cx| {
                        t1.update(cx, |s, cx| s.open_dm(&w1, cx)).ok();
                    })
                    .child(avatar(&d.name, person.and_then(|p| p.pic.as_deref()), shown, 24.))
                    .child(div().flex_1().truncate().child(d.name.clone()))
                    .when(d.unread > 0, |r| {
                        r.child(
                            div()
                                .px_1()
                                .rounded_md()
                                .bg(rgb(pal().error))
                                .text_color(rgb(pal().on_accent))
                                .child(d.unread.to_string()),
                        )
                    }),
                )
                .child(
                    focus_ring(
                        div()
                            .id(SharedString::from(format!("dm-close-{}", d.with.0)))
                            .role(Role::Button)
                            .aria_label(format!("Close the conversation with {}", d.name))
                            .focusable()
                            .tab_stop(true),
                    )
                    .px_1()
                    .on_click(move |_, _, cx| {
                        t2.update(cx, |s, cx| {
                            s.send_command(Command::CloseDm { with: w2.clone() });
                            if s.people_ui.dm.as_ref() == Some(&w2) {
                                s.people_ui.dm = None;
                            }
                            cx.notify();
                        })
                        .ok();
                    })
                    .child(crate::widgets::icon("x", 14., gpui::rgb(super::pal().muted))),
                )
        });
        Some(
            div()
                .flex()
                .flex_col()
                .child(super::frame::heading("Direct messages"))
                .children(rows)
                .into_any_element(),
        )
    }

    /// The open conversation, in place of the channel.
    pub(super) fn render_dm(&self, d: &DmVm, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let person = self.person(&d.with);
        let pic = person.and_then(|p| p.pic.as_deref());
        let profile = person.and_then(|p| p.profile.as_ref());
        let line = person.map_or_else(String::new, shown_line);
        let top = div()
            .flex()
            .flex_col()
            .gap_1()
            .pb_2()
            .child(avatar(&d.name, pic, None, 64.))
            .child(styled_name(&d.name, profile).text_size(gpui::rems(20. / 16.)))
            .child(format!(
                "This is the beginning of your direct message history with {}.",
                d.name
            ))
            .child(
                div()
                    .text_color(rgb(pal().muted))
                    .child("Direct messages aren't saved: they're gone when either of you leaves or reloads."),
            );
        let rows = d.messages.iter().map(|m| self.dm_row(d, m, cx));
        let main = div()
            .id("dm")
            .size_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            // the same bar as a channel's (`room.rs`)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .min_h(gpui::rems(48. / 16.))
                    .border_b_1()
                    .border_color(rgb(pal().deep))
                    .child(styled_name(&format!("@{}", d.name), profile).font_weight(gpui::FontWeight::BOLD))
                    .child(div().min_w(px(0.)).truncate().text_color(rgb(pal().muted)).child(line)),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .flex_col()
                    .child(crate::widgets::scroll_tracked(
                        "dm-bar",
                        &self.people_ui.dm_scroll,
                        div()
                            .id("dm-messages")
                            .track_scroll(&self.people_ui.dm_scroll)
                            .role(Role::List)
                            .aria_label(format!("Conversation with {}", d.name))
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .px_4()
                            .pb_2()
                            // a short conversation sits on the message box, as a channel's does
                            .child(div().flex_1())
                            .child(top)
                            .children(rows),
                    )),
            );
        let foot = if d.gone {
            div()
                .id("dm-gone")
                .role(Role::Status)
                .text_color(rgb(pal().muted))
                .child(format!("{} left the room: messages can't reach them.", d.name))
                .into_any_element()
        } else {
            self.people_ui.dm_box.clone().into_any_element()
        };
        main.child(div().px_4().pb_4().child(foot))
    }

    fn dm_row(&self, d: &DmVm, m: &MessageVm, cx: &mut Context<Self>) -> gpui::Div {
        let who = if m.mine { self.me_person() } else { self.person(&d.with) };
        let mut body = div()
            .flex()
            .flex_col()
            .min_w(px(0.))
            .when(m.delivery == Delivery::Pending, |b| b.opacity(0.6))
            .child(styled_name(&m.name, who.and_then(|p| p.profile.as_ref())).text_size(gpui::rems(13. / 16.)));
        if !m.text.is_empty() {
            body = body.child(m.text.clone());
        }
        if let Some(i) = m.image.as_ref().and_then(|i| pic_image(&i.src)) {
            body = body.child(img(i).max_w(gpui::rems(240. / 16.)).max_h(gpui::rems(240. / 16.)));
        }
        if m.delivery == Delivery::Failed {
            let (t, to, key) = (cx.weak_entity(), d.with.clone(), m.key.clone());
            body = body.child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().text_color(rgb(pal().error)).child("Not sent"))
                    .child(
                        focus_ring(
                            div()
                                .id(SharedString::from(format!("dm-retry-{key}")))
                                .role(Role::Button)
                                .aria_label("Retry")
                                .focusable()
                                .tab_stop(true),
                        )
                        .px_2()
                        .bg(rgb(pal().accent))
                        .text_color(rgb(pal().on_accent))
                        .child("Retry")
                        .on_click(move |_, _, cx| {
                            t.update(cx, |s, _| {
                                s.send_command(Command::RetryDm {
                                    to: to.clone(),
                                    key: key.clone(),
                                });
                            })
                            .ok();
                        }),
                    ),
            );
        }
        div()
            .flex()
            .gap_2()
            .child(avatar(&m.name, who.and_then(|p| p.pic.as_deref()), None, 32.))
            .child(body)
    }
}
