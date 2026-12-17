//! Recording a take (#1028; parity.md's jam recording rows), ported from renderer/jam-take.ts `record` and its helpers
//! in jam-pass.ts and jam-play.ts:
//! - which strips record onto which tracks (each track's Input and R: [`Arms`]);
//! - what the room would refuse anyway, and whose record lock is in the way;
//! - the record point, the count-in and Punch's pre-roll ([`start_of`]), and where a punch stops ([`punch_stop`]);
//! - the take's steps: lock, arm, record, stop, land ([`Recorder`]), as plain commands for the jam core and the engine;
//! - the take's mute in a voice channel ([`RecMute`]);
//! - a take recorded over a clip joining its take folder ([`over_take`]).
//!
//! The engine records every armed strip from the same sample and reports each take's passes, already placed by its
//! latency (jam-next.md §1.5), so loop passes land as lanes and several strips line up with no math here. The UI owns a
//! `Recorder` beside the jam core and feeds it what the core's view model shows.

use serde_json::Value;

use super::engine::{ArmTake, EngineCmd, EngineEvent};
use super::files::{dry_file, take_file};
use super::js::{list, nan, same};
use super::pass::{Pass, Span, punch_ends};
use super::rules::{CLIPS, LANES, RATE, TRACKS};
use super::state::JamCmd;
use super::take::Sidecar;
use super::vm::LockVm;

/// How long Record waits for the room's lock before giving up (ms).
pub const LOCK_WAIT: u64 = 5000;

// ---------- arms (#719): each track's Input and R, set together

/// Each track's Input (a strip's key onto a track id) and which tracks are armed. A track takes one strip and a strip
/// feeds one track; a track without an Input is never armed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Arms {
    pub routes: Vec<(String, Value)>,
    pub armed: Vec<Value>,
}

impl Arms {
    /// `key` onto `track` (`key` `None`: the track has none; `track` `None`: the strip feeds none).
    #[must_use]
    pub fn route(&self, key: Option<&str>, track: Option<&Value>) -> Vec<(String, Value)> {
        let mut out: Vec<(String, Value)> = self
            .routes
            .iter()
            .filter(|(k, t)| Some(k.as_str()) != key && !same(Some(t), track))
            .cloned()
            .collect();
        if let (Some(k), Some(t)) = (key, track) {
            out.push((k.to_owned(), t.clone()));
        }
        out
    }

    /// A track's Input and its R: `arm` arms `track`; tracks left without an Input are disarmed.
    #[must_use]
    pub fn set_input(&self, key: Option<&str>, track: Option<&Value>, arm: bool) -> Self {
        let routes = self.route(key, track);
        let fed = |t: &Value| routes.iter().any(|(_, x)| same(Some(x), Some(t)));
        let mut armed: Vec<Value> = Vec::new();
        for t in self.armed.iter().chain(track) {
            let this = same(Some(t), track);
            if fed(t) && (!this || arm) && !armed.iter().any(|a| same(Some(a), Some(t))) {
                armed.push(t.clone());
            }
        }
        Self { routes, armed }
    }

    /// What a take records: each armed track's Input that can record (`strips`) on a track still in the song
    /// (`tracks`), else `fallback` onto a new track (`None`), else nothing.
    #[must_use]
    pub fn plan(&self, strips: &[&str], tracks: &[Value], fallback: Option<&str>) -> Vec<(String, Option<Value>)> {
        let has = |all: &[Value], t: &Value| all.iter().any(|x| same(Some(x), Some(t)));
        let on: Vec<(String, Option<Value>)> = self
            .routes
            .iter()
            .filter(|(k, t)| has(&self.armed, t) && strips.contains(&k.as_str()) && has(tracks, t))
            .map(|(k, t)| (k.clone(), Some(t.clone())))
            .collect();
        if on.is_empty() {
            fallback.map_or_default(|f| vec![(f.to_owned(), None)])
        } else {
            on
        }
    }
}

