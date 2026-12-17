//! The join screen (web.md, "Your rooms"): name, room, password, Join, and the rooms joined before.
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, px,
    rgb,
};
use pf_core::Phase;

use super::{ERROR, Shell, button};
use crate::update::update_box;
use crate::widgets::list;

impl Shell {
    pub(super) fn render_join(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let connecting = matches!(self.room.phase, Phase::Connecting);
        let error = match &self.room.phase {
            Phase::Failed(p) | Phase::Removed(p) => Some(p.message.clone()),
            _ => self.form_error.clone(),
        };
        let typed = self.address.read(cx).text().trim().to_lowercase();
        let known = self.saved.rooms.iter().any(|r| r.address == typed);
        let mut card = div()
            .w(px(420.))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .child(div().text_size(px(24.)).child("Ping Floyd Next"))
            .child("Is there anybody out there?")
            .child(field("Your name", &self.name))
            .child(field("Room", &self.address))
            .child(field("Room password", &self.password));
        if !self.saved.rooms.is_empty() {
            let names: Vec<SharedString> = self.saved.rooms.iter().map(|r| r.address.clone().into()).collect();
            let rooms = self.saved.rooms.clone();
            let t = this.clone();
            card = card
                .child("Your rooms")
                .child(list("recent", "Your rooms", &names, None, move |i, _, cx| {
                    let r = rooms[i].clone();
                    t.update(cx, |s, cx| {
                        s.address.update(cx, |t, cx| t.set_text(&r.address, cx));
                        s.password.update(cx, |t, cx| t.set_text(&r.password, cx));
                        s.join_typed(cx);
                    })
                    .ok();
                }));
        }
        let t = this.clone();
        let join = button("join", if connecting { "Joining…" } else { "Join" }).on_click(move |_, _, cx| {
            t.update(cx, Shell::join_typed).ok();
        });
        card = card.child(div().flex().gap_2().child(join));
        if connecting {
            let t = this.clone();
            card = card.child(button("cancel", "Cancel").on_click(move |_, _, cx| {
                t.update(cx, |s, cx| {
                    s.send_command(pf_core::Command::Leave);
                    s.joining = None;
                    cx.notify();
                })
                .ok();
            }));
        }
        if known {
            let t = this.clone();
            card = card.child(button("forget", "Forget this room").on_click(move |_, _, cx| {
                t.update(cx, |s, cx| {
                    let a = s.address.read(cx).text().trim().to_lowercase();
                    if let Err(e) = s.saved.forget(&a) {
                        tracing::warn!("forgetting the room: {e}");
                    }
                    cx.notify();
                })
                .ok();
            }));
        }
        if let Some(e) = error {
            card = card.child(
                div()
                    .id("join-error")
                    .role(gpui::Role::Alert)
                    .text_color(rgb(ERROR))
                    .child(e),
            );
        }
        let t = this.clone();
        card = card.child(update_box(&self.update, move |_, cx| {
            t.update(cx, |s, _| s.press_update()).ok();
        }));
        div().size_full().flex().justify_center().items_center().child(card)
    }
}

fn field(label: &'static str, input: &gpui::Entity<crate::widgets::TextInput>) -> impl IntoElement {
    div().flex().flex_col().child(label).child(input.clone())
}
