//! The open channel's messages (today's chat.ts and message-actions.ts): the welcome row, date lines, the New line,
//! bylines grouped as today, each message's tools bar and menu (react, reply, forward, copy, pin, edit, delete),
//! replies' quotes, polls, the jump pill and the New bar. Rows are a `gpui::list`: only the visible ones are built.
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
}

/// The list state for a channel's rows: bottom-aligned, following new messages while at the bottom.
pub(super) fn new_list() -> ListState {
    let l = ListState::new(0, ListAlignment::Bottom, px(400.));
    l.set_follow_mode(gpui::FollowMode::Tail);
    l
}

/// "Ann is typing…" under the list.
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
            && !self.notify_ui.main_away()
            && self.channel_shown()
            && self.list.is_following_tail()
        {
            self.send_command(Command::MarkRead {
                channel: c.name.clone(),
            });
        }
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
        if let Err(e) = serde_json::to_string(&self.react_use).map(|s| std::fs::write(file, s)) {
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
            Action::Delete => self.ask_delete(channel, id, window, cx),
            Action::Forward => self.forward_dialog(Src { channel, id }, window, cx),
            Action::CopyText => cx.write_to_clipboard(ClipboardItem::new_string(tools::quote_text(&m.text))),
            Action::CopyLink => cx.write_to_clipboard(ClipboardItem::new_string(tools::link_of(&channel, &id))),
            Action::MarkUnread => self.send_command(Command::MarkUnread { channel, id }),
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

    fn ask_delete(&mut self, channel: String, id: MsgId, window: &mut Window, cx: &mut Context<Self>) {
        self.open_modal(
            "Delete this message?",
            move |_, _, cx| {
                let (channel, id) = (channel.clone(), id.clone());
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        crate::widgets::button::quiet("cancel", "Cancel")
                            .on_click(cx.listener(|s, _, w, cx| s.close_modal(w, cx))),
                    )
                    .child(crate::widgets::button::danger("delete", "Delete").on_click(cx.listener(
                        move |s, _, w, cx| {
                            s.send_command(Command::Delete {
                                channel: channel.clone(),
                                id: id.clone(),
                            });
                            s.close_modal(w, cx);
                        },
                    )))
                    .into_any_element()
            },
            window,
            cx,
        );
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
                    .child(line),
            );
        }
        let typing = self
            .chat
            .channels
            .get(self.channel)
            .and_then(|c| typing_text(&c.typing));
        col = col.child(
            div()
                .id("typing")
                .role(Role::Status)
                .h(gpui::rems(18. / 16.))
                .text_size(gpui::rems(12. / 16.))
                .text_color(rgb(pal().muted))
                .children(typing),
        );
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

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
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

