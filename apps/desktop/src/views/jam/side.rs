//! The jam room's side panel (#1167, #1168): the song's own chat (replies, reactions, edits, pins, unread), and the jam
//! voice button (#1165). The chat is the room's text channel `jam:<song id>`; the core keeps it in `ChatVm.songs`.

use gpui::{
    AppContext as _, Context, InteractiveElement, IntoElement, ParentElement, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Toggled, Window, div, prelude::*, rgb,
};
use pf_core::Command;
use pf_core::chat::tools::Action;
use pf_core::{ChannelVm, ChatVm, MessageVm};
use pf_proto::{MsgId, Reply};

use super::keys::Copy;
use super::{JamView, btn, u};
use crate::palette::pal;
use crate::views::chat::card_parts;
use crate::views::chat::select::{Part, Sel, seg, words};
use crate::views::chat::{poll_card, typing_line};
use crate::views::composer::TypingNote;
use crate::widgets::button::tool_btn;
use crate::widgets::{MenuItem, TextInput};

/// What fills the panel beside the tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Side {
    #[default]
    None,
    Chat,
    Notes,
}

/// What the message box is doing: sending, answering a message, or changing one of ours.
#[derive(Debug, Clone, Default)]
pub(super) enum Compose {
    #[default]
    New,
    Reply(Reply),
    Edit(MsgId),
}

/// The song chat's state in the view.
pub(super) struct SongChat {
    pub chat: ChatVm,
    pub input: gpui::Entity<TextInput>,
    pub compose: Compose,
    pub picked: Option<MsgId>,
    /// The chat you marked unread while looking at it: not read on sight again until you leave.
    pub held: Option<String>,
    typing: TypingNote,
    pub scroll: ScrollHandle,
    /// The messages' selected text, and the focus its copy key needs.
    select: Sel,
    focus: gpui::FocusHandle,
    /// The last message we scrolled to, so a new one (not a redraw) moves the list.
    pub scrolled: Option<usize>,
    /// The messages that set off the party: a rainbow behind each (the shell says which).
    pub rainbows: Vec<MsgId>,
}

/// A song row's right-click.
type OnRight = Box<dyn Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App)>;

const QUICK: [&str; 5] = ["👍", "❤️", "😂", "🔥", "🎸"];

impl SongChat {
    pub fn new(cx: &mut Context<JamView>) -> Self {
        let me = cx.weak_entity();
        let typing = me.clone();
        let input = cx.new(|cx| {
            let input = TextInput::new("Song chat message", "Message the song", cx).on_change(move |t, _, cx| {
                typing.update(cx, |s, _| s.chat_typed(t)).ok();
            });
            input.on_submit(move |t, _, cx| {
                let t = t.to_owned();
                me.update(cx, |s, cx| s.chat_submit(&t, cx)).ok();
            })
        });
        Self {
            chat: ChatVm::default(),
            input,
            compose: Compose::New,
            picked: None,
            held: None,
            typing: TypingNote::default(),
            scroll: ScrollHandle::new(),
            select: Sel::default(),
            focus: cx.focus_handle(),
            scrolled: None,
            rainbows: Vec::new(),
        }
    }
}

/// The room's own line, as drawn and copied.
fn system_line(m: &MessageVm) -> String {
    format!("{}  {}", m.text, crate::views::time::clock(&m.ts))
}

/// A reply's quoted line, as drawn and copied.
fn reply_line(r: &Reply) -> String {
    format!("{}: {}", r.name, r.text.chars().take(80).collect::<String>())
}

/// A message as it's copied: what its row draws, in that order.
fn song_parts(m: &MessageVm) -> Vec<Part> {
    if m.system {
        return vec![Part::new(seg::BODY, system_line(m))];
    }
    let mut out = vec![
        Part::new(seg::NAME, m.name.clone()),
        Part::new(seg::TIME, crate::views::time::clock(&m.ts)).glued(""),
    ];
    if m.edited {
        out.push(Part::new(seg::EDITED, "(edited)").glued(""));
    }
    if let Some(r) = &m.reply {
        out.push(Part::new(seg::FWD, reply_line(r)));
    }
    if m.poll.is_none() {
        out.push(Part::new(seg::BODY, split_spots(&m.text).0));
    }
    card_parts(m, &mut out);
    out
}

