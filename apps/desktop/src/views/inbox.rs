//! One inbox for direct messages (#625): the button atop the room rail, the conversations across rooms beside the open
//! one, and what feeds `pf_core::inbox` from every connected room and sends what was waiting.
use super::chat::select::{At, Part, seg, words};
use std::collections::{BTreeMap, BTreeSet};

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px, rgb,
};
use pf_core::chat::look::GROUP_MS;
use pf_core::chat::slash::literal;
use pf_core::inbox::{Inbox, Line, Target, is_account, key_of};
use pf_core::people::{presence_of, shown_line};
use pf_core::{Command, Delivery, DmSync, DmVm, MessageVm, PeopleVm, PersonVm, Phase};
use pf_proto::{MemberId, Ms};

use super::Shell;
use super::inviting::Slashed;
use super::people::{avatar, now_ms, styled_name};
use super::time;
use crate::mixer::FileStorage;
use crate::palette::pal;
use crate::rooms::{room_id, room_url};
use crate::widgets::a11y::focus_ring;
use crate::widgets::button::{icon_btn, quiet};
use crate::widgets::tokens::{self as t, u};

/// How long a refused message waits: past the room's own ration.
const RETRY: std::time::Duration = std::time::Duration::from_secs(5);

pub(super) struct InboxUi {
    pub core: Inbox<FileStorage>,
    /// The inbox is in the main column, in place of the channel.
    pub shown: bool,
    /// The open conversation's key.
    pub open: Option<String>,
    /// (session, member) -> (key, name), from each roster seen: a room's DMs name members by id.
    seen: BTreeMap<(String, MemberId), (String, String)>,
    /// session -> our member id there from before the inbox changed hands, until we're seen with another: that connection
    /// is the last person's.
    before: BTreeMap<String, MemberId>,
    /// Said that we're only a guest there.
    guest: BTreeSet<(String, MemberId)>,
    len: usize,
}

impl InboxUi {
    pub fn new(st: FileStorage) -> Self {
        Self {
            core: Inbox::new(st),
            shown: false,
            open: None,
            seen: BTreeMap::new(),
            before: BTreeMap::new(),
            guest: BTreeSet::new(),
            len: 0,
        }
    }
}

impl Shell {
    /// The name of the room we're in, as a session.
    fn session_here(&self) -> String {
        self.current.as_deref().map_or_default(room_id)
    }

    pub(super) fn inbox_key(&self, session: &str, p: &PersonVm) -> String {
        let ours = pf_core::is_ours(&room_url(&self.server, session).0, &self.server);
        key_of(session, ours, p.who.as_deref(), &p.id, &p.name)
    }

    /// The inbox is the signed-in user's. Someone else's now: what was on screen goes, and every room is joined again as
    /// whoever it is.
    pub(super) fn inbox_owner(&mut self, cx: &mut Context<Self>) {
        let owner = self.acct.vm.signed_in.as_ref().map_or("", |a| a.user.as_str());
        if !self.inbox.core.set_owner(owner) {
            return;
        }
        self.inbox.open = None;
        self.inbox.seen.clear();
        self.inbox.len = 0;
        self.people_ui.dm_box.update(cx, |t, cx| t.set_text("", cx));
        // until then, what the open room and the call's still say is the last person's
        let mut here = self.lite_people();
        here.push((self.session_here(), (*self.people).clone()));
        for (session, people) in here {
            if let Some(me) = people.members.iter().find(|p| p.is_me) {
                self.inbox.before.insert(session, me.id.clone());
            }
        }
        if let Some(url) = &self.current_url {
            let key = self.saved.key_for(url);
            self.send_command(Command::Reidentify { key });
        }
        self.apart_reidentify();
        self.lite_restart(cx);
        cx.notify();
    }

    /// Whether `session` knows us as this inbox's owner. Else nothing of its goes in, and nothing goes out through it.
    fn inbox_owns(&mut self, session: &str, people: &PeopleVm) -> bool {
        let me = people.members.iter().find(|p| p.is_me);
        let at = me.map(|p| (session.to_owned(), p.id.clone()));
        if let Some((_, id)) = &at
            && let Some(before) = self.inbox.before.get(session)
        {
            if before == id {
                return false;
            }
            self.inbox.before.remove(session); // a host may give that id out again
        }
        let account = me.and_then(|p| p.who.as_deref()).filter(|w| w.starts_with("a:"));
        let Some(owner) = self.acct.vm.signed_in.as_ref().map(|s| &s.user) else {
            return account.is_none();
        };
        if account.is_some() {
            return account == self.acct.who(owner).as_deref();
        }
        // a hosted room knows nobody's account, and its conversations stay with it
        if !pf_core::is_ours(&room_url(&self.server, session).0, &self.server) {
            return true;
        }
        if let Some(at) = at
            && self.inbox.guest.insert(at)
        {
            self.notice = Some(format!(
                "The account server didn't answer, so you're a guest in {session}. Its direct messages wait until you join it again."
            ));
        }
        false
    }

    /// Notes who is in `session`. False when its DMs aren't this inbox's: the roster is still the last room's, or the
    /// room has us as someone else.
    fn inbox_roster(&mut self, session: &str, people: &PeopleVm) -> bool {
        if people.room.as_ref() != Some(&room_url(&self.server, session)) || !self.inbox_owns(session, people) {
            return false;
        }
        for p in people.members.iter().filter(|p| !p.is_me) {
            let at = (session.to_owned(), p.id.clone());
            let who = (self.inbox_key(session, p), p.name.clone());
            self.inbox.seen.insert(at, who);
        }
        true
    }

