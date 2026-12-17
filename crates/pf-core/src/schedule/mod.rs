//! Scheduled jams (parity.md "Scheduled jams"; `renderer/events.ts` and shared/rules.ts `eventChange` today): the room's
//! list, your answer to each (Going is the room's; Maybe and No are kept on this device for the session), the reminder
//! 10 minutes before, and the .ics ([`ics`]). Pure: the Store feeds it the room's `events` and asks what is due.
mod ics;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use pf_proto::{EventReq, Ms, RoomEvent};
use serde::{Deserialize, Serialize};

pub use ics::{file_name, ics};

/// The reminder comes this long before the start (`REMIND_MS`).
pub const REMIND_MS: u64 = 10 * 60_000;

/// Your answer to a scheduled jam.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rsvp {
    Going,
    Maybe,
    No,
}

impl Rsvp {
    pub const ALL: [Rsvp; 3] = [Rsvp::Going, Rsvp::Maybe, Rsvp::No];

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Rsvp::Going => "Going",
            Rsvp::Maybe => "Maybe",
            Rsvp::No => "Can't go",
        }
    }
}

/// What the UI asks about scheduled jams.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", content = "c", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ScheduleCmd {
    Add {
        title: String,
        when: Ms,
        voice: Option<String>,
    },
    /// Its maker or an admin (the room decides).
    Edit {
        id: String,
        title: String,
        when: Ms,
        voice: Option<String>,
    },
    Rsvp {
        id: String,
        rsvp: Rsvp,
    },
    /// Its maker or an admin (the room decides).
    Delete {
        id: String,
    },
}

/// One scheduled jam as the UI draws it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JamEventVm {
    pub id: String,
    pub title: String,
    pub when: Ms,
    pub voice: Option<String>,
    pub by: String,
    /// Who is going, by name.
    pub going: Vec<String>,
    /// Your answer, if you gave one.
    pub me: Option<Rsvp>,
    /// You made it (the room's say): you may edit and delete it. An admin may too.
    pub mine: bool,
}

/// The room's scheduled jams, soonest first.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleVm {
    /// The room sent its list (an older server sends none: no calendar button).
    pub known: bool,
    pub events: Vec<JamEventVm>,
}

/// A reminder to show: a chat notice and a desktop notification.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reminder {
    pub id: String,
    pub text: String,
}

#[derive(Default)]
pub struct Schedule {
    events: Vec<RoomEvent>,
    mine: BTreeSet<String>,
    known: bool,
    /// Maybe and No: kept here, not in the room.
    local: BTreeMap<String, Rsvp>,
    /// Event id -> the start it was reminded for (a jam moved to another time reminds again).
    reminded: BTreeMap<String, u64>,
}

impl Schedule {
    /// The room's list (after each welcome and every change). Answers for jams that went are forgotten.
    pub fn set(&mut self, events: Vec<RoomEvent>, mine: Vec<String>) {
        self.known = true;
        self.local.retain(|id, _| events.iter().any(|e| &e.id == id));
        self.reminded.retain(|id, _| events.iter().any(|e| &e.id == id));
        self.events = events;
        self.mine = mine.into_iter().collect();
    }

    /// Another room, or left: nothing carries over.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// The room request for a command, after the local part of it (Maybe, No) took effect. `me` is our name.
    pub fn request(&mut self, c: ScheduleCmd, me: &str) -> Option<EventReq> {
        match c {
            ScheduleCmd::Add { title, when, voice } => Some(EventReq::Add { title, when, voice }),
            ScheduleCmd::Edit { id, title, when, voice } => Some(EventReq::Edit { id, title, when, voice }),
            ScheduleCmd::Delete { id } => Some(EventReq::Delete { id }),
            ScheduleCmd::Rsvp { id, rsvp } => {
                let e = self.events.iter().find(|e| e.id == id)?;
                let going = e.going.iter().any(|n| n == me);
                match rsvp {
                    Rsvp::Going => {
                        self.local.remove(&id);
                        (!going).then_some(EventReq::Rsvp { id, going: true })
                    }
                    other => {
                        self.local.insert(id.clone(), other);
                        going.then_some(EventReq::Rsvp { id, going: false })
                    }
                }
            }
        }
    }

    fn answer(&self, e: &RoomEvent, me: &str) -> Option<Rsvp> {
        if e.going.iter().any(|n| n == me) {
            Some(Rsvp::Going)
        } else {
            self.local.get(&e.id).copied()
        }
    }

    pub fn vm(&self, me: &str) -> ScheduleVm {
        let mut events: Vec<JamEventVm> = self
            .events
            .iter()
            .map(|e| JamEventVm {
                id: e.id.clone(),
                title: e.title.clone(),
                when: Ms(e.when.0),
                voice: e.voice.clone(),
                by: e.by.clone(),
                going: e.going.clone(),
                me: self.answer(e, me),
                mine: self.mine.contains(&e.id) || (self.mine.is_empty() && e.by == me && !me.is_empty()),
            })
            .collect();
        events.sort_by_key(|e| e.when.0);
        ScheduleVm {
            known: self.known,
            events,
        }
    }

    /// Jams you are going to (or may): the ones a reminder is for.
    fn remindable(&self, me: &str, now: u64) -> impl Iterator<Item = &RoomEvent> {
        self.events.iter().filter(move |e| {
            e.when.0 > now
                && self.reminded.get(&e.id) != Some(&e.when.0)
                && matches!(self.answer(e, me), Some(Rsvp::Going | Rsvp::Maybe))
        })
    }

    /// The reminders due at `now` (each once; a timer that fires late, after the computer slept, still says it before the
    /// start, never after).
    pub fn due(&mut self, me: &str, now: u64) -> Vec<Reminder> {
        let due: Vec<Reminder> = self
            .remindable(me, now)
            .filter(|e| now + REMIND_MS >= e.when.0)
            .map(|e| {
                let min = (e.when.0 - now).div_ceil(60_000).max(1);
                let place = e.voice.as_ref().map_or_else(String::new, |v| format!(", in {v}"));
                Reminder {
                    id: e.id.clone(),
                    text: format!("{} starts in {min} min{place}.", e.title),
                }
            })
            .collect();
        for r in &due {
            if let Some(e) = self.events.iter().find(|e| e.id == r.id) {
                self.reminded.insert(r.id.clone(), e.when.0);
            }
        }
        due
    }

    /// When the next reminder is due (ms), if any.
    pub fn wake_at(&self, me: &str, now: u64) -> Option<u64> {
        self.remindable(me, now)
            .map(|e| e.when.0.saturating_sub(REMIND_MS))
            .min()
    }
}