fn divider(id: impl Into<gpui::ElementId>, text: String, color: u32) -> AnyElement {
    let line = if color == pal().error { color } else { super::pal().row }; // the New line is red throughout
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(text.clone())
        .w_full()
        .flex()
        .items_center()
        .gap_2()
        .px_4()
        .py_1()
        .text_size(gpui::rems(12. / 16.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(color))
        .child(div().flex_1().h(gpui::rems(1. / 16.)).bg(rgb(line)))
        .child(text)
        .child(div().flex_1().h(gpui::rems(1. / 16.)).bg(rgb(line)))
        .into_any_element()
}

fn render_row(ctx: &Rc<RowCtx>, i: usize, window: &mut Window, cx: &mut App) -> AnyElement {
    let Some(ch) = ctx.chat.channels.get(ctx.channel) else {
        return div().into_any_element();
    };
    match ctx.rows.get(i) {
        Some(Row::Start) => div()
            .id("channel-start")
            .p_4()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .size(gpui::rems(68. / 16.))
                    .mb_2()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(super::pal().row))
                    .child(crate::widgets::icon("hash", 40., rgb(super::pal().text))),
            )
            .child(
                div()
                    .text_size(gpui::rems(28. / 16.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(format!("Welcome to #{}!", ch.name)),
            )
            .child(
                div()
                    .text_color(rgb(pal().muted))
                    .child(format!("This is the start of the #{} channel.", ch.name)),
            )
            .into_any_element(),
        Some(Row::Day(ts)) => divider(("day", i), time::long_date(ts), pal().muted),
        Some(Row::New) => divider("new-line", "New".into(), pal().error),
        Some(Row::Message { index, cont }) => ch.messages.get(*index).map_or_else(
            || div().into_any_element(),
            |m| message_row(ctx, &ch.name, m, *cont, window, cx),
        ),
        None => div().into_any_element(),
    }
}

#[allow(clippy::too_many_lines)] // one row's parts in reading order; splitting it only moves the lines
fn message_row(
    ctx: &Rc<RowCtx>,
    channel: &str,
    m: &MessageVm,
    cont: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let key = m.key.clone();
    let lit = ctx.selected.as_deref() == Some(&key);
    let hovered = ctx.hovered.as_deref() == Some(&key);
    let this = ctx.this.clone();
    let mut row = div()
        .id(SharedString::from(format!("msg-{key}")))
        .role(Role::ListItem)
        .aria_label(SharedString::from(format!(
            "{}: {}",
            m.name,
            pf_core::chat::tools::untagged(&m.text)
        )))
        .relative()
        // the whole width: the hover band and its toolbar don't depend on how long the text is
        .w_full()
        .pl(gpui::rems(72. / 16.))
        .pr_4()
        .pt(px(if cont { 1. } else { 16. }))
        .pb(gpui::rems(1. / 16.))
        .flex()
        .flex_col()
        .when(lit || hovered, |d| d.bg(rgb(pal().hover)))
        .on_hover({
            let (t, k) = (this.clone(), key.clone());
            move |on, _, cx| {
                t.update(cx, |s, cx| {
                    if *on {
                        s.hovered = Some(k.clone());
                    } else if s.hovered.as_deref() == Some(&k) {
                        s.hovered = None;
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .on_mouse_down(MouseButton::Right, {
            let (t, k) = (this.clone(), key.clone());
            move |e, w, cx| {
                t.update(cx, |s, cx| s.message_menu(&k, e.position, w, cx)).ok();
            }
        })
        .on_click({
            let (t, k, channel, id) = (this.clone(), key.clone(), channel.to_owned(), m.id.clone());
            move |e, w, cx| {
                t.update(cx, |s, cx| {
                    // Alt + click marks the channel unread from here, as today
                    if e.modifiers().alt
                        && let Some(id) = id.clone()
                    {
                        s.send_command(Command::MarkUnread {
                            channel: channel.clone(),
                            id,
                        });
                    }
                    s.selected_key = Some(k.clone());
                    w.focus(&s.messages_focus, cx);
                    cx.notify();
                })
                .ok();
            }
        });
    if let Some(r) = &m.reply {
        let (t, id) = (this.clone(), r.id.clone());
        row = row.child(
            div()
                .id(SharedString::from(format!("quote-{key}")))
                .role(Role::Button)
                .aria_label("Show the message this replies to")
                .text_size(gpui::rems(12. / 16.))
                .text_color(rgb(pal().muted))
                .flex()
                .gap_1()
                .child(crate::widgets::icon("reply", 12., rgb(pal().muted)))
                .child(div().min_w(px(0.)).child(format!("{}: {}", r.name, r.text)))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    t.update(cx, |s, cx| s.jump_to(&id, cx)).ok();
                }),
        );
    }
    if !cont {
        let mut by = div()
            .flex()
            .items_center()
            .gap_2()
            .child(super::people::byline(
                &ctx.people.members,
                m.from.as_ref(),
                &m.name,
                &key,
                this.clone(),
            ))
            .child(
                div()
                    .text_size(gpui::rems(12. / 16.))
                    .text_color(rgb(pal().muted))
                    .child(time::clock(&m.ts)),
            );
        if m.edited {
            by = by.child(
                div()
                    .text_size(gpui::rems(12. / 16.))
                    .text_color(rgb(pal().muted))
                    .child("(edited)"),
            );
        }
        if m.pinned {
            by = by.child(crate::widgets::icon("pin", 14., rgb(pal().muted)));
        }
        row = row.child(by);
    }
    if let Some(f) = &m.fwd {
        row = row.child(
            div()
                .text_size(gpui::rems(12. / 16.))
                .text_color(rgb(pal().muted))
                .child(format!("Forwarded from {} in #{}", f.name, f.channel)),
        );
    }
    if ctx.editing.as_deref() == Some(&key) {
        row = row.child(
            div()
                .on_action({
                    let t = this.clone();
                    move |_: &editor::Escape, _, cx| {
                        t.update(cx, |s, cx| {
                            s.editing = None;
                            s.focus = Some(super::Focus::Message);
                            cx.notify();
                        })
                        .ok();
                    }
                })
                .child(super::composer::format_bar(
                    "edit-format-bar",
                    &ctx.edit,
                    ctx.edit_marks,
                ))
                .child(
                    div()
                        .rounded(gpui::rems(8. / 16.))
                        .bg(rgb(super::pal().input))
                        .child(ctx.edit.clone()),
                )
                .child(
                    div()
                        .text_size(gpui::rems(12. / 16.))
                        .text_color(rgb(pal().muted))
                        .child("Enter saves, Esc cancels"),
                ),
        );
    } else {
        row = row.child(body(ctx, m, cx));
    }
    if let Some(p) = &m.poll {
        row = row.child(poll_card(&this, channel, m, p));
    }
    if let Some(r) = &m.riff {
        row = row.child(super::player::riff_card(r, &ctx.riff, &key, &this));
    }
    if let Some(f) = &m.file {
        row = row.child(super::files::file_card(m, f, &ctx.files, &this, window, cx));
    }
    if !m.reactions.is_empty() {
        let mut chips = div().flex().flex_wrap().gap_1();
        for (j, r) in m.reactions.iter().enumerate() {
            let (t, k, e) = (this.clone(), key.clone(), r.emoji.clone());
            chips = chips.child(
                div()
                    .id(SharedString::from(format!("react-{key}-{j}")))
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("{} {}", r.emoji, r.who.join(", "))))
                    .aria_toggled(r.mine.into())
                    .focusable()
                    .px_2()
                    .rounded(gpui::rems(8. / 16.))
                    .border_1()
                    .border_color(rgb(if r.mine { pal().link } else { pal().row }))
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        super::rich::emoji_picture(&ctx.rich, &r.emoji, &ctx.chat.emoji, 16., cx)
                            .unwrap_or_else(|| div().child(r.emoji.clone()).into_any_element()),
                    )
                    .child(r.who.len().to_string())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        t.update(cx, |s, _| s.react(&k, &e)).ok();
                    }),
            );
        }
        row = row.child(chips);
    }
    if m.delivery == Delivery::Failed {
        let (t, k, c) = (this.clone(), key.clone(), channel.to_owned());
        row = row.child(
            div()
                .flex()
                .gap_2()
                .text_color(rgb(pal().error))
                .child("Not sent")
                .child(super::button("retry", "Retry").on_click(move |_, _, cx| {
                    t.update(cx, |s, _| {
                        s.send_command(Command::Retry {
                            channel: c.clone(),
                            key: k.clone(),
                        });
                    })
                    .ok();
                })),
        );
    }
    if (hovered || lit) && m.id.is_some() {
        row = row.child(tools_bar(ctx, m, cx));
    }
    row.into_any_element()
}