    /// A room's live DMs go into the inbox; the blocked ones (all, with DMs off) are dropped from `dms`, so nothing
    /// else in the app sees them either.
    pub(super) fn inbox_take(&mut self, session: &str, people: &PeopleVm, dms: &mut Vec<DmVm>, cx: &mut Context<Self>) {
        self.inbox_owner(cx);
        if !self.inbox_roster(session, people) {
            return dms.clear();
        }
        dms.retain(|d| {
            let Some((key, name)) = self.inbox.seen.get(&(session.to_owned(), d.with.clone())) else {
                // nobody we've seen: with DMs off, nothing of theirs shows
                return !self.inbox.core.off();
            };
            if self.inbox.core.take(key, name, &d.messages) {
                let key = key.clone();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(RETRY).await;
                    this.update(cx, |s, cx| {
                        s.inbox.core.retry(&key);
                        s.inbox_flush(cx);
                    })
                    .ok();
                })
                .detach();
            }
            !self.inbox.core.hidden(key)
        });
    }

    /// Sends what was waiting for whoever is here now, through this room or a background one.
    pub(super) fn inbox_flush(&mut self, cx: &mut Context<Self>) {
        self.inbox_owner(cx);
        let mut here: BTreeMap<String, Target> = BTreeMap::new();
        let mine = self.me_person().and_then(|p| p.who.clone());
        let session = self.session_here();
        let joined = self.room.phase == Phase::Joined;
        let current = joined.then(|| (session.clone(), self.people.clone()));
        let others = (self.lite_people().into_iter()).map(|(s, p)| (s, std::rc::Rc::new(p)));
        for (s, people) in current.into_iter().chain(others) {
            if !self.inbox_roster(&s, &people) {
                continue;
            }
            for p in people.members.iter().filter(|p| !p.is_me && !p.ghost) {
                if mine.is_none() || p.who != mine {
                    here.entry(self.inbox_key(&s, p))
                        .or_insert_with(|| (s.clone(), p.id.clone()));
                }
            }
        }
        for send in self.inbox.core.due(&here) {
            let c = Command::SendDm {
                to: send.to,
                text: send.text,
                image: None,
                w: None,
                h: None,
            };
            if send.session == session {
                self.send_command(c);
            } else {
                self.lite_send(&send.session, c);
            }
        }
        cx.notify();
    }

    /// The conversation on screen.
    pub(super) fn dm_open(&self) -> Option<&str> {
        (self.inbox.open.as_deref()).filter(|k| self.inbox.shown && !self.inbox.core.hidden(k))
    }

    /// Its member id, if they're in this room.
    pub(super) fn dm_here(&self) -> Option<MemberId> {
        self.inbox_person(self.dm_open()?).map(|p| p.id.clone())
    }

    /// Opens (or starts) the conversation with someone in this room.
    pub(super) fn open_dm(&mut self, with: &MemberId, cx: &mut Context<Self>) {
        let session = self.session_here();
        let found = (self.person(with)).map(|p| (self.inbox_key(&session, p), p.name.clone()));
        let Some((key, name)) = found.or_else(|| self.inbox.seen.get(&(session, with.clone())).cloned()) else {
            return;
        };
        self.inbox.core.open(&key, &name);
        self.open_conversation(Some(key), cx);
    }

    /// Shows the inbox, over the call too.
    /// Asks, then deletes a conversation's history (its × and its menu's Close conversation).
    pub(super) fn ask_close(&mut self, k: String, who: &str, cx: &mut Context<Self>) {
        let devices = if self.dms_synced(&k) {
            "all your devices"
        } else {
            "this device"
        };
        let text = format!("Delete the conversation with {who}? Its history on {devices} goes.");
        self.ask(
            text,
            "Delete",
            move |s, cx| {
                s.inbox.core.close(&k);
                if s.inbox.open.as_deref() == Some(k.as_str()) {
                    s.inbox.open = None;
                }
                cx.notify();
            },
            cx,
        );
    }

    pub(super) fn open_conversation(&mut self, key: Option<String>, cx: &mut Context<Self>) {
        self.phone.went();
        self.close_card(cx);
        self.inbox.core.pull();
        self.inbox.shown = true;
        self.inbox.open = key.or_else(|| self.inbox.open.take());
        self.voice_ui.show_chat = true;
        self.pane = super::Pane::Chat;
        self.people_ui.dm_scroll.scroll_to_bottom();
        cx.notify();
    }

    /// A new message in the open conversation scrolls it to the bottom.
    pub(super) fn dms_changed(&mut self) {
        let len = (self.inbox.open.as_ref())
            .and_then(|k| self.inbox.core.conv(k))
            .map_or(0, |c| c.lines.len());
        if len != self.inbox.len {
            self.inbox.len = len;
            self.people_ui.dm_scroll.scroll_to_bottom();
        }
    }

    /// The open conversation is read only while you can see it, in the active window.
    pub(super) fn read_dm_if_seen(&mut self, window: &gpui::Window) {
        let Some(open) = self.inbox.open.clone() else { return };
        let seen = self.inbox.shown
            && self.pane == super::Pane::Chat
            && (self.voice_ui.show_chat || !super::in_voice(&self.people))
            && window.is_window_active();
        if !seen {
            return;
        }
        self.inbox.core.read(&open);
        if let Some(with) = self.dm_here()
            && self.chat.dms.iter().any(|d| d.with == with && d.unread > 0)
        {
            self.send_command(Command::ReadDm { with });
        }
    }

    pub(super) fn submit_dm(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.inbox.open.clone() else { return };
        let text = self.people_ui.dm_box.read(cx).text().to_string();
        let sent = match self.run_slash(text.trim(), None, cx) {
            Slashed::Message => self.send_dm(&open, literal(&text), cx),
            did => did == Slashed::Done,
        };
        if sent {
            self.people_ui.dm_box.update(cx, |t, cx| t.set_text("", cx));
        }
    }

    /// Into the conversation `k`: it waits there while no room can pass it on.
    pub(super) fn send_dm(&mut self, k: &str, text: &str, cx: &mut Context<Self>) -> bool {
        let queued = self.inbox.core.queue(k, text, now_ms());
        if queued {
            self.dms_changed();
            self.inbox_flush(cx);
        }
        queued
    }

    pub(super) fn set_dms_off(&mut self, off: bool, cx: &mut Context<Self>) {
        self.inbox.core.set_off(off);
        self.inbox_flush(cx);
    }

    /// Blocks them or lets them back, everywhere.
    pub(super) fn toggle_block(&mut self, with: &MemberId, cx: &mut Context<Self>) {
        let session = self.session_here();
        let Some((key, name)) = (self.person(with)).map(|p| (self.inbox_key(&session, p), p.name.clone())) else {
            return;
        };
        if self.inbox.core.blocked().contains_key(&key) {
            self.inbox.core.unblock(&key, now_ms());
        } else {
            self.inbox.core.block(&key, &name, now_ms());
        }
        cx.notify();
    }

    pub(super) fn is_blocked(&self, p: &PersonVm) -> bool {
        self.inbox
            .core
            .blocked()
            .contains_key(&self.inbox_key(&self.session_here(), p))
    }

    /// Atop the room rail: the inbox, with what's unread in it.
    pub(super) fn render_inbox_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let unread = self.inbox.core.unread();
        let label = if unread > 0 {
            format!("Direct messages, {unread} unread")
        } else {
            "Direct messages".into()
        };
        let p = pal();
        focus_ring(div().id("rail-dms"))
            .relative()
            .role(Role::Button)
            .aria_label(label)
            .tooltip(crate::widgets::tooltip::tip("Direct messages".to_string()))
            .focusable()
            .tab_stop(true)
            .size(gpui::rems(48. / 16.))
            .flex_none()
            .flex()
            .justify_center()
            .items_center()
            .rounded(gpui::rems(1.))
            .bg(rgb(if self.inbox.shown { p.accent } else { p.row }))
            .child(crate::widgets::icon(
                "message-square",
                22.,
                rgb(if self.inbox.shown { p.on_accent } else { p.text }),
            ))
            .when(unread > 0, |d| d.child(super::rail::mention_badge(unread)))
            .on_click(cx.listener(|s, _, _, cx| s.open_conversation(None, cx)))
            .into_any_element()
    }

    /// The conversations beside the open one.
    pub(super) fn render_inbox(&mut self, window: &gpui::Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let p = pal();
        let mut list = div()
            .id("inbox-list")
            .role(Role::List)
            .aria_label("Conversations")
            .w(gpui::rems(14.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .px_2()
            .border_r_1()
            .border_color(rgb(p.deep))
            .child(super::frame::heading("Direct messages"));
        // on the surface while other devices miss some; a conversation's top says the rest
        if self.acct.vm.signed_in.as_ref().is_some_and(|s| s.dms != DmSync::Synced) {
            list = list.child(div().px_2().pb_2().text_color(rgb(p.muted)).child(self.dms_kept("a:")));
        }
        list = list.children(self.invite_cards(cx));
        let convs = self.inbox.core.list();
        if convs.is_empty() {
            let none = if self.inbox.core.off() {
                "Direct messages are off (Settings, Notifications)."
            } else {
                "No conversations yet. Click someone, then Message."
            };
            list = list.child(div().px_2().text_color(rgb(p.muted)).child(none));
        }
        for (i, (k, c)) in convs.into_iter().enumerate() {
            list = list.child(self.inbox_row(i, k, &c.name, c.unread, cx));
        }
        if !self.inbox.core.blocked().is_empty() {
            list = list.child(super::frame::heading("Blocked"));
        }
        for (i, (k, name)) in self.inbox.core.blocked().iter().enumerate() {
            let k = k.clone();
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .child(div().flex_1().truncate().child(name.clone()))
                    .child(
                        quiet(("unblock", i), "Unblock")
                            .aria_label(format!("Unblock {name}"))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.inbox.core.unblock(&k, now_ms());
                                cx.notify();
                            })),
                    ),
            );
        }
        let main = match self.inbox.open.as_ref().filter(|k| !self.inbox.core.hidden(k)) {
            Some(k) => self.conversation(&k.to_owned(), window, cx),
            None => div().flex_1(),
        };
        div().id("dm").size_full().min_w(px(0.)).flex().child(list).child(main)
    }

    /// Who has this conversation's key and is in this room.
    pub(super) fn inbox_person(&self, k: &str) -> Option<&PersonVm> {
        let session = self.session_here();
        (self.people.members.iter()).find(|p| !p.is_me && self.inbox_key(&session, p) == k)
    }

    fn inbox_row(&self, i: usize, k: &str, name: &str, unread: u32, cx: &mut Context<Self>) -> AnyElement {
        let person = self.inbox_person(k);
        let shown = person.map(|p| presence_of(p.presence.as_ref()));
        let member = person.map(|p| p.id.clone());
        let open = self.inbox.open.as_deref() == Some(k);
        let label = if unread > 0 {
            format!("{name}, {unread} unread")
        } else {
            name.to_owned()
        };
        let (k1, k2, who) = (k.to_owned(), k.to_owned(), name.to_owned());
        let p = pal();
        let row = format!("dm-row-{i}");
        // today's `.dm-row`: a sidebar row (picture, name, count), the × inside its highlight while pointed at
        div()
            .id(("inbox-row", i))
            .group(SharedString::from(row.clone()))
            .relative()
            .flex_none()
            .mb(u(1.))
            .on_mouse_down(gpui::MouseButton::Right, {
                let (k, who) = (k.to_owned(), name.to_owned());
                let news = member.filter(|_| unread > 0);
                cx.listener(move |s, e: &gpui::MouseDownEvent, w, cx| {
                    s.dm_menu((&k, &who), news.as_ref(), e.position, w, cx);
                })
            })
            .child(
                focus_ring(super::frame::channel_row(("inbox-open", i), open))
                    .role(Role::Button)
                    .aria_label(label)
                    .focusable()
                    .tab_stop(true)
                    .gap_2()
                    .pr(u(36.))
                    .text_color(rgb(if open || unread > 0 { p.text } else { p.channel_name() }))
                    .when(unread > 0, |r| r.font_weight(gpui::FontWeight::BOLD))
                    .on_click(cx.listener(move |s, _, _, cx| s.open_conversation(Some(k1.clone()), cx)))
                    .child(avatar(name, person.and_then(|p| p.pic.as_deref()), shown, 22.))
                    .child(div().flex_1().min_w(px(0.)).truncate().child(name.to_owned()))
                    .when(unread > 0, |r| r.child(super::frame::badge(unread))),
            )
            // the unread pill at the list's edge, as a channel's
            .when(unread > 0 && !open, |d| {
                let pill = div().absolute().left(u(-8.)).top(u(12.)).w(u(4.)).h(u(8.));
                d.child(pill.rounded_r(u(4.)).bg(rgb(p.text)))
            })
            .child(
                icon_btn(
                    ("inbox-close", i),
                    "x",
                    format!("Delete the conversation with {name}"),
                    None,
                )
                .absolute()
                .right(u(4.))
                .top(u(5.))
                .size(u(24.))
                .opacity(0.)
                .group_hover(SharedString::from(row), |s| s.opacity(1.))
                .focus(|s| s.opacity(1.))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.ask_close(k2.clone(), &who, cx);
                })),
            )
            .into_any_element()
    }

    fn conversation(&mut self, k: &str, window: &gpui::Window, cx: &mut Context<Self>) -> gpui::Div {
        let p = pal();
        let Some(c) = self.inbox.core.conv(k) else {
            return div().flex_1();
        };
        let here = self.inbox_person(k);
        let last = c.lines.last().map(|l| l.id);
        let rows: Vec<_> = (c.lines.iter().enumerate())
            .map(|(i, l)| {
                let above = i.checked_sub(1).map(|i| &c.lines[i]);
                let cont = above.is_some_and(|a| grouped(a, l));
                self.inbox_line(&c.name, here, l, (cont, self.chat_fx.select.row(i, &dm_key(k, l))), cx)
                    // what waits is always the end: said once, under it
                    .when(l.waiting && last == Some(l.id), |d| d.child(waiting_note(l.id)))
            })
            .collect();
        let name = c.name.clone();
        // `.channel-start`: their picture, what this is, and where the history is kept
        let start = super::chat::channel_start(
            avatar(&name, here.and_then(|h| h.pic.as_deref()), None, 68.),
            name.clone(),
            format!("This is the beginning of your direct message history with {name}."),
        )
        .pb(t::S_2)
        .child(
            div()
                .mt(t::S_1)
                .text_size(t::FS_MD)
                .text_color(rgb(p.muted))
                .child(format!(
                    "{} Rooms pass direct messages on and never store them.",
                    self.dms_kept(k)
                )),
        );
        // today's `paintDmStatus`: their custom status where a channel's topic goes
        let topic = here.map_or_else(String::new, shown_line);
        div()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_none()
                    .min_h(gpui::rems(46. / 16.))
                    .shadow(t::hair())
                    .child(
                        div()
                            .px_4()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(p.header()))
                            .child(format!("@{name}")),
                    )
                    .child(
                        div()
                            .id("dm-topic")
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .pr_2()
                            .text_size(t::FS_MD)
                            .text_color(rgb(p.muted))
                            .aria_label(SharedString::from(format!("Status: {topic}")))
                            .child(topic),
                    ),
            )
            .child(
                div().flex_1().min_h(px(0.)).flex().flex_col().child(
                    self.dm_select(
                        k,
                        crate::widgets::scroll_tracked(
                            "dm-bar",
                            &self.people_ui.dm_scroll,
                            div()
                                .id("dm-messages")
                                .track_scroll(&self.people_ui.dm_scroll)
                                .role(Role::List)
                                .aria_label(format!("Conversation with {name}"))
                                .track_focus(&self.messages_focus)
                                .on_key_down(cx.listener(|s, e: &gpui::KeyDownEvent, _, cx| {
                                    s.copy_key(e, cx);
                                }))
                                .flex_1()
                                .min_h(px(0.))
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .px_4()
                                .py_4()
                                .child(start)
                                .children(rows),
                        ),
                    ),
                ),
            )
            .child(div().px_4().pb_4().child(self.render_dm_composer(&name, window, cx)))
    }

    /// The conversation's text can be selected, as a channel's can.
    fn dm_select(&self, k: &str, list: impl IntoElement) -> impl IntoElement {
        let keys: Vec<String> =
            (self.inbox.core.conv(k)).map_or_else(Vec::new, |c| c.lines.iter().map(|l| dm_key(k, l)).collect());
        let scroll = self.people_ui.dm_scroll.clone();
        self.chat_fx.select.area(
            move |key| keys.iter().position(|x| x == key),
            move |by| scroll.set_offset(scroll.offset() - gpui::point(px(0.), by)),
            list.into_any_element(),
        )
    }

    /// The open conversation's selected text, as it's copied.
    pub(super) fn dm_selection(&self, k: &str, cx: &gpui::App) -> Option<String> {
        let c = self.inbox.core.conv(k)?;
        let here = self.inbox_person(k);
        let rich = self.compose.rich.read(cx);
        self.chat_fx.select.text(|i| {
            let Some(l) = c.lines.get(i) else { return Vec::new() };
            let above = i.checked_sub(1).and_then(|i| c.lines.get(i));
            let mut out = Vec::new();
            let name = self.line_name(&c.name, here, l);
            if !above.is_some_and(|a| grouped(a, l)) {
                out.push(Part::new(seg::NAME, name));
                out.push(Part::new(seg::TIME, line_when(l)).glued(""));
            }
            let names = [name];
            out.extend(rich.parts(&dm_message(name, l), &self.dm_body(&names, None)));
            out
        })
    }

    fn line_name<'a>(&'a self, name: &'a str, here: Option<&'a PersonVm>, l: &Line) -> &'a str {
        let who = if l.mine { self.me_person() } else { here };
        who.map_or(if l.mine { "You" } else { name }, |p| p.name.as_str())
    }

    fn dm_body<'a>(&'a self, names: &'a [&'a str; 1], at: Option<At>) -> super::rich::BodyCtx<'a> {
        super::rich::BodyCtx {
            at,
            chat: &self.chat,
            names: pf_core::chat::Names { me: "", members: names },
        }
    }

    /// The account carries this conversation to your other devices.
    fn dms_synced(&self, k: &str) -> bool {
        is_account(k) && (self.acct.vm.signed_in.as_ref()).is_some_and(|s| !s.keyless && s.dms != DmSync::Not)
    }

    /// Where a conversation's history is kept.
    fn dms_kept(&self, k: &str) -> &'static str {
        match &self.acct.vm.signed_in {
            Some(s) if is_account(k) => match s.dms {
                _ if s.keyless => {
                    "History isn't synced: type your password in Settings, Account first. Kept on this device only."
                }
                DmSync::Not => "History isn't synced yet. Kept on this device only.",
                DmSync::Synced => "Kept on your devices, encrypted on your account. Pictures aren't kept.",
                DmSync::Busy => {
                    "Your account takes no more direct messages for now (too many today, or its server is full). New ones are kept on this device and sync later."
                }
                DmSync::Full => {
                    "Your account is full, so the oldest messages are only on this device. The rest are on your account, encrypted. Pictures aren't kept."
                }
            },
            _ => "Kept on this device only.",
        }
    }

    fn inbox_line(
        &self,
        name: &str,
        here: Option<&PersonVm>,
        l: &Line,
        (cont, at): (bool, At),
        cx: &mut gpui::App,
    ) -> gpui::Stateful<gpui::Div> {
        let who = if l.mine { self.me_person() } else { here };
        let name = self.line_name(name, here, l);
        let pic = who.and_then(|p| p.pic.as_deref());
        let when = line_when(l);
        let mut body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .when(l.waiting, |b| b.opacity(0.6));
        if !cont {
            body = body.child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(t::S_2)
                    .child(
                        at.boxed(
                            seg::NAME,
                            name.len(),
                            styled_name(name, who.and_then(|p| p.profile.as_ref()))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .when_some(at.ink(seg::NAME, name.len()), Styled::text_color),
                        ),
                    )
                    .child(div().text_size(t::FS_SM).text_color(rgb(pal().muted)).child(words(
                        Some(&at),
                        seg::TIME,
                        when,
                    ))),
            );
        }
        // the words as a channel's message has them: markdown, links, a GIF's picture
        let names = [name];
        let bc = self.dm_body(&names, Some(at));
        let m = dm_message(name, l);
        body = body.child(super::rich::message_body(&m, &bc, &self.compose.rich, cx));
        if l.pictured && l.image.is_none() {
            body = body.child(div().text_color(rgb(pal().muted)).child("Picture (not kept)"));
        }
        let row = SharedString::from(format!("dm-row-{}", l.id));
        let ts = Ms(l.ts);
        let pic = if cont {
            // a line under the one before: its time in the gutter while the pointer is on it
            div()
                .w(u(40.))
                .flex_none()
                .relative()
                .child(
                    div()
                        .id(SharedString::from(format!("dm-time-{}", l.id)))
                        .absolute()
                        .left(u(-16.))
                        .top(u(3.))
                        .w(u(72.))
                        .flex()
                        .justify_center()
                        .text_size(t::FS_XS)
                        .text_color(rgb(pal().muted))
                        .font_features(super::rich::tabular())
                        .invisible()
                        .group_hover(row.clone(), gpui::Styled::visible)
                        .tooltip(crate::widgets::tooltip::tip(time::full(&ts)))
                        .child(time::clock(&ts)),
                )
                .into_any_element()
        } else {
            avatar(name, pic, None, 40.).into_any_element()
        };
        // spaced as a channel's rows: 16 px between groups
        (div()
            .id(row.clone())
            .role(Role::ListItem)
            .aria_label(format!("{name}: {}", l.text))
            .group(row)
            // today's `.messages li:hover` band, the list's whole width
            .mx(u(-16.))
            .px(u(16.))
            .hover(|s| s.bg(rgb(pal().hover)))
            .py(u(2.))
            .when(!cont, Styled::mt_4))
        .child(div().flex().gap_4().child(pic).child(body))
    }
}

