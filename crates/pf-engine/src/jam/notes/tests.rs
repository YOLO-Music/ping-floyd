#![allow(clippy::float_cmp)] // exact values are the point

use std::sync::Arc;

use assert_no_alloc::assert_no_alloc;
use pf_audio::{Insert, Planar};

use super::*;
use crate::insert::{BLOCK, PluginInsert};
use crate::instrument::{Seated, TEST_TAIL, TestSynth};
use crate::jam::{Ends, Loader, Msg, Player, player_with};
use crate::wire::JamTrack;

fn note(start: u32, len: u32, key: u8) -> JamNote {
    JamNote {
        start: start.into(),
        len: len.into(),
        key,
        velocity: 100,
    }
}

fn track(stem: usize, notes: &[JamNote]) -> JamTrack {
    JamTrack {
        gain: 1.0,
        pan: 0.0,
        mono: false,
        mute: false,
        pieces: Vec::new(),
        stem: Some(stem),
        rack: 0,
        notes: notes.to_vec(),
    }
}

fn synth(seat: &Seat, latency: usize) -> Box<dyn Insert> {
    let synth = Seated::new(TestSynth::new(latency), seat.clone());
    let latency = Arc::new(AtomicUsize::new(latency));
    Box::new(PluginInsert::new(synth, latency, Arc::new(())))
}

/// What an instrument was told, at the frame it was: note-ons and note-offs.
type Told = (Vec<(usize, u8)>, Vec<(usize, u8)>);

/// The player and an instrument on stem 1, run block by block as the callback does.
struct Rig {
    ends: Ends,
    player: Player,
    loader: Loader,
    seat: Seat,
    synth: Box<dyn Insert>,
}

impl Rig {
    fn new(notes: &[JamNote], latency: usize) -> Self {
        let lanes: Arc<Lanes> = Arc::default();
        let (ends, player) = player_with(Arc::default(), Arc::clone(&lanes));
        let seat = Seat::new(lanes, Some(1));
        let synth = synth(&seat, latency);
        let mut rig = Self {
            ends,
            player,
            loader: Loader::default(),
            seat,
            synth,
        };
        let mut ahead = [0; STEMS];
        ahead[1] = latency as u64;
        rig.send(Msg::Ahead(ahead));
        rig.song(&[track(1, notes)]);
        rig
    }

    fn send(&mut self, m: Msg) {
        assert!(self.ends.tx.push(m).is_ok());
    }

    fn song(&mut self, tracks: &[JamTrack]) {
        let song = Arc::new(self.loader.song(tracks));
        self.send(Msg::Song(song));
    }

    /// `frames` more, in callbacks of `block`: the instrument's output.
    fn run(&mut self, frames: usize, block: usize) -> [Vec<f32>; 2] {
        let mut out = [Vec::new(), Vec::new()];
        let mut stems = vec![0.0; 2 * STEMS * block];
        let mut audio = vec![0.0; 2 * BLOCK];
        while out[0].len() < frames {
            let n = block.min(frames - out[0].len());
            assert_no_alloc(|| {
                self.player.take_messages();
                let stems = &mut stems[..2 * STEMS * n];
                self.player.render_at(0.0, None, None, Some(stems), n);
            });
            let mut done = 0;
            while done < n {
                let m = (n - done).min(BLOCK); // as pf-audio splits a longer block
                let mut planar = Planar::try_new(&mut audio[..2 * m], m).unwrap();
                assert_no_alloc(|| self.synth.process(&mut planar));
                out[0].extend_from_slice(&audio[..m]);
                out[1].extend_from_slice(&audio[m..2 * m]);
                done += m;
            }
        }
        while self.ends.garbage.pop().is_ok() {}
        out
    }

    fn told(&mut self, frames: usize, block: usize) -> Told {
        let [l, r] = self.run(frames, block);
        (keys(&l), keys(&r))
    }

    fn play(&mut self) {
        self.send(Msg::Play(0.0, 0.0));
    }
}

