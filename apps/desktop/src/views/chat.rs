//! The open channel's messages (today's chat.ts and message-actions.ts): the welcome row, date lines, the New line,
//! bylines grouped as today, each message's tools bar and menu (react, reply, forward, copy, pin, edit, delete),
//! replies' quotes, polls, the jump pill and the New bar. Rows are a `gpui::list`: only the visible ones are built.
mod row;
use row::render_row;
pub(super) use row::{message_head, poll_card, rainbow};
use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, Focusable, InteractiveElement, IntoElement, ListAlignment,
    ListState, MouseButton, ParentElement, Pixels, Point, Role, SharedString, StatefulInteractiveElement, Styled,
    WeakEntity, Window, div, list, prelude::FluentBuilder as _, px, rgb,
};
use pf_core::chat::look::{self, Row};
use pf_core::chat::tools::{self, Action};
use pf_core::{ChatVm, Command, Delivery, MessageVm, PollVm};
use pf_proto::{Ms, MsgId, Reply, Src};

use super::people::now_ms;
use super::{Shell, pal, time};
use crate::widgets::{Editor, MenuItem, editor};

/// What the list's rows need, snapshotted each frame (the list builds rows outside the shell's borrow).
struct RowCtx {
    chat: Rc<ChatVm>,
    channel: usize,
    rows: Rc<Vec<Row>>,
    hovered: Option<String>,
    selected: Option<String>,
    editing: Option<String>,
    edit: Entity<Editor>,
    /// The edit box's pressed marks, for its Aa bar.
    edit_marks: pf_core::chat::compose::Marks,
    top: Vec<String>,
    this: WeakEntity<Shell>,
    /// Message bodies (rich.rs): pictures, spoilers, the viewer.
    rich: Entity<super::rich::Rich>,
    /// Who is here, for the bylines' pictures and styled names.
    people: Rc<pf_core::PeopleVm>,
    riff: super::player::RiffNow,
    /// Files' cards: their downloads and ours.
    files: Rc<super::files::Cards>,
    /// The messages that set off the party: a rainbow behind each.
    rainbows: Vec<pf_proto::MsgId>,
}

/// The list state for a channel's rows: bottom-aligned, following new messages while at the bottom.
pub(super) fn new_list() -> ListState {
    let l = ListState::new(0, ListAlignment::Bottom, px(400.));
    l.set_follow_mode(gpui::FollowMode::Tail);
    l
}

/// The line under a chat's messages saying who is typing; empty, it keeps its height. The song's chat draws it too.
pub(super) fn typing_line(names: &[String]) -> gpui::Stateful<gpui::Div> {
    div()
        .id("typing")
        .role(Role::Status)
        .h(gpui::rems(18. / 16.))
        .text_size(gpui::rems(12. / 16.))
        .text_color(rgb(pal().muted))
        .when_some(typing_text(names), |d, t| {
            d.debug_selector(|| "typing-line".into()).aria_label(t.clone()).child(t)
        })
}

fn typing_text(names: &[String]) -> Option<String> {
    match names {
        [] => None,
        [a] => Some(format!("{a} is typing…")),
        [a, b] => Some(format!("{a} and {b} are typing…")),
        _ => Some("Several people are typing…".into()),
    }
}

impl Shell {
    /// The open channel's messages, if any.
    pub(super) fn open_messages(&self) -> &[MessageVm] {
        self.chat.channels.get(self.channel).map_or(&[], |c| &c.messages)
    }

    pub(super) fn open_name(&self) -> Option<String> {
        self.chat.channels.get(self.channel).map(|c| c.name.clone())
    }

    pub(super) fn message(&self, key: &str) -> Option<&MessageVm> {
        self.open_messages().iter().find(|m| m.key == key)
    }

    /// Lays the open channel's rows out again; appended messages keep the scroll, anything else starts over.
    pub(super) fn relayout(&mut self, same_channel: bool) {
        let rows = look::rows(self.open_messages(), self.new_since.as_ref(), self.offset_ms);
        let old = self.rows.len();
        if same_channel && rows.len() >= old && rows[..old] == self.rows[..] {
            if rows.len() > old {
                let added = rows[old..].iter().filter(|r| matches!(r, Row::Message { .. })).count();
                if !self.list.is_following_tail() {
                    self.below += added;
                }
                self.list.splice(old..old, rows.len() - old);
            }
            self.list.remeasure(); // an edit, a reaction or a vote changes heights
        } else {
            self.list.reset(rows.len());
            self.list.scroll_to_end();
            self.below = 0;
        }
        self.rows = Rc::new(rows);
    }