/// Whether `l` joins the lines above it, under one name.
fn grouped(above: &Line, l: &Line) -> bool {
    above.mine == l.mine && l.ts.saturating_sub(above.ts) < GROUP_MS
}

/// When a line was said: the time, and the date for an older one.
fn line_when(l: &Line) -> String {
    let (ts, now) = (Ms(l.ts), Ms(now_ms()));
    if time::long_date(&ts) == time::long_date(&now) {
        time::clock(&ts)
    } else {
        time::full(&ts)
    }
}

/// A line's key in the selection: another conversation's lines are never the same.
fn dm_key(k: &str, l: &Line) -> String {
    format!("{k}/{}", l.id)
}

/// A direct message as the chat's body renderer takes it.
fn dm_message(name: &str, l: &Line) -> MessageVm {
    MessageVm {
        key: format!("dm-{}", l.id),
        id: None,
        from: None,
        name: name.to_owned(),
        text: l.text.clone(),
        ts: Ms(l.ts),
        mine: l.mine,
        edited: false,
        delivery: Delivery::Sent,
        pinned: false,
        reply: None,
        image: l.image.clone(),
        poll: None,
        reactions: Vec::new(),
        fwd: None,
        mentions_me: false,
        file: None,
        riff: None,
        system: false,
    }
}

