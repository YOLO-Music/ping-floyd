//! Inviting someone by who they are (#547): `/invite`, Invite to… on their card, and the card an invited person sees. Only
//! rooms on our own room server count, on both sides: a hosted room can say anyone is anyone, and an invite never leads to
//! another server. One sent while you were away waits on the account server (#548) and joins the same list.
use crate::widgets::motion::{Enter, Motion as _, T_2};
use crate::widgets::tokens as t;
use gpui::rgba;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement,
    Styled, div, rgb,
};
use pf_core::inviting::{Inviter, Near, Plan, Step, near_people, plan, rooms_for};
use pf_core::notify::Target;
use pf_core::{AccountCommand, Command, PeopleVm, PersonVm, Phase, RoomVm, WaitingInvite, is_ours};
use pf_proto::MemberId;

use super::Shell;
use crate::palette::pal;
use crate::rooms::{room_id, room_url};
use crate::widgets::MenuItem;
use crate::widgets::button::{button, quiet};

/// Invites waiting for an answer; past this a new one is dropped.
const WAITING_MAX: usize = 5;

/// Someone gave us access to a room.
pub(super) struct Invited {
    /// Them, as the inbox knows them: Block is the direct messages' one.
    key: String,
    name: String,
    room: String,
}

#[derive(Default)]
pub(super) struct InviteUi {
    inviter: Inviter,
    pub(super) cards: Vec<Invited>,
}

impl Shell {
    fn ours(&self, session: &str) -> bool {
        is_ours(&room_url(&self.server, session).0, &self.server)
    }

    /// The rooms on our own server this device is in now.
    pub(super) fn near(&self) -> Vec<Near> {
        let one = |session: String, room: &RoomVm, people: &PeopleVm| {
            let whole = room.phase == Phase::Joined && people.room.as_ref() == Some(&room_url(&self.server, &session));
            (whole && self.ours(&session)).then(|| Near {
                title: self.saved.title(&session),
                may: room.may_invite,
                people: near_people(people),
                room: session,
            })
        };
        let here = self.current.as_deref().map(room_id);
        let here = here.and_then(|s| one(s, &self.room, &self.people));
        let mut near: Vec<Near> = here.into_iter().collect();
        for (session, room, people) in self.lite_rooms() {
            if near.iter().all(|n| n.room != session) {
                near.extend(one(session, &room, &people));
            }
        }
        near
    }

    /// Runs `text` if it's a command (a line starting with `/` never goes out as a message); false: send it.
    pub(super) fn run_slash(&mut self, text: &str, channel: Option<&str>, cx: &mut Context<Self>) -> Slashed {
        use pf_core::chat::slash::{Here, Outcome, run};
        let members: Vec<_> = (self.people.members.iter())
            .filter(|p| !p.ghost)
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        let (near, room) = (self.near(), self.current.as_deref().map(room_id));
        let here = Here {
            am_admin: self.am_admin(),
            room_has_admin: self.people.members.iter().any(|p| p.admin),
            channel,
            members: &members,
            babytalk: self.room.babytalk,
            near: &near,
            room: room.as_deref(),
        };
        match run(text, &here) {
            Outcome::Chat => return Slashed::Message,
            Outcome::Run(c) => {
                self.notice = None;
                // a new password is saved here once the room says it changed (`got_notice`)
                if let Command::Admin(pf_proto::AdminReq::Password { password }) = &*c {
                    self.new_password = Some(password.clone());
                }
                self.send_command(*c);
            }
            Outcome::Invite(p) => self.invite(p, cx),
            Outcome::InviteLink { text, room } => {
                self.ask(text, "Copy invite link", move |s, cx| s.copy_invite(&room, cx), cx);
            }
            Outcome::Say(s) => {
                self.notice = Some(s);
                cx.notify();
                return Slashed::Refused;
            }
        }
        cx.notify();
        Slashed::Done
    }

    fn invite(&mut self, plan: Plan, cx: &mut Context<Self>) {
        self.notice = Some(format!("Inviting {} to {}…", plan.name, plan.title));
        let step = self.inviting.inviter.start(plan);
        self.invite_step(step, cx);
    }

    fn invite_step(&mut self, step: Step, cx: &mut Context<Self>) {
        match step {
            Step::Send(room, c) if self.current.as_deref().map(room_id).as_ref() == Some(&room) => {
                self.send_command(*c);
            }
            Step::Send(room, c) => self.lite_send(&room, *c),
            Step::Done(text) => {
                self.announcer.say(&text);
                self.notice = Some(text);
            }
            Step::Failed(why) => {
                self.announcer.say(&why);
                self.notice = Some(why);
            }
        }
        cx.notify();
    }

