//! The main thread's side of the jam room: requests, arming and recording takes, and what the callback is told.

use super::{
    Click, Control, Ends, Finish, Group, Latency, Loader, MAX_AHEAD, MEASURED_MAX, Msg, Place, Player, STEMS,
    TAKE_RING, Taps, Writer, player_with, sample, wall_ms, write_takes,
};
use crate::stream::Pool;
use crate::wire::{JamArmTake, JamTrack, Request};
use pf_audio::Tap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{Ordering::Acquire, Ordering::Relaxed, Ordering::Release};
use std::sync::mpsc::{self};

impl Control {
    /// Starts the loader thread: files are decoded there, never on the main thread (the watchdog) or the audio one.
    pub(crate) fn start() -> std::io::Result<Self> {
        let (load, songs) = mpsc::channel::<(Vec<JamTrack>, bool)>();
        let (done, loaded) = mpsc::channel();
        let pool = Pool::start()?;
        std::thread::Builder::new()
            .name("pf-engine-jam".into())
            .spawn(move || {
                let mut files = Loader::new(Some(pool));
                while let Ok(mut next) = songs.recv() {
                    while let Ok(newer) = songs.try_recv() {
                        next = newer; // only the newest is worth decoding
                    }
                    let mut song = files.song(&next.0);
                    song.private = next.1;
                    if done.send(Arc::new(song)).is_err() {
                        return;
                    }
                }
            })?;
        Ok(Self {
            load,
            loaded,
            ends: None,
            song: None,
            playing: false,
            shared_play: None,
            cycle: None,
            click: None,
            group: None,
            rec: Arc::default(),
            seq: 0,
            recording: (false, None),
            held: None,
            writer: None,
            latency: Latency::default(),
            elsewhere: None,
            chains: Vec::new(),
            adjust: 0.0,
            stem_strips: [None; STEMS],
            ahead: [0; STEMS],
            into: [None; STEMS],
            buses: 0,
            lanes: Arc::default(),
            at: 0,
            pos: 0,
        })
    }

    /// A player for a new device's callback, sharing the take's record.
    pub(crate) fn player(&self) -> (Ends, Player) {
        player_with(Arc::clone(&self.rec), Arc::clone(&self.lanes))
    }

    /// Where an instrument on `stem`'s strip reads its notes.
    pub(crate) fn seat(&self, stem: usize) -> super::Seat {
        super::Seat::new(Arc::clone(&self.lanes), Some(stem))
    }

    /// A strip's inserts now delay it by `frames`.
    pub(crate) fn chain(&mut self, strip: usize, frames: usize) {
        if self.chains.len() <= strip {
            self.chains.resize(strip + 1, 0);
        }
        self.chains[strip] = frames;
        self.send_ahead(false);
    }

    /// The strips were rebuilt: strip `i` is the old strip `from[i]` (carried, its latency known) or new (none yet).
    pub(crate) fn remap(&mut self, from: &[Option<usize>]) {
        let old = std::mem::take(&mut self.chains);
        self.chains = from
            .iter()
            .map(|j| j.and_then(|j| old.get(j).copied()).unwrap_or(0))
            .collect();
        self.send_ahead(false);
    }

    /// The strips now: which reads each stem.
    pub(crate) fn stems(&mut self, inputs: impl IntoIterator<Item = crate::wire::InputSpec>) {
        self.stem_strips = [None; STEMS];
        self.into = [None; STEMS];
        let mut buses = 0;
        for (i, input) in inputs.into_iter().enumerate() {
            use crate::wire::InputSpec::{Bus, Jam, JamInto};
            let (Jam(k) | JamInto(k, _) | Bus(k)) = input else {
                continue;
            };
            if let Some(s) = self.stem_strips.get_mut(k) {
                s.get_or_insert(i);
                match input {
                    JamInto(_, bus) => self.into[k] = Some(bus).filter(|&b| b < STEMS),
                    Bus(_) => buses |= 1 << k,
                    _ => {}
                }
            }
        }
        self.buses = buses;
        self.send_ahead(false);
    }

