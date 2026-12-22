//! A track group's rack (#672): the player, the read-ahead and pf-audio's buses, run block by block as the callback
//! does, with no device.

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use assert_no_alloc::assert_no_alloc;
use pf_audio::{Command, Controller, Edit, Engine, Event, Graph, Insert, Mix, Planar, SlotRef, Strip, StripIndex};

use super::{piece, track};
use crate::insert::PluginInsert;
use crate::instrument::{Seated, TestSynth};
use crate::jam::{Control, Latency, Msg, Player, STEM_BASE, STEMS, Song, events};
use crate::wire::{InputSpec, InputSpec::Bus, InputSpec::Jam, InputSpec::JamInto, JamNote};

const BLOCK: usize = 128;
const LENGTH: usize = 100_000;

/// A pure delay that reports itself, as a look-ahead plug-in does.
struct Delay(Vec<[f32; 2]>, usize);

impl Insert for Delay {
    fn process(&mut self, audio: &mut Planar<'_>) {
        let mut sides = audio.channels_mut();
        let (Some(l), Some(r)) = (sides.next(), sides.next()) else {
            return;
        };
        for (l, r) in l.iter_mut().zip(r) {
            let out = std::mem::replace(&mut self.0[self.1], [*l, *r]);
            self.1 = (self.1 + 1) % self.0.len();
            [*l, *r] = out;
        }
    }
    fn latency_frames(&self) -> usize {
        self.0.len()
    }
    fn set_bypass(&mut self, _: bool) {}
}

fn delay(frames: usize) -> Box<dyn Insert> {
    Box::new(Delay(vec![[0.0; 2]; frames], 0))
}

/// Track `i`'s sound at frame `n`: no two shifts of it alike.
fn source(i: usize, n: usize) -> f32 {
    let x = (n as u32 + 1).wrapping_mul(2_654_435_761 ^ (i as u32) << 7);
    ((x >> 8) as f32 / (1 << 24) as f32 - 0.5) * 0.2
}

/// Each track on its stem; `None`: no rack, so on the pair.
fn song(tracks: &[(Vec<f32>, Option<usize>, f32)]) -> Arc<Song> {
    let tracks = tracks.iter().map(|(audio, stem, gain)| {
        let mut t = track(vec![piece(vec![audio.clone()], 0, 0, audio.len() as u64)]);
        (t.stem, t.gain) = (*stem, *gain);
        t
    });
    Arc::new(Song {
        private: false,
        tracks: tracks.collect(),
        stems: true,
    })
}

fn sources(i: usize) -> Vec<f32> {
    (0..LENGTH).map(|n| source(i, n)).collect()
}

/// A layout: each strip's input and its one insert, with the old strip it carries on from.
type Layout = Vec<(InputSpec, Option<Box<dyn Insert>>, Option<usize>)>;

struct Rig {
    control: Control,
    player: Player,
    engine: Engine,
    out: Controller,
    /// Every frame heard so far, left; and right, where the test instrument says its note-offs.
    heard: Vec<f32>,
    right: Vec<f32>,
}

impl Rig {
    fn new() -> Self {
        let mut control = Control::start().unwrap();
        let (ends, player) = control.player();
        control.opened(ends, Latency::default());
        let (engine, out) = Engine::new();
        Self {
            control,
            player,
            engine,
            out,
            heard: Vec::new(),
            right: Vec::new(),
        }
    }

    fn send(&mut self, m: Msg) {
        assert!(self.control.ends.as_mut().unwrap().tx.push(m).is_ok());
    }

    /// As the host's `set_strips` and `build` do.
    fn apply(&mut self, layout: Layout) {
        self.control.stems(layout.iter().map(|s| s.0));
        self.control.remap(&layout.iter().map(|s| s.2).collect::<Vec<_>>());
        let listening = Mix {
            listen: true,
            ..Mix::default()
        };
        let strips = layout.into_iter().map(|(input, insert, from)| {
            let strip = input.shape(Strip::new(input.to_route(), listening));
            match (from, insert) {
                (Some(j), _) => strip.carrying(StripIndex(j)),
                (None, Some(insert)) => strip.with_insert(0, insert),
                (None, None) => strip,
            }
        });
        let graph = Graph::try_new(strips.collect()).unwrap();
        assert!(self.out.send(Command::Graph(Box::new(graph))).is_ok());
    }

    /// A plug-in's latency change: a new one in the strip's slot.
    fn place(&mut self, strip: usize, insert: Box<dyn Insert>) {
        let at = SlotRef {
            strip: StripIndex(strip),
            slot: 0,
        };
        let edit = Edit::Place {
            at,
            insert: Some(insert),
        };
        assert!(self.out.send(Command::Edit(edit)).is_ok());
    }

    fn run(&mut self, blocks: usize) {
        let mut ins = vec![0.0; (STEM_BASE + 2 * STEMS) * BLOCK];
        let mut output = vec![0.0; 2 * BLOCK];
        for _ in 0..blocks {
            let stems = &mut ins[STEM_BASE * BLOCK..];
            let input = &mut *stems;
            assert_no_alloc(|| {
                self.player.take_messages();
                self.player.render_at(0.0, None, None, Some(input), BLOCK);
            });
            let inp = Planar::try_new(&mut ins, BLOCK).unwrap();
            let mut out = Planar::try_new(&mut output, BLOCK).unwrap();
            assert_no_alloc(|| pf_audio::AudioCallback::process(&mut self.engine, &inp, &mut out));
            self.heard.extend_from_slice(&output[..BLOCK]);
            self.right.extend_from_slice(&output[BLOCK..]);
            while let Some(Event::Latency { strip, frames }) = self.out.event() {
                self.control.chain(strip.0, frames);
            }
        }
    }