impl JamView {
    /// The open song's chat, if the room has sent it.
    fn song_channel(&self) -> Option<&ChannelVm> {
        let id = self.song_id.as_deref()?;
        let name = format!("jam:{id}");
        self.sc.chat.songs.iter().find(|c| c.name == name)
    }

    /// Song `id`'s chat as the list shows it: messages since you read it, and those @mentioning you (none while
    /// it's muted: today's "a muted one never looks unread").
    pub(super) fn song_chat_look(&self, id: &str) -> (u32, u32) {
        let name = format!("jam:{id}");
        match self.sc.chat.songs.iter().find(|c| c.name == name) {
            Some(_) if self.muted_songs.contains(&name) => (0, 0),
            Some(c) => (c.unread, c.mentions),
            None => (0, 0),
        }
    }

    /// Song `id`'s chat has messages you haven't read (muted or not: Mark as read is offered either way).
    pub(super) fn song_chat_unread(&self, id: &str) -> bool {
        let name = format!("jam:{id}");
        self.sc.chat.songs.iter().any(|c| c.name == name && c.unread > 0)
    }

    /// The sidebar's Jam room row: whether a song looks unread (changed since you were in it, or its chat), and the
    /// @mentions across the songs' chats.
    pub fn songs_look(&self) -> (bool, u32) {
        self.vm.songs.iter().fold((false, 0), |(any, m), r| {
            let (n, at) = self.song_chat_look(&r.id);
            (any || r.news || n > 0, m + at)
        })
    }

    /// Any song's chat has news (today's `.jam-chat-dot`).
    pub fn song_chat_news(&self) -> bool {
        self.vm.songs.iter().any(|r| self.song_chat_look(&r.id).0 > 0)
    }

    /// Mark as read on a song (today's song menu): its chat.
    pub(super) fn song_read(&mut self, id: &str) {
        self.sc.held = None;
        self.chat_cmd(Command::MarkRead {
            channel: format!("jam:{id}"),
        });
    }

    /// Each song row's look in the list (today's Jams list): bold and bright with a pill while it changed since you
    /// were in it or its chat has news, its @mentions, and a right-click menu (Mark as read, Open).
    pub(super) fn song_row_look(
        &self,
        picked: Option<usize>,
        cx: &mut Context<Self>,
    ) -> impl FnMut(usize, crate::widgets::motion::Eased) -> crate::widgets::motion::Eased + use<> {
        let mut rows: Vec<_> = (self.vm.songs.iter())
            .map(|r| {
                let (n, mentions) = self.song_chat_look(&r.id);
                let id = r.id.clone();
                let menu: OnRight = Box::new(
                    cx.listener(move |s, e: &gpui::MouseDownEvent, w, cx| s.song_menu(&id, e.position, w, cx)),
                );
                (r.news || n > 0, mentions, Some(menu))
            })
            .collect();
        move |i, row| {
            let Some((unread, mentions, menu)) = rows.get_mut(i) else {
                return row;
            };
            let p = pal();
            let row = row
                .relative()
                .gap_2()
                .text_color(rgb(if *unread || picked == Some(i) { p.text } else { p.muted }))
                .when(*unread, |d| {
                    d.font_weight(gpui::FontWeight::BOLD).child(
                        div()
                            .absolute()
                            .left(u(-8.))
                            .top(u(8.))
                            .w(u(4.))
                            .h(u(8.))
                            .rounded_r(u(4.))
                            .bg(rgb(p.text)),
                    )
                })
                .when(*mentions > 0, |d| d.child(crate::views::frame::badge(*mentions)));
            match menu.take() {
                Some(f) => row.on_mouse_down(gpui::MouseButton::Right, f),
                None => row,
            }
        }
    }

