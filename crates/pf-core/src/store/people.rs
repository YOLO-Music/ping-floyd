//! The roster: who is here, away or offline, and our own picture and profile.

use std::collections::BTreeSet;

use pf_proto::{ClientMsg, Member, MemberId, Profile, Voice};
use std::time::Duration;

use super::{GHOST, Store};
use crate::platform::{Clock, Identity, ReadStore, Socket};
use crate::vm::{Event, OfflineVm, PersonVm};

/// The room takes one profile change per 2 s and drops the rest silently (as `sendProfile` today).
const PROFILE_GAP_MS: u64 = 2100;
/// The Offline group's length (as `renderMembers` today; the room sends at most as many).
const OFFLINE_MAX: usize = 100;

pub(super) const NO_PROFILE: &str = "{}";

fn profile_json(p: Option<&Profile>) -> String {
    p.and_then(|p| serde_json::to_string(p).ok())
        .unwrap_or_else(|| NO_PROFILE.into())
}

impl<S: Socket, C: Clock, I: Identity, R: ReadStore> Store<S, C, I, R> {
    /// Sends our profile if the room doesn't have it yet, no sooner than `PROFILE_GAP_MS` after the last.
    pub(super) fn send_profile(&mut self) {
        self.profile_timer = None;
        if !self.is_joined() || profile_json(self.my_profile.as_ref()) == self.sent_profile {
            return;
        }
        let wait = (self.profile_at + PROFILE_GAP_MS).saturating_sub(self.clock.now_ms());
        self.profile_timer = Some(Box::pin(self.clock.sleep(Duration::from_millis(wait))));
    }

    pub(super) fn profile_due(&mut self) {
        self.profile_timer = None;
        let Some(profile) = self.my_profile.clone() else { return };
        self.sent_profile = profile_json(Some(&profile));
        self.profile_at = self.clock.now_ms();
        self.send(&ClientMsg::Profile { profile });
    }

    /// The room's name and picture as it says them, held to the limits (a friend's host is not ours).
    pub(super) fn set_look(&mut self, name: Option<String>, pic: Option<String>) {
        self.room.name = name
            .map(|n| n.chars().filter(|c| !c.is_control()).take(40).collect::<String>())
            .filter(|n| !n.is_empty());
        self.room.pic = pic
            .filter(|p| p.len() <= 65536 && (p.starts_with("data:image/png;") || p.starts_with("data:image/gif;")))
            .map(Into::into);
    }

    pub(super) fn members(&mut self, members: Vec<Member>, gone: Option<&MemberId>) {
        // ghosts: friends who dropped out with us stay as they were until they're back (in voice again, if they were),
        // gone for good (kicked, left voice: `gone`), or their name is back under another id (names are unique in a
        // room, and compared in lowercase)
        // a friend in our call who drops without `gone` is reconnecting: a ghost too, so the call holds
        if let Some(mine) = &self.voice {
            let dropped: Vec<Member> = (self.raw.iter())
                .filter(|m| Some(&m.id) != self.room.me.as_ref() && Some(&m.id) != gone)
                .filter(|m| matches!(&m.voice, Voice::In(c) if c == mine))
                .filter(|m| !members.iter().chain(&self.ghosts).any(|o| o.id == m.id))
                .cloned()
                .collect();
            if !dropped.is_empty() {
                // shortcut: one timer for all ghosts, so an earlier one can stay up to 40 s. A deadline each, and
                // ending one when its call drops (today's app), if that's ever noticed.
                self.ghost_timer = Some(Box::pin(self.clock.sleep(GHOST)));
                self.ghosts.extend(dropped);
                self.signals_lost = true;
            }
        }
        self.ghosts.retain(|g| {
            let name = g.name.to_lowercase();
            let back = members
                .iter()
                .find(|m| m.id == g.id)
                .is_some_and(|m| m.voice != Voice::Out || g.voice == Voice::Out);
            // an account can have another device here, under the same name: only one in voice is them back
            let account = g.who.as_deref().is_some_and(|w| w.starts_with("a:"));
            let other = (members.iter())
                .any(|m| m.id != g.id && m.name.to_lowercase() == name && (m.voice != Voice::Out || !account));
            Some(&g.id) != gone && !back && !other
        });
        if self.ghosts.is_empty() {
            self.ghost_timer = None;
        }
        // a rename sticks: the next join says the roster's name for us, not the one we started with
        if let (Some(me), Some(req)) = (&self.room.me, &mut self.req)
            && let Some(m) = members.iter().find(|m| &m.id == me)
        {
            req.name.clone_from(&m.name);
        }
        // here now: Online, and not Offline again unless the room says so
        for w in members.iter().filter_map(|m| m.who.as_ref()) {
            self.offline.remove(w);
        }
        // a rename keeps the mix we set for them (people.ts `rosterChanged`)
        let renamed: Vec<(String, String)> = (self.raw.iter())
            .filter_map(|old| {
                let m = members.iter().find(|m| m.id == old.id && m.name != old.name)?;
                Some((old.name.clone(), m.name.clone()))
            })
            .collect();
        for (from, to) in renamed {
            self.ears_renamed(&from, &to);
        }
        let before = std::mem::replace(&mut self.raw, members);
        for a in self.jam_watch.roster(&before, &self.raw, &self.room.me) {
            self.event(Event::JamAlert(a));
        }
        let fx = self.jam.roster(&self.raw, self.clock.now_ms());
        self.jam_effects(fx);
        self.paint_people();
        self.paint_typing();
        self.find_dms();
        self.paint_dms();
    }

