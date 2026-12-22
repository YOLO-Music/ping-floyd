//! A track group's rack (#672): the player, the read-ahead and pf-audio's buses, run block by block as the callback
//! does, with no device.

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use assert_no_alloc::assert_no_alloc;
use pf_audio::{Command, Controller, Db, Edit, Engine, Event, Graph, Insert, Mix, Planar, SlotRef, Strip, StripIndex};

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
    let x = (n as u32 + 1).wrapping_mul(0x9E37_79B1 ^ (i as u32) << 7);
    ((x >> 8) as f32 / (1 << 24) as f32 - 0.5) * 0.2
}

/// A track's sound, its stem with the strip it names (`None`: no rack), and its gain.
type Part = (Vec<f32>, Option<(usize, u32)>, f32);

/// Each track on its stem, with the strip it names; `None`: no rack, so on the pair.
fn song(tracks: &[Part]) -> Arc<Song> {
    let tracks = tracks.iter().map(|(audio, stem, gain)| {
        let mut t = track(vec![piece(vec![audio.clone()], 0, 0, audio.len() as u64)]);
        (t.stem, t.rack, t.gain) = (stem.map(|s| s.0), stem.map_or(0, |s| s.1), *gain);
        t
    });
    Arc::new(Song {
        tracks: tracks.collect(),
        stems: true,
        ..Song::default()
    })
}

fn sources(i: usize) -> Vec<f32> {
    (0..LENGTH).map(|n| source(i, n)).collect()
}

/// A layout's strip: the app's id for it, its input, fader and one insert, and the old strip it carries on from.
struct Spec {
    id: u32,
    input: InputSpec,
    fader: f32,
    insert: Option<Box<dyn Insert>>,
    from: Option<usize>,
}

fn spec(id: u32, input: InputSpec, insert: Option<Box<dyn Insert>>, from: Option<usize>) -> Spec {
    Spec {
        id,
        input,
        fader: 1.0,
        insert,
        from,
    }
}

type Layout = Vec<Spec>;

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

    /// The new graph goes out and the read-ahead follows it, as `build` does once the plug-ins have loaded. Until then
    /// the host tells the player nothing.
    fn swaps(&mut self, layout: Layout) {
        let owners = crate::jam::owners(layout.iter().map(|s| (s.id, s.input)));
        let inputs: Vec<_> = layout.iter().map(|s| s.input).collect();
        let from: Vec<_> = layout.iter().map(|s| s.from).collect();
        let strips = layout.into_iter().map(|s| {
            let mix = Mix {
                listen: true,
                fader: Db(20.0 * s.fader.log10()),
                ..Mix::default()
            };
            let strip = s.input.shape(Strip::new(s.input.to_route(), mix));
            match (s.from, s.insert) {
                (Some(j), _) => strip.carrying(StripIndex(j)),
                (None, Some(insert)) => strip.with_insert(0, insert),
                (None, None) => strip,
            }
        });
        let graph = Graph::try_new(strips.collect()).unwrap().tagged(owners);
        assert!(self.out.send(Command::Graph(Box::new(graph))).is_ok());
        self.control.stems(inputs);
        self.control.remap(&from);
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
                self.player.route(self.engine.begin_block());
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
        for (n, &got) in self.heard.iter().enumerate().skip(self.heard.len() - 10 * BLOCK) {
            assert!((got - want(n)).abs() < 1e-5, "frame {n}: {got}, not {}", want(n));
        }
    }
}

/// Track 0 with a rack in the group (64 late), track 1 in it without one (on the bus's stem, at half), track 2
/// outside it with a rack of its own. Their strips are 1, 2 and 3.
fn grouped(carry: bool) -> Layout {
    let strip = |i: usize, input, latency| {
        spec(
            i as u32 + 1,
            input,
            (!carry).then(|| delay(latency)),
            carry.then_some(i),
        )
    };
    vec![strip(0, JamInto(0, 2), 64), strip(1, Bus(2), 100), strip(2, Jam(3), 10)]
}

#[test]
fn a_group_stays_in_time_through_its_rack_and_every_change_to_it_while_playing() {
    let all = |n| source(0, n) + 0.5 * source(1, n) + source(2, n);
    let tracks = [
        (sources(0), Some((0, 1)), 1.0),
        (sources(1), Some((2, 2)), 0.5),
        (sources(2), Some((3, 3)), 1.0),
    ];
    let mut rig = Rig::new();
    rig.swaps(grouped(false));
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
    left[0].input = Jam(0);
    rig.swaps(left);
    rig.settles(all);
    assert_eq!(rig.control.ahead[0], 64);
    // the group's rack goes while a member still names it: it is heard past it, in time
    let without = |n| source(0, n) + source(2, n);
    rig.swaps(vec![
        spec(1, JamInto(0, 2), None, Some(0)),
        spec(3, Jam(3), None, Some(2)),
    ]);
    rig.settles(without);
    assert_eq!(rig.control.ahead[..4], [64, 0, 0, 10]);
    // the group is deleted: the other track is back on the pair, which this rig doesn't hear
    let mut tracks = tracks;
    tracks[1].1 = None;
    rig.send(Msg::Song(song(&tracks)));
    rig.swaps(vec![spec(1, Jam(0), None, Some(0)), spec(3, Jam(3), None, Some(1))]);
    rig.settles(without);
}