    /// Shows channel `i`: its New line over what came since it was last read, then marks it read.
    pub(super) fn open_channel(&mut self, i: usize, cx: &mut Context<Self>) {
        self.channel = i;
        self.unread_held = None;
        self.tell_jam_channel(cx);
        self.selected_key = None;
        self.hovered = None;
        self.editing = None;
        self.reply = None;
        self.new_since = self
            .chat
            .channels
            .get(i)
            .filter(|c| c.unread > 0)
            .map(|c| c.read.clone());
        self.relayout(false);
        self.load_draft(cx);
        if let Some(Row::New) = self.rows.iter().find(|r| **r == Row::New) {
            let at = self.rows.iter().position(|r| *r == Row::New).unwrap_or(0);
            self.list.scroll_to_reveal_item(at);
        }
        self.mark_read();
        cx.notify();
    }

    /// Marks the open channel read while its newest messages are in view in a focused window.
    pub(super) fn mark_read(&self) {
        if let Some(c) = self.chat.channels.get(self.channel)
            && c.unread > 0
            && self.unread_held.as_deref() != Some(&c.name)
            && !self.notify_ui.main_away()
            && self.channel_shown()
            && self.list.is_following_tail()
        {
            self.send_command(Command::MarkRead {
                channel: c.name.clone(),
            });
        }
    }

    /// Mark unread from message `id` on. An open chat would read itself again at once, so it's held until you come
    /// back to it (or something else reads it).
    pub(super) fn mark_unread(&mut self, channel: String, id: MsgId) {
        self.unread_held = Some(channel.clone());
        self.send_command(Command::MarkUnread { channel, id });
    }

    pub(super) fn react(&mut self, key: &str, emoji: &str) {
        let Some((channel, m)) = self.open_name().zip(self.message(key).cloned()) else {
            return;
        };
        let Some(id) = m.id else { return };
        if !m.reactions.iter().any(|r| r.emoji == emoji && r.mine) {
            *self.react_use.entry(emoji.to_owned()).or_default() += 1;
            self.save_react_use();
        }
        self.send_command(Command::React {
            channel,
            id,
            emoji: emoji.to_owned(),
        });
    }

    fn save_react_use(&self) {
        let file = self.settings.join("reactions.json");
        let saved = serde_json::to_vec(&self.react_use).map_err(std::io::Error::other);
        if let Err(e) = saved.and_then(|b| crate::rooms::write_fresh(&file, &b)) {
            tracing::warn!("saving reactions: {e}");
        }
    }

