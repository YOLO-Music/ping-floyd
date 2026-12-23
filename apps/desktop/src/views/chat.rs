//! The open channel's messages (today's chat.ts and message-actions.ts): the welcome row, date lines, the New line,
//! bylines grouped as today, each message's tools bar and menu (react, reply, forward, copy, pin, edit, delete),
//! replies' quotes, polls, the jump pill and the New bar. Rows are a `gpui::list`: only the visible ones are built.
mod row;
pub(in crate::views) mod select;
use row::render_row;
pub(super) use row::{card_parts, channel_start, message_head, poll_card, rainbow};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use crate::widgets::motion::{self, T_2, T_3};
use crate::widgets::tokens::{self as t, u};
use crate::widgets::{Enter, Motion as _};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, ClipboardItem, Context, Entity, Focusable, Instant,
    InteractiveElement, IntoElement, ListAlignment, ListState, MouseButton, ParentElement, Pixels, Point, Role,
    SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, div, list, prelude::FluentBuilder as _, px,
    rgb, rgba,
};
use pf_core::chat::look::{self, Row};
use pf_core::chat::tools::{self, Action};
use pf_core::{ChatVm, Command, Delivery, MessageVm, PollVm};
use pf_proto::{Ms, MsgId, Reply, Src};

use super::people::now_ms;
use super::{Shell, pal, time};
use crate::widgets::{Editor, MenuItem, editor};

/// How long a jumped-to message stays lit.
const FLASH: Duration = Duration::from_secs(2);

/// What moves in the chat.
#[derive(Default)]
pub(super) struct ChatFx {
    /// Messages that just came in (never history), by key: they rise in.
    arrived: Vec<(String, Instant)>,
    /// The message jumped to, and when.
    flash: Option<(String, Instant)>,
    /// Your last reaction (message key, emoji), which pops as it comes back.
    popped: Option<(String, String, Instant)>,
    /// The dragged selection.
    pub(in crate::views) select: select::Sel,
}

/// Said within the last minute: it arrived, it isn't history (the server's clock and ours may differ a little).
fn just_said(ts: u64, now: u64) -> bool {
    now.abs_diff(ts) < 60_000
}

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
    /// The message ↑ brought back into the box.
    recalled: Option<String>,
    arrived: Vec<String>,
    flash: Option<(String, Instant)>,
    popped: Option<(String, String)>,
    select: select::Sel,
}

/// Today's `.messages li.notice`: the last line in the chat, 6px under the last message.
fn chat_note(note: gpui::SharedString) -> impl IntoElement {
    div()
        .id("chat-note")
        .role(Role::Status)
        .aria_label(note.clone())
        .mx(t::S_4)
        .mt(t::u(6.))
        .py(t::u(2.))
        .pl(t::u(10.))
        .border_l_2()
        .border_color(gpui::rgba(pal().line_2))
        .text_color(rgb(pal().muted))
        .text_size(t::FS_MD)
        .child(note)
}

/// The list state for a channel's rows: bottom-aligned, following new messages while at the bottom.
pub(super) fn new_list() -> ListState {
    let l = ListState::new(0, ListAlignment::Top, px(400.));
    l.set_follow_mode(gpui::FollowMode::Tail);
    l
}

