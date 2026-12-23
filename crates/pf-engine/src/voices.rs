//! The app's sounds on the engine's monitor pair (#979's mixer): up to [`VOICES`] at once, each a slot in shared
//! memory that the callback mixes beside friends (so it follows "Play friends through" and the echo reference
//! hears it). A thread here tops each slot's ring up from the whole sound the app keeps, so the callback only
//! reads a ring: pause holds it, stop and seek empty it (the callback does, then says so in `took`).

use std::sync::atomic::Ordering::{Acquire, Release};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::os::Mapping;
use crate::shm::{FRIEND_RING, OFF, PAUSE, PLAY, VOICES};

/// Voices a player or the soundboard may take: the rest stay for UI cues, so none waits behind a long sound.
const PLAYERS: usize = VOICES - 3;
/// How often the thread tops the rings up (each holds ~340 ms).
const TICK: Duration = Duration::from_millis(5);
/// A sound that plays nothing this long (no device running) ends.
const STALL: Duration = Duration::from_secs(3);

/// What a sound is, for [`Voices::stop_kind`] (Leave and Deafen) and the room kept for cues.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The UI's short sounds: blips, knocks, ring trills, the message sound, room effects. Deafen leaves them to
    /// the UI's rules (the Deafen blip itself plays).
    Cue,
    /// A riff in chat.
    Riff,
    /// A soundboard sound.
    Board,
    /// An audio file's player.
    File,
}

/// One playing sound, from [`Voices::play`]; the default names none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Sound(u64);

/// Where a sound is, for a player's progress bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Played {
    /// Frames played (48 kHz) from the sound's start.
    pub at: usize,
    /// Paused, by [`Voices::pause`] or Deafen.
    pub paused: bool,
}

/// The app's handle on the voices. Cheap to clone; one per engine ([`crate::Client::voices`]).
#[derive(Clone)]
pub struct Voices {
    shared: Arc<Mapping>,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    slots: [Slot; VOICES],
    next: u64,
    deaf: bool,
    /// The soundboard's volume; `None` is full.
    board_gain: Option<f32>,
    /// The topping-up thread runs.
    feeding: bool,
    ended: Vec<Sender<Sound>>,
}

#[derive(Default)]
struct Slot {
    on: Option<Voice>,
    /// The last command written to the slot's `cmd`.
    cmd: u32,
    /// When the last Off was written.
    off: Option<Instant>,
}

struct Voice {
    sound: Sound,
    kind: Kind,
    /// Interleaved stereo.
    samples: Box<[f32]>,
    /// Samples written to the ring so far.
    fed: usize,
    paused: bool,
    /// A restart at this sample, once the callback has emptied the ring.
    seek: Option<usize>,
    /// Samples played when that last moved, and when, to end a sound no device plays.
    played: usize,
    moved: Instant,
}

