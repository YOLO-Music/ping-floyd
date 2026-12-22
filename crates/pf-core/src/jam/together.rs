//! Playing together (today's `renderer/together.ts`, rules.ts `togetherOf`): the room clock, a click for everyone in
//! your voice channel, and a song played for everyone. Every app makes its own sound at the same room time; none of
//! it goes into the call. Pure state: the frames to send and the events for the app come back, the engine schedules
//! the sound itself (`pf-engine`'s `JamPlayAt` and `JamGroupClick`, in this computer's clock).
//!
//! The clock's milliseconds are the Store's (`Clock::now_ms`, since the epoch): the room's offset is added to them to
//! give room time, and taken off a room time to give the engine's.

use pf_proto::{ClickState, MemberId};
use serde_json::{Value, json};

use crate::helpers::clock::{ClockOffset, Sample, clock_of};

/// Round trips in one sync, one after another.
const ROUNDS: usize = 8;
/// While a click or a song runs, clocks drift a few ms a minute: a new round every 2 minutes.
const RESYNC_MS: u64 = 120_000;
/// A late Join starts where everyone is this far from now.
const JOIN_AHEAD_MS: f64 = 300.0;
/// Ahead of the room's relay, so the message reaches everyone before it starts.
const CLICK_AHEAD_MS: f64 = 400.0;
const PLAY_AHEAD_MS: f64 = 500.0;
/// The words when a song plays for everyone and a click is asked.
pub const PLAYING: &str =
    "A song is playing for everyone: its own Click (the jam room's) is the metronome until it stops.";

/// A click's beat 0 and its tempo, in this computer's clock (what the engine plays on).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Grid {
    pub at: f64,
    pub bpm: f64,
    pub beats: u32,
}

/// The room's click, as it said (room time).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClickRun {
    pub id: Option<u64>,
    pub bpm: f64,
    pub beats: u32,
    pub at: f64,
}

/// The room's play for everyone, as it said (room time; `from` in samples).
#[derive(Debug, Clone, PartialEq)]
pub struct PlayRun {
    pub id: Option<u64>,
    pub song: String,
    pub from: f64,
    pub at: f64,
    pub loop_: Option<(f64, f64)>,
}

/// What a `play` frame was.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Got {
    Stop,
    /// Another play, and what that does to the one before it (`Replaced` or `Gone`), if there was one.
    New(Option<TogetherEvent>),
    Same,
}

/// What the app does for it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum TogetherEvent {
    /// The click's grid for the engine, or none: stopped.
    Click(Option<Grid>),
    /// Someone started `song` for everyone (us too: `mine`). The app joins it with `JamCmd::JoinPlay` when it can (the
    /// song open, or nothing busy), else offers Join.
    Played { song: String, by: String, mine: bool },
    /// Join: play `song` from sample `from` plus `late_ms` of what's gone by, heard at `at` (this computer's clock),
    /// wrapped into `loop_` (bars from 0, `to` not in it) as everyone's was.
    Start {
        song: String,
        from: f64,
        at: f64,
        late_ms: f64,
        loop_: Option<(f64, f64)>,
    },
    /// The play ended (stopped, or we left voice): stop what we joined.
    Stopped,
    /// A play we hadn't joined ended, or another took its place: its Join offer is off.
    Gone,
    /// Another play took the place of the one we'd joined, which we haven't joined: the old one is over.
    Replaced,
}