/// The message's markdown, pictures and card (rich.rs): dimmed while pending.
fn body(ctx: &RowCtx, m: &MessageVm, cx: &mut App) -> AnyElement {
    let names: Vec<&str> = ctx.people.members.iter().map(|p| p.name.as_str()).collect();
    let me = ctx
        .people
        .members
        .iter()
        .find(|p| p.is_me)
        .map_or("", |p| p.name.as_str());
    let bc = super::rich::BodyCtx {
        chat: &ctx.chat,
        names: pf_core::chat::Names { me, members: &names },
    };
    let b = super::rich::message_body(m, &bc, &ctx.rich, cx);
    if m.delivery == Delivery::Pending {
        return div().text_color(rgb(pal().muted)).child(b).into_any_element();
    }
    b
}

fn poll_card(this: &WeakEntity<Shell>, channel: &str, m: &MessageVm, p: &PollVm) -> AnyElement {
    let total: usize = p.options.iter().map(|o| o.who.len()).sum();
    let mut card = div()
        .p_2()
        .rounded(gpui::rems(6. / 16.))
        .bg(rgb(pal().panel))
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .font_weight(gpui::FontWeight::BOLD)
                .child(format!("📊 {}", p.question)),
        );
    for (i, o) in p.options.iter().enumerate() {
        let n = o.who.len();
        let pct = if total == 0 { 0. } else { n as f32 / total as f32 };
        let i32_ = u32::try_from(i).unwrap_or(0);
        let mine = p.my_vote == Some(i32_);
        let (t, channel, id) = (this.clone(), channel.to_owned(), m.id.clone());
        let mut opt = div()
            .id(SharedString::from(format!("poll-{}-{i}", m.key)))
            .role(Role::Button)
            .aria_label(SharedString::from(format!("{} {n}", o.text)))
            .aria_toggled(mine.into())
            .focusable()
            .relative()
            .px_2()
            .py_1()
            .rounded(gpui::rems(4. / 16.))
            .border_1()
            .border_color(rgb(if mine { pal().link } else { pal().row }))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .h_full()
                    .w(gpui::relative(pct))
                    .bg(rgb(pal().row)),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .child(div().flex_1().child(o.text.clone()))
                    .child(n.to_string()),
            );
        if !p.closed {
            opt = opt.on_click(move |_, _, cx| {
                cx.stop_propagation();
                if let Some(id) = id.clone() {
                    t.update(cx, |s, _| {
                        s.send_command(Command::Vote {
                            channel: channel.clone(),
                            id,
                            option: if mine { None } else { Some(i32_) },
                        });
                    })
                    .ok();
                }
            });
        }
        card = card.child(opt);
    }
    let foot = if p.closed {
        "Poll closed".to_string()
    } else if let Some(e) = &p.ends {
        format!("Closes {}", time::full(e))
    } else {
        format!("{total} vote{}", if total == 1 { "" } else { "s" })
    };
    card.child(
        div()
            .text_size(gpui::rems(12. / 16.))
            .text_color(rgb(pal().muted))
            .child(foot),
    )
    .into_any_element()
}