    /// A song's right-click menu: Mark as read while its chat has news, and Open.
    fn song_menu(&mut self, id: &str, at: gpui::Point<gpui::Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.vm.songs.iter().find(|r| r.id == id).map(|r| r.name.clone()) else {
            return;
        };
        let mut items = Vec::new();
        if self.song_chat_unread(id) {
            let (me, id) = (cx.weak_entity(), id.to_owned());
            items.push(
                MenuItem::new("Mark as read", move |_, cx| {
                    me.update(cx, |s, cx| {
                        s.song_read(&id);
                        cx.notify();
                    })
                    .ok();
                })
                .icon("check-check"),
            );
        }
        let (me, opened) = (cx.weak_entity(), id.to_owned());
        items.push(
            MenuItem::new("Open", move |_, cx| {
                me.update(cx, |s, cx| {
                    s.open_asked(&opened, cx);
                })
                .ok();
            })
            .icon("music"),
        );
        let mine = self.vm.voice.as_deref() == Some(id);
        let (me, song) = (cx.weak_entity(), id.to_owned());
        let (label, icon) = if mine {
            ("Leave jam voice", "phone-off")
        } else {
            ("Join jam voice", "volume-2")
        };
        items.push(
            MenuItem::new(label, move |_, cx| {
                me.update(cx, |s, cx| {
                    s.chat_cmd(if mine {
                        Command::LeaveJamVoice
                    } else {
                        Command::SetVoice(Some(format!("jam:{song}")))
                    });
                    cx.notify();
                })
                .ok();
            })
            .icon(icon),
        );
        let link = format!("jam:{id}@1");
        items.push(
            MenuItem::new("Copy link", move |_, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(link.clone()));
            })
            .icon("link"),
        );
        if !self.read_only() && self.may_delete(id) {
            let (me, song) = (cx.weak_entity(), id.to_owned());
            items.push(MenuItem::separator());
            items.push(
                MenuItem::new("Delete song", move |_, cx| {
                    me.update(cx, |s, cx| s.ask(super::Ask::Song(song.clone()), cx)).ok();
                })
                .icon("trash-2")
                .danger(),
            );
        }
        self.open_menu(format!("♫ {name}"), at, items, w, cx);
    }

    pub(super) fn chan_name(&self) -> Option<String> {
        self.song_id.as_ref().map(|id| format!("jam:{id}"))
    }

    pub(super) fn chat_cmd(&self, c: Command) {
        let _ = self.commands.send(c); // the Store ends only when the app closes
    }

    pub(crate) fn set_rainbows(&mut self, rainbows: Vec<MsgId>, cx: &mut Context<Self>) {
        self.sc.rainbows = rainbows;
        cx.notify();
    }

    pub(super) fn set_chat(&mut self, chat: ChatVm, cx: &mut Context<Self>) {
        let was = self.song_channel().map_or(0, |c| c.unread);
        self.sc.chat = chat;
        // another song, or read elsewhere since it was marked unread: the hold is over
        let now = self.song_channel().map_or(0, |c| c.unread);
        if self.sc.held != self.chan_name() || was > 0 && now == 0 {
            self.sc.held = None;
        }
        // read as it arrives while the panel is open
        if self.side == Side::Chat
            && let (Some(ch), Some(name)) = (self.song_channel(), self.chan_name())
            && ch.unread > 0
            && self.sc.held.is_none()
        {
            self.chat_cmd(Command::MarkRead { channel: name });
        }
        cx.notify();
    }

    pub(super) fn toggle_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use gpui::Focusable as _;
        self.sc.held = None;
        if self.side == Side::Chat {
            self.side = Side::None;
            window.focus(&self.focus, cx);
        } else {
            self.side = Side::Chat;
            if let Some(name) = self.chan_name() {
                self.chat_cmd(Command::MarkRead { channel: name });
            }
            let h = self.sc.input.focus_handle(cx);
            window.focus(&h, cx);
        }
        cx.notify();
    }

    /// The message box changed: "typing" to the room, unless it's an old message being edited.
    fn chat_typed(&mut self, text: &str) {
        if !matches!(self.sc.compose, Compose::Edit(_))
            && let Some(c) = self.chan_name().and_then(|n| self.sc.typing.typed(n, text))
        {
            self.chat_cmd(c);
        }
    }

    /// Mark unread from message `id` on, as a channel's does.
    fn chat_mark_unread(&mut self, id: MsgId) {
        if let Some(channel) = self.chan_name() {
            self.sc.held = Some(channel.clone());
            self.chat_cmd(Command::MarkUnread { channel, id });
        }
    }

    /// Enter in the message box.
    fn chat_submit(&mut self, text: &str, cx: &mut Context<Self>) {
        let (Some(channel), text) = (self.chan_name(), text.trim()) else {
            return;
        };
        if text.is_empty() {
            return;
        }
        match std::mem::take(&mut self.sc.compose) {
            Compose::Edit(id) => self.chat_cmd(Command::Edit {
                channel,
                id,
                text: text.to_owned(),
            }),
            Compose::Reply(r) => self.chat_cmd(Command::SendChat {
                channel,
                text: text.to_owned(),
                reply: Some(r),
            }),
            Compose::New => self.chat_cmd(Command::SendChat {
                channel,
                text: text.to_owned(),
                reply: None,
            }),
        }
        // deferred: the box is still inside its own submit
        let input = self.sc.input.clone();
        cx.defer(move |cx| input.update(cx, |t, cx| t.set_text("", cx)));
        self.sc.scrolled = None;
        cx.notify();
    }

    /// The × over the box, and Escape: the reply or edit is dropped. False when there was none.
    pub(super) fn compose_cancel(&mut self, cx: &mut Context<Self>) -> bool {
        if self.side != Side::Chat || matches!(self.sc.compose, Compose::New) {
            return false;
        }
        self.sc.compose = Compose::New;
        self.sc.input.update(cx, |t, cx| t.set_text("", cx));
        cx.notify();
        true
    }

    #[allow(clippy::too_many_lines)] // one message: its reply, reactions and the tools it opens
    fn message_row(&self, m: &MessageVm, i: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(channel) = self.chan_name() else {
            return div().into_any_element();
        };
        let at = self.sc.select.row(i, &m.key);
        // the room's own line (#637): small and grey, nothing to click
        if m.system {
            let line = system_line(m);
            return div()
                .id(("jam-msg", i))
                .role(Role::ListItem)
                .aria_label(SharedString::from(line.clone()))
                .px_2()
                .text_size(u(11.))
                .text_color(rgb(pal().muted))
                .child(words(Some(&at), seg::BODY, line))
                .into_any_element();
        }
        let picked = m.id.as_ref().is_some_and(|id| self.sc.picked.as_ref() == Some(id));
        let mut head = format!("{}  {}", m.name, crate::views::time::clock(&m.ts));
        if m.edited {
            head.push_str(" (edited)");
        }
        if m.pinned {
            head.push_str(" 📌");
        }
        let mut row = div()
            .id(("jam-msg", i))
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!("{head}: {}", m.text)))
            .flex()
            .flex_col()
            .gap(u(2.))
            .px_2()
            .py_1()
            .rounded_sm()
            .when(picked, |d| d.bg(rgb(pal().row)))
            .relative()
            .hover(|d| d.bg(rgb(pal().hover)))
            .children(
                (m.id.as_ref())
                    .filter(|id| self.sc.rainbows.contains(id))
                    .map(|_| crate::views::chat::rainbow()),
            )
            .child(crate::views::chat::message_head(
                div()
                    .text_size(u(13.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .when_some(at.ink(seg::NAME, &m.name), gpui::Styled::text_color)
                    .child(m.name.clone()),
                m,
                Some(&at),
            ));
        if let Some(r) = &m.reply {
            row = row.child(
                div()
                    .text_size(u(11.))
                    .text_color(rgb(pal().muted))
                    .border_l_2()
                    .border_color(rgb(pal().muted))
                    .pl_1()
                    .child(words(Some(&at), seg::FWD, reply_line(r))),
            );
        }
        // a shared spot is a button, not the raw `jam:<song>@<bar>` token (#1194)
        let (text, spots) = split_spots(&m.text);
        // a poll's card says its question
        match &m.poll {
            Some(p) => {
                let commands = self.commands.clone();
                let send = move |c, _: &mut gpui::App| {
                    let _ = commands.send(c);
                };
                row = row.child(
                    div()
                        .text_size(u(13.))
                        .child(poll_card(send, &channel, m, p, Some(&at))),
                );
            }
            None => row = row.child(div().text_size(u(13.)).child(words(Some(&at), seg::BODY, text))),
        }
        for (k, (song, bar)) in spots.into_iter().enumerate() {
            row = row.child(
                btn(
                    ("jam-open-at", i * 8 + k),
                    format!("♫ Open at bar {bar}"),
                    "Open the song at this bar",
                )
                .self_start()
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.open_at(&song, bar, cx);
                })),
            );
        }
        if !m.reactions.is_empty() {
            let mut chips = div().flex().flex_wrap().gap_1();
            for (k, r) in m.reactions.iter().enumerate() {
                let (ch, id, emoji) = (channel.clone(), m.id.clone(), r.emoji.clone());
                let dragged = at.clone();
                let label = format!("{} {}", r.emoji, r.who.len());
                chips = chips.child(
                    btn(
                        format!("jam-react-{i}-{k}"),
                        "",
                        &format!("{} reacted {}", r.who.join(", "), r.emoji),
                    )
                    .when(r.mine, |d| d.bg(rgb(pal().accent)).text_color(rgb(pal().on_accent)))
                    .child({
                        let n = seg::REACT + u32::try_from(k).unwrap_or(0);
                        let ink = at.ink(n, &label);
                        at.boxed(
                            n,
                            label.len(),
                            div().when_some(ink, gpui::Styled::text_color).child(label.clone()),
                        )
                    })
                    .on_click(cx.listener(move |s, _, _, _| {
                        if dragged.dragged() {
                            return;
                        }
                        if let Some(id) = id.clone() {
                            s.chat_cmd(Command::React {
                                channel: ch.clone(),
                                id,
                                emoji: emoji.clone(),
                            });
                        }
                    })),
                );
            }
            row = row.child(chips);
        }
        if let Some(id) = m.id.clone() {
            row = row.on_click(cx.listener({
                let id = id.clone();
                move |s, e: &gpui::ClickEvent, _, cx| {
                    // a drag that selected its words doesn't open its tools
                    if s.sc.select.dragged() {
                        return;
                    }
                    // Alt + click marks it unread from here, as in a channel
                    if e.modifiers().alt {
                        s.chat_mark_unread(id.clone());
                    }
                    s.sc.picked = if s.sc.picked.as_ref() == Some(&id) {
                        None
                    } else {
                        Some(id.clone())
                    };
                    cx.notify();
                }
            }));
            if picked {
                let mut tools = div().flex().flex_wrap().gap_1();
                for (k, e) in QUICK.iter().enumerate() {
                    let (ch, id, e) = (channel.clone(), id.clone(), (*e).to_owned());
                    tools = tools.child(
                        btn(format!("jam-quick-{i}-{k}"), e.clone(), &format!("React {e}")).on_click(cx.listener(
                            move |s, _, _, _| {
                                s.chat_cmd(Command::React {
                                    channel: ch.clone(),
                                    id: id.clone(),
                                    emoji: e.clone(),
                                });
                            },
                        )),
                    );
                }
                let reply = Reply {
                    id: id.clone(),
                    name: m.name.clone(),
                    text: m.text.clone(),
                };
                tools = tools.child(btn(("jam-reply", i), "Reply", "Reply").on_click(cx.listener(
                    move |s, _, window, cx| {
                        s.sc.compose = Compose::Reply(reply.clone());
                        let h = gpui::Focusable::focus_handle(s.sc.input.read(cx), cx);
                        window.focus(&h, cx);
                        cx.notify();
                    },
                )));
                let uid = id.clone();
                tools = tools.child(
                    btn(
                        ("jam-unread", i),
                        Action::MarkUnread.label(),
                        Action::MarkUnread.label(),
                    )
                    .debug_selector(|| "jam-unread".into())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        cx.stop_propagation();
                        s.chat_mark_unread(uid.clone());
                    })),
                );
                let (ch, pid, pinned) = (channel.clone(), id.clone(), m.pinned);
                tools = tools.child(
                    btn(("jam-pin", i), if pinned { "Unpin" } else { "Pin" }, "Pin or unpin").on_click(cx.listener(
                        move |s, _, _, _| {
                            s.chat_cmd(Command::Pin {
                                channel: ch.clone(),
                                id: pid.clone(),
                                pinned: !pinned,
                            });
                        },
                    )),
                );
                if m.mine {
                    let (eid, text) = (id.clone(), m.text.clone());
                    tools = tools.child(btn(("jam-edit", i), "Edit", "Edit your message").on_click(cx.listener(
                        move |s, _, window, cx| {
                            s.sc.compose = Compose::Edit(eid.clone());
                            s.sc.input.update(cx, |t, cx| t.set_text(&text, cx));
                            let h = gpui::Focusable::focus_handle(s.sc.input.read(cx), cx);
                            window.focus(&h, cx);
                            cx.notify();
                        },
                    )));
                }
                if m.mine {
                    let (ch, did) = (channel.clone(), id.clone());
                    tools =
                        tools.child(btn(("jam-del-msg", i), "Delete", "Delete your message").on_click(
                            cx.listener(move |s, _, _, cx| s.ask(super::Ask::Msg(ch.clone(), did.clone()), cx)),
                        ));
                }
                row = row.child(tools);
            }
        }
        row.into_any_element()
    }

    /// The chat panel under the tracks' right edge, when open.
    #[allow(clippy::too_many_lines)] // one panel, top to bottom
    pub(super) fn render_side(&mut self, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        if self.side == Side::Notes {
            return Some(self.render_notes(cx));
        }
        if self.side != Side::Chat {
            return None;
        }
        let msgs: Vec<MessageVm> = self.song_channel().map_or_else(Vec::new, |c| c.messages.clone());
        let typing = self.song_channel().map_or_else(Vec::new, |c| c.typing.clone());
        let n = msgs.len();
        if self.sc.scrolled != Some(n) {
            self.sc.scrolled = Some(n);
            self.sc.scroll.scroll_to_bottom();
        }
        let rows: Vec<_> = msgs
            .iter()
            .enumerate()
            .skip(n.saturating_sub(200))
            .map(|(i, m)| self.message_row(m, i, cx))
            .collect();
        let bar = match &self.sc.compose {
            Compose::New => None,
            c => Some(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .text_size(u(11.))
                    .text_color(rgb(pal().muted))
                    .child(match c {
                        Compose::Reply(r) => format!("Replying to {}", r.name),
                        _ => "Editing your message".to_owned(),
                    })
                    .child(btn("jam-compose-x", "×", "Cancel").on_click(cx.listener(|s, _, _, cx| {
                        s.compose_cancel(cx);
                    }))),
            ),
        };
        Some(
            div()
                .id("jam-chat-panel")
                .role(Role::Group)
                .aria_label("Song chat")
                .w(u(300.))
                .h_full()
                .flex_none()
                .flex()
                .flex_col()
                .border_l_1()
                .border_color(rgb(pal().row))
                .bg(rgb(pal().panel))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_2()
                        .h(u(34.))
                        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child("Song chat"))
                        .child(
                            div().flex().child(
                                tool_btn(
                                    "jam-chat-x",
                                    "x",
                                    "Close the song chat",
                                    false,
                                    crate::palette::pal().accent,
                                )
                                .on_click(cx.listener(|s, _, window, cx| s.toggle_chat(window, cx))),
                            ),
                        ),
                )
                .child(
                    self.song_select(crate::widgets::scroll_tracked(
                        "jam-chat-bar",
                        &self.sc.scroll,
                        div()
                            .id("jam-chat-list")
                            .role(Role::List)
                            .aria_label("Messages")
                            .track_focus(&self.sc.focus)
                            // the room's own Copy (its regions), taken here for the words
                            .on_action(cx.listener(|s, _: &Copy, _, cx| s.copy_text(cx)))
                            .flex_1()
                            .min_h(u(0.))
                            .overflow_y_scroll()
                            .track_scroll(&self.sc.scroll)
                            .children(rows)
                            .when(n == 0, |d| {
                                d.child(
                                    div()
                                        .p_2()
                                        .text_color(rgb(pal().muted))
                                        .child("Nothing here yet. Say something about the song."),
                                )
                            }),
                    )),
                )
                .child(typing_line(&typing).px_2().flex_none())
                .children(bar)
                .child(div().p_2().child(self.sc.input.clone())),
        )
    }

    /// The chat's text can be selected, as a channel's can.
    fn song_select(&self, list: impl IntoElement) -> impl IntoElement {
        let keys: Vec<String> =
            (self.song_channel()).map_or_else(Vec::new, |c| c.messages.iter().map(|m| m.key.clone()).collect());
        let scroll = self.sc.scroll.clone();
        self.sc.select.area(
            move |key| keys.iter().position(|x| x == key),
            move |by| scroll.set_offset(scroll.offset() - gpui::point(gpui::px(0.), by)),
            list.into_any_element(),
        )
    }

    /// Cmd/Ctrl+C on the chat's list.
    fn copy_text(&mut self, cx: &mut Context<Self>) {
        let msgs = self.song_channel().map_or(&[][..], |c| &c.messages);
        if let Some(text) = (self.sc.select).text(|i| msgs.get(i).map_or_else(Vec::new, song_parts)) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
    }

    /// The Chat button for the control bar, with the unread count.
    pub(super) fn chat_button(&self, cx: &mut Context<Self>) -> crate::widgets::motion::Eased {
        let (unread, mentions) = self.song_channel().map_or((0, 0), |c| (c.unread, c.mentions));
        let on = self.side == Side::Chat;
        let tip = match (unread, mentions) {
            (0, _) => "Song chat".to_owned(),
            (u, 0) => format!("Song chat, {u} unread"),
            (u, m) => format!("Song chat, {u} unread, {m} mention you"),
        };
        tool_btn("jam-chat", "message-square", &tip, on, crate::palette::pal().accent)
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .when(unread > 0 && !on, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(u(0.))
                        .right(u(0.))
                        .px(u(4.))
                        .rounded_full()
                        .bg(rgb(pal().error))
                        .text_size(u(9.))
                        .text_color(rgb(pal().on_accent))
                        .child(unread.to_string()),
                )
            })
            .relative()
            .on_click(cx.listener(|s, _, window, cx| s.toggle_chat(window, cx)))
    }

    /// Join jam voice · N here / Leave jam voice (#1165), as the strip and ⋯ say it: (label, tip, whether I'm in it). The
    /// channel is `jam:<song id>`.
    pub(super) fn voice_choice(&self) -> Option<(String, String, bool)> {
        let id = self.song_id.as_ref()?;
        let here = self.vm.voices.get(id).map_or(0, Vec::len);
        let mine = self.vm.voice.as_deref() == Some(id.as_str());
        let label = if mine {
            "Leave jam voice".to_owned()
        } else if here > 0 {
            format!("Join jam voice · {here} here")
        } else {
            "Join jam voice".to_owned()
        };
        let who = self.vm.voices.get(id).map(|v| v.join(", ")).filter(|w| !w.is_empty());
        let tip = who.map_or_else(|| label.clone(), |w| format!("{label}: {w}"));
        Some((label, tip, mine))
    }

    pub(super) fn toggle_jam_voice(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.song_id.clone() else { return };
        self.chat_cmd(if self.vm.voice.as_deref() == Some(id.as_str()) {
            Command::LeaveJamVoice
        } else {
            Command::SetVoice(Some(format!("jam:{id}")))
        });
        cx.notify();
    }

    pub(super) fn voice_button(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (label, tip, mine) = self.voice_choice()?;
        Some(
            super::chip("jam-voice", tip, mine, pal().accent, 26.)
                .child(label)
                .on_click(cx.listener(|s, _, _, cx| s.toggle_jam_voice(cx)))
                .into_any_element(),
        )
    }
}