/// The line under a chat's messages saying who is typing, behind three breathing dots; empty, it keeps its height.
/// The song's chat draws it too.
pub(super) fn typing_line(names: &[String]) -> gpui::Stateful<gpui::Div> {
    let p = pal();
    div()
        .id("typing")
        .role(Role::Status)
        .h(u(18.))
        .flex()
        .items_center()
        .gap(t::S_1)
        .px(t::S_1)
        .text_size(t::FS_SM)
        .text_color(rgb(p.muted))
        .when_some(typing_text(names), |d, text| {
            let dots = div().child("•••").with_animation(
                "typing-dots",
                Animation::new(Duration::from_millis(1200)).repeat(),
                // .6 s each way (`alternate`)
                |d, x| {
                    let x = motion::held_loop(x, Duration::from_millis(1200));
                    // CSS `ease-in-out`
                    d.opacity(motion::Ease::css(0.42, 0., 0.58, 1.).at(1. - (2. * x - 1.).abs()))
                },
            );
            // the names stand out; "Several people" is not a name
            let bold = names.iter().filter(|_| names.len() < 3).filter_map(|n| {
                let at = text.find(n.as_str())?;
                let style = gpui::HighlightStyle {
                    color: Some(rgb(p.text).into()),
                    font_weight: Some(gpui::FontWeight::SEMIBOLD),
                    ..Default::default()
                };
                Some((at..at + n.len(), style))
            });
            let mut bold: Vec<_> = bold.collect();
            bold.sort_by_key(|(r, _)| r.start);
            bold.dedup_by(|b, a| b.0.start < a.0.end);
            d.debug_selector(|| "typing-line".into())
                .aria_label(text.clone())
                .child(dots)
                .child(gpui::StyledText::new(text.clone()).with_highlights(bold))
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
    pub(super) fn relayout(&mut self, same_channel: bool, cx: &gpui::App) {
        let rows = look::rows(self.open_messages(), self.new_since.as_ref(), self.offset_ms);
        let old = self.rows.len();
        if same_channel && rows.len() >= old && rows[..old] == self.rows[..] {
            if rows.len() > old {
                let (now, clock) = (now_ms(), motion::now(cx));
                self.chat_fx.arrived.retain(|(_, at)| clock.duration_since(*at) < T_3);
                let fresh: Vec<_> = rows[old..]
                    .iter()
                    .filter_map(|r| match r {
                        Row::Message { index, .. } => self.open_messages().get(*index),
                        _ => None,
                    })
                    .filter(|m| just_said(m.ts.0, now))
                    .map(|m| (m.key.clone(), clock))
                    .collect();
                self.chat_fx.arrived.extend(fresh);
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
        self.chat_note = None;
        self.unread_held = None;
        self.tell_jam_channel(cx);
        self.selected_key = None;
        self.hovered = None;
        self.editing = None;
        self.chat_fx.select.clear();
        self.reply = None;
        self.new_since = self
            .chat
            .channels
            .get(i)
            .filter(|c| c.unread > 0)
            .map(|c| c.read.clone());
        self.relayout(false, cx);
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

    pub(super) fn react(&mut self, key: &str, emoji: &str, cx: &gpui::App) {
        let Some((channel, m)) = self.open_name().zip(self.message(key).cloned()) else {
            return;
        };
        let Some(id) = m.id else { return };
        if !m.reactions.iter().any(|r| r.emoji == emoji && r.mine) {
            self.chat_fx.popped = Some((key.to_owned(), emoji.to_owned(), motion::now(cx)));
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
                            t.update(cx, |s, cx| s.react(&k, &e, cx)).ok();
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
        let mut items = tools::actions(&m, self.am_admin(), other, saved)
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
                item = item.icon(match a {
                    Action::React => "smile-plus",
                    Action::Reply => "reply",
                    Action::Forward => "forward",
                    Action::CopyText => "copy",
                    Action::CopyLink => "link",
                    Action::MarkUnread => "mail",
                    Action::Message => "message-circle",
                    Action::Pin => "pin",
                    Action::Unpin => "pin-off",
                    Action::Save => "bookmark",
                    Action::Unsave => "bookmark-x",
                    Action::Edit => "pencil",
                    Action::Delete => "trash-2",
                });
                if let Some(h) = a.key() {
                    item = item.hint(h);
                }
                if a == Action::Delete {
                    item = item.danger();
                }
                item
            })
            .collect::<Vec<_>>();
        if let Some(i) = items.iter().position(|i| i.danger) {
            items.insert(i, MenuItem::separator());
        }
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
                s.modal_wide = Some(480.);
                // 6px between rows, and the 3px today's `li` adds under its button
                let mut col = div().flex().flex_col().gap(u(9.));
                for (i, c) in s.chat.channels.iter().enumerate() {
                    let (src, channel) = (src.clone(), c.name.clone());
                    col = col.child(
                        card_row(("fwd-ch", i), format!("#{}", c.name))
                            .child(format!("#{}", c.name))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.send_command(Command::Forward {
                                    channel: channel.clone(),
                                    src: src.clone(),
                                });
                                s.close_modal(w, cx);
                            })),
                    );
                }
                for (i, d) in s.chat.dms.iter().filter(|d| !d.gone).enumerate() {
                    let (src, to) = (src.clone(), d.with.clone());
                    col = col.child(
                        card_row(("fwd-dm", i), format!("@{}", d.name))
                            .child(format!("@{}", d.name))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.send_command(Command::ForwardDm {
                                    to: to.clone(),
                                    src: src.clone(),
                                });
                                s.close_modal(w, cx);
                            })),
                    );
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
                s.modal_wide = Some(480.); // `.pins-dialog`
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
                    let text = tools::untagged(&p.text).to_owned(); // whole, its lines kept (`.pin-item span`)
                    col = col.child(
                        card_row(("pin", i), format!("{}: {text}", p.name))
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(t::S_2)
                                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(p.name.clone()))
                                    .child(
                                        div()
                                            .text_size(t::FS_SM)
                                            .text_color(rgb(pal().muted))
                                            .child(super::time::dated(&p.ts, true)),
                                    ),
                            )
                            .child(div().mt(u(2.)).child(text))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.close_modal(w, cx);
                                if let Some(id) = &id {
                                    s.jump_to(id, cx);
                                }
                            })),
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
        self.reveal(id, cx);
        let Some(key) = self.selected_key.clone() else { return };
        self.chat_fx.flash = Some((key, motion::now(cx)));
        // with reduced motion nothing else draws again when its time is up
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FLASH).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    /// Scrolls to it and selects it, without the flash (↑ and ↓).
    fn reveal(&mut self, id: &MsgId, cx: &mut Context<Self>) {
        let msgs = self.open_messages();
        let Some(index) = msgs.iter().position(|m| m.id.as_ref() == Some(id)) else {
            self.notice = Some("That message isn't loaded here.".into());
            self.selected_key = None;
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
            recalled: self.compose.recalled(),
            arrived: (self.chat_fx.arrived.iter())
                .filter(|(_, at)| motion::now(cx).duration_since(*at) < T_3)
                .map(|(k, _)| k.clone())
                .collect(),
            flash: self.chat_fx.flash.clone(),
            popped: (self.chat_fx.popped.as_ref())
                .filter(|(.., at)| motion::now(cx).duration_since(*at) < FLASH)
                .map(|(k, e, _)| (k.clone(), e.clone())),
            select: self.chat_fx.select.clone(),
        });
        // a scrollbar that stays takes room beside the rows, once there is more than the list shows
        let room = crate::widgets::gutter(cx);
        let more = |l: &gpui::ListState| l.max_offset_for_scrollbar().y > px(0.);
        let (over, list_state, this) = (more(&self.list), self.list.clone(), cx.weak_entity());
        let (note, count) = (self.chat_note.clone(), self.rows.len());
        let messages = list(self.list.clone(), move |i, w, cx| {
            let mut row = render_row(&ctx, i, w, cx);
            if let Some(note) = note.clone().filter(|_| i + 1 == count) {
                row = div().child(row).child(chat_note(note)).into_any_element();
            }
            if room == 0. {
                return row;
            }
            let (list_state, this) = (list_state.clone(), this.clone());
            // after this draw, not on a next frame: that would ask for frames for ever
            w.defer(cx, move |_, cx| {
                if more(&list_state) != over {
                    this.update(cx, |_, cx| cx.notify()).ok();
                }
            });
            div().pr(px(if over { room } else { 0. })).child(row).into_any_element()
        })
        .size_full()
        .pt(t::S_2)
        .pb(t::S_4)
        .into_any_element();
        let messages = crate::widgets::scroll_list("chat-bar", &self.list, messages);
        let (chat, channel, scroll) = (self.chat.clone(), self.channel, self.list.clone());
        let place = move |key: &str| {
            let ms = &chat.channels.get(channel)?.messages;
            ms.iter().position(|m| m.key == key)
        };
        let messages = (self.chat_fx.select).area(place, move |by| scroll.scroll_by(by), messages.into_any_element());
        // `#messages { animation: pf-fade }` runs when the room shows; another channel just replaces the rows
        let messages = div()
            .id("list")
            .size_full()
            .child(messages)
            .enter(Enter::FADE, T_2)
            .into_any_element();
        // files dropped on the chat are sent (files.ts: on the window)
        let mut col = Self::drop_target(div().flex_1().min_h(px(0.)).flex().flex_col().relative(), cx);
        // the list, and what floats over its bottom edge: the typing line and the jump pill
        let mut area = div().flex_1().min_h(px(0.)).flex().flex_col().relative().child(
            div()
                .id("messages")
                .role(Role::List)
                .aria_label("Messages")
                .track_focus(&self.messages_focus)
                .on_key_down(cx.listener(|s, e: &gpui::KeyDownEvent, w, cx| s.message_key(e, w, cx)))
                .flex_1()
                .min_h(px(0.))
                // on a parent of the list: its own text style never reaches its rows
                .when_some(self.chat_font(), gpui::Styled::font_family)
                .child(messages),
        );
        let typing = self.chat.channels.get(self.channel).map_or(&[][..], |c| &c.typing);
        if !typing.is_empty() {
            area = area.child(
                div()
                    .absolute()
                    .left(t::S_4)
                    .bottom(px(1.))
                    .bg(rgb(pal().bg))
                    .child(typing_line(typing)),
            );
        }
        if !self.list.is_following_tail() && !self.rows.is_empty() {
            area = area.child(self.jump_pill(cx));
        }
        area = area.children(self.new_bar(cx));
        col = col.group("chat-drop").child(area);
        // files on their way to the room's storage (files.ts `storeFile`)
        for card in self.upload_cards() {
            col = col.child(div().px(t::S_4).child(card));
        }
        if let Some(r) = &self.reply {
            col = col.child(reply_bar(
                &r.name,
                cx.listener(|s, _, _, cx| {
                    s.reply = None;
                    cx.notify();
                }),
            ));
        }
        let into = (self.chat.channels.get(self.channel)).map_or_else(String::new, |c| c.name.clone());
        col.child(drop_overlay(&into)).into_any_element()
    }

    /// "Jump to present", or how many came in meanwhile.
    fn jump_pill(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal();
        let text = look::jump_text(self.below);
        crate::widgets::a11y::focus_ring(div().id("jump"))
            .role(Role::Button)
            // its text says how many are new
            .aria_label(text.clone())
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .absolute()
            .right(t::S_5)
            .bottom(t::S_2)
            .occlude()
            .flex()
            .items_center()
            .gap(u(6.))
            .py(u(6.))
            .pl(u(10.))
            .pr(t::S_4)
            .rounded_full()
            .bg(rgb(p.accent))
            .text_color(rgb(p.on_accent))
            .text_size(t::FS_MD)
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .shadow(t::elev_2())
            .child(crate::widgets::icon("arrow-down", 16., rgb(p.on_accent)))
            .child(text)
            .hover_ease(move |s| s.bg(rgb(crate::palette::brightness(p.accent, 1.1))))
            .enter(Enter::Settle, T_2)
            .on_click(cx.listener(|s, _, _, cx| {
                s.list.scroll_to_end();
                s.list.set_follow_mode(gpui::FollowMode::Tail);
                s.below = 0;
                s.focus = Some(super::Focus::Message);
                s.mark_read();
                cx.notify();
            }))
    }

    /// "N new messages since …" while the New line is above the view: a bar over the messages' top.
    fn new_bar(&self, cx: &mut Context<Self>) -> Option<crate::widgets::motion::Eased> {
        let at = self.rows.iter().position(|r| *r == Row::New)?;
        if self.list.logical_scroll_top().item_ix <= at {
            return None;
        }
        let since = self.new_since.clone()?;
        let (n, first) = look::unseen(self.open_messages(), &since);
        let first = first?;
        let today = time::long_date(&first) == time::long_date(&Ms(now_ms()));
        let when = if today { time::clock(&first) } else { time::full(&first) };
        let p = pal();
        let part = |id: &'static str, label: &'static str| {
            crate::widgets::a11y::focus_ring(div().id(id))
                .role(Role::Button)
                .aria_label(label)
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .px(t::S_3)
                .py(t::S_1)
                .hover_ease(|s| s.bg(rgba(0xffff_ff24)))
        };
        Some(
            div()
                .id("new-bar")
                .absolute()
                .top_0()
                .left(t::S_4)
                .right(t::S_4)
                .occlude()
                .flex()
                .rounded_b(t::R_MD)
                .overflow_hidden()
                .bg(rgb(p.accent))
                .text_color(rgb(p.on_accent))
                .text_size(t::FS_MD)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .shadow(t::elev_2())
                .child(
                    part("new-jump", "Jump to the New line")
                        .flex_1()
                        .min_w(px(0.))
                        .child(look::new_since(n, &when))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.list.scroll_to_reveal_item(at);
                            cx.notify();
                        })),
                )
                .child(
                    part("new-read", "Mark as read")
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(u(6.))
                        .child("Mark as read")
                        .child(crate::widgets::icon("check", 16., rgb(p.on_accent)))
                        .on_click(cx.listener(|s, _, _, cx| {
                            if let Some(c) = s.open_name() {
                                s.send_command(Command::MarkRead { channel: c });
                            }
                            s.new_since = None;
                            s.relayout(true, cx);
                            cx.notify();
                        })),
                )
                .enter(Enter::Settle, T_2),
        )
    }

    /// The selected text, as it's copied.
    pub(super) fn selection(&self, cx: &App) -> Option<String> {
        let msgs = self.open_messages();
        let rich = self.compose.rich.read(cx);
        let cont = |i| self.rows.contains(&Row::Message { index: i, cont: true });
        self.chat_fx.select.text(|i| {
            msgs.get(i)
                .map_or_else(Vec::new, |m| row::parts(m, cont(i), &self.chat, &self.people, rich))
        })
    }

    /// Cmd/Ctrl+C copies what's selected; whether the key was that one.
    pub(super) fn copy_key(&mut self, e: &gpui::KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let mods = &e.keystroke.modifiers;
        if e.keystroke.key != "c" || !mods.secondary(cx) || mods.alt {
            return false;
        }
        let dm = self.inbox.shown.then(|| self.inbox.open.clone()).flatten();
        let text = match &dm {
            Some(k) => self.dm_selection(k, cx),
            None => self.selection(cx),
        };
        if let Some(text) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            cx.stop_propagation();
        }
        true
    }

    /// Keys on the message list: ↑ ↓ select, and the selected message's R, E, +, Delete.
    fn message_key(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = e.keystroke.key.as_str();
        if self.copy_key(e, cx) {
            return;
        }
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
                self.reveal(&id, cx);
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

/// "Replying to …" joined onto the message box's top. The song's chat could draw it too.
fn reply_bar(name: &str, cancel: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
    let p = pal();
    let text = format!("Replying to {name}");
    let bold = gpui::HighlightStyle {
        color: Some(rgb(p.text).into()),
        font_weight: Some(gpui::FontWeight::BOLD),
        ..Default::default()
    };
    div()
        .id("reply-bar")
        .flex()
        .items_center()
        .gap(t::S_1)
        .mx(t::S_4)
        .py(t::S_1)
        .pr(t::S_1)
        .pl(t::S_3)
        .rounded_t(t::R_MD)
        .bg(rgb(p.panel))
        .text_size(t::FS_MD)
        .text_color(rgb(p.muted))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .child(gpui::StyledText::new(text.clone()).with_highlights([("Replying to ".len()..text.len(), bold)])),
        )
        .child(
            crate::widgets::button::face_btn("reply-x", "Cancel reply", false)
                .rounded(t::R_MD)
                .child(crate::widgets::icon("x", 16., rgb(p.muted)))
                .on_click(cancel),
        )
        .enter(Enter::Settle, T_2)
}

