//! The suggestion list over the message box while typing `@` someone, `#` a channel, `:` an emoji or a `/` command:
//! ↑ ↓ move, Tab or Enter picks, Escape hides it (admin.ts `showSuggest`).
use gpui::prelude::FluentBuilder as _;
use gpui::rgba;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled,
    Window, div, rgb,
};
use pf_core::chat::{slash, suggest};

use super::super::{FocusNext, Shell};
use crate::palette::pal;
use crate::widgets::editor;
use crate::widgets::motion::T_2;
use crate::widgets::tokens::{self as t, u};
use crate::widgets::{Enter, Motion as _};

/// Today's list shows this many at most.
const SHOWN: usize = 8;

/// One suggestion: what the replaced text becomes, and what the row says.
struct Item {
    text: String,
    label: String,
    help: String,
}

/// The open list.
pub(super) struct Pop {
    items: Vec<Item>,
    sel: usize,
    /// A pick replaces the box's text up to here (the caret, or the whole box for a command).
    end: usize,
}

impl Shell {
    fn slash_list(&self, text: &str) -> Vec<Item> {
        let members: Vec<_> = self
            .people
            .members
            .iter()
            .filter(|p| !p.ghost)
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        let channel = self.chat.channels.get(self.channel).map(|c| c.name.clone());
        let (near, room) = (self.near(), self.current.as_deref().map(crate::rooms::room_id));
        let here = slash::Here {
            am_admin: self.am_admin(),
            room_has_admin: self.people.members.iter().any(|p| p.admin),
            channel: channel.as_deref(),
            members: &members,
            babytalk: false,
            near: &near,
            room: room.as_deref(),
        };
        let chans: Vec<String> = self.chat.channels.iter().map(|c| c.name.clone()).collect();
        slash::suggestions(text, &here, &chans, &self.room.voice_channels)
            .into_iter()
            .map(|(text, label, help)| Item {
                text,
                label,
                help: help.to_owned(),
            })
            .collect()
    }

    /// Works out the list for what's in the box now (after every change).
    pub(super) fn suggest(&mut self, cx: &mut Context<Self>) {
        let e = self.message.read(cx).edit();
        self.compose.pop = None;
        if e.start != e.end {
            return;
        }
        let (items, end) = if e.value.starts_with('/') && !e.value.contains('\n') {
            (self.slash_list(&e.value), e.value.len())
        } else {
            let others: Vec<&str> = self
                .people
                .members
                .iter()
                .filter(|p| !p.is_me && !p.ghost)
                .map(|p| p.name.as_str())
                .collect();
            let chans: Vec<&str> = self.chat.channels.iter().map(|c| c.name.as_str()).collect();
            let room = self.room_emoji();
            let found = suggest::suggestions(&e.value[..e.start], &others, &chans, &room);
            let items = found
                .into_iter()
                .map(|s| Item {
                    text: s.text,
                    label: s.label,
                    help: s.help,
                })
                .collect();
            (items, e.start)
        };
        if !items.is_empty() {
            let mut items = items;
            items.truncate(SHOWN);
            self.compose.pop = Some(Pop { items, sel: 0, end });
        }
        cx.notify();
    }

    fn pick(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.compose.pop.take() else { return };
        let Some(item) = p.items.get(i) else { return };
        let (end, text) = (p.end, item.text.clone());
        // the box calls back (deferred) and the list is worked out again for the new text
        self.message.update(cx, |ed, cx| ed.replace(0..end, &text, window, cx));
        cx.notify();
    }

    fn pop_step(&mut self, down: bool, cx: &mut Context<Self>) -> bool {
        let Some(p) = &mut self.compose.pop else { return false };
        let n = p.items.len();
        p.sel = if down { (p.sel + 1) % n } else { (p.sel + n - 1) % n };
        cx.notify();
        true
    }

    /// Takes the box's keys while the list is open or a message is recalled; on the box's wrapper, in the capture
    /// phase.
    pub(super) fn box_keys(el: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        el.capture_action(cx.listener(|s, _: &editor::Up, _, cx| {
            if s.pop_step(false, cx) || s.recall_up(cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|s, _: &editor::Down, _, cx| {
            if s.pop_step(true, cx) || s.recall_down(cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|s, _: &editor::Right, w, cx| {
            if s.compose.pop.is_none() && s.recall_edit(w, cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|s, _: &editor::Enter, w, cx| {
            if let Some(i) = s.compose.pop.as_ref().map(|p| p.sel) {
                s.pick(i, w, cx);
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|s, _: &FocusNext, w, cx| {
            if let Some(i) = s.compose.pop.as_ref().map(|p| p.sel) {
                s.pick(i, w, cx);
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|s, _: &editor::Escape, _, cx| {
            if s.compose.pop.take().is_some() {
                cx.notify();
                cx.stop_propagation();
            } else if s.compose.recall.is_some() {
                s.recall_back(cx);
                cx.stop_propagation();
            }
        }))
    }

    /// The list, hung over the box.
    pub(super) fn render_pop(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.compose.pop.as_ref()?;
        let n = p.items.len();
        // a room emoji has no label: its picture stands before its `:name:` (admin.ts)
        let pics: Vec<_> = (p.items.iter())
            .map(|it| {
                (it.label.is_empty())
                    .then(|| super::super::rich::emoji_picture(&self.compose.rich, &it.help, &self.chat.emoji, 22., cx))
                    .flatten()
            })
            .collect();
        let rows = p.items.iter().zip(pics).enumerate().map(|(i, (it, pic))| {
            let on = i == p.sel;
            div()
                .id(("suggestion", i))
                .role(Role::ListBoxOption)
                .aria_label(if it.help.is_empty() {
                    it.label.clone()
                } else {
                    format!("{}, {}", it.label, it.help)
                })
                .aria_selected(on)
                .aria_position_in_set(i + 1)
                .aria_size_of_set(n)
                .cursor_pointer()
                .flex()
                .items_baseline()
                .gap(u(10.))
                .when(pic.is_some(), gpui::Styled::items_center)
                .px(u(10.))
                .py(t::S_2)
                .rounded(t::R_XS)
                .whitespace_nowrap()
                .when(on, |d| d.bg(rgba(pal().wash_2)))
                .when(!on, |d| d.hover(|s| s.bg(rgba(pal().wash_1))))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .children(pic)
                        .line_height(u(21.))
                        .font_weight(gpui::FontWeight::BOLD)
                        .map(|d| {
                            // an emoji suggestion's label is the emoji itself
                            if it.help.starts_with(':') && !it.label.is_empty() {
                                d.child(crate::widgets::lettering::emoji(it.label.clone(), 15.))
                            } else {
                                d.child(it.label.clone())
                            }
                        }),
                )
                // an empty line beside a name would still stretch its row
                .when(!it.help.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(t::FS_MD)
                            .text_color(rgb(pal().muted))
                            .child(it.help.clone()),
                    )
                })
                .on_click(cx.listener(move |s, _, w, cx| s.pick(i, w, cx)))
        });
        Some(
            div()
                .id("suggestions")
                .role(Role::ListBox)
                .aria_label("Suggestions")
                .absolute()
                .bottom_full()
                .left_0()
                .right_0()
                .mb(u(6.))
                .p(t::S_1)
                .occlude()
                .rounded(t::R_MD)
                .bg(rgb(pal().float))
                .shadow(t::elev_2())
                .children(rows)
                .enter(Enter::RISE, T_2)
                .into_any_element(),
        )
    }
}