fn waiting_note(id: u64) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(format!("dm-waiting-{id}")))
        .role(Role::Status)
        .pl(gpui::rems(56. / 16.))
        .text_size(gpui::rems(12. / 16.))
        .text_color(rgb(pal().muted))
        .aria_label("Waiting to send")
        .child("Waiting to send")
}

#[cfg(test)]
mod window_tests {
    #![allow(clippy::unwrap_used)]
    use std::rc::Rc;

    use gpui::TestAppContext;
    use pf_core::{AccountVm, ChatVm, Command, DmSync, DmVm, PeopleVm, PersonVm, Phase, SignedInVm};
    use pf_proto::{MemberId, Voice};

    use super::super::harness::shell;

    fn bob_in(room: &str) -> PeopleVm {
        let bob = PersonVm {
            id: MemberId(2),
            name: "bob".into(),
            is_me: false,
            admin: false,
            voice: Voice::Out,
            muted: false,
            deafened: false,
            status: None,
            emoji: None,
            presence: None,
            activity: None,
            ghost: false,
            pic: None,
            profile: None,
            guest: false,
            ears: pf_core::Ears::default(),
            devices: Vec::new(),
            who: Some("a:bob".into()),
            lite: false,
        };
        PeopleVm {
            members: vec![bob],
            room: Some(crate::rooms::room_url("ws://127.0.0.1:1", room)),
            ..PeopleVm::default()
        }
    }

