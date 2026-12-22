//! The room's jam frames: a song as it came, and the room's refusals.

use pf_proto::ServerMsg;
use serde::Deserialize;
use serde_json::Value;

use crate::jam::js::{get, same, str_of};
use crate::jam::news::{self};

use crate::jam::rules::over_limits;

use super::{Effects, JamEvent, JamState, Open, Pending, RATION_MS, SLOW, SLOW_MS, forget, same_change};

/// How the room's refusals of a jam change begin (rules.ts jamChange and jamBatch, `LIMITS.jamEdit`, the worker's write
/// budget; each up to its first variable part). Before the room echoes `req`, only a notice saying one of these is an
/// op's refusal. `tests/jam_rules.rs` checks every refusal in the fixtures is one.
const REFUSALS: &[&str] = &[
    "A bar has 1 to 12 beats.",
    "A batch holds 1 to 16 changes.",
    "A bounce is FLAC or WAV.",
    "A comp has ",
    "A comp needs passes to pick from",
    "A fade is a whole number of samples.",
    "A file can be up to ",
    "A key is a short text.",
    "A loop goes from one bar to a later one.",
    "A marker sits on a whole beat of the song.",
    "A note holds ",
    "A note is text up to ",
    "A region holds up to ",
    "A room holds ",
    "A song holds ",
    "A song needs a name.",
    "A song plays ",
    "A take can't play past the end of its recording.",
    "A take can't start before the song.",
    "A take folder holds ",
    "A track's EQ is ",
    "An instrument track takes MIDI, not a recording",
    "Audio goes on an audio track",
    "Bad tracks to record.",
    "Everyone, or the maker and admins.",
    "Give both parts the same gain first.",
    "Link a Google Drive first",
    "MIDI goes on an instrument track.",
    "No such pass.",
    "Notes go on an instrument track.",
    "Only the song's maker or a room admin",
    "Only an admin can delete a track with someone else's takes.",
    "Only takes split from one recording",
    "Only whoever made the song (or an admin) can delete it.",
    "Only whoever recorded it (or an admin) can delete a take.",
    "Only whoever wrote it (or an admin) can change a note.",
    "Pick another take first.",
    "Slow down: too many jam changes at once.",
    "Someone else changed these notes",
    "Slow down: too many uploads this minute.",
    "Slow down: your connection has saved a lot in this room today.",
    "Song notes are text up to ",
    "Split inside the take.",
    "That bounce has no place on the timeline.",
    "That change can't go in a batch.",
    "That marker is gone.",
    "That note has no place on the timeline.",
    "That note is gone.",
    "That pass has nothing there.",
    "That region has no place on the timeline.",
    "That region is gone.",
    "That song is gone.",
    "That take has no place on the timeline.",
    "That take is gone",
    "That take is on the Drive already.",
    "That take's dry copy has a bad name.",
    "Only its maker can upload a dry take.",
    "That dry take is uploaded already.",
    "A dry take is FLAC or WAV.",
    "That track is gone.",
    "The count-in is 0, 1 or 2 bars.",
    "That track plays audio, not an instrument.",
    "The fades are longer than the take.",
    "The room is full (",
    "The room's Google Drive is full (",
    "The tempo goes from 30 to 300 BPM.",
    "The tracks changed meanwhile: try again.",
    "These parts have different takes in their folders",
    "This song's notes are full",
    "Unknown color.",
    "Unknown jam change.",
    "Unknown note change.",
    "Unknown sound.",
    "WAV, AIFF, FLAC, Ogg or MP3 only.",
    "You have ",
];

/// The room's words refusing a jam change (a record lock's: "<name> is recording …: wait for the take.").
pub fn is_refusal(text: &str) -> bool {
    REFUSALS.iter().any(|r| text.starts_with(r))
        || (text.contains(" is recording") && text.ends_with("wait for the take."))
}

#[derive(Deserialize)]
struct Head<'a> {
    #[serde(borrow)]
    t: &'a str,
}

const DRAG_MS: u64 = 2_000;