    /// Everyone here by device, ghosts too (true), and the voice each counts in: one back in the room but not yet in
    /// voice again is still in the call, as before the drop.
    pub(super) fn present(&self) -> impl Iterator<Item = (&Member, bool, &Voice)> {
        let ghost = |id: &MemberId| self.ghosts.iter().find(|g| g.id == *id);
        (self.raw.iter())
            .map(move |m| (m, false, ghost(&m.id).map_or(&m.voice, |g| &g.voice)))
            .chain(
                (self.ghosts.iter())
                    .filter(|g| !self.raw.iter().any(|m| m.id == g.id))
                    .map(|g| (g, true, &g.voice)),
            )
    }

    pub(super) fn paint_people(&mut self) {
        let me = self.room.me.clone();
        let person = |m: &Member, ghost: bool, voice: Voice| PersonVm {
            id: m.id.clone(),
            name: m.name.clone(),
            is_me: Some(&m.id) == me.as_ref(),
            admin: m.admin,
            voice,
            muted: m.muted == Some(true),
            deafened: m.deafened == Some(true),
            status: m.status.clone(),
            emoji: m.emoji.clone(),
            presence: m.presence.clone(),
            activity: m.activity.clone(),
            ghost,
            pic: self.pics.get(&m.id).cloned(),
            profile: self.profiles.get(&m.id).cloned(),
            guest: self.accounts && !m.who.as_deref().is_some_and(|w| w.starts_with("a:")),
            ears: self.ears_for(&m.name),
            devices: Vec::new(),
            who: m.who.clone(),
            lite: m.lite == Some(true),
        };
        let rows = self
            .present()
            .map(|(m, ghost, v)| person(m, ghost, v.clone()))
            .collect();
        let known: Vec<&Member> = self.raw.iter().chain(&self.ghosts).collect();
        self.people.members = crate::account::one_per_person(rows, &known);
        // the same first device in voice whose voice the merged row shows
        let who = |id: &MemberId| {
            let who = known.iter().find(|m| m.id == *id)?.who.as_deref()?;
            who.starts_with("a:").then_some(who)
        };
        let calls = (self.people.members.iter())
            .filter(|p| !p.is_me && p.voice != Voice::Out)
            .filter_map(|p| {
                let account = who(&p.id)?;
                let (m, ..) =
                    (self.present()).find(|(m, _, v)| **v != Voice::Out && m.who.as_deref() == Some(account))?;
                (m.id != p.id).then(|| (p.id.clone(), m.id.clone()))
            })
            .collect();
        self.people.calls = calls;
        // our merged row borrows any device's voice: say when it isn't this one's (by the roster, as the row is)
        let mine = self.raw.iter().find(|m| Some(&m.id) == me.as_ref());
        self.people.elsewhere = mine
            .filter(|m| m.voice == Voice::Out)
            .and_then(|m| m.who.as_ref().filter(|w| w.starts_with("a:")))
            .and_then(|who| {
                self.raw
                    .iter()
                    .filter(|m| m.who.as_ref() == Some(who))
                    .find_map(|m| match &m.voice {
                        Voice::In(c) => Some(c.clone()),
                        Voice::Out => None,
                    })
            });
        // a reconnecting friend still shown (a ghost) is never Offline too
        let here: BTreeSet<&String> = self
            .raw
            .iter()
            .chain(&self.ghosts)
            .filter_map(|m| m.who.as_ref())
            .collect();
        let mut offline: Vec<OfflineVm> = self
            .offline
            .values()
            .filter(|o| !here.contains(&o.who))
            .cloned()
            .collect();
        offline.sort_by_key(|o| std::cmp::Reverse(o.seen.0));
        offline.truncate(OFFLINE_MAX);
        self.people.offline = offline;
    }
}