/// The frames that hold a key's number (an instrument's tail is half a key more than none does: left out).
fn keys(side: &[f32]) -> Vec<(usize, u8)> {
    let whole = |x: f32| (x * 128.0).fract() == 0.0 && x > 0.0;
    let at = side.iter().enumerate().filter(|(_, x)| whole(**x));
    at.map(|(i, x)| (i, (x * 128.0) as u8)).collect()
}

// odd keys only, so a tail (half a key) never looks like one

#[test]
fn notes_land_on_their_frame_whatever_the_blocks() {
    let notes = [
        note(0, 100, 61),
        note(127, 1, 63),
        note(128, 3_000, 65),
        note(5_000, 10, 67),
    ];
    for block in [1, 37, 128, 480, BLOCK, 4_096] {
        let mut rig = Rig::new(&notes, 0);
        rig.play();
        assert_eq!(
            rig.told(9_000, block),
            (
                vec![(0, 61), (127, 63), (128, 65), (5_000, 67)],
                vec![(100, 61), (128, 63), (3_128, 65), (5_010, 67)]
            ),
            "blocks of {block}"
        );
    }
}

#[test]
fn a_cycle_that_ends_inside_a_block_lets_go_there_and_starts_over_on_its_frame() {
    // the second note is still down at the cycle's end, 1000
    let mut rig = Rig::new(&[note(10, 20, 61), note(900, 500, 63)], 0);
    rig.send(Msg::Loop(Some((0.0, 1_000.0))));
    rig.play();
    assert_eq!(
        rig.told(2_048, 1_024),
        (
            vec![(10, 61), (900, 63), (1_010, 61), (1_900, 63), (2_010, 61)],
            vec![(30, 61), (1_000, 63), (1_030, 61), (2_000, 63), (2_030, 61)]
        )
    );
}

#[test]
fn a_tempo_change_keeps_the_offsets_of_the_new_positions() {
    let mut rig = Rig::new(&[note(100, 50, 61), note(1_000, 50, 63)], 0);
    rig.play();
    assert_eq!(rig.told(512, 512), (vec![(100, 61)], vec![(150, 61)]));
    // twice as fast: the app sends the same notes at new samples
    rig.song(&[track(1, &[note(50, 25, 61), note(600, 25, 63)])]);
    assert_eq!(rig.told(512, 512), (vec![(88, 63)], vec![(113, 63)]));
}

type Act = fn(&mut Rig);

#[test]
fn stop_seek_a_new_part_and_a_deleted_or_muted_track_leave_no_note_down() {
    let held = [note(0, 48_000, 61), note(5, 48_000, 63)];
    let up = (vec![], vec![(0, 124)]); // both let go of at once: 61 + 63
    let acts: [(&str, Act); 7] = [
        ("stop", |r| r.send(Msg::Stop)),
        ("seek", |r| r.send(Msg::Seek(40_000.0))),
        ("play from elsewhere", |r| r.send(Msg::Play(40_000.0, 0.0))),
        ("a count-in", |r| r.send(Msg::Play(0.0, 10_000.0))),
        ("a play for everyone", |r| r.send(Msg::PlayAt(0.0, 1e9))),
        ("deleted", |r| r.song(&[])),
        ("muted", |r| {
            r.song(&[JamTrack {
                mute: true,
                ..track(1, &[note(0, 48_000, 61)])
            }]);
        }),
    ];
    for (what, act) in acts {
        let mut rig = Rig::new(&held, 0);
        rig.play();
        assert_eq!(rig.told(128, 128), (vec![(0, 61), (5, 63)], vec![]));
        act(&mut rig);
        assert_eq!(rig.told(512, 128), up, "{what}");
    }
    // edited: the old part's keys come up, the new one's play on
    let mut rig = Rig::new(&held, 0);
    rig.play();
    rig.run(128, 128);
    rig.song(&[track(1, &[note(200, 10, 65)])]);
    assert_eq!(rig.told(128, 128), (vec![(72, 65)], vec![(0, 124), (82, 65)]));
}

#[test]
fn a_fader_move_or_a_seek_nowhere_cuts_no_note() {
    let part = [note(0, 1_000, 61)];
    let mut rig = Rig::new(&part, 0);
    rig.play();
    rig.run(128, 128);
    rig.song(&[JamTrack {
        gain: 0.5,
        ..track(1, &part)
    }]);
    rig.send(Msg::Seek(128.0));
    assert_eq!(rig.told(1_000, 128), (vec![], vec![(872, 61)]));
}