    #[gpui::test]
    fn a_message_waits_for_them_and_block_drops_theirs(cx: &mut TestAppContext) {
        let mut h = shell("inbox", false, cx);
        cx.run_until_parked(); // the first (empty) room view applies before ours
        let here = bob_in("a");
        h.room.send_modify(|r| r.phase = Phase::Joined);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                s.current = Some("a".into());
                s.people = Rc::new(here.clone());
                s.open_dm(&MemberId(2), cx);
                s.people = Rc::default(); // bob goes
                s.people_ui.dm_box.update(cx, |t, cx| t.set_text("hi bob", cx));
                s.submit_dm(cx);
                assert!(s.inbox.core.conv("a:bob").unwrap().lines[0].waiting);
            })
            .unwrap();
        let mut sent = || {
            std::iter::from_fn(|| h.commands.try_recv().ok())
                .filter(|c| matches!(c, Command::SendDm { to, text, .. } if *to == MemberId(2) && text == "hi bob"))
                .count()
        };
        assert_eq!(sent(), 0, "nobody to send it to");
        h.window
            .update(cx, |s, _, cx| {
                s.people = Rc::new(here.clone());
                s.inbox_flush(cx);
                s.inbox_flush(cx);
            })
            .unwrap();
        assert_eq!(sent(), 1, "sent once when they're back");
        h.window
            .update(cx, |s, _, cx| {
                s.toggle_block(&MemberId(2), cx);
                let chat = ChatVm {
                    dms: vec![DmVm {
                        with: MemberId(2),
                        name: "bob".into(),
                        messages: Vec::new(),
                        unread: 3,
                        gone: false,
                    }],
                    ..ChatVm::default()
                };
                let mut dms = chat.dms;
                s.inbox_take("a", &here, &mut dms, cx);
                assert!(dms.is_empty(), "nothing else in the app sees a blocked person's DMs");
            })
            .unwrap();
    }

    #[gpui::test]
    fn an_open_dm_in_the_front_window_is_read_as_it_arrives(cx: &mut TestAppContext) {
        let mut h = shell("inbox-read", false, cx);
        cx.run_until_parked();
        let here = bob_in("a");
        h.room.send_modify(|r| r.phase = Phase::Joined);
        cx.run_until_parked();
        h.window
            .update(cx, |s, window, cx| {
                window.activate_window();
                s.entered = true;
                s.current = Some("a".into());
                s.people = Rc::new(here.clone());
                s.open_dm(&MemberId(2), cx);
            })
            .unwrap();
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                let dm = DmVm {
                    with: MemberId(2),
                    name: "bob".into(),
                    messages: Vec::new(),
                    unread: 1,
                    gone: false,
                };
                s.chat = Rc::new(ChatVm {
                    dms: vec![dm],
                    ..ChatVm::default()
                });
                cx.notify();
            })
            .unwrap();
        cx.run_until_parked();
        let read = std::iter::from_fn(|| h.commands.try_recv().ok())
            .any(|c| matches!(c, Command::ReadDm { with } if with == MemberId(2)));
        assert!(read);
    }

    #[gpui::test]
    fn a_conversations_text_is_selected_and_copied(cx: &mut TestAppContext) {
        let h = shell("inbox-select", false, cx);
        cx.run_until_parked();
        h.room.send_modify(|r| r.phase = Phase::Joined);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                s.entered = true;
                s.current = Some("a".into());
                s.people = Rc::new(bob_in("a"));
                s.open_dm(&MemberId(2), cx);
                for text in ["hello bob", "second line"] {
                    s.people_ui.dm_box.update(cx, |t, cx| t.set_text(text, cx));
                    s.submit_dm(cx);
                }
                cx.notify();
            })
            .unwrap();
        let mut v = gpui::VisualTestContext::from_window(h.window.into(), cx);
        v.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
        v.run_until_parked();
        let area = h
            .window
            .update(&mut v, |s, _, _| s.people_ui.dm_scroll.bounds())
            .unwrap();
        // from the pane's top left to its bottom right: everything said
        let (from, to) = (
            area.origin + gpui::point(gpui::px(20.), gpui::px(5.)),
            area.bottom_right(),
        );
        let none = gpui::Modifiers::default();
        v.simulate_mouse_down(from, gpui::MouseButton::Left, none);
        v.simulate_mouse_move(
            to - gpui::point(gpui::px(40.), gpui::px(3.)),
            gpui::MouseButton::Left,
            none,
        );
        v.simulate_mouse_up(
            to - gpui::point(gpui::px(40.), gpui::px(3.)),
            gpui::MouseButton::Left,
            none,
        );
        v.simulate_keystrokes("secondary-c");
        let got = v.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
        assert!(got.contains("hello bob\nsecond line"), "{got:?}");
    }

    #[gpui::test]
    fn a_conversation_says_where_its_history_is_kept(cx: &mut TestAppContext) {
        let h = shell("inbox-kept", false, cx);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                assert!(s.dms_kept("a:bob").starts_with("Kept on this device only"));
                let mut say = |keyless, dms| {
                    let me = SignedInVm {
                        user: "ann".into(),
                        keyless,
                        dms,
                        ..SignedInVm::default()
                    };
                    let vm = AccountVm {
                        signed_in: Some(me),
                        ..AccountVm::default()
                    };
                    s.set_account(vm, cx);
                    (s.dms_kept("a:bob"), s.dms_kept("a guest"))
                };
                assert!(say(false, DmSync::Not).0.contains("isn't synced yet"));
                assert!(say(true, DmSync::Not).0.contains("type your password"));
                let (theirs, guest) = say(false, DmSync::Synced);
                assert!(theirs.contains("encrypted on your account. Pictures aren't kept"));
                assert_eq!(guest, "Kept on this device only.");
                assert!(
                    say(false, DmSync::Full)
                        .0
                        .contains("oldest messages are only on this device")
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn an_emoji_picked_over_a_conversation_goes_into_its_box(cx: &mut TestAppContext) {
        let h = shell("inbox-emoji", false, cx);
        cx.run_until_parked();
        h.window
            .update(cx, |s, window, cx| {
                s.current = Some("a".into());
                s.people = Rc::new(bob_in("a"));
                s.open_dm(&MemberId(2), cx);
                s.open_picker(None, window, cx);
                s.pick_emoji("🎸", None, window, cx);
                assert_eq!(s.people_ui.dm_box.read(cx).text(), "🎸");
                assert_eq!(s.message.read(cx).text(), "");
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_host_cant_pass_someone_off_as_a_friend(cx: &mut TestAppContext) {
        let mut h = shell("inbox-host", false, cx);
        cx.run_until_parked();
        h.room.send_modify(|r| r.phase = Phase::Joined);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                s.current = Some("a".into());
                s.people = Rc::new(bob_in("a"));
                s.open_dm(&MemberId(2), cx);
                s.people = Rc::default();
                s.inbox.core.queue("a:bob", "for bob", 1);
                // a room someone hosts says its member is bob
                s.current = Some("203.0.113.5".into());
                s.people = Rc::new(bob_in("203.0.113.5"));
                s.inbox_flush(cx);
                let row = pf_core::testing::message("x", "from the liar", 9);
                let mut dms = vec![DmVm {
                    with: MemberId(2),
                    name: "bob".into(),
                    messages: vec![row],
                    unread: 1,
                    gone: false,
                }];
                s.inbox_take("203.0.113.5", &bob_in("203.0.113.5"), &mut dms, cx);
                assert_eq!(s.inbox.core.conv("a:bob").unwrap().lines.len(), 1, "only ours");
                s.toggle_block(&MemberId(2), cx);
                assert!(!s.inbox.core.blocked().contains_key("a:bob"));
                // the next room's chat came before its roster: the last room's ids mean nothing there
                s.current = Some("b".into());
                s.people = Rc::new(bob_in("a"));
                s.inbox_flush(cx);
            })
            .unwrap();
        let sent = std::iter::from_fn(|| h.commands.try_recv().ok()).any(|c| matches!(c, Command::SendDm { .. }));
        assert!(!sent);
    }

    #[gpui::test]
    fn signing_out_takes_the_inbox_off_the_screen_and_sends_nothing(cx: &mut TestAppContext) {
        let mut h = shell("inbox-out", false, cx);
        cx.run_until_parked();
        h.room.send_modify(|r| r.phase = Phase::Joined);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                let signed_in = AccountVm {
                    signed_in: Some(SignedInVm {
                        user: "ann".into(),
                        ..SignedInVm::default()
                    }),
                    ..AccountVm::default()
                };
                s.set_account(signed_in, cx);
                s.current = Some("a".into());
                s.people = Rc::new(bob_in("a"));
                s.open_dm(&MemberId(2), cx);
                s.people = Rc::default(); // bob goes
                s.inbox.core.queue("a:bob", "for bob", 1);
                s.people_ui.dm_box.update(cx, |t, cx| t.set_text("half", cx));
                s.set_account(AccountVm::default(), cx);
                assert!(s.inbox.core.list().is_empty() && s.inbox.open.is_none());
                assert_eq!(s.people_ui.dm_box.read(cx).text().to_string(), "");
                s.people = Rc::new(bob_in("a"));
                s.inbox_flush(cx);
            })
            .unwrap();
        let sent = std::iter::from_fn(|| h.commands.try_recv().ok()).any(|c| matches!(c, Command::SendDm { .. }));
        assert!(!sent);
    }

    fn signed_in(user: &str) -> AccountVm {
        AccountVm {
            signed_in: Some(SignedInVm {
                user: user.into(),
                ..SignedInVm::default()
            }),
            ..AccountVm::default()
        }
    }

    /// Bob and us, as the room knows us.
    fn with_me(room: &str, id: u32, who: &str) -> PeopleVm {
        let mut p = bob_in(room);
        p.members.push(PersonVm {
            id: MemberId(id),
            is_me: true,
            who: Some(who.into()),
            ..p.members[0].clone()
        });
        p
    }

    #[gpui::test]
    fn the_last_persons_room_never_feeds_or_sends_for_the_next_one(cx: &mut TestAppContext) {
        let mut h = shell("inbox-ann-zoe", false, cx);
        cx.run_until_parked();
        h.room.send_modify(|r| r.phase = Phase::Joined);
        cx.run_until_parked();
        let ann = with_me("a", 5, "a:ann");
        h.window
            .update(cx, |s, _, cx| {
                // zoe left a message waiting for bob, the last time they were here
                s.set_account(signed_in("zoe"), cx);
                s.inbox.core.open("a:bob", "bob");
                s.inbox.core.queue("a:bob", "zoe to bob", 1);
                s.set_account(signed_in("ann"), cx);
                s.current = Some("a".into());
                s.current_url = Some(crate::rooms::room_url("ws://127.0.0.1:1", "a").0);
                s.people = Rc::new(ann.clone());
                s.set_account(AccountVm::default(), cx);
                s.set_account(signed_in("zoe"), cx);
                let mut dms = vec![DmVm {
                    with: MemberId(2),
                    name: "bob".into(),
                    messages: vec![pf_core::testing::message("x", "bob to ann", 9)],
                    unread: 1,
                    gone: false,
                }];
                s.inbox_take("a", &ann, &mut dms, cx);
                assert_eq!(s.inbox.core.conv("a:bob").unwrap().lines.len(), 1, "only zoe's own");
                assert!(dms.is_empty(), "nor on screen");
                s.inbox_flush(cx);
            })
            .unwrap();
        let sent: Vec<Command> = std::iter::from_fn(|| h.commands.try_recv().ok()).collect();
        assert!(
            !sent.iter().any(|c| matches!(c, Command::SendDm { .. })),
            "zoe's words must not go out as ann"
        );
        assert!(
            sent.iter().any(|c| matches!(c, Command::Reidentify { .. })),
            "the room is joined again as zoe"
        );
        // a room that still has ann, under any id, is refused by who it says we are; as zoe it works again
        h.window
            .update(cx, |s, _, cx| {
                pf_core::testing::signed_in_as(&s.acct.store, "zoe", "zoe");
                s.people = Rc::new(with_me("a", 5, "a:zoe"));
                s.inbox_flush(cx); // the last person's connection, whatever it says
                s.people = Rc::new(with_me("a", 6, "a:ann"));
                s.inbox_flush(cx);
                s.people = Rc::new(with_me("a", 7, "g:1"));
                s.inbox_flush(cx);
                assert!(s.notice.as_deref().is_some_and(|n| n.contains("you're a guest in a")));
            })
            .unwrap();
        let mut dm = || std::iter::from_fn(|| h.commands.try_recv().ok()).any(|c| matches!(c, Command::SendDm { .. }));
        assert!(!dm());
        h.window
            .update(cx, |s, _, cx| {
                s.people = Rc::new(with_me("a", 5, "a:zoe")); // the id again, from a host that restarted
                s.inbox_flush(cx);
            })
            .unwrap();
        assert!(dm());
    }
}
