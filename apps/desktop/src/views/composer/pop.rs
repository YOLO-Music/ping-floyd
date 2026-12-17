//! The suggestion list over the message box while typing `@` someone, `#` a channel, `:` an emoji or a `/` command:
//! ↑ ↓ move, Tab or Enter picks, Escape hides it (admin.ts `showSuggest`).
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled,
    Window, div, px, rgb,
};
use pf_core::chat::{slash, suggest};

use super::super::{FocusNext, Shell};
use crate::widgets::editor;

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
        let here = slash::Here {
            am_admin: self.am_admin(),
            room_has_admin: self.people.members.iter().any(|p| p.admin),
            channel: channel.as_deref(),
            members: &members,
            babytalk: false,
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
        self.composer.pop = None;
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
            let found = suggest::suggestions(&e.value[..e.start], &others, &chans, &[]);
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
            self.composer.pop = Some(Pop { items, sel: 0, end });
        }
        cx.notify();
    }

    fn pick(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.composer.pop.take() else { return };
        let Some(item) = p.items.get(i) else { return };
        let (end, text) = (p.end, item.text.clone());
        // the box calls back (deferred) and the list is worked out again for the new text
        self.message.update(cx, |ed, cx| ed.replace(0..end, &text, window, cx));
        cx.notify();
    }

    fn step(&mut self, down: bool, cx: &mut Context<Self>) -> bool {
        let Some(p) = &mut self.composer.pop else { return false };
        let n = p.items.len();
        p.sel = if down { (p.sel + 1) % n } else { (p.sel + n - 1) % n };
        cx.notify();
        true
    }

    /// Takes the box's keys while the list is open; on the box's wrapper, in the capture phase.
    pub(super) fn pop_keys(el: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        el.capture_action(cx.listener(|s, _: &editor::Up, _, cx| {
            if s.step(false, cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|s, _: &editor::Down, _, cx| {
            if s.step(true, cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|s, _: &editor::Enter, w, cx| {
            if let Some(i) = s.composer.pop.as_ref().map(|p| p.sel) {
                s.pick(i, w, cx);
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|s, _: &FocusNext, w, cx| {
            if let Some(i) = s.composer.pop.as_ref().map(|p| p.sel) {
                s.pick(i, w, cx);
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|s, _: &editor::Escape, _, cx| {
            if s.composer.pop.take().is_some() {
                cx.notify();
                cx.stop_propagation();
            }
        }))
    }

    /// The list, hung over the box.
    pub(super) fn render_pop(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.composer.pop.as_ref()?;
        let n = p.items.len();
        let rows = p.items.iter().enumerate().map(|(i, it)| {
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
                .flex()
                .gap_2()
                .px_2()
                .py_1()
                .bg(rgb(if on { 0x0045_475a } else { 0x0018_1825 }))
                .child(it.label.clone())
                .child(div().text_color(rgb(0x00a6_adc8)).child(it.help.clone()))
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
                .occlude()
                .rounded(px(6.))
                .bg(rgb(0x0018_1825))
                .children(rows)
                .into_any_element(),
        )
    }
}