// ---------- before the lock

/// What the room would refuse anyway, in its words (rules.ts), said before asking for the lock.
pub fn refusal(song: &Value, plan: &[(String, Option<Value>)]) -> Option<String> {
    let new_tracks = plan.iter().filter(|(_, t)| t.is_none()).count() as f64;
    let clips: f64 = list(song, "tracks").iter().map(|t| list(t, "clips").len() as f64).sum();
    if list(song, "tracks").len() as f64 + new_tracks > TRACKS {
        return Some(format!("A song holds {TRACKS} tracks. Delete one first."));
    }
    (clips + plan.len() as f64 > CLIPS).then(|| format!("A song holds {CLIPS} takes. Delete some first."))
}

/// Someone else's record lock on a track this take lands on (or an older app's on the whole song).
pub fn blocked_by<'a>(locks: &'a [LockVm], plan: &[(String, Option<Value>)]) -> Option<&'a LockVm> {
    locks.iter().find(|l| {
        !l.mine
            && l.tracks.as_ref().is_none_or(|held| {
                plan.iter()
                    .any(|(_, t)| t.as_ref().is_some_and(|t| held.iter().any(|h| same(Some(h), Some(t)))))
            })
    })
}

/// Why Record can't start, for its title and the line by it (empty: it can).
pub fn why_not(plan: &[(String, Option<Value>)], locks: &[LockVm]) -> String {
    if plan.is_empty() {
        return "Its Low latency input isn't open yet".into();
    }
    match blocked_by(locks, plan) {
        Some(l) if l.tracks.is_some() => format!(
            "{} is recording on a track you armed: disarm it to record onto a new track",
            l.name
        ),
        Some(l) => format!("{} is recording in this song", l.name),
        None => String::new(),
    }
}

// ---------- where a take starts and stops

/// The transport as Record finds it (samples, the song's tempo and meter, the jam room's switches).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transport {
    pub playhead: f64,
    pub playing: bool,
    pub bpm: f64,
    pub beats: f64,
    /// The cycle, while it's on.
    pub cycle: Option<Span>,
    /// Punch in and out, while Punch is on.
    pub punch: Option<Span>,
    pub snap: bool,
    /// Bars of count-in.
    pub count_in: u32,
}

impl Transport {
    /// A bar in samples.
    pub fn bar(&self) -> f64 {
        RATE * 60.0 / self.bpm * self.beats
    }
}

/// How a take starts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Start {
    /// Where playing starts from (after the count-in).
    pub from: f64,
    /// The record point: where the take starts, its sidecar's `start`.
    pub at: f64,
    /// Bars of count-in for this take: Punch has at least one (its pre-roll).
    pub count_in: u32,
    /// Playing is stopped first: a punch counts in from its pre-roll, as from a stop.
    pub stop_first: bool,
    pub punch: Option<Span>,
    pub cycle: Option<Span>,
}

/// Takes start on a bar line: the punch-in, else the cycle's start, else the playhead's bar (Snap), else the playhead.
/// Playing on (no punch), the take starts where the playhead is when it lands.
pub fn start_of(t: &Transport) -> Start {
    let count_in = if t.punch.is_some() {
        t.count_in.max(1)
    } else {
        t.count_in
    };
    let from = match (t.punch, t.cycle) {
        (Some(p), _) => p.start,
        (None, Some(c)) => c.start,
        _ if t.snap => (t.playhead.max(0.0) / t.bar()).floor() * t.bar(),
        _ => t.playhead,
    }
    .round();
    let stop_first = t.punch.is_some() && t.playing;
    let playing_on = t.playing && !stop_first;
    Start {
        from,
        at: if playing_on { t.playhead.round() } else { from },
        count_in,
        stop_first,
        punch: t.punch,
        cycle: t.cycle,
    }
}