/// What the jam bar shows.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TogetherVm {
    /// "Clock in sync ±N ms": the uncertainty, or none yet ("Syncing the clock…").
    pub sync_ms: Option<u32>,
    /// The room's click: tempo, meter, whose (`mine`, else `by`'s name).
    pub click: Option<ClickVm>,
    /// A song playing for everyone (`song` its id), and whether we joined it.
    pub play: Option<PlayVm>,
    /// Something to say under the buttons ("Tempo 20 to 300…").
    pub note: Option<String>,
    /// In a voice channel: the buttons work only there.
    pub in_voice: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClickVm {
    pub bpm: f64,
    pub beats: u32,
    pub mine: bool,
    pub by: String,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayVm {
    pub song: String,
    pub mine: bool,
    pub by: String,
    pub joined: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Together {
    round: Vec<Sample>,
    clock: Option<ClockOffset>,
    synced: bool,
    synced_at: Option<u64>,
    click: Option<ClickRun>,
    play: Option<PlayRun>,
    joined: bool,
    /// The call is deafened: the click is silent.
    deafened: bool,
    note: Option<String>,
}

/// Samples and milliseconds go out as whole numbers: pf-proto reads them so, and pf-relay drops a `1.0`.
fn whole(x: f64) -> u64 {
    x.round() as u64 // saturates: never below 0
}

fn num(v: &Value, k: &str) -> Option<f64> {
    v.get(k)?.as_f64().filter(|x| x.is_finite())
}

impl Together {
    // ---- the room clock ----

    pub fn offset(&self) -> f64 {
        self.clock.map_or(0.0, |c| c.offset)
    }

    pub fn room_now(&self, now: u64) -> f64 {
        now as f64 + self.offset()
    }

    fn local(&self, room: f64) -> f64 {
        room - self.offset()
    }

    pub fn sync_ms(&self) -> Option<u32> {
        self.clock.map(|c| (c.rtt / 2.0).ceil().max(1.0) as u32)
    }

    /// A round of round trips starts: its first `{t:'time'}`.
    pub fn start_round(&mut self, now: u64) -> Value {
        self.round.clear();
        self.synced_at = Some(now);
        json!({ "t": "time", "c": now })
    }

    /// When a new round is due while something plays together.
    pub fn resync_at(&self) -> Option<u64> {
        (self.click.is_some() || self.play.is_some()).then(|| self.synced_at.map_or(0, |t| t + RESYNC_MS))
    }

    /// Joined voice: a round if the last is over 60 s old.
    pub fn stale(&self, now: u64) -> bool {
        self.synced_at.is_none_or(|t| now.saturating_sub(t) > 60_000)
    }

    /// An answer: the next round trip (a round is `ROUNDS`), and whether the clock changed (a running click's grid moves
    /// with it). The first round improves with each answer; a later one replaces the clock only once complete.
    pub fn got_time(&mut self, v: &Value, now: u64) -> (Option<Value>, bool) {
        let (Some(c), Some(s)) = (num(v, "c"), num(v, "s")) else {
            return (None, false);
        };
        self.round.push(Sample { c, s, r: now as f64 });
        let was = self.clock;
        if !self.synced || self.round.len() == ROUNDS {
            self.clock = clock_of(self.round.iter().copied());
        }
        let next = if self.round.len() < ROUNDS {
            Some(json!({ "t": "time", "c": now }))
        } else {
            self.synced = true;
            None
        };
        (next, self.clock != was)
    }

    // ---- the click ----

    pub fn grid(&self) -> Option<Grid> {
        self.click.filter(|_| !self.deafened).map(|k| Grid {
            at: self.local(k.at),
            bpm: k.bpm,
            beats: k.beats,
        })
    }

    /// Deafened (or not): whether that changed.
    pub fn set_deafened(&mut self, on: bool) -> bool {
        std::mem::replace(&mut self.deafened, on) != on
    }

    pub fn click(&self) -> Option<ClickRun> {
        self.click
    }

    /// The click we hear, on its own grid at the bar nearest now (the room takes a start within 10 s): a rejoin sends
    /// it, for a room that forgot it.
    pub fn click_back(&self, now: u64) -> Option<ClickState> {
        let k = self.click?;
        let bar = f64::from(k.beats) * 60_000.0 / k.bpm;
        Some(ClickState {
            bpm: k.bpm,
            beats: k.beats,
            at: k.at + ((self.room_now(now) - k.at) / bar).round() * bar,
            id: k.id.and_then(|i| u32::try_from(i).ok()).map(MemberId),
        })
    }

    /// `{t:'click', id, bpm, beats, at}` from the room (also on joining a channel where one runs; without `bpm`: none).
    /// Whether it changed (the grid for the engine is then `grid()`).
    pub fn got_click(&mut self, v: &Value) -> bool {
        let id = v.get("id").and_then(Value::as_u64);
        let next = num(v, "bpm").filter(|b| *b > 0.0).and_then(|bpm| {
            Some(ClickRun {
                id,
                bpm,
                beats: u32::try_from(v.get("beats")?.as_u64()?).ok()?.max(1),
                at: num(v, "at")?,
            })
        });
        // ours again on its own grid (a reconnect): its scheduled beats stand
        if let (Some(k), Some(n)) = (self.click, next) {
            let bar = f64::from(k.beats) * 60_000.0 / k.bpm;
            let d = (n.at - k.at) / bar;
            if (n.bpm - k.bpm).abs() < 1e-9 && n.beats == k.beats && (d - d.round()).abs() * bar < 1.0 {
                self.click = Some(ClickRun { id, ..k });
                return false;
            }
        }
        if next == self.click {
            return false;
        }
        self.click = next;
        true
    }

    /// Start (or change) the click: `{t:'click', bpm, beats, at}` 400 ms ahead. Not while a song plays for everyone
    /// (one metronome), and tempo 20 to 300, 1 to 12 beats a bar.
    pub fn send_click(&mut self, bpm: f64, beats: u32, now: u64) -> Option<Value> {
        self.note = None;
        if self.play.is_some() && self.click.is_none() {
            self.note = Some(PLAYING.into());
            return None;
        }
        let bpm = bpm.round();
        if !(20.0..=300.0).contains(&bpm) || !(1..=12).contains(&beats) {
            self.note = Some("Tempo 20 to 300, 1 to 12 beats a bar.".into());
            return None;
        }
        Some(json!({ "t": "click", "bpm": bpm, "beats": beats, "at": whole(self.room_now(now) + CLICK_AHEAD_MS) }))
    }

    // ---- play for everyone ----

    pub fn play(&self) -> Option<&PlayRun> {
        self.play.as_ref()
    }

    pub fn joined(&self) -> bool {
        self.joined
    }

    /// `{t:'play', song, from, at, loop?, id}`, or without `song`: stopped.
    pub fn got_play(&mut self, v: &Value) -> Got {
        let Some(song) = v.get("song").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return Got::Stop;
        };
        let Some(at) = num(v, "at") else {
            return Got::Same;
        };
        let run = PlayRun {
            id: v.get("id").and_then(Value::as_u64),
            song: song.to_owned(),
            at,
            from: num(v, "from").unwrap_or(0.0),
            // the wire counts bars from 1 (`to` the first one after the loop), the app from 0
            loop_: v
                .get("loop")
                .and_then(|l| Some((num(l, "from")? - 1.0, num(l, "to")? - 1.0))),
        };
        // the same one again (a jam voice's kept play, after a reconnect): it plays on
        if let Some(was) = &self.play
            && (was.song.as_str(), was.from, was.at, was.id) == (run.song.as_str(), run.from, run.at, run.id)
        {
            return Got::Same;
        }
        // having joined the last one says nothing about this one
        let over = self.end().map(|e| match e {
            TogetherEvent::Stopped => TogetherEvent::Replaced,
            e => e,
        });
        self.play = Some(run);
        Got::New(over)
    }

    /// The play ended, or we left voice: what we joined stops.
    pub fn end(&mut self) -> Option<TogetherEvent> {
        self.play.take()?;
        Some(if std::mem::take(&mut self.joined) {
            TogetherEvent::Stopped
        } else {
            TogetherEvent::Gone
        })
    }

    /// The transport's Play while Plays for is Everyone.
    pub fn send_play(&mut self, song: &str, from: f64, loop_: Option<(f64, f64)>, now: u64) -> Value {
        let mut m = json!({
            "t": "play", "song": song, "from": whole(from), "at": whole(self.room_now(now) + PLAY_AHEAD_MS)
        });
        if let Some((a, b)) = loop_ {
            m["loop"] = json!({ "from": a + 1.0, "to": b + 1.0 });
        }
        m
    }

    /// Join the room's play: where everyone is 300 ms from now when it started already.
    pub fn join(&mut self, now: u64) -> Option<TogetherEvent> {
        let p = self.play.clone()?;
        self.joined = true;
        let late = self.room_now(now) + JOIN_AHEAD_MS - p.at;
        let at_room = if late > 0.0 { p.at + late } else { p.at };
        Some(TogetherEvent::Start {
            song: p.song,
            from: p.from,
            at: self.local(at_room),
            late_ms: late.max(0.0),
            loop_: p.loop_,
        })
    }

    /// Joined by hand (the starter's own app, or a Join pressed).
    pub fn leave_play(&mut self) {
        self.joined = false;
    }

    /// Out of voice (or into another channel): nothing of it is ours any more.
    pub fn left_voice(&mut self) -> Vec<TogetherEvent> {
        let mut out = Vec::new();
        if self.click.take().is_some() {
            out.push(TogetherEvent::Click(None));
        }
        out.extend(self.end());
        out
    }

    pub fn note(&self) -> Option<String> {
        self.note.clone()
    }

    pub fn set_note(&mut self, n: Option<String>) {
        self.note = n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(t: &mut Together, c: u64, server: u64, r: u64) -> (Option<Value>, bool) {
        t.got_time(&json!({ "t": "time", "c": c, "s": server }), r)
    }

    #[test]
    fn a_round_of_eight_keeps_the_quickest_and_stops() {
        let mut t = Together::default();
        let first = t.start_round(1_000);
        assert_eq!(first, json!({ "t": "time", "c": 1000 }));
        // the server's clock is 500 ahead; the 4th trip is the quickest (4 ms)
        for i in 0..8u64 {
            let c = 1_000 + i * 100;
            let rtt = if i == 3 { 4 } else { 20 };
            let (next, _) = answer(&mut t, c, c + rtt / 2 + 500, c + rtt);
            assert_eq!(next.is_some(), i < 7, "eight round trips in all");
        }
        assert!((t.offset() - 500.0).abs() < 1e-9);
        assert_eq!(t.sync_ms(), Some(2), "±rtt/2");
    }

    #[test]
    fn a_click_follows_the_room_and_its_own_grid_is_left_alone() {
        let mut t = Together::default();
        let k = json!({ "t": "click", "id": 2, "bpm": 120, "beats": 4, "at": 10_000 });
        assert!(t.got_click(&k));
        let g = t.grid().unwrap();
        assert_eq!((g.at, g.bpm, g.beats), (10_000.0, 120.0, 4));
        assert!(!t.got_click(&k), "the same again");
        // a reconnect hands back the same grid a bar (2000 ms) later: scheduled beats stand
        let again = json!({ "t": "click", "id": 2, "bpm": 120, "beats": 4, "at": 12_000 });
        assert!(!t.got_click(&again));
        assert_eq!(t.click().unwrap().at, 10_000.0);
        let faster = json!({ "t": "click", "id": 2, "bpm": 90, "beats": 4, "at": 12_000 });
        assert!(t.got_click(&faster));
        assert!(t.got_click(&json!({ "t": "click" })) && t.grid().is_none(), "stopped");
    }

    #[test]
    fn the_click_is_refused_while_a_song_plays_for_everyone_and_out_of_range() {
        let mut t = Together::default();
        assert!(t.send_click(10.0, 4, 0).is_none());
        assert_eq!(t.note().as_deref(), Some("Tempo 20 to 300, 1 to 12 beats a bar."));
        let m = t.send_click(120.0, 4, 1_000).unwrap();
        assert_eq!(m["at"], json!(1_400));
        t.got_play(&json!({ "t": "play", "id": 1, "song": "s1", "from": 0, "at": 5000 }));
        assert!(t.send_click(120.0, 4, 1_000).is_none());
        assert_eq!(t.note().as_deref(), Some(PLAYING));
    }

    #[test]
    fn a_late_join_starts_where_everyone_is_300_ms_from_now() {
        let mut t = Together::default();
        t.got_play(&json!({ "t": "play", "id": 2, "song": "s1", "from": 48_000, "at": 10_000 }));
        let Some(TogetherEvent::Start { at, late_ms, from, .. }) = t.join(10_000) else {
            panic!("joins")
        };
        assert_eq!(
            (from, late_ms, at),
            (48_000.0, 300.0, 10_300.0),
            "300 ms late: where it is then"
        );
        let Some(TogetherEvent::Start { at, late_ms, .. }) = t.join(9_000) else {
            panic!()
        };
        assert_eq!((at, late_ms), (10_000.0, 0.0), "early: on time");
        assert!(t.joined());
        assert_eq!(t.end(), Some(TogetherEvent::Stopped));
        assert_eq!(t.end(), None);
    }

    #[test]
    fn the_same_play_again_is_ignored() {
        let mut t = Together::default();
        let p = json!({ "t": "play", "id": 2, "song": "s1", "from": 0, "at": 10_000 });
        t.got_play(&p);
        let before = t.play().cloned();
        t.got_play(&p);
        assert_eq!(t.play().cloned(), before);
    }
}