    /// Tells the player each stem's read-ahead when it changed (or `always`).
    fn send_ahead(&mut self, always: bool) {
        let chain = |k: usize| {
            self.stem_strips[k]
                .and_then(|s| self.chains.get(s))
                .map_or(0, |&f| (f as u64).min(MAX_AHEAD))
        };
        // a strip into a bus is heard after both racks
        let ahead = std::array::from_fn(|k| {
            let bus = self.into[k].filter(|&b| self.buses & (1 << b) != 0);
            chain(k) + bus.map_or(0, chain)
        });
        if always || ahead != self.ahead {
            self.ahead = ahead;
            self.send(Msg::Ahead(ahead));
        }
    }

    /// Arms `takes` (`mono[i]`: strip `i` reads one input, so its take is one channel; `aux[i]`: strip `i` reads an
    /// aux source, which reaches it this many frames after the sound), ending any take before.
    pub(crate) fn arm(
        &mut self,
        takes: Vec<JamArmTake>,
        adjust: f64,
        mono: impl Fn(usize) -> bool,
        aux: impl Fn(usize) -> Option<f64>,
    ) {
        self.finish();
        self.recording = (false, None); // its own Record starts it, never the last take's
        self.adjust = if adjust.is_finite() { adjust } else { 0.0 };
        let mut taps = Vec::with_capacity(takes.len());
        let mut files = Vec::with_capacity(takes.len());
        for t in takes {
            let (tap, from) = Tap::new(t.strip, t.dry, TAKE_RING);
            taps.push(tap);
            // a dry copy starts the rack's latency late, so it lines up with the take (today's `lag`)
            let lag = if t.dry {
                self.chains.get(t.strip).copied().unwrap_or(0)
            } else {
                0
            };
            files.push((from, t.path, mono(t.strip), lag));
        }
        let strips: Vec<(usize, Option<f64>)> = taps.iter().map(|t| (t.strip, aux(t.strip))).collect();
        let take = Arc::<Place>::default();
        let taps = Taps {
            taps,
            take: Arc::clone(&take),
        };
        if self.ends.is_some() {
            self.send(Msg::Taps(taps));
        } else {
            self.held = Some(taps); // a device reopening (#1227): they go to its player
        }
        if files.is_empty() {
            return;
        }
        let (finish, done) = mpsc::channel();
        let rec = Arc::clone(&self.rec);
        let place = Arc::clone(&take);
        // its place as it stands now, kept in `<file>.rec` for an engine that dies mid-take
        let guess = Finish {
            seq: None,
            latency: strips
                .iter()
                .map(|&(s, a)| self.latency_of(s, a, self.output()))
                .collect(),
            moved: 0.0,
            cycle: self.cycle,
        };
        let spawned = std::thread::Builder::new()
            .name("pf-engine-take".into())
            .spawn(move || write_takes(files, &rec, &place, &done, &guess));
        match spawned {
            Ok(_) => {
                self.writer = Some(Writer {
                    finish,
                    strips,
                    out: None,
                    moved: 0.0,
                    take,
                    from: None,
                    until: None,
                });
            }
            Err(e) => eprintln!("jam: no take writer: {e}"),
        }
    }

    /// How late a played note is in strip `s`'s take: the device's, what Measure found it misses, the strip's
    /// inserts' and the adjust. A strip on an aux source (an app, a virtual cable: today's browser strips) hears the
    /// song through the device's output but comes in through `aux` frames of its own path, not the device's input.
    /// `out`: how late that output is heard.
    fn latency_of(&self, s: usize, aux: Option<f64>, out: f64) -> f64 {
        let chain = self.chains.get(s).copied().unwrap_or(0) as f64;
        let path = aux.map_or(self.latency.take - self.latency.output as f64 + out, |a| out + a);
        path + self.latency.measured + chain + self.adjust
    }

    /// How late what the callback renders is heard: the monitor device's when it plays elsewhere, else the device's.
    pub(super) fn output(&self) -> f64 {
        self.elsewhere.unwrap_or(self.latency.output as f64)
    }

    /// The monitor now plays on another device `late` frames after the callback, or on the device's own (`None`):
    /// what a take keeps from now on is placed by it, and the playhead and the group click follow it.
    pub(crate) fn monitor_late(&mut self, late: Option<f64>) {
        if late == self.elsewhere {
            return;
        }
        self.elsewhere = late;
        let out = self.output();
        self.send(Msg::Late(out.round() as u64));
        let kept = self.kept();
        let Some(w) = &mut self.writer else { return };
        let Some(was) = w.out else { return };
        if kept {
            w.moved = w.moved.max((out - was).abs());
        } else {
            w.out = Some(out);
            self.recording.1 = self.stop(); // the punch-out waits for the latency
            self.send(Msg::Record(true, self.seq, self.recording.1));
        }
    }