fn lock(m: &Mutex<State>) -> MutexGuard<'_, State> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Voices {
    pub(crate) fn new(shared: Arc<Mapping>) -> Self {
        Self {
            shared,
            state: Arc::default(),
        }
    }

    /// Plays a sound once: one channel (mono) or two, at 48 kHz. `None` when no voice is free: a player or a board
    /// sound past [`PLAYERS`] at once, or all [`VOICES`] for a cue.
    pub fn play(&self, kind: Kind, channels: &[impl AsRef<[f32]>]) -> Option<Sound> {
        let l = channels.first()?.as_ref();
        let r = channels.get(1).map_or(l, AsRef::as_ref);
        let samples: Box<[f32]> = l.iter().zip(r).flat_map(|(&a, &b)| [a, b]).collect();
        let mut st = lock(&self.state);
        let players = st
            .slots
            .iter()
            .filter_map(|s| s.on.as_ref())
            .filter(|v| v.kind != Kind::Cue)
            .count();
        if kind != Kind::Cue && players >= PLAYERS {
            return None;
        }
        let now = Instant::now();
        let i = (0..VOICES).find(|&i| self.free(&st, i, now))?;
        let voice = &self.shared.voices[i];
        if voice.took.load(Acquire) != st.slots[i].cmd {
            // shortcut: no callback took the last Off, so none reads the ring; one starting this instant could
            // still empty what's pushed next (the sound then starts up to a ring late)
            voice.ring.reset_writer();
        }
        st.next += 1;
        let sound = Sound(st.next);
        st.slots[i].on = Some(Voice {
            sound,
            kind,
            samples,
            fed: 0,
            paused: false,
            seek: None,
            played: 0,
            moved: now,
        });
        self.step(&mut st, i, now);
        if !st.feeding && !cfg!(test) {
            st.feeding = true;
            let me = self.clone();
            let spawned = std::thread::Builder::new().name("pf-voices".into()).spawn(move || {
                while me.tick() {
                    std::thread::sleep(TICK);
                }
            });
            if spawned.is_err() {
                st.feeding = false; // the next play tries again
            }
        }
        Some(sound)
    }

    /// The soundboard's volume, a gain: what is queued already (a third of a second) plays as it was.
    pub fn set_board_gain(&self, gain: f32) {
        lock(&self.state).board_gain = Some(gain.clamp(0., 1.));
    }

    /// Stops a sound (nothing if it ended).
    pub fn stop(&self, sound: Sound) {
        self.each(|v| v.sound == sound, Self::end);
    }

    /// Stops every sound of a kind: Leave and Deafen stop the soundboard's.
    pub fn stop_kind(&self, kind: Kind) {
        self.each(|v| v.kind == kind, Self::end);
    }

    /// Pauses a sound where it is, or plays it on.
    pub fn pause(&self, sound: Sound, paused: bool) {
        self.each(
            |v| v.sound == sound,
            |me, st, i| {
                if let Some(v) = &mut st.slots[i].on {
                    v.paused = paused;
                }
                me.apply(st, i);
            },
        );
    }

    /// Plays a sound on from `frame` (48 kHz), paused or not as it was; past its end, it ends.
    pub fn seek(&self, sound: Sound, frame: usize) {
        self.each(
            |v| v.sound == sound,
            |me, st, i| {
                if let Some(v) = &mut st.slots[i].on {
                    v.seek = Some((2 * frame).min(v.samples.len()));
                }
                me.command(st, i, OFF);
            },
        );
    }

    /// Where a sound is; `None` once it ended or was stopped.
    pub fn state(&self, sound: Sound) -> Option<Played> {
        let st = lock(&self.state);
        let (i, v) = st
            .slots
            .iter()
            .enumerate()
            .find_map(|(i, s)| s.on.as_ref().filter(|v| v.sound == sound).map(|v| (i, v)))?;
        let at = v
            .seek
            .unwrap_or_else(|| v.fed.saturating_sub(self.shared.voices[i].ring.available()));
        Some(Played {
            at: at / 2,
            paused: v.paused || (st.deaf && v.kind != Kind::Cue),
        })
    }

    /// Deafen holds every sound but the cues silent where it is; undeafened, they play on.
    pub fn deafen(&self, on: bool) {
        let mut st = lock(&self.state);
        st.deaf = on;
        for i in 0..VOICES {
            self.apply(&mut st, i);
        }
    }

    /// Every sound's end from now on (played out, stopped, or no device played it): a player's play button and the
    /// device's hold follow it.
    pub fn ended(&self) -> Receiver<Sound> {
        let (tx, rx) = mpsc::channel();
        lock(&self.state).ended.push(tx);
        rx
    }

    /// One round of topping up; `false` once nothing plays (the thread stops).
    pub(crate) fn tick(&self) -> bool {
        self.tick_at(Instant::now())
    }

    fn tick_at(&self, now: Instant) -> bool {
        let mut st = lock(&self.state);
        for i in 0..VOICES {
            self.step(&mut st, i, now);
        }
        st.feeding = st.slots.iter().any(|s| s.on.is_some());
        st.feeding
    }

    fn each(&self, pick: impl Fn(&Voice) -> bool, mut f: impl FnMut(&Self, &mut State, usize)) {
        let mut st = lock(&self.state);
        for i in 0..VOICES {
            if st.slots[i].on.as_ref().is_some_and(&pick) {
                f(self, &mut st, i);
            }
        }
    }

    /// No sound, and the callback has emptied the ring since the last one, or hasn't run for [`STALL`] (no device:
    /// `play` empties it).
    fn free(&self, st: &State, i: usize, now: Instant) -> bool {
        let slot = &st.slots[i];
        slot.on.is_none()
            && (self.shared.voices[i].took.load(Acquire) == slot.cmd
                || slot.off.is_some_and(|t| now.duration_since(t) > STALL))
    }

    /// One slot: a seek the callback is ready for, the ring topped up, its mode, and its end.
    fn step(&self, st: &mut State, i: usize, now: Instant) {
        let voice = &self.shared.voices[i];
        let cmd = st.slots[i].cmd;
        let gain = st.board_gain;
        let Some(v) = &mut st.slots[i].on else {
            return;
        };
        if let Some(at) = v.seek {
            if voice.took.load(Acquire) != cmd {
                // the callback hasn't emptied the ring yet
                if now.duration_since(v.moved) > STALL {
                    self.end(st, i);
                }
                return;
            }
            (v.fed, v.seek) = (at, None);
        }
        let queued = voice.ring.available();
        // what the callback took, not the ring's fill: topped up, a full ring stays full while it plays
        let played = v.fed.saturating_sub(queued);
        if played != v.played || cmd & 3 != PLAY {
            (v.played, v.moved) = (played, now);
        }
        let n = (FRIEND_RING - queued).min(v.samples.len() - v.fed) & !1;
        let next = &v.samples[v.fed..v.fed + n];
        let pushed = n > 0
            && match gain.filter(|_| v.kind == Kind::Board) {
                // scaled here, on the feeding side: the audio callback only reads the ring
                Some(g) => voice.ring.push(&next.iter().map(|s| s * g).collect::<Vec<_>>()),
                None => voice.ring.push(next),
            };
        if pushed {
            v.fed += n;
        }
        let played_out = v.fed == v.samples.len() && voice.ring.available() == 0;
        if played_out || now.duration_since(v.moved) > STALL {
            self.end(st, i);
        } else {
            self.apply(st, i);
        }
    }

    /// The slot's mode from its sound: playing, or held by pause or Deafen. A seek's Off stays until it's done.
    fn apply(&self, st: &mut State, i: usize) {
        let Some(v) = st.slots[i].on.as_ref().filter(|v| v.seek.is_none()) else {
            return;
        };
        let mode = if v.paused || (st.deaf && v.kind != Kind::Cue) {
            PAUSE
        } else {
            PLAY
        };
        if st.slots[i].cmd & 3 != mode {
            self.command(st, i, mode);
        }
    }

    fn end(&self, st: &mut State, i: usize) {
        if let Some(v) = st.slots[i].on.take() {
            self.command(st, i, OFF);
            st.ended.retain(|tx| tx.send(v.sound).is_ok());
        }
    }

    fn command(&self, st: &mut State, i: usize, mode: u32) {
        let slot = &mut st.slots[i];
        if mode == OFF {
            slot.off = Some(Instant::now());
        }
        // each Off a new number, so the callback empties the ring once for it
        let number = (slot.cmd >> 2).wrapping_add(u32::from(mode == OFF));
        slot.cmd = (number << 2) | mode;
        self.shared.voices[i].cmd.store(slot.cmd, Release);
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp)] // exact values are the point
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    use assert_no_alloc::assert_no_alloc;
    use pf_audio::{AudioCallback, Engine, Planar};

    use super::{Kind, PLAYERS, Played, Voices};
    use crate::callback::Callback;
    use crate::shm::VOICES;

    const N: usize = 128;

    /// The callback and the voices on one shared block; the thread's ticks are the test's to make.
    fn rig() -> (Callback, Voices) {
        let (_, shared) = crate::os::create_fresh().unwrap();
        let shared = Arc::new(shared);
        let (engine, mut controller) = Engine::new();
        let outs = [controller.take_call_out(), controller.take_instrument_out()];
        let cb = Callback::new(
            engine,
            outs,
            Arc::clone(&shared),
            Arc::new(AtomicUsize::new(0)),
            Arc::default(),
        );
        std::mem::forget(controller); // the engine keeps its empty graph
        (cb, Voices::new(shared))
    }

    /// One block on the output pair, without allocating, then a tick: (left, right).
    fn block(cb: &mut Callback, v: &Voices) -> (Vec<f32>, Vec<f32>) {
        let out = run(cb);
        v.tick();
        out
    }

    /// One block alone.
    fn run(cb: &mut Callback) -> (Vec<f32>, Vec<f32>) {
        let mut input = vec![0.0_f32; 2 * N];
        let mut output = vec![0.0_f32; 2 * N];
        assert_no_alloc(|| {
            let input = Planar::try_new(&mut input, N).unwrap();
            let mut out = Planar::try_new(&mut output, N).unwrap();
            cb.process(&input, &mut out);
        });
        let r = output.split_off(N);
        (output, r)
    }

    fn ramp(frames: usize) -> Vec<f32> {
        (0..frames).map(|i| i as f32 / 65_536.0).collect()
    }

    #[test]
    fn two_voices_mix_mono_and_stereo_on_the_pair() {
        let (mut cb, v) = rig();
        v.play(Kind::Cue, &[vec![0.25; 4 * N]]).unwrap();
        v.play(Kind::Riff, &[vec![0.5; 4 * N], vec![-0.5; 4 * N]]).unwrap();
        let (l, r) = block(&mut cb, &v);
        assert!(l.iter().all(|&s| s == 0.75), "{:?}", &l[..4]);
        assert!(r.iter().all(|&s| s == -0.25), "{:?}", &r[..4]);
    }

    #[test]
    fn the_boards_volume_scales_board_sounds_only() {
        let (mut cb, v) = rig();
        v.set_board_gain(0.5);
        v.play(Kind::Board, &[vec![0.5; 4 * N]]).unwrap();
        v.play(Kind::Cue, &[vec![0.125; 4 * N]]).unwrap();
        assert!(block(&mut cb, &v).0.iter().all(|&s| s == 0.375));
    }

    #[test]
    fn a_sound_stops_by_handle_or_by_kind_and_frees_its_voice() {
        let (mut cb, v) = rig();
        let cue = v.play(Kind::Cue, &[vec![0.25; 100 * N]]).unwrap();
        let riff = v.play(Kind::Riff, &[vec![0.5; 100 * N]]).unwrap();
        let board = v.play(Kind::Board, &[vec![0.125; 100 * N]]).unwrap();
        block(&mut cb, &v);
        v.stop(riff);
        assert_eq!(v.state(riff), None);
        assert!(block(&mut cb, &v).0.iter().all(|&s| s == 0.375));
        v.stop_kind(Kind::Board);
        assert_eq!(v.state(board), None);
        assert!(block(&mut cb, &v).0.iter().all(|&s| s == 0.25));
        assert!(v.state(cue).is_some());
        // every voice is free again once the callback emptied the stopped ones: 7 more fit beside the cue
        let more: Vec<_> = (0..VOICES).map_while(|_| v.play(Kind::Cue, &[[0.0; N]])).collect();
        assert_eq!(more.len(), VOICES - 1);
    }

    #[test]
    fn a_ui_cue_still_plays_while_players_and_the_board_take_their_share() {
        let (mut cb, v) = rig();
        for _ in 0..PLAYERS {
            v.play(Kind::Board, &[vec![0.125; 100 * N]]).unwrap();
        }
        assert_eq!(v.play(Kind::Riff, &[vec![0.5; N]]), None, "players are full");
        v.play(Kind::Cue, &[vec![0.25; N]]).unwrap();
        let (l, _) = block(&mut cb, &v);
        assert!(
            l.iter().all(|&s| s == (PLAYERS as f32).mul_add(0.125, 0.25)),
            "{:?}",
            &l[..4]
        );
    }

    #[test]
    fn deafen_holds_everything_but_cues_silent_in_place() {
        let (mut cb, v) = rig();
        let riff = v.play(Kind::Riff, &[ramp(100 * N)]).unwrap();
        block(&mut cb, &v);
        v.deafen(true);
        let cue = v.play(Kind::Cue, &[vec![0.25; 2 * N]]).unwrap();
        for _ in 0..3 {
            assert!(block(&mut cb, &v).0.iter().all(|&s| s == 0.25 || s == 0.0));
        }
        assert_eq!(v.state(cue), None, "the cue played out");
        assert_eq!(v.state(riff), Some(Played { at: N, paused: true }));
        v.deafen(false);
        let (l, _) = block(&mut cb, &v);
        assert_eq!(l, ramp(2 * N)[N..], "on from where it was held");
    }

    #[test]
    fn pause_holds_and_seek_plays_on_from_the_new_place() {
        let (mut cb, v) = rig();
        let riff = v.play(Kind::Riff, &[ramp(100 * N)]).unwrap();
        block(&mut cb, &v);
        v.pause(riff, true);
        assert!(block(&mut cb, &v).0.iter().all(|&s| s == 0.0));
        assert_eq!(v.state(riff), Some(Played { at: N, paused: true }));
        v.seek(riff, 50 * N);
        assert_eq!(
            v.state(riff),
            Some(Played {
                at: 50 * N,
                paused: true
            })
        );
        block(&mut cb, &v); // the callback empties the ring; the tick refills it from there
        v.pause(riff, false);
        let (l, _) = block(&mut cb, &v);
        assert_eq!(l, ramp(51 * N)[50 * N..]);
        assert_eq!(
            v.state(riff),
            Some(Played {
                at: 51 * N,
                paused: false
            })
        );
        v.seek(riff, 100 * N);
        block(&mut cb, &v);
        assert_eq!(v.state(riff), None, "past its end it ends");
    }

    #[test]
    fn a_long_sound_is_topped_up_its_position_counts_and_its_end_is_told() {
        let (mut cb, v) = rig();
        let ended = v.ended();
        let frames = 200 * N; // longer than a ring holds
        let riff = v.play(Kind::Riff, &[ramp(frames)]).unwrap();
        let mut heard = Vec::new();
        for k in 1..=200 {
            heard.extend(block(&mut cb, &v).0);
            if k < 200 {
                assert_eq!(v.state(riff).map(|p| p.at), Some(k * N));
            }
        }
        assert_eq!(heard, ramp(frames), "every sample once, in order");
        assert_eq!(v.state(riff), None);
        assert_eq!(ended.try_recv(), Ok(riff));
        assert!(ended.try_recv().is_err(), "told once");
    }

    #[test]
    fn a_sound_ends_only_after_stall_without_progress_and_its_voice_comes_back_with_no_device() {
        let (mut cb, v) = rig();
        let riff = v.play(Kind::Riff, &[ramp(1_000 * N)]).unwrap();
        let t0 = std::time::Instant::now();
        // the ring stays full while it plays: progress is what the callback took
        for k in 1..=3 {
            run(&mut cb);
            v.tick_at(t0 + k * super::STALL);
            assert!(v.state(riff).is_some(), "still playing at {k} stalls");
        }
        // no callback runs from here on (no device): it ends, and its voice is free once the Off waited too
        v.tick_at(t0 + 5 * super::STALL);
        assert_eq!(v.state(riff), None);
        let full: Vec<_> = (0..VOICES).map_while(|_| v.play(Kind::Cue, &[[0.0625; N]])).collect();
        assert_eq!(full.len(), VOICES - 1, "the stopped one waits for its Off");
        let mut st = super::lock(&v.state);
        for s in &mut st.slots {
            s.off = s.off.and_then(|t| t.checked_sub(2 * super::STALL));
        }
        drop(st);
        v.stop(full[0]);
        v.play(Kind::Cue, &[[0.25; N]]).unwrap();
        let (l, _) = block(&mut cb, &v);
        assert!(
            l.iter().all(|&s| s == 0.0625f32.mul_add((VOICES - 2) as f32, 0.25)),
            "{:?}",
            &l[..2]
        );
    }
}