#[test]
fn tails_ring_out_after_a_stop() {
    let mut rig = Rig::new(&[note(0, 48_000, 62)], 0);
    rig.play();
    rig.run(128, 128);
    rig.send(Msg::Stop);
    let [_, r] = rig.run(TEST_TAIL + 128, 128);
    assert_eq!(r[TEST_TAIL], 31.0 / 128.0);
}

#[test]
fn live_keys_play_without_the_song_and_come_up_with_their_keyboard() {
    let mut rig = Rig::new(&[note(1_000, 100, 61)], 0);
    rig.send(Msg::Key(1, 63, 90));
    rig.send(Msg::Key(0, 65, 90)); // another track's
    assert_eq!(rig.told(128, 128), (vec![(0, 63)], vec![]));
    // the song's stop, seek and cycle aren't the player's hands
    rig.play();
    rig.send(Msg::Loop(Some((0.0, 100.0))));
    assert_eq!(rig.told(256, 128), (vec![], vec![]));
    rig.send(Msg::Stop);
    assert_eq!(rig.told(128, 128), (vec![], vec![]));
    rig.send(Msg::Key(1, 63, 0));
    rig.send(Msg::Key(1, 63, 0)); // twice is once
    assert_eq!(rig.told(128, 128), (vec![], vec![(0, 63)]));
    rig.send(Msg::Key(1, 67, 90));
    rig.run(128, 128);
    rig.send(Msg::KeysUp);
    assert_eq!(rig.told(128, 128), (vec![], vec![(0, 67)]));
    for bad in [Msg::Key(STEMS, 60, 1), Msg::Key(1, 200, 1), Msg::Key(usize::MAX, 0, 0)] {
        rig.send(bad);
    }
    assert_eq!(rig.told(128, 128), (vec![], vec![]));
}

#[test]
fn a_key_held_live_and_by_the_song_comes_up_after_both() {
    let mut rig = Rig::new(&[note(0, 200, 61)], 0);
    rig.play();
    rig.send(Msg::Key(1, 61, 90));
    rig.run(128, 128);
    assert_eq!(rig.told(128, 128), (vec![], vec![]), "the song's ends at 200");
    rig.send(Msg::Key(1, 61, 0));
    assert_eq!(rig.told(128, 128), (vec![], vec![(0, 61)]));
}

#[test]
fn notes_of_one_key_that_overlap_end_with_the_last() {
    let mut rig = Rig::new(&[note(0, 300, 61), note(100, 400, 61), note(150, 50, 61)], 0);
    rig.play();
    let (_, off) = rig.told(1_024, 1_024);
    assert_eq!(off, [(500, 61)]);
    // a jump past a note's start: its end isn't the next one's
    let mut rig = Rig::new(&[note(0, 300, 61), note(100, 400, 61)], 0);
    rig.send(Msg::Play(50.0, 0.0));
    assert_eq!(rig.told(1_024, 1_024), (vec![(50, 61)], vec![(450, 61)]));
}

#[test]
fn an_instruments_latency_is_played_ahead_and_a_note_at_the_start_isnt_lost() {
    let mut rig = Rig::new(&[note(0, 100, 61), note(1_000, 100, 63)], 64);
    rig.play();
    let want = (vec![(64, 61), (1_000, 63)], vec![(100, 61), (1_100, 63)]);
    assert_eq!(rig.told(2_000, 128), want, "the first is late, the rest in time");
    // the cycle's start is read ahead of its end: in time
    let mut rig = Rig::new(&[note(0, 100, 61)], 64);
    rig.send(Msg::Loop(Some((0.0, 1_000.0))));
    rig.play();
    let (on, _) = rig.told(2_500, 128);
    assert_eq!(on, [(64, 61), (1_000, 61), (2_000, 61)]);
}

#[test]
fn a_swapped_instrument_starts_with_nothing_down_and_plays_on() {
    let mut rig = Rig::new(&[note(0, 200, 61), note(300, 50, 63)], 0);
    rig.play();
    rig.run(128, 128);
    rig.synth = synth(&rig.seat, 0);
    assert_eq!(rig.told(384, 128), (vec![(172, 63)], vec![(222, 63)]));
}