/// Where a punched take stops by itself (`None`: it doesn't, the punch overlapping a running cycle): half a second, the
/// largest Recording offset and the armed strips' slowest plug-ins past the punch-out, so the cut (`take_place`) is
/// exact. `offsets` and `latencies` in samples.
pub fn punch_stop(punch: Span, cycle: Option<Span>, offsets: &[f64], latencies: &[f64]) -> Option<f64> {
    let most = |l: &[f64]| l.iter().copied().fold(0.0, f64::max);
    punch_ends(punch, cycle).then(|| punch.end + RATE / 2.0 + most(offsets) + most(latencies))
}

/// A Recording offset (ms) in samples.
pub fn offset_samples(ms: f64) -> f64 {
    (ms * RATE / 1000.0).round()
}

// ---------- the take

/// A strip a take records.
#[derive(Debug, Clone, PartialEq)]
pub struct Strip {
    pub key: String,
    /// Low latency: its take is FLAC, else WAV (parity.md).
    pub low_latency: bool,
    /// Record a dry copy too (#477).
    pub dry: bool,
    /// Its device's Recording offset (samples).
    pub offset: f64,
    /// Its plug-ins' latency (samples).
    pub latency: f64,
}

impl Strip {
    /// Its take file's kind.
    pub fn ext(&self) -> &'static str {
        if self.low_latency { "flac" } else { "wav" }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Idle,
    /// Waiting for the room's record lock (Record reads Cancel).
    Locking,
    Recording,
    /// The engine is closing the files (Saving…).
    Stopping,
}

/// What a step asks of the jam core and the engine, and what to say (`Some("")` clears the line).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Out {
    pub jam: Vec<JamCmd>,
    pub engine: Vec<EngineCmd>,
    pub status: Option<String>,
}

/// The open song as the view model has it, and where the files go.
#[derive(Debug, Clone, Copy)]
pub struct Song<'a> {
    pub id: &'a str,
    pub json: &'a Value,
    pub room: &'a str,
    pub locks: &'a [LockVm],
    /// The jam room's folder (`None`: nothing records, as on the web).
    pub dir: Option<&'a std::path::Path>,
}

/// One take, from Record to its files in the outbox.
#[derive(Debug, Default)]
pub struct Recorder {
    phase: Phase,
    /// Counts takes: the mute holds per take ([`RecMute`]).
    serial: u64,
    since: u64,
    song: String,
    plan: Vec<(Strip, Option<Value>)>,
    /// The take ids, by strip key, once armed.
    takes: Vec<(String, String)>,
}

impl Recorder {
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The take under way, if any (its serial number).
    pub fn take(&self) -> Option<u64> {
        (self.phase != Phase::Idle).then_some(self.serial)
    }

    /// Record pressed: a take starts by asking for the lock on the tracks it lands on; pressed again, it stops.
    pub fn record(&mut self, song: Song<'_>, plan: Vec<(Strip, Option<Value>)>, now: u64) -> Out {
        if self.phase != Phase::Idle {
            return self.stop();
        }
        let keys: Vec<(String, Option<Value>)> = plan.iter().map(|(s, t)| (s.key.clone(), t.clone())).collect();
        if plan.is_empty() || song.dir.is_none() || blocked_by(song.locks, &keys).is_some() {
            return Out::default(); // Record is disabled, with its why
        }
        if let Some(no) = refusal(song.json, &keys) {
            return Out {
                status: Some(no),
                ..Out::default()
            };
        }
        self.serial += 1;
        self.phase = Phase::Locking;
        self.since = now;
        song.id.clone_into(&mut self.song);
        let tracks = plan.iter().filter_map(|(_, t)| t.clone()).collect();
        let takes = u32::try_from(plan.len()).unwrap_or(u32::MAX);
        self.plan = plan;
        Out {
            jam: vec![JamCmd::Lock { tracks, takes }],
            status: Some(String::new()),
            ..Out::default()
        }
    }