/// Today's pinned message and search result: a card that tints on hover.
pub(super) fn card_row(id: impl Into<gpui::ElementId>, label: String) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .px(u(10.))
        .py(t::S_2)
        .rounded(t::R_MD)
        .bg(rgb(pal().panel))
        .shadow(t::elev_1())
        .hover(|s| s.bg(rgb(pal().raised_hover)))
}

/// Today's "Drop to send it in X", over the chat while a file is dragged onto it.
fn drop_overlay(channel: &str) -> gpui::Div {
    let p = pal();
    div()
        .absolute()
        .top(u(8.))
        .bottom(u(8.))
        .left(u(8.))
        .right(u(8.))
        .invisible()
        .group_drag_over::<gpui::ExternalPaths>("chat-drop", gpui::Styled::visible)
        .flex()
        .items_center()
        .justify_center()
        .p(t::S_5)
        .rounded(t::R_LG)
        .border_2()
        .border_dashed()
        .border_color(rgb(p.accent))
        .bg(gpui::rgba((p.deep << 8) | 0xe6))
        .text_size(u(18.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(format!("Drop to send it in #{channel}"))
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
    fn only_what_was_just_said_rises_in() {
        assert!(super::just_said(100_000, 100_500));
        assert!(super::just_said(100_500, 100_000), "a clock a little ahead");
        assert!(!super::just_said(100_000, 200_000), "history");
    }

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