impl JamView {
    /// Whether `v`'s open song is the one a link asked for.
    pub(super) fn vm_open_is(&self, v: &pf_core::jam::vm::JamVm) -> bool {
        v.open
            .as_ref()
            .is_some_and(|o| o.song.is_some() && self.link_song.as_deref() == Some(o.id.as_str()))
    }

    /// The chat panel beside song `id`; one still on its way shows it when it arrives.
    pub fn show_chat(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        use gpui::Focusable as _;
        self.side = Side::Chat;
        if self.song_id.as_deref() == Some(id) && self.song_chat_unread(id) {
            self.song_read(id);
        }
        window.focus(&self.sc.input.focus_handle(cx), cx);
        cx.notify();
    }

    /// "Open at bar N" (a shared spot): the song opens, and the playhead goes to the bar once it has arrived.
    pub fn open_at(&mut self, id: &str, bar: u32, cx: &mut Context<Self>) {
        if !self.vm.songs.iter().any(|s| s.id == id) {
            self.status = Some("That song is gone.".into());
            return cx.notify();
        }
        if !self.may_open(id, cx) {
            return;
        }
        self.nt.peek = Some((id.to_owned(), bar));
        self.link_song = Some(id.to_owned());
        self.go_bar = Some(bar);
        self.show(Some(id), cx);
        if self.song_id.as_deref() != Some(id) {
            self.commands
                .send(Command::Jam(pf_core::jam::state::JamCmd::Open(id.to_owned())))
                .ok();
        } else if let Some(s) = self.song.clone() {
            self.go_bar = None;
            self.seek(f64::from(bar.saturating_sub(1)) * s.bar());
        }
        cx.notify();
    }
}