/// The bar over a hovered or selected message: your three reactions, add one, Reply, Edit (else Forward), ⋯ More.
fn tools_bar(ctx: &Rc<RowCtx>, m: &MessageVm, _cx: &mut App) -> AnyElement {
    let key = m.key.clone();
    let theme = super::pal();
    let glyph = |n: &'static str| crate::widgets::icon(n, 18., rgb(theme.muted)).into_any_element();
    let tool = |id: String, label: String, face: AnyElement, a: Option<Action>, emoji: Option<String>| {
        let (t, k) = (ctx.this.clone(), key.clone());
        div()
            .id(SharedString::from(id))
            .role(Role::Button)
            .aria_label(SharedString::from(label))
            .focusable()
            .size(gpui::rems(32. / 16.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(gpui::rems(4. / 16.))
            .hover(move |s| s.bg(rgb(theme.row)))
            .child(face)
            .on_click(move |e, w, cx| {
                cx.stop_propagation();
                let at = e.position();
                t.update(cx, |s, cx| match (&emoji, a) {
                    (Some(em), _) => s.react(&k, em),
                    (None, Some(a)) => s.act(a, &k, at, w, cx),
                    (None, None) => s.message_menu(&k, at, w, cx),
                })
                .ok();
            })
    };
    let mut bar = div()
        .absolute()
        .top(gpui::rems(-16. / 16.))
        .right(gpui::rems(1.))
        .flex()
        .p(gpui::rems(2. / 16.))
        .rounded(gpui::rems(8. / 16.))
        .bg(rgb(theme.bg))
        .border_1()
        .border_color(rgb(theme.row));
    for (j, e) in ctx.top.iter().enumerate() {
        bar = bar.child(tool(
            format!("t-{key}-{j}"),
            format!("React {e}"),
            e.clone().into_any_element(),
            None,
            Some(e.clone()),
        ));
    }
    bar = bar
        .child(tool(
            format!("t-{key}-add"),
            "Add reaction (+)".into(),
            glyph("smile-plus"),
            Some(Action::React),
            None,
        ))
        .child(tool(
            format!("t-{key}-reply"),
            "Reply (R)".into(),
            glyph("reply"),
            Some(Action::Reply),
            None,
        ));
    if tools::editable(m) {
        bar = bar.child(tool(
            format!("t-{key}-edit"),
            "Edit (E)".into(),
            glyph("pencil"),
            Some(Action::Edit),
            None,
        ));
    } else if m.file.is_none() {
        bar = bar.child(tool(
            format!("t-{key}-fwd"),
            "Forward".into(),
            glyph("forward"),
            Some(Action::Forward),
            None,
        ));
    }
    bar.child(tool(
        format!("t-{key}-more"),
        "More".into(),
        glyph("ellipsis"),
        None,
        None,
    ))
    .into_any_element()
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