#[test]
fn an_instrument_whose_strip_moves_to_another_stem_lets_go_first() {
    let mut rig = Rig::new(&[note(0, 48_000, 61)], 0);
    rig.play();
    rig.run(128, 128);
    rig.seat.sit(Some(2));
    assert_eq!(rig.told(128, 128), (vec![], vec![(0, 61)]));
    rig.send(Msg::Key(2, 63, 90));
    assert_eq!(rig.told(128, 128), (vec![(0, 63)], vec![]));
    rig.seat.sit(None);
    assert_eq!(rig.told(128, 128), (vec![], vec![(0, 63)]));
}

#[test]
fn a_block_with_too_many_notes_loses_starts_and_never_an_end() {
    let lanes: Arc<Lanes> = Arc::default();
    let mut notes = Notes::new(Arc::clone(&lanes));
    let part: Vec<JamNote> = (0..4_000)
        .map(|i| note(i / 8, 1 + i % 90, (i * 37 % 128) as u8))
        .collect();
    let part = events(&part);
    let seat = Seat::new(lanes, Some(0));
    let mut reader = Reader::default();
    let (mut down, mut starts) = (0u128, 0);
    let mut hear = |notes: &Notes| {
        assert!(notes.lanes.0[0].len.load(Relaxed) <= EVENTS);
        let mut last = 0;
        seat.read(&mut reader, 512, |n| {
            let (at, key, velocity) = n.unwrap();
            assert!(at >= last);
            last = at;
            if velocity > 0 {
                starts += 1;
                down |= 1 << key;
            } else {
                down &= !(1 << key);
            }
        });
    };
    notes.begin();
    notes.play(0, &part, 0, 0, 512, 0);
    hear(&notes);
    notes.begin();
    notes.rest(0, 0);
    hear(&notes);
    assert!((100..4_000).contains(&starts), "{starts}: it filled up");
    assert_eq!(down, 0, "every key came up");
}

#[test]
fn an_export_plays_the_notes_live_playback_does() {
    let part: Vec<JamNote> = (0..200u32)
        .map(|i| note(100 + i * 97, 40 + i * 13 % 700, 30 + (i * 7 % 60) as u8))
        .collect();
    let frames = 24_000;
    let mut rig = Rig::new(&part, 64);
    rig.play();
    let live = rig.run(frames, 480);

    let lanes: Arc<Lanes> = Arc::default();
    let mut chain = [synth(&Seat::new(Arc::clone(&lanes), Some(0)), 64)];
    let mut silence = std::io::Read::take(std::io::repeat(0), frames as u64 * 8);
    let mut bytes = Vec::new();
    let part = events(&part);
    let keep = crate::rack::stream(
        &mut silence,
        &mut bytes,
        48_000,
        &mut chain,
        Some((Notes::new(lanes), &part)),
    )
    .unwrap();
    assert_eq!(
        keep,
        19_403 + 527 + TEST_TAIL as u64 + 1,
        "to the last note's tail, past the end"
    );
    let out: Vec<[f32; 2]> = (bytes.as_chunks::<8>().0.iter())
        .map(|f| crate::rack::sides(*f).into())
        .collect();
    assert!(live[0].iter().filter(|x| **x != 0.0).count() > 100);
    for i in 0..frames {
        assert_eq!([live[0][i], live[1][i]], out[i], "frame {i}");
    }
}

#[test]
fn a_note_from_the_wire_that_makes_no_sense_is_left_out_or_cut_to_fit() {
    let mut bad = [note(0, 1, 60); 4];
    bad[0].key = 128;
    bad[1].velocity = 0;
    bad[2].start = f64::NAN;
    bad[2].len = -5.0;
    bad[3].velocity = 255;
    let got = events(&bad);
    let ons: Vec<_> = got.iter().filter(|e| e.velocity > 0).collect();
    assert_eq!(ons.len(), 2);
    assert!(ons.iter().all(|e| e.velocity <= 127 && e.end == 1));
}