    /// `session`'s answer to a step of our invite.
    pub(super) fn invite_answered(&mut self, session: &str, who: &str, error: Option<&str>, cx: &mut Context<Self>) {
        if let Some(step) = self.inviting.inviter.answer(session, who, error) {
            self.invite_step(step, cx);
        }
    }

    /// Invite to… for someone's card and menu: the rooms you may invite to that they aren't in.
    pub(super) fn invite_items(&self, p: &PersonVm, cx: &mut Context<Self>) -> Option<MenuItem> {
        if p.is_me {
            return None;
        }
        let items = self.invite_rooms(p.who.as_deref()?, cx);
        (!items.is_empty()).then(|| MenuItem::sub("Invite to…", items))
    }

    /// Whether who the room on screen says someone is holds elsewhere: a hosted room's word doesn't.
    pub(super) fn account_room(&self) -> bool {
        self.current.as_deref().is_some_and(|c| self.ours(c))
    }

    pub(super) fn invite_rooms(&self, who: &str, cx: &mut Context<Self>) -> Vec<MenuItem> {
        if !self.account_room() {
            return Vec::new();
        }
        rooms_for(Some(who), &self.near())
            .into_iter()
            .map(|(room, _)| {
                let (t, who, label) = (cx.weak_entity(), who.to_owned(), self.saved.title_at(&room));
                MenuItem::new(label, move |_, cx| {
                    t.update(cx, |s, cx| s.invite_to(&who, &room, cx)).ok();
                })
            })
            .collect()
    }

    /// From the card: checked again now, as rosters change while it's open.
    fn invite_to(&mut self, who: &str, room: &str, cx: &mut Context<Self>) {
        let here = self.current.as_deref().map(room_id);
        match plan(who, room, &self.near(), here.as_deref()) {
            Ok(p) => self.invite(p, cx),
            Err(why) => self.invite_step(Step::Failed(why), cx),
        }
    }

    /// Someone in `session` gave us access to `room`, which is on the server this app is on, as `session` is.
    pub(super) fn invited(&mut self, session: &str, from: &MemberId, room: &str, cx: &mut Context<Self>) {
        if !self.ours(session) || self.near().iter().any(|n| n.room == room) {
            return;
        }
        let here = self.current.as_deref().map(room_id).as_deref() == Some(session);
        let people = if here {
            (*self.people).clone()
        } else {
            (self.lite_people().into_iter())
                .find(|(s, _)| s == session)
                .map_or_else(PeopleVm::default, |p| p.1)
        };
        let Some(p) = people.members.iter().find(|p| p.id == *from && !p.is_me) else {
            return;
        };
        let key = self.inbox_key(session, p);
        let cards = &mut self.inviting.cards;
        if self.inbox.core.hidden(&key) || cards.len() >= WAITING_MAX || cards.iter().any(|c| c.room == room) {
            return;
        }
        let title = format!("{} invites you to {}", p.name, self.saved.title(room));
        cards.push(Invited {
            key,
            name: p.name.clone(),
            room: room.to_owned(),
        });
        self.announcer.say(&title);
        self.notify_view(cx);
        if self.invite_alerts() {
            let body = format!("Open {} to answer", crate::APP_NAME);
            self.notify_ui.remind(&title, &body, Target::Room(session.to_owned()));
        }
        cx.notify();
    }

    /// Whether a new invite gets a desktop notification.
    fn invite_alerts(&self) -> bool {
        // our own setting, as every alert: with no room joined there's no row of ours to read it from
        self.notify_ui.away() && !self.people_ui.me.me.status.dnd()
    }

    /// Invites left while we were away: the ones we're not showing yet.
    pub(super) fn invites_waited(&mut self, waited: Vec<WaitingInvite>) {
        for w in waited {
            let cards = &mut self.inviting.cards;
            // past the most shown, the rest come at the next look: they stay waiting
            if self.inbox.core.hidden(&w.by) || cards.len() >= WAITING_MAX || cards.iter().any(|c| c.room == w.room) {
                continue;
            }
            self.announcer
                .say(&format!("{} invites you to {}", w.name, self.saved.title(&w.room)));
            cards.push(Invited {
                key: w.by, // an account's inbox key is its who
                name: w.name,
                room: w.room,
            });
        }
    }

    /// The invites to show: blocks and rooms may have come after them (at a launch, both do).
    fn waiting(&self) -> Vec<&Invited> {
        if self.inviting.cards.is_empty() {
            return Vec::new();
        }
        let near = self.near();
        (self.inviting.cards.iter())
            .filter(|c| !self.inbox.core.hidden(&c.key) && near.iter().all(|n| n.room != c.room))
            .collect()
    }

