//! Invites (#545): a pasted link fills the join card, and Copy invite link copies one that works once where the room makes
//! them, else the password link.
use gpui::{ClipboardItem, Context};
use pf_core::invite::{invite_link, invite_of};
use pf_core::{Command, http_url};

use super::Shell;
use crate::rooms::{is_room, room_id};

pub(super) const NEW_ROOM: &str = "a new room: pick one; open rooms need none";

impl Shell {
    /// Pasted invite text fills the room and its password; a one-time code is kept for the join to that room.
    pub(super) fn fill_invite(&mut self, text: &str, cx: &mut Context<Self>) {
        match invite_of(text) {
            Some(i) => {
                self.form_error = None;
                // a room we've been in may still know us by its saved password: the link then stays unused
                let saved = self.saved.find(&i.room).map(|r| r.password.clone());
                let pw = if i.code.is_some() {
                    saved.unwrap_or_default()
                } else {
                    i.password.clone()
                };
                self.address.update(cx, |t, cx| t.set_text(&i.room, cx));
                self.password.update(cx, |t, cx| t.set_text(&pw, cx));
                if i.code.is_some() {
                    self.info = Some("Invite added: you don't need a password. Press Join.".into());
                }
                self.invite = Some(i);
            }
            None => self.form_error = Some("That invite link isn't valid: ask for a new one.".into()),
        }
        cx.notify();
    }

    /// The one-time code for a join to `address`, if a pasted invite is for it.
    pub(super) fn invite_code(&self, address: &str) -> Option<String> {
        let i = self.invite.as_ref().filter(|i| i.room == room_id(address))?;
        i.code.clone()
    }

    /// The password box answers for itself while a pasted invite is for the room typed in.
    pub(super) fn password_hint(&self, cx: &mut Context<Self>) {
        let invited = self.invite_code(self.address.read(cx).text()).is_some();
        let hint = if invited {
            "not needed: you have an invite"
        } else {
            NEW_ROOM
        };
        self.password.update(cx, |t, _| t.set_placeholder(hint));
    }

    /// Copies an invite to `address`: the room is asked for a link that works once, where it makes them.
    pub(super) fn copy_invite(&mut self, address: &str, cx: &mut Context<Self>) {
        let id = room_id(address);
        if !is_room(address) {
            // an invite opens a room server's room: a link can't point the app at someone's host
            self.notice = Some("Only rooms on the room server have invite links.".into());
        } else if self.current.as_deref().is_some_and(|c| room_id(c) == id) {
            if self.room.links {
                self.send_command(Command::InviteLink);
            } else {
                self.copy_password_invite(address, cx);
            }
        } else if self.lite_links(&id) {
            self.lite_send(&id, Command::InviteLink);
        } else {
            self.copy_password_invite(address, cx);
        }
        cx.notify();
    }

    /// The link for a room that makes none: the password in its fragment, never sent anywhere.
    fn copy_password_invite(&mut self, address: &str, cx: &mut Context<Self>) {
        let pw = (self.saved.find(address)).map_or_else(String::new, |r| r.password.clone());
        let link = invite_link(&http_url(&self.server), &room_id(address), &pw);
        let how = if pw.is_empty() {
            ""
        } else {
            " It carries the room password: share it only with friends."
        };
        self.copied_invite(address, link, how, cx);
    }

    /// The room's answer to `copy_invite`.
    pub(super) fn invite_made(&mut self, address: &str, link: Result<String, String>, cx: &mut Context<Self>) {
        match link {
            Ok(link) => self.copied_invite(address, link, " It works once, for a week.", cx),
            Err(why) => {
                let here = self.current.as_deref().is_some_and(|c| room_id(c) == room_id(address));
                let why = if here {
                    why
                } else {
                    format!("{}: {why}", self.saved.title(address))
                };
                self.announcer.say(&why);
                self.notice = Some(why);
            }
        }
        cx.notify();
    }