    /// Each view model change, and each second while locking: the lock came (the take starts), the room refused it
    /// (`refused`: its words are already in the status line), or it never came.
    pub fn update(
        &mut self,
        song: Song<'_>,
        t: &Transport,
        refused: bool,
        now: u64,
        new_id: &mut dyn FnMut() -> String,
    ) -> Out {
        if self.phase != Phase::Locking {
            return Out::default();
        }
        if song.id != self.song || refused {
            return self.give_up(None);
        }
        if song.locks.iter().any(|l| l.mine) {
            return self.begin(song, t, new_id);
        }
        if now.saturating_sub(self.since) >= LOCK_WAIT {
            return self.give_up(Some("Couldn't start recording: the room server didn't answer."));
        }
        Out::default()
    }

    fn give_up(&mut self, why: Option<&str>) -> Out {
        self.phase = Phase::Idle;
        self.plan.clear();
        Out {
            jam: vec![JamCmd::Unlock], // also a lock that comes after we stopped waiting
            status: why.map(str::to_owned),
            ..Out::default()
        }
    }

    /// The lock is ours: every strip's sidecar, then the engine counts in and records.
    fn begin(&mut self, song: Song<'_>, t: &Transport, new_id: &mut dyn FnMut() -> String) -> Out {
        let Some(dir) = song.dir else { return self.give_up(None) };
        let s = start_of(t);
        let mut out = Out::default();
        let mut arm = Vec::new();
        self.takes.clear();
        for (strip, track) in &self.plan {
            let id = new_id();
            let ext = strip.ext();
            let dry = strip.dry.then(|| dry_file(dir, &id, ext)).flatten();
            let Some(path) = take_file(dir, &id, ext) else {
                return self.give_up(Some("Couldn't record: a take's file name was refused."));
            };
            #[allow(clippy::cast_possible_truncation)] // a sample on the timeline: far under 2^63
            let start = s.at as i64;
            out.jam.push(JamCmd::TakeArmed(Sidecar {
                id: id.clone(),
                room: song.room.to_owned(),
                song: song.id.to_owned(),
                track: track.clone().unwrap_or(Value::Null),
                start,
                punch: s.punch,
                strip: strip.key.clone(),
                ext: ext.to_owned(),
                dry: dry.is_some().then(|| id.clone()),
                passes: Vec::new(),
                done: false,
                offline: false,
            }));
            arm.push(ArmTake {
                strip: strip.key.clone(),
                path: path.to_string_lossy().into_owned(),
                dry_path: dry.map(|d| d.to_string_lossy().into_owned()),
            });
            self.takes.push((strip.key.clone(), id));
        }
        if s.stop_first {
            out.engine.push(EngineCmd::Stop);
        }
        if !t.playing || s.stop_first {
            out.engine.push(EngineCmd::Seek(s.from));
        }
        out.engine.push(EngineCmd::CountIn(s.count_in));
        let offsets: Vec<f64> = self.plan.iter().map(|(x, _)| x.offset).collect();
        let latencies: Vec<f64> = self.plan.iter().map(|(x, _)| x.latency).collect();
        let stop = s
            .punch
            .and_then(|p| punch_stop(p, s.cycle, &offsets, &latencies).map(|end| (p.start, end)));
        out.engine.push(EngineCmd::Punch(stop));
        // shortcut: one offset for every strip, as today's Low latency strips share the first's; per strip once the
        // engine's Arm takes one per take (#979)
        out.engine.push(EngineCmd::Arm {
            takes: arm,
            adjust: offsets.first().copied().unwrap_or(0.0),
        });
        out.engine.push(EngineCmd::Record { on: true });
        self.phase = Phase::Recording;
        out
    }