/// A message's text without its `jam:<song>@<bar>` tokens, and those spots.
fn split_spots(text: &str) -> (String, Vec<(String, u32)>) {
    let mut spots = Vec::new();
    let kept: Vec<&str> = text
        .split(' ')
        .filter(|w| {
            let spot = w.strip_prefix("jam:").and_then(|r| r.split_once('@'));
            let Some((song, bar)) = spot else { return true };
            let Ok(bar) = bar.parse::<u32>() else { return true };
            spots.push((song.to_owned(), bar));
            false
        })
        .collect();
    (kept.join(" ").trim().to_owned(), spots)
}

/// Song settings' Notifications was pressed: the shell opens the song's notification settings (#1194).
pub struct SongBell(pub gpui::Point<gpui::Pixels>);

impl gpui::EventEmitter<SongBell> for JamView {}

impl JamView {
    /// Every song chat's channel the room has (`jam:<id>`).
    pub fn song_chats(&self) -> Vec<String> {
        self.sc.chat.songs.iter().map(|c| c.name.clone()).collect()
    }

    /// The song chat's channel while its panel is open (what the notifier counts as looked at).
    pub fn song_chat_open(&self) -> Option<String> {
        self.chan_name()
            .filter(|_| self.side == Side::Chat && self.song.is_some())
    }

    /// The open song's id and name.
    pub fn song_label(&self) -> Option<(String, String)> {
        let s = self.song.as_ref()?;
        Some((s.id.clone(), s.name.clone()))
    }
}

#[cfg(test)]
mod spot_tests {
    use super::split_spots;

    #[test]
    fn a_shared_spot_leaves_its_words_and_gives_its_bar() {
        let (t, s) = split_spots("📍 Bar 3 in “Riff” jam:abc-1@3");
        assert_eq!(t, "📍 Bar 3 in “Riff”");
        assert_eq!(s, vec![("abc-1".to_owned(), 3)]);
        assert_eq!(split_spots("jam:x@y").0, "jam:x@y");
    }
}