    /// Whether the take under way plays what it keeps: past its count-in, and the pre-roll to the record point.
    pub(super) fn kept(&self) -> bool {
        let Some(w) = &self.writer else { return false };
        let take = &w.take;
        let begun = take.begun.load(Acquire);
        let past = take.frames.load(Relaxed).checked_sub(take.head.load(Relaxed));
        begun && past.is_some_and(|p| w.from.is_none_or(|f| take.at.load(Relaxed) + p >= sample(f)))
    }

    /// Where the callback ends the take under way by itself: once its slowest strip's frames reach the punch-out.
    pub(super) fn stop(&self) -> Option<u64> {
        let w = self.writer.as_ref()?;
        let out = w.out.unwrap_or_else(|| self.output());
        let slowest = (w.strips.iter().map(|&(s, a)| self.latency_of(s, a, out))).fold(0.0, f64::max);
        Some(sample((w.until? + slowest).ceil()))
    }

    /// Ends the take under way, if any: its writer closes the files once the callback stops tapping.
    pub(super) fn finish(&mut self) {
        self.held = None;
        let Some(w) = self.writer.take() else { return };
        let seq = self.ends.is_some().then_some(self.seq);
        let out = w.out.unwrap_or_else(|| self.output());
        let latency = w.strips.iter().map(|&(s, a)| self.latency_of(s, a, out)).collect();
        let _ = w.finish.send(Finish {
            seq,
            latency,
            moved: w.moved,
            cycle: self.cycle,
        });
    }

    /// Records (from the record point `from` on, up to the punch-out `until`) or ends the take.
    pub(super) fn record(&mut self, on: bool, until: Option<f64>, from: Option<f64>) {
        self.seq += 1;
        let out = self.output();
        let mut stop = None;
        if on && let Some(w) = &mut self.writer {
            (w.from, w.until) = (from, until);
            if self.ends.is_some() {
                w.out.get_or_insert(out);
            }
            stop = self.stop();
        }
        self.recording = (on, stop);
        self.send(Msg::Record(on, self.seq, stop));
        if !on {
            self.finish();
        }
    }

    /// Measure found a round trip of `frames` on the open device: takes are placed by it from now on. What it
    /// adds to the driver's report, to be kept for this device.
    pub(crate) fn measured(&mut self, frames: f64) -> f64 {
        self.latency.measured = (frames - self.latency.take).clamp(-MEASURED_MAX, MEASURED_MAX);
        self.latency.measured
    }

    /// A `Jam…` request; others are ignored.
    pub(crate) fn request(&mut self, request: Request) {
        match request {
            Request::JamSong { tracks, private } => {
                let _ = self.load.send((tracks, private)); // the loader lives as long as the process
            }
            Request::JamPlay { from, lead } => {
                self.playing = true;
                self.shared_play = None;
                self.send(Msg::Play(from, lead));
            }
            Request::JamStop => {
                self.playing = false;
                self.send(Msg::Stop);
                self.record(false, None, None);
            }
            Request::JamRecord { on, until, from } => self.record(on, until, from),
            Request::JamClick { on, bpm, beats, level } => {
                self.click = (bpm.is_finite() && bpm > 0.0).then(|| Click {
                    on,
                    beat: 48_000.0 * 60.0 / bpm.clamp(20.0, 300.0),
                    beats: beats.clamp(1, 12),
                    level: level.clamp(0.0, 1.0) as f32,
                });
                self.send(Msg::Click(self.click));
            }
            Request::JamPlayAt { from, at } => {
                self.playing = true;
                self.shared_play = Some((from, at));
                self.send(Msg::PlayAt(from, at));
            }
            Request::JamGroupClick {
                on,
                at,
                bpm,
                beats,
                level,
            } => {
                self.group = (on && at.is_finite() && bpm.is_finite() && bpm > 0.0).then(|| Group {
                    at,
                    beat_ms: 60_000.0 / bpm.clamp(20.0, 300.0),
                    beats: beats.clamp(1, 12),
                    level: level.clamp(0.0, 1.0) as f32,
                });
                self.send(Msg::Group(self.group));
            }
            Request::JamKey { stem, key, velocity } => self.send(Msg::Key(stem, key, velocity)),
            Request::JamKeysUp => self.send(Msg::KeysUp),
            Request::JamSeek { to } => {
                self.shared_play = None;
                self.send(Msg::Seek(to));
            }
            Request::JamLoop { span } => {
                self.cycle = span;
                self.send(Msg::Loop(span));
            }
            _ => {}
        }
    }