    /// Stop (or Cancel while locking): the engine stops, the files close and `TakeDone` follows. Pressed again after a
    /// punch-out stopped the take, playing stops too.
    pub fn stop(&mut self) -> Out {
        match self.phase {
            Phase::Idle => Out::default(),
            Phase::Locking => self.give_up(None),
            Phase::Recording | Phase::Stopping => {
                self.phase = Phase::Stopping;
                Out {
                    engine: vec![EngineCmd::Stop],
                    ..Out::default()
                }
            }
        }
    }

    /// The engine's word: the take's files closed (each with its passes, placed), or the engine went down mid-take
    /// (its files are crashed takes: the journal lands them).
    pub fn engine(&mut self, ev: &EngineEvent) -> Out {
        if !matches!(self.phase, Phase::Recording | Phase::Stopping) {
            return Out::default();
        }
        let mut out = match ev {
            EngineEvent::TakeDone { takes } => {
                let mut out = Out::default();
                for f in takes {
                    if let Some((_, id)) = self.takes.iter().find(|(k, _)| *k == f.strip) {
                        out.jam.push(JamCmd::TakeDone {
                            id: id.clone(),
                            passes: f.passes.clone(),
                        });
                    }
                }
                if takes.iter().any(|f| f.dropped > 0) {
                    out.status = Some(
                        "Saved, but your disk fell behind: the take has gaps, and what came after a gap is out of time."
                            .into(),
                    );
                }
                out
            }
            EngineEvent::Faulted(_) => Out {
                status: Some("The audio engine stopped: what was recorded is kept on this computer.".into()),
                ..Out::default()
            },
            _ => return Out::default(),
        };
        out.jam.push(JamCmd::Unlock);
        self.phase = Phase::Idle;
        self.plan.clear();
        self.takes.clear();
        out
    }
}

// ---------- the take's mute in a voice channel

/// A take mutes you in a voice channel the way the master Mute does (friends shouldn't hear it), except in the song's
/// own jam voice, which hears takes live. The end unmutes only if the take muted you; an Unmute meanwhile stands.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RecMute {
    muted_for: Option<u64>,
    by_take: bool,
}

impl RecMute {
    /// `take`: the take under way ([`Recorder::take`]); `muted`: the call's Mute now. Gives the new Mute when the take
    /// changes it.
    pub fn apply(&mut self, take: Option<u64>, in_song_voice: bool, muted: bool) -> Option<bool> {
        match take {
            Some(t) if self.muted_for != Some(t) && !in_song_voice => {
                self.muted_for = Some(t);
                (!muted).then(|| {
                    self.by_take = true;
                    true
                })
            }
            None if self.by_take => {
                self.by_take = false;
                Some(false)
            }
            _ => None,
        }
    }

    /// The Mute is the take's: not saved as yours, and push-to-talk leaves it alone.
    pub fn by_take(&self) -> bool {
        self.by_take
    }
}

// ---------- recording over a take

/// Recording over a take (Logic's take folder): the clip on `track` the new take's passes overlap most, whose folder
/// the take joins as new lanes (the upload's `into`), or `None` (a clip of its own; also when the folder is full).
pub fn over_take(song: &Value, track: &Value, passes: &[Pass]) -> Option<Value> {
    let t = list(song, "tracks").iter().find(|t| same(t.get("id"), Some(track)))?;
    let over = |c: &Value| {
        let (s, l) = (nan(c, "start"), nan(c, "length"));
        passes
            .iter()
            .map(|p| ((p.start + p.length).min(s + l) - p.start.max(s)).max(0.0))
            .sum::<f64>()
    };
    let mut best: Option<(&Value, f64)> = None;
    for c in list(t, "clips") {
        let o = over(c);
        if o > best.map_or(0.0, |(_, b)| b) {
            best = Some((c, o));
        }
    }
    let (c, _) = best?;
    let lanes = c.get("lanes").and_then(Value::as_array).map_or(1, Vec::len);
    ((lanes + passes.len()) as f64 <= LANES)
        .then(|| c.get("id").cloned())
        .flatten()
}

#[cfg(test)]
mod tests;