    /// Answered, so it stops waiting on the account server too: everyone's to that room, or only `by`'s.
    fn invite_done(&mut self, room: &str, by: Option<&str>) {
        self.inviting
            .cards
            .retain(|c| c.room != room || by.is_some_and(|b| b != c.key));
        self.acct.send(AccountCommand::AnswerInvite {
            room: room.to_owned(),
            by: by.map(str::to_owned),
        });
    }

    fn block_inviter(&mut self, key: &str, name: &str) {
        // as Block in direct messages, which lists them to unblock
        self.inbox.core.block(key, name, super::people::now_ms());
        let theirs = self.inviting.cards.iter().filter(|c| c.key == key);
        for room in theirs.map(|c| c.room.clone()).collect::<Vec<_>>() {
            self.invite_done(&room, Some(key));
        }
    }

    pub(super) fn accept_invite(&mut self, room: &str, cx: &mut Context<Self>) {
        self.invite_done(room, None);
        if self.saved.find(room).is_some() {
            self.lite.refused.remove(room);
            return self.switch_to(room, cx);
        }
        let room = room.to_owned();
        self.unless_busy(
            None,
            "Switch",
            move |s, cx| {
                let name = s.saved.name.clone();
                s.join(&name, &room, "", false, cx);
            },
            cx,
        );
    }

    /// The oldest invite waiting: a card in the corner, never a dialog. It comes from someone else, so it takes no focus:
    /// a key meant for the message box can't answer it. In direct messages they're all in the list instead.
    pub(super) fn render_invited(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.entered && self.inbox.shown {
            return None;
        }
        let c = *self.waiting().first()?;
        let card = self
            .invite_card(0, c, cx)
            .occlude()
            .absolute()
            .bottom(gpui::rems(88. / 16.)) // over the message box, not on it
            .right_4()
            .w(t::u(300.))
            .shadow(t::elev_3())
            .enter(Enter::RISE, T_2);
        Some(card.into_any_element())
    }

    /// Every invite waiting, for the list in direct messages.
    pub(super) fn invite_cards(&self, cx: &mut Context<Self>) -> Vec<gpui::Stateful<gpui::Div>> {
        (self.waiting().into_iter().enumerate())
            .map(|(i, c)| self.invite_card(i, c, cx).mb_2())
            .collect()
    }

    fn invite_card(&self, i: usize, c: &Invited, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (key, name, p) = (c.key.clone(), c.name.clone(), pal());
        let (accept, decline) = (c.room.clone(), c.room.clone());
        let room = self.saved.title(&c.room);
        let title = format!("{name} invites you to {room}");
        // today's sign-in hint card (`.signin-hint`): raised, outlined, its buttons at the right
        div()
            .id(("invited", i))
            .role(Role::Group)
            .aria_label(format!("Invite to {room}"))
            .p(t::S_4)
            .flex()
            .flex_col()
            .gap(t::S_2)
            .rounded(t::R_LG)
            .bg(rgb(p.raised))
            .border_1()
            .border_color(rgba(p.line_2))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(
                div()
                    .text_size(t::FS_SM)
                    .text_color(rgb(p.muted))
                    .child("You can join without a password."),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("invite-accept", "Accept").on_click(cx.listener(move |s, _, _, cx| {
                            s.accept_invite(&accept, cx);
                            cx.notify();
                        })),
                    )
                    .child(
                        quiet("invite-decline", "Decline").on_click(cx.listener(move |s, _, _, cx| {
                            s.invite_done(&decline, None);
                            cx.notify();
                        })),
                    )
                    .child(
                        quiet("invite-block", format!("Block invites from {name}")).on_click(cx.listener(
                            move |s, _, _, cx| {
                                s.block_inviter(&key, &name);
                                cx.notify();
                            },
                        )),
                    ),
            )
    }
}

/// What became of a typed line.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Slashed {
    /// Not a command: send it.
    Message,
    Done,
    /// Said why not: it stays in the box.
    Refused,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use gpui::TestAppContext;

    #[gpui::test]
    fn do_not_disturb_holds_an_invites_notification_with_no_room_joined(cx: &mut TestAppContext) {
        let h = super::super::harness::shell("invite-dnd", false, cx);
        h.window
            .update(cx, |s, _, _| {
                s.notify_ui.core.view.away = true;
                assert!(s.invite_alerts());
                s.people_ui.me.me.status.presence = Some(pf_proto::Presence::Dnd);
                assert!(!s.invite_alerts());
            })
            .unwrap();
    }
}