#[test]
fn a_groups_rack_changing_sounds_as_a_tracks_does() {
    let sine: Vec<f32> = (0..LENGTH)
        .map(|n| 0.3 * (std::f32::consts::TAU * 440.0 * n as f32 / 48_000.0).sin())
        .collect();
    let run = |layout: Layout, rack: usize, stem: usize| {
        let mut rig = Rig::new();
        rig.swaps(layout);
        rig.send(Msg::Song(song(&[(sine.clone(), Some((stem, 1)), 1.0)])));
        rig.send(Msg::Play(0.0, 0.0));
        rig.run(40);
        rig.place(rack, delay(300));
        rig.run(40);
        rig.heard.split_off(30 * BLOCK)
    };
    let track = run(vec![spec(1, Jam(0), Some(delay(100)), None)], 0, 0);
    let group = run(
        vec![
            spec(1, JamInto(0, 2), None, None),
            spec(2, Bus(2), Some(delay(100)), None),
        ],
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
    rig.swaps(vec![
        spec(1, JamInto(1, 2), Some(Box::new(synth)), None),
        spec(2, Bus(2), Some(delay(100)), None),
    ]);
    let note = |start: u32, len: u32| JamNote {
        start: start.into(),
        len: len.into(),
        key: 65,
        velocity: 100,
    };
    let mut part = track(Vec::new());
    (part.stem, part.rack) = (Some(1), 1);
    part.notes = events(&[note(5_000, 1_000), note(9_000, 8_000), note(20_000, 500)]).into();
    rig.send(Msg::Song(Arc::new(Song {
        tracks: vec![part],
        stems: true,
        ..Song::default()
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

/// The blocks between a `Strips` request and its graph, and after it, with the song as it was: each no louder than
/// `loud`, and `settled` at the end of each.
fn changes(before: Layout, tracks: &[Part], after: impl Fn() -> Layout, loud: f32) -> Rig {
    let mut rig = Rig::new();
    rig.swaps(before);
    rig.send(Msg::Song(song(tracks)));
    rig.send(Msg::Play(0.0, 0.0));
    rig.run(40);
    let from = rig.heard.len();
    rig.run(40); // the plug-ins loading
    let was = rig.heard[from - 1];
    assert!(
        rig.heard[from..].iter().all(|&x| (x - was).abs() < 1e-5),
        "the running layout plays on as it was"
    );
    rig.swaps(after());
    rig.run(40);
    let loudest = rig.heard[from..].iter().fold(0.0_f32, |m, x| m.max(x.abs()));
    assert!(loudest <= loud + 1e-5, "{loudest}, louder than {loud}");
    rig
}

#[test]
fn a_layout_loading_never_plays_a_track_past_its_volume() {
    let dc = |x: f32| vec![x; LENGTH];
    let strip = |id, input, fader, from| Spec {
        fader,
        ..spec(id, input, None, from)
    };
    let last = |rig: &Rig| rig.heard[rig.heard.len() - 1];
    let near = |got: f32, want: f32| assert!((got - want).abs() < 1e-5, "{got}, not {want}");
    // a group's rack moves to another stem, a track's rack taking its old one: the track at 0.1 stays there
    let grouped = [(dc(0.5), Some((0, 1)), 0.1)];
    let moved = || vec![strip(2, Jam(0), 1.0, None), strip(1, Bus(1), 1.0, Some(0))];
    let rig = changes(vec![strip(1, Bus(0), 1.0, None)], &grouped, moved, 0.05);
    near(last(&rig), 0.05);
    // it goes: silent until the song says where the track plays now
    let gone = || vec![strip(2, Jam(0), 1.0, None)];
    near(
        last(&changes(vec![strip(1, Bus(0), 1.0, None)], &grouped, gone, 0.05)),
        0.0,
    );
    // a stem going from a track's rack to a group's: the track's gain is not applied twice, nor left off
    let racked = [(dc(0.5), Some((0, 1)), 0.1)];
    let bus = || vec![strip(2, Bus(0), 1.0, None)];
    changes(vec![strip(1, Jam(0), 0.1, None)], &racked, bus, 0.05);
    // two tracks' racks move up a stem for a group's: each keeps its own volume, the same sum throughout
    let two = [(dc(0.5), Some((0, 1)), 0.1), (dc(0.25), Some((1, 2)), 1.0)];
    let before = vec![strip(1, Jam(0), 0.1, None), strip(2, Jam(1), 1.0, None)];
    let after = || {
        vec![
            strip(3, Bus(0), 1.0, None),
            strip(1, Jam(1), 0.1, Some(0)),
            strip(2, Jam(2), 1.0, Some(1)),
        ]
    };
    near(last(&changes(before, &two, after, 0.3)), 0.3);
}

/// Both racks at pf-audio's most: the member is read ahead by both, not by one's cap. A stream holds it (`stream.rs`:
/// half a second past a jump).
#[test]
fn a_member_is_read_ahead_by_both_racks_however_long() {
    let mut control = Control::start().unwrap();
    control.stems([JamInto(0, 1), Bus(1)]);
    control.chain(0, 6_000);
    control.chain(1, 6_000);
    assert_eq!(control.ahead[..2], [12_000, 6_000]);
}

/// A rack added above a track's rack moves it up a stem: it is read by its own read-ahead before, during and after.
#[test]
fn a_racked_track_stays_in_time_while_a_rack_above_it_loads() {
    let mut rig = Rig::new();
    rig.swaps(vec![spec(1, Jam(0), Some(delay(640)), None)]);
    rig.send(Msg::Song(song(&[(sources(0), Some((0, 1)), 1.0)])));
    rig.send(Msg::Play(0.0, 0.0));
    rig.run(40);
    let from = rig.heard.len() - 10 * BLOCK;
    rig.run(40); // the plug-ins loading
    rig.swaps(vec![spec(2, Jam(0), None, None), spec(1, Jam(1), None, Some(0))]);
    rig.run(40);
    let wrong = (from..rig.heard.len())
        .filter(|&n| (rig.heard[n] - source(0, n)).abs() > 1e-5)
        .count();
    assert_eq!(wrong, 0, "frames out of time");
}