    fn copied_invite(&mut self, address: &str, link: String, how: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(link));
        let name = self.saved.title(address);
        let what = if name.eq_ignore_ascii_case(address) {
            "Invite link copied.".to_owned()
        } else {
            format!("Invite link to {name} copied (address: {}).", room_id(address))
        };
        let said = format!("{what}{how}");
        // today's `notice()`: a line at the foot of the chat; with another view up, the toast
        if self.current.as_deref() == Some(address) && !self.inbox.shown && self.pane != super::Pane::Jam {
            self.announcer.say(&said);
            self.chat_note = Some(said.into());
        } else {
            self.notice = Some(said); // a room doesn't show `info`
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use gpui::TestAppContext;
    use pf_core::{Command, Event, Phase, RoomVm};

    use super::super::harness::{Harness, shell};
    use super::NEW_ROOM;

    const LINK: &str = "https://h/#join=den&inv=Ab-_5678901234567890yZ";

    fn sent(h: &mut Harness) -> Vec<Command> {
        std::iter::from_fn(|| h.commands.try_recv().ok()).collect()
    }

    fn clip(cx: &TestAppContext) -> Option<String> {
        cx.read_from_clipboard().and_then(|c| c.text())
    }

    #[gpui::test]
    fn a_pasted_invite_goes_with_the_join_to_its_room_only(cx: &mut TestAppContext) {
        let mut h = shell("invite-paste", false, cx);
        cx.run_until_parked();
        let codes = |h: &mut Harness| -> Vec<Option<String>> {
            (sent(h).into_iter())
                .filter_map(|c| match c {
                    Command::Join(r) => Some(r.inv.clone()),
                    _ => None,
                })
                .collect()
        };
        (h.window)
            .update(cx, |s, _, cx| {
                s.fill_invite(LINK, cx);
                assert_eq!(s.address.read(cx).text(), "den");
                assert_eq!(s.password.read(cx).text(), "");
                assert!(s.info.as_deref().unwrap().contains("Press Join"));
                s.password_hint(cx);
                assert_eq!(s.password.read(cx).placeholder(), "not needed: you have an invite");
                s.address.update(cx, |t, cx| t.set_text("garage", cx));
                s.password_hint(cx);
                assert_eq!(s.password.read(cx).placeholder(), NEW_ROOM, "another room");
                s.join("Cara", "garage", "pw", false, cx);
                s.join("Cara", "Den", "", false, cx);
            })
            .unwrap();
        assert_eq!(codes(&mut h), [None, Some("Ab-_5678901234567890yZ".into())]);
        // refused (the name is taken): the next try has it still; in, it's done with
        (h.window)
            .update(cx, |s, _, cx| {
                s.join("Bea", "den", "", false, cx);
                let room = RoomVm {
                    phase: Phase::Joined,
                    ..RoomVm::default()
                };
                s.set_room(room, cx);
                s.join("Bea", "den", "", false, cx);
            })
            .unwrap();
        assert_eq!(codes(&mut h), [Some("Ab-_5678901234567890yZ".into()), None]);
    }

    #[gpui::test]
    fn copy_invite_asks_a_room_that_makes_links_and_else_copies_the_password(cx: &mut TestAppContext) {
        let mut h = shell("invite-copy", false, cx);
        cx.run_until_parked();
        (h.window)
            .update(cx, |s, _, cx| {
                s.saved.remember("den", "s3cret", "Cara", 1).unwrap();
                s.current = Some("den".into());
                s.copy_invite("den", cx);
                assert!(s.chat_note.as_deref().unwrap().contains("carries the room password"));
            })
            .unwrap();
        assert!(clip(cx).unwrap().ends_with("/#join=den&pw=s3cret"));
        sent(&mut h);
        (h.window)
            .update(cx, |s, _, cx| {
                s.room.links = true;
                s.copy_invite("den", cx);
            })
            .unwrap();
        assert_eq!(sent(&mut h), [Command::InviteLink]);
        assert!(
            clip(cx).unwrap().ends_with("pw=s3cret"),
            "nothing new until the room answers"
        );
        (h.window)
            .update(cx, |s, _, cx| {
                s.room_event(None, Event::InviteLink(LINK.into()), cx);
                assert_eq!(
                    s.chat_note.as_deref(),
                    Some("Invite link copied. It works once, for a week.")
                );
            })
            .unwrap();
        assert_eq!(clip(cx).as_deref(), Some(LINK));
        (h.window)
            .update(cx, |s, _, cx| {
                s.room_event(
                    None,
                    Event::InviteRefused("Only room admins can invite here.".into()),
                    cx,
                );
                assert_eq!(s.notice.as_deref(), Some("Only room admins can invite here."));
            })
            .unwrap();
        assert_eq!(clip(cx).as_deref(), Some(LINK), "a refusal leaves the clipboard");
    }
}
