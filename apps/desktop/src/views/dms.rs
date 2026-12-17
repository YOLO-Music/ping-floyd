//! Direct messages (#998, dms.ts): a sidebar row per conversation (picture, name, unread, ×), the conversation with its
//! live-only note at the top, and its box, off once they've left. The core keeps them (`ChatVm.dms`, `Command::SendDm`).
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div, img, prelude::*, px, rgb,
};
use pf_core::people::{presence_of, shown_line};
use pf_core::{Command, Delivery, DmVm};
use pf_proto::MemberId;

use super::people::{avatar, pic_image, styled_name};
use super::{ERROR, Shell};

const MUTED: u32 = 0x00a6_adc8;

impl Shell {
    /// Opens (or starts) a conversation and shows it.
    pub(super) fn open_dm(&mut self, with: &MemberId, cx: &mut Context<Self>) {
        self.people_ui.card = None;
        self.people_ui.dm = Some(with.clone());
        self.send_command(Command::ReadDm { with: with.clone() });
        cx.notify();
    }

    /// The new chat: an open conversation with something unread is read now.
    pub(super) fn dms_changed(&mut self) {
        let Some(with) = self.people_ui.dm.clone() else { return };
        match self.people_ui.dms.iter().find(|d| d.with == with) {
            Some(d) if d.unread > 0 => self.send_command(Command::ReadDm { with }),
            Some(_) => {}
            None => self.people_ui.dm = None, // closed
        }
    }

    fn send_dm(&mut self, cx: &mut Context<Self>) {
        let Some(to) = self.people_ui.dm.clone() else { return };
        let text = self.people_ui.dm_box.read(cx).text().trim().to_string();
        if text.is_empty() || self.people_ui.dms.iter().any(|d| d.with == to && d.gone) {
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
    }

    pub(super) fn submit_dm(&mut self, cx: &mut Context<Self>) {
        self.send_dm(cx);
        cx.notify();
    }

    /// The sidebar's Direct messages: a row each, with their picture and an ×.
    pub(super) fn render_dm_rows(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dms = &self.people_ui.dms;
        if dms.is_empty() {
            return None;
        }
        let rows = dms.iter().map(|d| {
            let person = self.person(&d.with);
            let shown = person.map(|p| presence_of(p.presence.as_ref()));
            let (t1, t2, w1, w2) = (cx.weak_entity(), cx.weak_entity(), d.with.clone(), d.with.clone());
            let open = self.people_ui.dm.as_ref() == Some(&d.with);
            div()
                .id(SharedString::from(format!("dm-{}", d.with.0)))
                .flex()
                .items_center()
                .gap_2()
                .px_1()
                .when(open, |r| r.bg(rgb(0x0045_475a)))
                .child(
                    div()
                        .id(SharedString::from(format!("dm-open-{}", d.with.0)))
                        .role(Role::Button)
                        .aria_label(if d.unread > 0 {
                            format!("{}, {} unread", d.name, d.unread)
                        } else {
                            d.name.clone()
                        })
                        .focusable()
                        .tab_stop(true)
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
                                    .bg(rgb(ERROR))
                                    .text_color(rgb(0x0011_1214))
                                    .child(d.unread.to_string()),
                            )
                        }),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("dm-close-{}", d.with.0)))
                        .role(Role::Button)
                        .aria_label(format!("Close the conversation with {}", d.name))
                        .focusable()
                        .tab_stop(true)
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
                        .child("×"),
                )
        });
        Some(
            div()
                .flex()
                .flex_col()
                .child("Direct messages")
                .children(rows)
                .into_any_element(),
        )
    }

    /// The open conversation, in place of the channel.
    pub(super) fn render_dm(&self, d: &DmVm, cx: &mut Context<Self>) -> AnyElement {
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
            .child(styled_name(&d.name, profile).text_size(px(20.)))
            .child(format!(
                "This is the beginning of your direct message history with {}.",
                d.name
            ))
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .child("Direct messages aren't saved: they're gone when either of you leaves or reloads."),
            );
        let rows = d.messages.iter().map(|m| self.dm_row(d, m, cx));
        let mut main = div()
            .id("dm")
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .child(
                div()
                    .child(format!("@{}", d.name))
                    .child(div().text_color(rgb(MUTED)).child(line)),
            )
            .child(
                div()
                    .id("dm-messages")
                    .role(Role::List)
                    .aria_label(format!("Conversation with {}", d.name))
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(top)
                    .children(rows),
            );
        main = if d.gone {
            main.child(
                div()
                    .id("dm-gone")
                    .role(Role::Status)
                    .text_color(rgb(MUTED))
                    .child(format!("{} left.", d.name)),
            )
        } else {
            main.child(self.people_ui.dm_box.clone())
        };
        main.into_any_element()
    }

    fn dm_row(&self, d: &DmVm, m: &pf_core::MessageVm, cx: &mut Context<Self>) -> gpui::Div {
        let who = if m.mine { self.me_person() } else { self.person(&d.with) };
        let state = match m.delivery {
            Delivery::Sent => "",
            Delivery::Pending => " (sending…)",
            Delivery::Failed => " (Not sent)",
        };
        let mut body = div()
            .flex()
            .flex_col()
            .min_w(px(0.))
            .child(styled_name(&m.name, who.and_then(|p| p.profile.as_ref())).text_size(px(13.)));
        if !m.text.is_empty() {
            body = body.child(format!("{}{state}", m.text));
        }
        if let Some(i) = m.image.as_ref().and_then(|i| pic_image(&i.src)) {
            body = body.child(img(i).max_w(px(240.)).max_h(px(240.)));
        }
        if m.delivery == Delivery::Failed {
            let (t, to, key) = (cx.weak_entity(), d.with.clone(), m.key.clone());
            body = body.child(
                div()
                    .id(SharedString::from(format!("dm-retry-{key}")))
                    .role(Role::Button)
                    .aria_label("Retry")
                    .focusable()
                    .tab_stop(true)
                    .px_2()
                    .bg(rgb(0x0089_b4fa))
                    .text_color(rgb(0x001e_1e2e))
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
            );
        }
        div()
            .flex()
            .gap_2()
            .child(avatar(&m.name, who.and_then(|p| p.pic.as_deref()), None, 32.))
            .child(body)
    }
}
