//! The join screen (web.md, "Your rooms"): name, room, password, Join, and the rooms joined before.
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, rgb,
};
use pf_core::Phase;

use super::{Shell, button, pal, problem_text, quiet, retry_text};
use crate::settings_nav::Section;
use crate::update::update_box;
use crate::widgets::list_picking;

impl Shell {
    #[allow(clippy::too_many_lines)]
    pub(super) fn render_join(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let typed = self.address.read(cx).text().trim().to_string();
        let waiting = matches!(self.room.phase, Phase::Connecting | Phase::Reconnecting { .. });
        // a failure shows over the fields, which a launch join has filled
        let (status, error) = match &self.room.phase {
            Phase::Connecting => (Some("Connecting…".to_string()), None),
            Phase::Reconnecting { attempt } => (Some(retry_text(*attempt)), None),
            Phase::Failed(p) | Phase::Removed(p) => (None, Some(problem_text(&typed, p))),
            _ => (None, self.form_error.clone()),
        };
        let mut card = div()
            .w(gpui::rems(420. / 16.))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .child(div().text_size(gpui::rems(24. / 16.)).child("Ping Floyd Next"))
            .child("Is there anybody out there?")
            .child(field("Your name", &self.name))
            .child(field("Room", &self.address))
            .child(field("Room password", &self.password));
        if !self.saved.rooms.is_empty() {
            let names: Vec<SharedString> = self.saved.rooms.iter().map(|r| r.address.clone().into()).collect();
            let rooms = self.saved.rooms.clone();
            let (t_sel, t_pick) = (this.clone(), this.clone());
            card = card.child("Your rooms").child(list_picking(
                "recent",
                "Your rooms",
                &names,
                self.saved_row,
                // the arrow keys only move the highlight: Enter or a click joins
                move |i, _, cx| {
                    t_sel
                        .update(cx, |s, cx| {
                            s.saved_row = Some(i);
                            cx.notify();
                        })
                        .ok();
                },
                Some(move |i: usize, _: &mut gpui::Window, cx: &mut gpui::App| {
                    let r = rooms[i].clone();
                    t_pick
                        .update(cx, |s, cx| {
                            s.address.update(cx, |t, cx| t.set_text(&r.address, cx));
                            s.password.update(cx, |t, cx| t.set_text(&r.password, cx));
                            s.join_another(cx);
                        })
                        .ok();
                }),
            ));
        }
        let t = this.clone();
        let join = button("join", if waiting { "Joining…" } else { "Join" }).on_click(move |_, _, cx| {
            t.update(cx, Shell::join_another).ok();
        });
        let mut row = div().flex().gap_2().child(join);
        if self.adding && !waiting {
            let t = this.clone();
            row = row.child(quiet("back", "Back to the room").on_click(move |_, _, cx| {
                t.update(cx, |s, cx| {
                    s.adding = false;
                    cx.notify();
                })
                .ok();
            }));
        }
        let t = this.clone();
        row = row.child(quiet("settings", "Settings").on_click(move |_, _, cx| {
            t.update(cx, |s, cx| s.open_settings(Section::Appearance, cx)).ok();
        }));
        card = card.child(row);
        if waiting {
            let t = this.clone();
            card = card.child(button("cancel", "Cancel").on_click(move |_, _, cx| {
                t.update(cx, Shell::cancel_join).ok();
            }));
        }
        if self.saved.find(&typed).is_some() {
            let t = this.clone();
            card = card.child(button("forget", "Forget this room").on_click(move |_, _, cx| {
                t.update(cx, |s, cx| {
                    let a = s.address.read(cx).text().trim().to_string();
                    s.forget_room(&a, cx);
                })
                .ok();
            }));
        }
        if let Some(i) = &self.info {
            card = card.child(div().id("join-info").role(gpui::Role::Status).child(i.clone()));
        }
        if let Some(s) = status {
            card = card.child(div().id("join-status").role(gpui::Role::Status).child(s));
        }
        if let Some(e) = error {
            card = card.child(
                div()
                    .id("join-error")
                    .role(gpui::Role::Alert)
                    .text_color(rgb(pal().error))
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