    /// Runs on, then checks the last blocks: each frame is `want` at its own playhead.
    #[track_caller]
    fn settles(&mut self, want: impl Fn(usize) -> f32) {
        self.run(40);
        for n in self.heard.len() - 10 * BLOCK..self.heard.len() {
            let got = self.heard[n];
            assert!((got - want(n)).abs() < 1e-5, "frame {n}: {got}, not {}", want(n));
        }
    }
}

/// Track 0 with a rack in the group (64 late), track 1 in it without one (on the bus's stem, at half), track 2
/// outside it with a rack of its own.
fn grouped(carry: bool) -> Layout {
    let strip = |i: usize, input, latency| (input, (!carry).then(|| delay(latency)), carry.then_some(i));
    vec![strip(0, JamInto(0, 2), 64), strip(1, Bus(2), 100), strip(2, Jam(3), 10)]
}

#[test]
fn a_group_stays_in_time_through_its_rack_and_every_change_to_it_while_playing() {
    let all = |n| source(0, n) + 0.5 * source(1, n) + source(2, n);
    let tracks = [
        (sources(0), Some(0), 1.0),
        (sources(1), Some(2), 0.5),
        (sources(2), Some(3), 1.0),
    ];
    let mut rig = Rig::new();
    rig.apply(grouped(false));
    rig.send(Msg::Song(song(&tracks)));
    rig.send(Msg::Play(0.0, 0.0));
    rig.settles(all);
    assert_eq!(
        rig.control.ahead[..4],
        [164, 0, 100, 10],
        "member, -, the rest of the group, outside"
    );
    // the group's rack changes its latency
    rig.place(1, delay(300));
    rig.settles(all);
    assert_eq!(rig.control.ahead[..4], [364, 0, 300, 10]);
    // the first track leaves the group
    let mut left = grouped(true);
    left[0].0 = Jam(0);
    rig.apply(left);
    rig.settles(all);
    assert_eq!(rig.control.ahead[0], 64);
    // the group's rack goes while a member still names it: it is heard past it, in time
    let without = |n| source(0, n) + source(2, n);
    rig.apply(vec![(JamInto(0, 2), None, Some(0)), (Jam(3), None, Some(2))]);
    rig.settles(without);
    assert_eq!(rig.control.ahead[..4], [64, 0, 0, 10]);
    // the group is deleted: the other track is back on the pair, which this rig doesn't hear
    let mut tracks = tracks;
    tracks[1].1 = None;
    rig.send(Msg::Song(song(&tracks)));
    rig.apply(vec![(Jam(0), None, Some(0)), (Jam(3), None, Some(1))]);
    rig.settles(without);
}

#[test]
fn a_groups_rack_changing_sounds_as_a_tracks_does() {
    let sine: Vec<f32> = (0..LENGTH)
        .map(|n| 0.3 * (std::f32::consts::TAU * 440.0 * n as f32 / 48_000.0).sin())
        .collect();
    let run = |layout: Layout, rack: usize, stem: usize| {
        let mut rig = Rig::new();
        rig.apply(layout);
        rig.send(Msg::Song(song(&[(sine.clone(), Some(stem), 1.0)])));
        rig.send(Msg::Play(0.0, 0.0));
        rig.run(40);
        rig.place(rack, delay(300));
        rig.run(40);
        rig.heard.split_off(30 * BLOCK)
    };
    let track = run(vec![(Jam(0), Some(delay(100)), None)], 0, 0);
    let group = run(
        vec![(JamInto(0, 2), None, None), (Bus(2), Some(delay(100)), None)],
        1,
        0,
    );
    assert!(
        track.iter().zip(&group).all(|(a, b)| (a - b).abs() < 1e-6),
        "no louder a click than a track's rack changing"
    );
}

#[test]
fn an_instrument_in_a_group_plays_on_the_note_and_leaves_none_down() {
    let mut rig = Rig::new();
    let synth = Seated::new(TestSynth::new(64), rig.control.seat(1));
    let synth = PluginInsert::new(synth, Arc::new(AtomicUsize::new(64)), Arc::new(()));
    rig.apply(vec![
        (JamInto(1, 2), Some(Box::new(synth)), None),
        (Bus(2), Some(delay(100)), None),
    ]);
    let note = |start: u32, len: u32| JamNote {
        start: start.into(),
        len: len.into(),
        key: 65,
        velocity: 100,
    };
    let mut part = track(Vec::new());
    part.stem = Some(1);
    part.notes = events(&[note(5_000, 1_000), note(9_000, 8_000), note(20_000, 500)]).into();
    rig.send(Msg::Song(Arc::new(Song {
        private: false,
        tracks: vec![part],
        stems: true,
    })));
    rig.send(Msg::Play(0.0, 0.0));
    rig.run(80); // 10,240: the second note is down
    let first = |heard: &[f32], from: usize| (from..heard.len()).find(|&n| heard[n] > 0.0);
    assert_eq!(
        first(&rig.heard, 0),
        Some(5_000),
        "the note's own frame, both racks' latency read ahead"
    );
    assert_eq!(rig.heard[5_000], 65.0 / 128.0);
    assert_eq!(first(&rig.heard, 8_000), Some(9_000));
    rig.place(1, delay(300));
    rig.run(200); // past every note and tail
    assert_eq!(
        first(&rig.heard, 16_000),
        Some(20_000),
        "in time through the new latency"
    );
    let said = |side: &[f32]| side.iter().filter(|&&x| x == 65.0 / 128.0).count();
    assert_eq!(
        (said(&rig.heard), said(&rig.right)),
        (3, 3),
        "every note let go of: none hangs"
    );
}