    /// A new device's player, given the song, the cycle and the playhead where the last one left them, and how late
    /// the device is.
    pub(crate) fn opened(&mut self, ends: Ends, latency: Latency) {
        self.ends = Some(ends);
        self.latency = latency;
        if let Some(s) = self.song.clone() {
            self.send(Msg::Song(s));
        }
        self.send(Msg::Loop(self.cycle));
        self.send(Msg::Click(self.click));
        self.send(Msg::Group(self.group));
        self.send(Msg::Late(self.output().round() as u64));
        self.send_ahead(true);
        let pos = self.pos as f64;
        self.send(match self.shared_play {
            Some((from, at)) if self.playing => self.where_everyone_is(from, at),
            _ if self.playing => Msg::Play(pos, 0.0),
            _ => Msg::Seek(pos),
        });
        // a take armed while it was closed (the app carrying a take on across a reopen, #1227) starts here
        if let Some(taps) = self.held.take() {
            self.send(Msg::Taps(taps));
        }
        let out = self.output();
        if let (Some(w), true) = (&mut self.writer, self.recording.0) {
            w.out = Some(out);
            self.recording.1 = self.stop(); // by this device's latency, not the closed one's
            self.send(Msg::Record(true, self.seq, self.recording.1));
        }
    }

    /// A play for everyone (`from`, heard at `at`) on a device that opens after it began: from where the others are now,
    /// the cycle's wraps counted.
    fn where_everyone_is(&self, from: f64, at: f64) -> Msg {
        let now = wall_ms();
        let on = from + (now - at).max(0.0) * 48.0;
        let on = match self.cycle {
            Some((a, b)) if b > a && from < b && on >= b => a + (on - a) % (b - a),
            _ => on,
        };
        Msg::PlayAt(on, at.max(now))
    }

    /// The device closed: its player went with it, and a take ends there. `pos`: the playhead it left, if one ran.
    pub(crate) fn closed(&mut self, pos: Option<u64>) {
        self.ends = None;
        self.pos = pos.unwrap_or(self.pos);
        // no callback takes the requests it was sent any more: a take that waits for one is over (#1448)
        self.rec.closed.store(self.seq, Release);
        self.finish();
    }

    /// Hands decoded songs to the player and drops the ones it gave back; closes a take the callback punched out.
    /// The songs' files that couldn't be read.
    pub(crate) fn tick(&mut self) -> Vec<PathBuf> {
        // one armed since, its Record not sent yet, has nothing to end (#1448)
        let sent = self.writer.as_ref().is_some_and(|w| w.out.is_some());
        if sent && self.rec.ended.load(Acquire) == self.seq {
            self.finish();
        }
        let mut unread = Vec::new();
        while let Ok(song) = self.loaded.try_recv() {
            unread.extend_from_slice(&song.unread);
            self.song = Some(Arc::clone(&song));
            self.send(Msg::Song(song));
        }
        if let Some(e) = &mut self.ends {
            while e.garbage.pop().is_ok() {}
            while e.taps.pop().is_ok() {}
        }
        unread
    }

    fn send(&mut self, m: Msg) {
        // the song's streams hold where the next jump lands: the cycle's start, else the last seek or play
        let mut jump = None;
        if let Msg::Seek(to) | Msg::Play(to, _) | Msg::PlayAt(to, _) = m {
            self.at = sample(to);
            jump = Some(self.at);
            if self.ends.is_none() {
                self.pos = self.at;
            }
        }
        if matches!(
            m,
            Msg::Song(_) | Msg::Seek(_) | Msg::Play(..) | Msg::PlayAt(..) | Msg::Loop(_)
        ) && let Some(song) = &self.song
        {
            song.cue(self.cycle.map_or(self.at, |(a, _)| sample(a)), jump);
        }
        if let Some(e) = &mut self.ends {
            let _ = e.tx.push(m); // full only if the callback stopped running: a reopen sends the state again
        }
    }
}