    pub(super) fn load_react_use(settings: &std::path::Path) -> BTreeMap<String, u32> {
        std::fs::read_to_string(settings.join("reactions.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Runs one of a message's actions.
    pub(super) fn act(
        &mut self,
        action: Action,
        key: &str,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((channel, m)) = self.open_name().zip(self.message(key).cloned()) else {
            return;
        };
        let Some(id) = m.id.clone() else { return };
        match action {
            Action::React => {
                let items = tools::REACTIONS
                    .iter()
                    .map(|e| {
                        let (t, k, e) = (cx.weak_entity(), key.to_owned(), (*e).to_owned());
                        MenuItem::new(e.clone(), move |_, cx| {
                            t.update(cx, |s, _| s.react(&k, &e)).ok();
                        })
                    })
                    .chain(std::iter::once({
                        let (t, k) = (cx.weak_entity(), key.to_owned());
                        MenuItem::new("More emoji…", move |w, cx| {
                            t.update(cx, |s, cx| s.open_picker(Some(k.clone()), w, cx)).ok();
                        })
                    }))
                    .collect();
                self.open_menu("Add reaction", at, items, window, cx);
            }
            Action::Reply => {
                self.reply = Some(Reply {
                    id,
                    name: m.name.clone(),
                    text: tools::quote_text(&m.text),
                });
                self.focus = Some(super::Focus::Message);
            }
            Action::Edit if tools::editable(&m) => {
                self.editing = Some(key.to_owned());
                self.edit.update(cx, |t, cx| t.set_text(&m.text, cx));
                window.focus(&self.edit.focus_handle(cx), cx);
            }
            Action::Edit => {}
            Action::Delete => self.ask_delete(channel, id, cx),
            Action::Forward => self.forward_dialog(Src { channel, id }, window, cx),
            Action::CopyText => cx.write_to_clipboard(ClipboardItem::new_string(tools::quote_text(&m.text))),
            Action::CopyLink => cx.write_to_clipboard(ClipboardItem::new_string(tools::link_of(&channel, &id))),
            Action::MarkUnread => self.mark_unread(channel, id),
            Action::Pin | Action::Unpin => self.send_command(Command::Pin {
                channel,
                id,
                pinned: action == Action::Pin,
            }),
            Action::Message => {
                if let Some(with) = m.from {
                    self.open_dm(&with, cx);
                }
            }
            Action::Save | Action::Unsave => self.toggle_saved(&channel, &m),
        }
        cx.notify();
    }

    /// The message's menu (right-click or ⋯).
    pub(super) fn message_menu(&mut self, key: &str, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.message(key).cloned() else { return };
        let other = m.from.as_ref().is_some_and(|f| {
            Some(f) != self.room.me.as_ref() && self.people.members.iter().any(|p| p.id == *f && !p.ghost)
        });
        let saved = self.is_saved(&m);
        let items = tools::actions(&m, self.am_admin(), other, saved)
            .into_iter()
            .map(|a| {
                let (t, k) = (cx.weak_entity(), key.to_owned());
                let label = if a == Action::Message {
                    format!("Message {}", m.name)
                } else {
                    a.label().to_owned()
                };
                let mut item = MenuItem::new(label, move |w, cx| {
                    t.update(cx, |s, cx| s.act(a, &k, at, w, cx)).ok();
                });
                if let Some(h) = a.key() {
                    item = item.hint(h);
                }
                if a == Action::Delete {
                    item = item.danger();
                }
                item
            })
            .collect();
        self.open_menu("Message actions", at, items, window, cx);
    }

    pub(super) fn am_admin(&self) -> bool {
        self.people
            .members
            .iter()
            .any(|p| Some(&p.id) == self.room.me.as_ref() && p.admin)
    }

    fn ask_delete(&mut self, channel: String, id: MsgId, cx: &mut Context<Self>) {
        let then = move |s: &mut Self, _: &mut Context<Self>| s.send_command(Command::Delete { channel, id });
        self.ask("Delete this message?", "Delete", then, cx);
    }

    fn forward_dialog(&mut self, src: Src, window: &mut Window, cx: &mut Context<Self>) {
        self.open_modal(
            "Forward to",
            move |s, _, cx| {
                let mut col = div().flex().flex_col().gap_1();
                for (i, c) in s.chat.channels.iter().enumerate() {
                    let (src, channel) = (src.clone(), c.name.clone());
                    col = col.child(pick_row(("fwd-ch", i), format!("# {}", c.name)).on_click(cx.listener(
                        move |s, _, w, cx| {
                            s.send_command(Command::Forward {
                                channel: channel.clone(),
                                src: src.clone(),
                            });
                            s.close_modal(w, cx);
                        },
                    )));
                }
                for (i, d) in s.chat.dms.iter().filter(|d| !d.gone).enumerate() {
                    let (src, to) = (src.clone(), d.with.clone());
                    col = col.child(pick_row(("fwd-dm", i), format!("@ {}", d.name)).on_click(cx.listener(
                        move |s, _, w, cx| {
                            s.send_command(Command::ForwardDm {
                                to: to.clone(),
                                src: src.clone(),
                            });
                            s.close_modal(w, cx);
                        },
                    )));
                }
                col.into_any_element()
            },
            window,
            cx,
        );
    }

    /// The pins button: asks the room for the channel's pins and lists them; a click jumps to one.
    pub(super) fn pins_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.open_name() else { return };
        self.send_command(Command::Pins {
            channel: channel.clone(),
        });
        self.open_modal(
            format!("Pinned in #{channel}"),
            move |s, _, cx| {
                let pins = s
                    .chat
                    .channels
                    .iter()
                    .find(|c| c.name == channel)
                    .map_or_default(|c| c.pins.clone());
                if pins.is_empty() {
                    return div()
                        .text_color(rgb(pal().muted))
                        .child("No pinned messages yet.")
                        .into_any_element();
                }
                let mut col = div().flex().flex_col().gap_1();
                for (i, p) in pins.into_iter().enumerate() {
                    let id = p.id.clone();
                    col = col.child(
                        pick_row(("pin", i), format!("{}: {}", p.name, tools::quote_text(&p.text))).on_click(
                            cx.listener(move |s, _, w, cx| {
                                s.close_modal(w, cx);
                                if let Some(id) = &id {
                                    s.jump_to(id, cx);
                                }
                            }),
                        ),
                    );
                }
                col.into_any_element()
            },
            window,
            cx,
        );
    }

    /// Scrolls to a message of the open channel and selects it (a reply's quote, a pin, a search hit, a `pf:` link).
    pub(super) fn jump_to(&mut self, id: &MsgId, cx: &mut Context<Self>) {
        let msgs = self.open_messages();
        let Some(index) = msgs.iter().position(|m| m.id.as_ref() == Some(id)) else {
            self.notice = Some("That message isn't loaded here.".into());
            cx.notify();
            return;
        };
        let key = msgs[index].key.clone();
        if let Some(row) = self
            .rows
            .iter()
            .position(|r| matches!(r, Row::Message { index: i, .. } if *i == index))
        {
            self.list.scroll_to_reveal_item(row);
        }
        self.selected_key = Some(key);
        cx.notify();
    }

    /// Enter in the edit box saves; an empty one is refused, as today.
    pub(super) fn save_edit(&mut self, cx: &mut Context<Self>) {
        let text = self.edit.read(cx).text().trim().to_string();
        if let (Some(key), Some(channel)) = (self.editing.take(), self.open_name())
            && let Some(id) = self.message(&key).and_then(|m| m.id.clone())
            && !text.is_empty()
            && self.message(&key).is_some_and(|m| m.text != text)
        {
            self.send_command(Command::Edit { channel, id, text });
        }
        self.focus = Some(super::Focus::Message);
        cx.notify();
    }

    /// The message list with its New bar, jump pill, reply bar and typing line.
    #[allow(clippy::too_many_lines)] // one column of the chat
    pub(super) fn render_messages(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let ctx = Rc::new(RowCtx {
            chat: self.chat.clone(),
            channel: self.channel,
            rows: self.rows.clone(),
            hovered: self.hovered.clone(),
            selected: self.selected_key.clone(),
            editing: self.editing.clone(),
            edit: self.edit.clone(),
            edit_marks: self.edit.read(cx).active(),
            top: tools::top_reactions(&self.react_use),
            this: cx.weak_entity(),
            rich: self.compose.rich.clone(),
            people: self.people.clone(),
            riff: self.riff_now(),
            files: self.files_ui.cards.clone(),
            rainbows: self.notify_ui.fx.rainbows(self.current.as_deref()),
        });
        let messages = list(self.list.clone(), move |i, w, cx| render_row(&ctx, i, w, cx))
            .size_full()
            .when_some(self.chat_font(), gpui::Styled::font_family)
            .into_any_element();
        // files dropped on the chat are sent (files.ts: on the window)
        let mut col = Self::drop_target(div().flex_1().min_h(px(0.)).flex().flex_col().relative(), cx);
        if let Some(bar) = self.new_bar(cx) {
            col = col.child(bar);
        }
        col = col.child(
            div()
                .id("messages")
                .role(Role::List)
                .aria_label("Messages")
                .track_focus(&self.messages_focus)
                .on_key_down(cx.listener(|s, e: &gpui::KeyDownEvent, w, cx| s.message_key(e, w, cx)))
                .flex_1()
                .min_h(px(0.))
                .child(crate::widgets::scroll_list("chat-bar", &self.list, messages)),
        );
        if !self.list.is_following_tail() && !self.rows.is_empty() {
            col = col.child(
                // its text says how many are new
                crate::widgets::button::pick("jump", look::jump_text(self.below), true)
                    .absolute()
                    .bottom(gpui::rems(8. / 16.))
                    .right(gpui::rems(1.))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.list.scroll_to_end();
                        s.list.set_follow_mode(gpui::FollowMode::Tail);
                        s.below = 0;
                        s.focus = Some(super::Focus::Message);
                        s.mark_read();
                        cx.notify();
                    })),
            );
        }
        // files on their way to the room's storage (files.ts `storeFile`: a pending card, "Uploading n%")
        for (i, line) in self.upload_lines().into_iter().enumerate() {
            col = col.child(
                div()
                    .id(SharedString::from(format!("upload-{i}")))
                    .role(Role::Status)
                    .px_2()
                    .text_size(gpui::rems(12. / 16.))
                    .text_color(rgb(pal().muted))
                    .aria_label(line.clone())
                    .child(line),
            );
        }
        let typing = self.chat.channels.get(self.channel).map_or(&[][..], |c| &c.typing);
        col = col.child(typing_line(typing));
        if let Some(r) = &self.reply {
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mx_4()
                    .px_4()
                    .rounded_t_lg()
                    .bg(rgb(pal().panel))
                    .child(div().flex_1().child(format!("Replying to {}", r.name)))
                    .child(
                        div()
                            .id("reply-x")
                            .role(Role::Button)
                            .aria_label("Cancel reply")
                            .focusable()
                            .px_2()
                            .child(crate::widgets::icon("x", 14., gpui::rgb(super::pal().muted)))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.reply = None;
                                cx.notify();
                            })),
                    ),
            );
        }
        col.into_any_element()
    }

    /// "N new messages since …" while the New line is above the view.
    fn new_bar(&self, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let at = self.rows.iter().position(|r| *r == Row::New)?;
        if self.list.logical_scroll_top().item_ix <= at {
            return None;
        }
        let since = self.new_since.clone()?;
        let (n, first) = look::unseen(self.open_messages(), &since);
        let first = first?;
        let today = time::long_date(&first) == time::long_date(&Ms(now_ms()));
        let when = if today { time::clock(&first) } else { time::full(&first) };
        Some(
            div()
                .id("new-bar")
                .flex()
                .gap_2()
                .px_2()
                .bg(rgb(pal().accent))
                .text_color(rgb(pal().on_accent))
                .child(div().flex_1().child(look::new_since(n, &when)))
                .child(
                    div()
                        .id("new-jump")
                        .role(Role::Button)
                        .aria_label("Jump to the New line")
                        .focusable()
                        .child("Jump")
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.list.scroll_to_reveal_item(at);
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id("new-read")
                        .role(Role::Button)
                        .aria_label("Mark as read")
                        .focusable()
                        .child("Mark as read")
                        .on_click(cx.listener(|s, _, _, cx| {
                            if let Some(c) = s.open_name() {
                                s.send_command(Command::MarkRead { channel: c });
                            }
                            s.new_since = None;
                            s.relayout(true);
                            cx.notify();
                        })),
                ),
        )
    }

    /// Keys on the message list: ↑ ↓ select, and the selected message's R, E, +, Delete.
    fn message_key(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = e.keystroke.key.as_str();
        let msgs = self.open_messages();
        if msgs.is_empty() || e.keystroke.modifiers.control || e.keystroke.modifiers.platform {
            return;
        }
        let at = self
            .selected_key
            .as_ref()
            .and_then(|s| msgs.iter().position(|m| &m.key == s));
        let next = match k {
            "up" => Some(at.map_or(msgs.len() - 1, |a| a.saturating_sub(1))),
            "down" => Some(at.map_or(msgs.len() - 1, |a| (a + 1).min(msgs.len() - 1))),
            _ => None,
        };
        if let Some(n) = next {
            let id = msgs[n].id.clone();
            self.selected_key = Some(msgs[n].key.clone());
            if let Some(id) = id {
                self.jump_to(&id, cx);
            }
            cx.stop_propagation();
            return;
        }
        let Some(key) = self.selected_key.clone() else { return };
        let Some(a) = tools::action_of_key(k) else { return };
        let other = false;
        let allowed = self
            .message(&key)
            .is_some_and(|m| tools::actions(m, self.am_admin(), other, self.is_saved(m)).contains(&a));
        if allowed {
            self.act(a, &key, window.mouse_position(), window, cx);
            cx.stop_propagation();
        }
    }
}

/// A row to pick in a dialog's list.
fn pick_row(id: impl Into<gpui::ElementId>, label: String) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .focusable()
        .tab_stop(true)
        .px_2()
        .py_1()
        .rounded(gpui::rems(4. / 16.))
        .hover(|s| s.bg(rgb(pal().row)))
        .child(label)
}

impl Shell {
    /// The jam room posts "Share this spot" into the text channel on screen (#1194).
    pub(super) fn tell_jam_channel(&self, cx: &mut Context<Self>) {
        let name = self.chat.channels.get(self.channel).map(|c| c.name.clone());
        self.jam.update(cx, |j, _| j.text_channel = name);
    }
}

#[cfg(test)]
mod tests {
    use super::typing_text;

    #[test]
    fn says_who_is_typing() {
        assert_eq!(typing_text(&[]), None);
        assert_eq!(typing_text(&["Ann".into()]).as_deref(), Some("Ann is typing…"));
        assert_eq!(
            typing_text(&["Ann".into(), "Bob".into()]).as_deref(),
            Some("Ann and Bob are typing…")
        );
        assert_eq!(
            typing_text(&["a".into(), "b".into(), "c".into()]).as_deref(),
            Some("Several people are typing…")
        );
    }
}