impl JamState {
    /// A frame from the room; jam ones are ours (`jamSong`, a `notice` answering our `req`). Others: nothing.
    pub fn frame(&mut self, text: &str, now: u64) -> Effects {
        let mut fx = Effects::default();
        let Ok(head) = serde_json::from_str::<Head>(text) else {
            return fx;
        };
        if matches!(head.t, "time" | "click" | "play") {
            self.together_frame(head.t, text, now, &mut fx);
            self.paint();
            return fx;
        }
        if head.t == "jamDrag" {
            self.drag_frame(text, now);
            return fx;
        }
        if !matches!(head.t, "jamSong" | "notice" | "jamTicket") {
            return fx;
        }
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return fx;
        };
        let req = get(&v, "req")
            .and_then(Value::as_u64)
            .and_then(|r| u32::try_from(r).ok());
        // the room refuses an edit with a req as a ticket when the address's write budget is spent
        let edit = req.is_some_and(|r| self.pending.iter().any(|p| p.req == r));
        if head.t == "jamTicket" && edit {
            let e = str_of(&v, "error")
                .unwrap_or("The room refused that change.")
                .to_owned();
            self.refused(req, &e, now, &mut fx);
        } else if head.t == "jamTicket" {
            self.ticket(&v, req, now, &mut fx);
        } else if head.t == "notice" {
            self.refused(req, str_of(&v, "text").unwrap_or(""), now, &mut fx);
        } else {
            self.song(&v, req, now, &mut fx);
        }
        fx
    }

    /// A friend's drag (#697): drawn until they let go, or for 2 s of silence.
    fn drag_frame(&mut self, text: &str, now: u64) {
        let Ok(Some(ServerMsg::JamDrag { id, song, at })) = pf_proto::parse_server(text) else {
            return;
        };
        if self.open.as_ref().is_none_or(|o| o.id != song.0) {
            return;
        }
        let id = u64::from(id.0);
        if at.is_empty() {
            self.drags.remove(&id);
        } else {
            self.drags.insert(id, (now + DRAG_MS, at));
        }
        self.paint();
    }

    fn mine_from(&self, from: Option<&Value>) -> bool {
        let me = self.me.as_ref().and_then(|m| serde_json::to_value(m).ok());
        from.is_some() && same(from, me.as_ref())
    }

    pub(super) fn song(&mut self, v: &Value, req: Option<u32>, now: u64, fx: &mut Effects) {
        let Some(song) = get(v, "song") else { return };
        let id = str_of(song, "id").unwrap_or("").to_owned();
        let from_me = self.mine_from(get(v, "from"));
        if req.is_some() {
            self.req_ok = true;
        }
        // the ack, whichever song is open: exact by req; from an older room, a song from us that is my op's own change
        let acked = match req {
            Some(r) => self.pending.iter().position(|p| p.req == r),
            None if from_me && !self.req_ok => self
                .pending
                .iter()
                .position(|p| p.sent && p.song == id)
                .filter(|&i| self.own_change(&self.pending[i], song, now)),
            None => None,
        };
        let ids = acked.and_then(|i| self.pending.remove(i)).map(|p| {
            self.slow_n = 0;
            self.touch();
            p.makes
        });
        self.settle(song, ids);
        if self.left.remove(&id).is_some() && self.pending.iter().any(|p| p.song == id) {
            self.left.insert(id.clone(), song.clone());
        }
        if get(v, "created") == Some(&Value::Bool(true)) && from_me {
            // ours: the app that made it opens it, as today
            self.open_song(&id, fx);
            fx.events.push(JamEvent::Opened(id.clone()));
        }
        if get(song, "deleted") == Some(&Value::Bool(true)) {
            self.pending.retain(|p| p.song != id);
            if self.open.as_ref().is_some_and(|o| o.id == id) {
                let r = self.db.0.as_ref().map(|d| d.drop_song(&self.room, &id));
                self.db_ok(r);
                self.kept.remove(&id);
                self.open = None;
                self.status = Some("This song was deleted.".into());
            }
            self.refresh(now, fx);
            return;
        }
        if self.open.as_ref().is_none_or(|o| o.id != id) {
            self.refresh(now, fx);
            return;
        }
        // a relayed song can be anything: one no room allows isn't taken (it would freeze the app)
        if let Some(e) = over_limits(song) {
            self.status = Some(e);
            self.refresh(now, fx);
            return;
        }
        let Some(o) = self.open.as_mut().filter(|o| o.id == id) else {
            return;
        };
        o.dirty = true;
        let first = !o.fresh;
        o.fresh = true;
        o.confirmed = Some(song.clone());
        if first {
            o.news = news::diff(o.seen.as_ref(), song);
            if let Some(line) = o.news.removed_line() {
                self.status = Some(line);
            }
        }
        let r = self
            .db
            .0
            .as_ref()
            .map(|d| d.put_song(&self.room, &id, &song.to_string()));
        if self.db_ok(r).is_some() {
            self.kept.entry(id).or_insert(None);
        }
        self.refresh(now, fx);
    }

    /// Closing `o` with ops on it still waiting: its song is kept, to tell an older room's answer to them.
    pub(super) fn keep_left(&mut self, o: &Open) {
        if let Some(c) = &o.confirmed
            && self.pending.iter().any(|p| p.song == o.id)
        {
            self.left.insert(o.id.clone(), c.clone());
        }
    }

    /// An older room's song from me is the in-flight op's ack only if it is that op's change on the song we had (a song
    /// we don't hold: taken as it, today's assumption).
    fn own_change(&self, p: &Pending, song: &Value, now: u64) -> bool {
        let open = self.open.as_ref().filter(|o| o.id == p.song);
        let Some(had) = open.map_or_else(|| self.left.get(&p.song), |o| o.confirmed.as_ref()) else {
            return true;
        };
        let made = open.map_or(&[][..], |o| o.made.as_slice());
        self.apply(had, &p.msg, now, made)
            .is_ok_and(|want| same_change(&want, song))
    }

    fn refused(&mut self, req: Option<u32>, text: &str, now: u64, fx: &mut Effects) {
        // an older room's refusal carries no req: a notice in the room's refusal words while an op is in flight is its
        let i = match req {
            Some(r) => self.pending.iter().position(|p| p.req == r),
            None if !self.req_ok && is_refusal(text) => self.pending.iter().position(|p| p.sent),
            None => None,
        };
        match i {
            // the ration spent anyway (another app at the same address): the op waits and goes again
            Some(i) if text == SLOW => {
                if let Some(p) = self.pending.get_mut(i) {
                    p.sent = false;
                }
                self.slow_until = now + (SLOW_MS << self.slow_n.min(4)).min(RATION_MS);
                self.slow_n += 1;
            }
            Some(i) => {
                if let Some(p) = self.pending.remove(i) {
                    if let Some(o) = self.open.as_mut().filter(|o| o.id == p.song) {
                        forget(o, p.req);
                    }
                    self.drop_made(&p.song, p.makes);
                }
                self.status = Some(text.to_owned());
                self.touch();
            }
            // our req on something not queued (a lock, a new song): its words
            None if req.is_some_and(|r| r > 0 && r <= self.req) => self.status = Some(text.to_owned()),
            None => return,
        }
        self.refresh(now, fx);
    }
}
