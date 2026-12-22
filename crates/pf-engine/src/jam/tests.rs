#![allow(clippy::float_cmp)] // exact values are the point

use std::sync::Arc;
use std::time::Duration;

use assert_no_alloc::assert_no_alloc;

use super::{Click, Control, Msg, Piece, Song, TakeOut, Track, beside, player, rec_file, recover};
use crate::wire::{JamArmTake, JamTakeDone, Request};

/// A tap's other end with this audio and these gaps in it.
fn tapped(audio: rtrb::Consumer<f32>, missing: &[pf_audio::Gap]) -> pf_audio::TapOut {
    let (mut tx, gaps) = rtrb::RingBuffer::new(missing.len());
    for g in missing {
        tx.push(*g).unwrap();
    }
    pf_audio::TapOut { audio, gaps }
}

fn piece(audio: Vec<Vec<f32>>, start: u64, at: u64, len: u64) -> Piece {
    Piece {
        audio: crate::stream::Source::Whole(Arc::new(audio)),
        start,
        at,
        len,
        gain: 1.0,
        fade_in: 0,
        fade_out: 0,
    }
}

fn track(pieces: Vec<Piece>) -> Track {
    Track {
        gain: 1.0,
        bal: [1.0, 1.0],
        mono: false,
        pieces,
        stem: None,
        rack: 0,
        notes: Arc::default(),
    }
}

/// One block of `n` frames; the pair and the playhead.
fn block(p: &mut super::Player, n: usize) -> (Vec<f32>, Vec<f32>, u64, bool) {
    let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
    let (pos, on) = assert_no_alloc(|| p.process(Some(&mut l), Some(&mut r), n));
    (l, r, pos, on)
}

#[test]
fn a_piece_plays_its_window_with_gain_fades_and_balance() {
    let (mut ends, mut p) = player();
    let ramp: Vec<f32> = (0..100).map(|i| i as f32 / 100.0).collect();
    let mut clip = piece(vec![ramp.clone()], 10, 20, 40);
    clip.gain = 0.5;
    clip.fade_in = 4;
    let mut t = track(vec![clip]);
    t.bal = [1.0, 0.5]; // pan 0.5
    t.gain = 2.0;
    assert!(
        ends.tx
            .push(Msg::Song(Arc::new(Song {
                tracks: vec![t],
                ..Song::default()
            })))
            .is_ok()
    );
    assert!(ends.tx.push(Msg::Play(0.0, 0.0)).is_ok());
    let (left, right, pos, on) = block(&mut p, 64);
    assert_eq!((pos, on), (64, true));
    assert!(left[..10].iter().all(|&x| x == 0.0), "silence before it starts");
    assert_eq!(left[10], 0.0, "the fade starts at 0");
    assert_eq!(left[12], ramp[22] * 0.5 * 0.5 * 2.0, "halfway up the fade");
    assert_eq!(left[30], ramp[40] * 0.5 * 2.0);
    assert_eq!(right[30], left[30] * 0.5);
    assert!(left[50..].iter().all(|&x| x == 0.0), "its 40 samples end at 50");
}

#[test]
fn a_stem_track_plays_into_its_stem_read_ahead_and_wraps_at_the_cycle() {
    let (mut ends, mut p) = player();
    let ramp: Vec<f32> = (0..100).map(|i| i as f32 / 100.0).collect();
    let mut ramped = track(vec![piece(vec![ramp.clone()], 0, 0, 100)]);
    ramped.stem = Some(1);
    let plain = track(vec![piece(vec![vec![0.25; 100]], 0, 0, 100)]);
    let song = Song {
        tracks: vec![ramped, plain],
        stems: true,
        ..Song::default()
    };
    let mut ahead = [0; super::STEMS];
    ahead[1] = 8;
    assert!(ends.tx.push(Msg::Song(Arc::new(song))).is_ok());
    assert!(ends.tx.push(Msg::Ahead(ahead)).is_ok());
    assert!(ends.tx.push(Msg::Loop(Some((0.0, 40.0)))).is_ok());
    assert!(ends.tx.push(Msg::Play(0.0, 0.0)).is_ok());
    let frames = 48;
    let (mut l, mut r) = (vec![0.0; frames], vec![0.0; frames]);
    let mut stems = vec![9.0; 2 * super::STEMS * frames];
    assert_no_alloc(|| {
        p.take_messages();
        p.render_at(0.0, Some(&mut l), Some(&mut r), Some(&mut stems), frames);
    });
    assert!(l.iter().all(|&x| x == 0.25), "only the plain track on the pair");
    assert!(stems[..2 * frames].iter().all(|&x| x == 0.0), "stem 0 plays nothing");
    let (sl, sr) = stems[2 * frames..4 * frames].split_at(frames);
    assert_eq!(sl[0], ramp[8], "read 8 ahead");
    assert_eq!(sl[31], ramp[39], "up to the cycle's end");
    assert_eq!(sl[32], ramp[0], "then from its start, as the playhead will be");
    assert_eq!(sr[39], ramp[7]);
    assert_eq!(sr[40], ramp[8], "the playhead wrapped: 8 ahead of 0");
}

#[test]
fn a_stem_is_read_ahead_by_its_strips_latency_which_follows_it_through_a_rebuild() {
    use crate::wire::InputSpec;
    let mut c = super::Control::start().unwrap();
    c.stems([InputSpec::Mono(0), InputSpec::Jam(0)]);
    c.chain(1, 64);
    assert_eq!(c.ahead[0], 64);
    c.remap(&[Some(1), None]); // the jam strip moved up; a new strip came in after it
    c.stems([InputSpec::Jam(0), InputSpec::Mono(0)]);
    assert_eq!(c.ahead[0], 64, "carried with its strip");
    c.remap(&[None, Some(0)]);
    assert_eq!(c.ahead[0], 0, "a new strip has none until it reports");
}

#[test]
fn without_stems_a_stem_track_plays_on_the_pair() {
    let (mut ends, mut p) = player();
    let mut t = track(vec![piece(vec![vec![0.5; 8]], 0, 0, 8)]);
    t.stem = Some(0);
    let song = Song {
        tracks: vec![t],
        stems: true,
        ..Song::default()
    };
    assert!(ends.tx.push(Msg::Song(Arc::new(song))).is_ok());
    assert!(ends.tx.push(Msg::Play(0.0, 0.0)).is_ok());
    let (l, ..) = block(&mut p, 4);
    assert_eq!(l[0], 0.5, "a block too long for stems still plays it");
}

#[test]
fn a_mono_track_downmixes_and_the_sum_is_clamped() {
    let (mut ends, mut p) = player();
    let mut t = track(vec![piece(vec![vec![0.2; 8], vec![0.6; 8]], 0, 0, 8)]);
    t.mono = true;
    let loud = track(vec![piece(vec![vec![0.9; 8]], 0, 0, 8)]);
    assert!(
        ends.tx
            .push(Msg::Song(Arc::new(Song {
                tracks: vec![t],
                ..Song::default()
            })))
            .is_ok()
    );
    assert!(ends.tx.push(Msg::Play(0.0, 0.0)).is_ok());
    let (l, r, ..) = block(&mut p, 4);
    assert_eq!((l[0], r[0]), (0.4, 0.4));
    // a song swapped mid-play keeps the playhead; the old one comes back to be dropped
    let mut t = track(vec![piece(vec![vec![0.9; 8]], 0, 0, 8)]);
    t.mono = true;
    assert!(
        ends.tx
            .push(Msg::Song(Arc::new(Song {
                tracks: vec![t, loud],
                stems: false,
                ..Song::default()
            })))
            .is_ok()
    );
    let (l, _, pos, _) = block(&mut p, 4);
    assert_eq!((l[0], pos), (1.0, 8));
    assert!(ends.garbage.pop().is_ok());
}

#[test]
fn stop_seek_and_the_cycle_move_the_playhead() {
    let (mut ends, mut p) = player();
    assert_eq!(block(&mut p, 32).2, 0, "stopped, it stays");
    assert!(ends.tx.push(Msg::Loop(Some((100.0, 150.0)))).is_ok());
    assert!(ends.tx.push(Msg::Play(90.0, 0.0)).is_ok());
    assert_eq!(block(&mut p, 32).2, 122);
    assert_eq!(block(&mut p, 32).2, 100 + (154 - 150), "wrapped at the cycle's end");
    assert!(ends.tx.push(Msg::Seek(200.0)).is_ok());
    assert_eq!(block(&mut p, 32).2, 232, "after the cycle, it plays on");
    assert!(ends.tx.push(Msg::Stop).is_ok());
    assert_eq!(block(&mut p, 32), (vec![0.0; 32], vec![0.0; 32], 232, false));
    assert!(ends.tx.push(Msg::Seek(-5.0)).is_ok());
    assert_eq!(block(&mut p, 32).2, 0);
}

#[test]
fn a_full_garbage_ring_holds_the_new_song_back() {
    let (mut ends, mut p) = player();
    for _ in 0..=super::GARBAGE + 1 {
        assert!(ends.tx.push(Msg::Song(Arc::new(Song::default()))).is_ok());
    }
    block(&mut p, 1);
    assert_eq!(ends.garbage.slots(), super::GARBAGE);
    assert_eq!(ends.tx.slots(), super::MESSAGES - 1, "one waits");
    while ends.garbage.pop().is_ok() {}
    block(&mut p, 1);
    assert_eq!(ends.tx.slots(), super::MESSAGES);
}

#[test]
fn a_count_in_clicks_with_the_playhead_held_then_plays() {
    let (mut ends, mut p) = player();
    let click = Click {
        on: false,
        beat: 100.0,
        beats: 4,
        level: 0.5,
    };
    assert!(ends.tx.push(Msg::Click(Some(click))).is_ok());
    assert!(ends.tx.push(Msg::Play(1_000.0, 400.0)).is_ok());
    let (l, _, pos, on) = block(&mut p, 300);
    assert_eq!((pos, on), (1_000, true), "held through the count-in");
    assert!(l[..100].iter().any(|x| x.abs() > 0.1), "a beat at the count-in's start");
    assert!(l[100..110].iter().any(|x| x.abs() > 0.1), "and the next");
    let (l, _, pos, _) = block(&mut p, 300);
    assert_eq!(pos, 1_200, "100 more of count-in, then 200 played");
    assert!(
        l[150..].iter().all(|&x| x == 0.0),
        "the metronome off: no click once it plays"
    );
}

/// Into the call: kept apart, the count-in and the click for everyone never reach the pair (friends get the
/// pair with the track bus); the clicks are there for the monitor, and the playhead runs as before.
#[test]
fn clicks_kept_apart_stay_off_the_pair() {
    let (mut ends, p) = player();
    let mut p = p.clicks_apart();
    let click = Click {
        on: true,
        beat: 100.0,
        beats: 4,
        level: 0.5,
    };
    let g = super::Group {
        at: 0.0,
        beat_ms: 10.0,
        beats: 4,
        level: 0.5,
    };
    assert!(ends.tx.push(Msg::Click(Some(click))).is_ok());
    assert!(ends.tx.push(Msg::Group(Some(g))).is_ok());
    assert!(ends.tx.push(Msg::Play(1_000.0, 400.0)).is_ok());
    p.take_messages();
    let (mut l, mut r) = (vec![0.0; 300], vec![0.0; 300]);
    let (pos, on) = assert_no_alloc(|| p.render_at(0.0, Some(&mut l), Some(&mut r), None, 300));
    assert_eq!((pos, on), (1_000, true), "held through the count-in");
    assert!(l.iter().chain(&r).all(|&x| x == 0.0), "no click in the pair");
    let (cl, cr) = p.clicks(300).unwrap();
    assert!(cl[..100].iter().any(|x| x.abs() > 0.1) && cl == cr, "the clicks, apart");
    assert!(p.clicks(super::STEM_FRAMES + 1).is_none());
}

/// A block of `n` frames heard from room-local time `t0` ms.
fn block_at(p: &mut super::Player, t0: f64, n: usize) -> (Vec<f32>, u64, bool) {
    p.take_messages();
    let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
    let (pos, on) = p.render_at(t0, Some(&mut l), Some(&mut r), None, n);
    (l, pos, on)
}

#[test]
fn a_group_click_beats_on_its_grid_in_local_time_and_none_before_the_first() {
    let (mut ends, mut p) = player();
    // beats 10 ms (480 frames) apart from t = 1_000 ms
    let g = super::Group {
        at: 1_000.0,
        beat_ms: 10.0,
        beats: 4,
        level: 0.5,
    };
    assert!(ends.tx.push(Msg::Group(Some(g))).is_ok());
    p.take_messages();
    // a block heard from 995 ms: its frame 240 is 1_000 ms, the first beat; before it, silence
    let (l, _, on) = block_at(&mut p, 995.0, 1_000);
    assert!(!on, "the song isn't playing");
    assert!(l[..240].iter().all(|&x| x == 0.0), "nothing before beat 0");
    assert!(l[241..260].iter().any(|x| x.abs() > 0.1), "beat 0 sounds at frame 240");
    // the next beat is 480 frames on
    assert!(l[721..740].iter().any(|x| x.abs() > 0.1), "beat 1 at frame 720");
    // a second app 3 ms later by its clock hears the same beat 144 frames earlier in its block
    let (l2, _, _) = block_at(&mut p, 998.0, 1_000);
    assert!(l2[..96].iter().all(|&x| x == 0.0));
    assert!(l2[97..120].iter().any(|x| x.abs() > 0.1), "beat 0 at frame 96");
}

#[test]
fn a_play_at_waits_for_its_moment_then_starts_mid_block_or_late_further_on() {
    let (mut ends, mut p) = player();
    let ones: Vec<f32> = vec![1.0; 100_000];
    let t = track(vec![piece(vec![ones], 0, 0, 100_000)]);
    assert!(
        ends.tx
            .push(Msg::Song(Arc::new(Song {
                tracks: vec![t],
                ..Song::default()
            })))
            .is_ok()
    );
    assert!(ends.tx.push(Msg::PlayAt(2_000.0, 1_010.0)).is_ok());
    let (l, _, on) = block_at(&mut p, 1_000.0, 240); // 5 ms: not yet
    assert!(!on && l.iter().all(|&x| x == 0.0), "waits");
    let (l, pos, on) = block_at(&mut p, 1_005.0, 480); // its 240th frame is 1_010 ms
    assert!(on);
    assert!(l[..240].iter().all(|&x| x == 0.0) && l[240] == 1.0, "starts mid-block");
    assert_eq!(pos, 2_240, "from 2_000, 240 frames in");
    // another PlayAt already 2 ms late: it starts at frame 0, 96 frames further on
    assert!(ends.tx.push(Msg::PlayAt(2_000.0, 1_008.0)).is_ok());
    let (l, pos, on) = block_at(&mut p, 1_010.0, 100);
    assert!(on && l[0] == 1.0);
    assert_eq!(pos, 2_000 + 96 + 100);
}

#[test]
fn the_anchor_drops_at_once_and_rises_slowly() {
    let (_, mut p) = player();
    let a = p.heard_at(1_000.0);
    p.rendered += 480;
    let late = p.heard_at(1_000.0 + 10.0 + 8.0); // a callback 8 ms late
    assert!(
        (late - (a + 10.0)).abs() < 0.05,
        "a late callback barely moves it: {late} vs {a}"
    );
    p.rendered += 480;
    let early = p.heard_at(1_000.0 + 20.0 - 1.0);
    assert!(
        (early - (a + 20.0 - 1.0)).abs() < 1e-9,
        "an earlier reading wins at once"
    );
}

#[test]
fn the_playhead_read_is_what_is_heard() {
    let (mut ends, mut p) = player();
    assert!(ends.tx.push(Msg::Late(50)).is_ok());
    assert!(ends.tx.push(Msg::Loop(Some((0.0, 1_000.0)))).is_ok());
    assert!(ends.tx.push(Msg::Play(500.0, 0.0)).is_ok());
    assert_eq!(block(&mut p, 20).2, 500, "never before where it started");
    assert_eq!(block(&mut p, 100).2, 570);
    for _ in 0..4 {
        block(&mut p, 100);
    }
    assert_eq!(
        block(&mut p, 20).2,
        990,
        "wrapped to 40, heard 50 behind: before the wrap"
    );
    assert_eq!(block(&mut p, 20).2, 10);
}

/// Why the app sends Play before Record when a punch restarts a playing song: a block can land between the two, and a
/// Record taken then starts the take at the old playhead.
#[test]
fn a_record_ahead_of_its_restart_is_placed_at_the_old_playhead() {
    use std::sync::atomic::Ordering::Relaxed;
    let run = |first: Msg, then: Msg| {
        let (mut ends, mut p) = player();
        assert!(ends.tx.push(Msg::Play(0.0, 0.0)).is_ok());
        p.begin();
        p.render(None, None, None, 128);
        assert!(ends.tx.push(first).is_ok());
        p.begin(); // the two reach different blocks
        p.render(None, None, None, 128);
        assert!(ends.tx.push(then).is_ok());
        p.begin();
        p.take.at.load(Relaxed)
    };
    let record = || Msg::Record(true, 1, None);
    let play = || Msg::Play(48_000.0, 0.0);
    assert_eq!(run(record(), play()), 128, "the old playhead");
    assert_eq!(run(play(), record()), 48_128, "where the song restarted, one block on");
}

#[test]
fn a_take_starts_and_ends_on_block_edges_with_its_count_in() {
    use std::sync::atomic::Ordering::Relaxed;
    let (mut ends, mut p) = player();
    assert!(ends.tx.push(Msg::Taps(super::Taps::default())).is_ok());
    assert!(ends.tx.push(Msg::Record(true, 1, None)).is_ok());
    let (got, on) = p.begin();
    assert!(got.is_some() && !on, "armed, but stopped: no tapping");
    assert!(ends.tx.push(Msg::Play(4_800.0, 256.0)).is_ok());
    let (_, on) = p.begin();
    assert!(on);
    p.render(None, None, None, 128);
    p.begin();
    p.render(None, None, None, 128);
    p.begin();
    p.render(None, None, None, 128);
    assert!(ends.tx.push(Msg::Record(false, 2, None)).is_ok());
    let (_, on) = p.begin();
    assert!(!on);
    let take = &p.take;
    assert_eq!(
        (
            take.at.load(Relaxed),
            take.head.load(Relaxed),
            take.frames.load(Relaxed),
            p.rec.acked.load(Relaxed)
        ),
        (4_800, 256, 384, 2)
    );
    assert!(!take.on.load(Relaxed));
    assert_eq!(p.render(None, None, None, 128).0, 5_056, "the song plays on");
}

/// #1103: a take cut off (a crash) before it closes still has its length in STREAMINFO: every whole frame.
#[test]
fn a_take_cut_off_mid_way_knows_its_length() {
    let dir = std::env::temp_dir().join(format!("pf-jam-cut-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.flac");
    let _ = std::fs::remove_file(&path);
    let (mut ring, from) = rtrb::RingBuffer::new(2 * 5_000);
    for k in 0..2 * 5_000 {
        ring.push((k as f32 / 10_000.0).sin() * 0.5).unwrap();
    }
    let mut out = TakeOut::open(tapped(from, &[]), path.clone(), true, 0);
    out.drain(); // 5 000 frames: one whole frame of 4 096 written, the rest held
    let bytes = std::fs::read(&path).unwrap();
    drop(out); // never closed
    let _ = std::fs::remove_dir_all(&dir);
    let at = pf_files::FLAC_LENGTH_AT as usize;
    let info = u64::from_be_bytes(bytes[at..at + 8].try_into().unwrap());
    assert_eq!(info & ((1 << 36) - 1), 4_096, "the length in its header");
    let audio = pf_files::decode(bytes, Some("flac")).unwrap();
    assert_eq!(audio.samples.len(), 4_096);
}

/// #1206: a take stopped before it played once reported the last take's place and every frame of it dropped.
#[test]
fn a_take_stopped_before_it_played_reports_none_of_the_last_one() {
    use std::sync::atomic::Ordering::Relaxed;
    let dir = std::env::temp_dir().join(format!("pf-jam-untapped-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.flac");
    let _ = std::fs::remove_file(&path);
    let mut c = Control::start().unwrap();
    // the last take, through a player sharing the record
    let (mut e, mut p) = c.player();
    assert!(e.tx.push(Msg::Record(true, 1, None)).is_ok());
    assert!(e.tx.push(Msg::Play(4_800.0, 2_400.0)).is_ok());
    p.begin();
    p.render(None, None, None, 128);
    assert!(e.tx.push(Msg::Record(false, 2, None)).is_ok());
    p.begin();
    assert_eq!(p.take.frames.load(Relaxed), 128);
    c.arm(
        vec![JamArmTake {
            strip: 0,
            path: path.clone(),
            dry: false,
        }],
        0.0,
        |_| true,
        |_| None,
    );
    c.request(Request::JamStop); // no device: the writer closes at once
    let d = done_of(&path);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((d.at, d.head, d.frames, d.dropped), (0, 0, 0, 0), "{d:?}");
}

/// `<file>.done`, waited for.
fn done_of(path: &std::path::Path) -> JamTakeDone {
    let done = path.with_extension("flac.done");
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while !done.exists() && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    serde_json::from_slice(&std::fs::read(&done).unwrap()).unwrap()
}

/// #1120: a punch-out ends the take by itself on the first block edge where its frames (past the count-in,
/// counted from where it began, so a cycle's wrap can't hide the stop) reach it, and says so.
#[test]
fn a_punch_out_ends_the_take_on_the_block_edge_its_frames_reach() {
    use std::sync::atomic::Ordering::Relaxed;
    let (mut ends, mut p) = player();
    assert!(ends.tx.push(Msg::Loop(Some((4_800.0, 5_000.0)))).is_ok());
    assert!(ends.tx.push(Msg::Record(true, 3, Some(5_300))).is_ok());
    assert!(ends.tx.push(Msg::Play(4_800.0, 256.0)).is_ok());
    let mut blocks = 0;
    while assert_no_alloc(|| {
        let (_, on) = p.begin();
        p.render(None, None, None, 128);
        on
    }) {
        blocks += 1;
        assert!(blocks < 100, "it never ended");
    }
    // 256 of count-in, then 500 past 4 800 is 756 frames: the sixth block's edge, 768
    let take = &p.take;
    let ended = p.rec.ended.load(Relaxed);
    assert_eq!((blocks, take.frames.load(Relaxed), ended), (6, 768, 3));
    assert!(!take.on.load(Relaxed) && p.playing, "the song plays on");
}

/// #1120: the stop is the punch-out plus the slowest armed strip's latency (the device's, what Measure found,
/// its inserts'), and the main thread closes a take the callback ended; Measure keeps what the driver missed.
#[test]
fn the_punch_out_waits_for_the_slowest_strip_and_the_take_closes_itself() {
    let dir = std::env::temp_dir().join(format!("pf-jam-punch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut c = Control::start().unwrap();
    let (e, mut p) = c.player();
    let latency = super::Latency {
        take: 100.0,
        output: 0,
        measured: 0.0,
    };
    c.opened(e, latency);
    assert_eq!(c.measured(128.0), 28.0, "the round trip less the driver's report");
    c.chain(1, 64);
    let take = |strip, name: &str| JamArmTake {
        strip,
        path: dir.join(name),
        dry: false,
    };
    c.arm(vec![take(0, "a.flac"), take(1, "b.flac")], 2.0, |_| true, |_| None);
    c.request(Request::JamRecord {
        on: true,
        until: Some(1_000.0),
        from: None,
    });
    c.request(Request::JamPlay { from: 0.0, lead: 0.0 });
    p.begin();
    assert_eq!(
        p.stop,
        Some(1_000 + 100 + 28 + 64 + 2),
        "strip 1's inserts are the slowest"
    );
    while p.begin().1 {
        p.render(None, None, None, 128);
    }
    c.tick();
    let (first, second) = (done_of(&dir.join("a.flac")), done_of(&dir.join("b.flac")));
    let _ = std::fs::remove_dir_all(&dir);
    // ten blocks tapped (no engine fed the rings: all of them dropped here)
    assert_eq!(
        (first.dropped, first.latency, second.latency),
        (1_280, 130.0, 194.0),
        "{first:?} {second:?}"
    );
}

/// Any input records (#1125): a strip on an aux source (an app, a virtual cable) is placed by the device's output
/// and its own path in, not the device's input; a device strip beside it by the device's round trip.
#[test]
fn an_aux_strips_take_is_placed_by_its_own_path_in() {
    let dir = std::env::temp_dir().join(format!("pf-jam-aux-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut c = Control::start().unwrap();
    let (e, mut p) = c.player();
    let latency = super::Latency {
        take: 100.0,
        output: 40,
        measured: 0.0,
    };
    c.opened(e, latency);
    let take = |strip, name: &str| JamArmTake {
        strip,
        path: dir.join(name),
        dry: false,
    };
    c.arm(
        vec![take(0, "mic.flac"), take(1, "app.flac")],
        2.0,
        |_| true,
        |s| (s == 1).then_some(300.0),
    );
    c.request(Request::JamRecord {
        on: true,
        until: Some(1_000.0),
        from: None,
    });
    c.request(Request::JamPlay { from: 0.0, lead: 0.0 });
    p.begin();
    assert_eq!(p.stop, Some(1_000 + 40 + 300 + 2), "the aux strip is the slowest");
    while p.begin().1 {
        p.render(None, None, None, 128);
    }
    c.tick();
    let (mic, app) = (done_of(&dir.join("mic.flac")), done_of(&dir.join("app.flac")));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((mic.latency, app.latency), (102.0, 342.0), "{mic:?} {app:?}");
}

/// #1323: with the monitor on another device (Hear friends on…), takes are placed by that device's output, not
/// the device's; the playhead's lateness follows it, and back on the device's own outputs it is the device's.
#[test]
fn takes_follow_the_monitor_device_when_it_plays_elsewhere() {
    let dir = std::env::temp_dir().join(format!("pf-jam-elsewhere-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut c = Control::start().unwrap();
    let (e, mut p) = c.player();
    c.monitor_late(Some(70.0)); // set before the device's player starts, as the host does
    let latency = super::Latency {
        take: 100.0,
        output: 40,
        measured: 0.0,
    };
    c.opened(e, latency);
    p.begin();
    assert_eq!(p.late, 70, "the playhead is the monitor device's late");
    let take = |strip, name: &str| JamArmTake {
        strip,
        path: dir.join(name),
        dry: false,
    };
    c.arm(
        vec![take(0, "mic.flac"), take(1, "app.flac")],
        2.0,
        |_| true,
        |s| (s == 1).then_some(300.0),
    );
    c.request(Request::JamRecord {
        on: true,
        until: Some(1_000.0),
        from: None,
    });
    c.request(Request::JamPlay { from: 0.0, lead: 0.0 });
    while p.begin().1 {
        p.render(None, None, None, 128);
    }
    c.tick();
    let (mic, app) = (done_of(&dir.join("mic.flac")), done_of(&dir.join("app.flac")));
    let _ = std::fs::remove_dir_all(&dir);
    // the device's input (100 − 40) and the monitor's 70; the app's own 300 and the monitor's 70
    assert_eq!((mic.latency, app.latency), (132.0, 372.0), "{mic:?} {app:?}");
    c.monitor_late(None);
    p.begin();
    assert_eq!(p.late, 40, "back on the device's own outputs");
}

/// #1393's review: the headphones friends play on drop out mid-take: the whole take keeps the delay it started
/// with, and the next one gets the new output's. A take's start counts, not when it was armed.
#[test]
fn a_take_keeps_the_output_delay_it_started_with() {
    let dir = std::env::temp_dir().join(format!("pf-jam-outmoved-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut c = Control::start().unwrap();
    let (e, mut p) = c.player();
    c.monitor_late(Some(1.0));
    let latency = super::Latency {
        take: 100.0,
        output: 40,
        measured: 0.0,
    };
    c.opened(e, latency);
    let mut late = Vec::new();
    for (name, during) in [("one.flac", 960.0), ("two.flac", 500.0)] {
        c.arm(
            vec![JamArmTake {
                strip: 0,
                path: dir.join(name),
                dry: false,
            }],
            0.0,
            |_| true,
            |_| None,
        );
        if name == "one.flac" {
            c.monitor_late(Some(9_600.0)); // Bluetooth, 200 ms
        }
        c.request(Request::JamRecord {
            on: true,
            until: None,
            from: None,
        });
        c.request(Request::JamPlay { from: 0.0, lead: 0.0 });
        p.begin();
        p.render(None, None, None, 128);
        c.monitor_late(Some(during));
        c.request(Request::JamStop);
        p.begin();
        let done = done_of(&dir.join(name));
        late.push((done.latency, done.moved));
    }
    let _ = std::fs::remove_dir_all(&dir);
    // the device's input (100 − 40) and the output each started on, and how far it moved from there
    assert_eq!(late, [(9_660.0, 8_640.0), (1_020.0, 460.0)]);
}

/// #1396: headphones that drop out during the count-in, or the pre-roll before the record point, left the whole
/// take placed by them.
#[test]
fn a_take_is_placed_by_the_output_it_begins_on_not_its_count_ins() {
    let dir = std::env::temp_dir().join(format!("pf-jam-countin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut c = Control::start().unwrap();
    let (e, mut p) = c.player();
    let latency = super::Latency {
        take: 100.0,
        output: 40,
        measured: 0.0,
    };
    c.opened(e, latency);
    for (name, lead, from) in [("click.flac", 256.0, None), ("roll.flac", 0.0, Some(256.0))] {
        c.monitor_late(Some(9_600.0)); // Bluetooth, 200 ms
        c.arm(
            vec![JamArmTake {
                strip: 0,
                path: dir.join(name),
                dry: false,
            }],
            0.0,
            |_| true,
            |_| None,
        );
        c.request(Request::JamRecord {
            on: true,
            until: Some(1_000.0),
            from,
        });
        c.request(Request::JamPlay { from: 0.0, lead });
        assert!(p.begin().1);
        p.render(None, None, None, 128);
        c.monitor_late(None); // before what is kept begins
        let mut blocks = 1;
        while p.begin().1 {
            p.render(None, None, None, 128);
            blocks += 1;
            assert!(blocks < 100, "the punch-out waits for the headphones that are gone");
        }
        // up to 1 000, and the 100 a note played there takes to come in
        assert_eq!(blocks, (lead as u64 + 1_100).div_ceil(128), "{name}");
        c.tick();
        let done = done_of(&dir.join(name));
        assert_eq!((done.latency, done.moved), (100.0, 0.0), "{name}");
        c.request(Request::JamStop);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// #1396: a play for everyone sent while the device is closed joins the others where they are once it opens, not
/// where they began; a play of one's own goes on where it was.
#[test]
fn a_play_for_everyone_is_in_time_when_its_device_opens_late() {
    let mut c = Control::start().unwrap();
    let ms = |at: f64| super::wall_ms() - at;
    c.request(Request::JamPlayAt {
        from: 48_000.0,
        at: ms(1_000.0),
    });
    let (e, mut p) = c.player();
    c.opened(e, super::Latency::default());
    p.begin();
    let (pos, playing) = p.render(None, None, None, 128);
    assert!(playing && (96_000..144_000).contains(&pos), "{pos}");
    // past the cycle's end: wrapped as everyone's is
    c.closed(Some(pos));
    c.request(Request::JamLoop {
        span: Some((48_000.0, 72_000.0)),
    });
    c.request(Request::JamPlayAt {
        from: 48_000.0,
        at: ms(10_000.0),
    });
    let (e, mut p) = c.player();
    c.opened(e, super::Latency::default());
    p.begin();
    let (pos, _) = p.render(None, None, None, 128);
    assert!((48_000..=72_000).contains(&pos), "{pos}");
    c.request(Request::JamLoop { span: None });
    c.closed(Some(pos));
    c.request(Request::JamPlay {
        from: 9_600.0,
        lead: 0.0,
    });
    let (e, mut p) = c.player();
    c.opened(e, super::Latency::default());
    p.begin();
    assert_eq!(p.render(None, None, None, 128), (9_728, true));
}

/// Whether `path` goes: a take's `.rec` does just after its `.done` is there.
fn goes(path: &std::path::Path) -> bool {
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while path.exists() && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    !path.exists()
}

/// #1227: a take armed and recording while the device is closed (the app carrying a take on across a reopen)
/// starts at the reopened device's first block, where the playhead went on.
#[test]
fn a_take_armed_while_the_device_is_closed_starts_once_it_reopens() {
    use std::sync::atomic::Ordering::Relaxed;
    let dir = std::env::temp_dir().join(format!("pf-jam-reopen-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.flac");
    let mut c = Control::start().unwrap();
    let (e, _gone) = c.player();
    c.opened(e, super::Latency::default());
    c.request(Request::JamPlay { from: 0.0, lead: 0.0 });
    c.closed(Some(9_600));
    c.arm(
        vec![JamArmTake {
            strip: 0,
            path: path.clone(),
            dry: false,
        }],
        0.0,
        |_| true,
        |_| None,
    );
    c.request(Request::JamRecord {
        on: true,
        until: None,
        from: None,
    });
    let (e, mut p) = c.player();
    c.opened(e, super::Latency::default());
    let (taps, on) = assert_no_alloc(|| p.begin());
    assert!(taps.is_some_and(|t| t.taps.len() == 1) && on, "armed and tapping");
    assert_eq!(p.take.at.load(Relaxed), 9_600);
    p.render(None, None, None, 128);
    // #1245: its place kept beside it once it taps, for an engine that dies
    let rec = rec_file(&path);
    let end = std::time::Instant::now() + Duration::from_secs(5);
    let kept = loop {
        let k = std::fs::read(&rec)
            .ok()
            .and_then(|b| serde_json::from_slice::<Option<JamTakeDone>>(&b).ok())
            .flatten();
        if k.is_some() || std::time::Instant::now() > end {
            break k;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    c.request(Request::JamStop);
    p.begin();
    let d = done_of(&path);
    let gone = goes(&rec);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(kept.map(|k| k.at), Some(9_600));
    assert_eq!((d.at, d.dropped), (9_600, 128), "{d:?}");
    assert!(gone, "a closed take's .rec goes");
}

/// #1245: an engine that died mid-take left its `.rec`; the app's side gives it a `.done` placed where it began,
/// as long as its FLAC's header says (every whole frame), and an empty one to a take that never tapped.
#[test]
fn a_dead_engines_take_is_closed_by_what_it_kept() {
    let dir = std::env::temp_dir().join(format!("pf-jam-dead-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut ring, from) = rtrb::RingBuffer::new(2 * 5_000);
    for _ in 0..2 * 5_000 {
        ring.push(0.25).unwrap();
    }
    let (cut, idle, never) = (dir.join("cut.flac"), dir.join("idle.flac"), dir.join("never.flac"));
    let mut out = TakeOut::open(tapped(from, &[]), cut.clone(), true, 0);
    out.drain();
    let place = JamTakeDone {
        at: 4_800,
        head: 256,
        frames: 0,
        latency: 130.0,
        cycle: Some((0.0, 96_000.0)),
        dropped: 0,
        gap: None,
        moved: 0.0,
        error: None,
    };
    out.keep_place(Some(&place));
    drop(out); // never closed: the engine died
    drop(TakeOut::open(
        tapped(rtrb::RingBuffer::new(2).1, &[]),
        idle.clone(),
        true,
        0,
    )); // armed, never tapped
    std::fs::write(&never, b"").unwrap();
    for p in [&cut, &idle, &never] {
        recover(p);
    }
    let (a, b) = (done_of(&cut), done_of(&idle));
    let gone = !rec_file(&cut).exists() && !rec_file(&idle).exists();
    let untouched = !beside(&never, "done").exists();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        a,
        JamTakeDone { frames: 4_096, ..place },
        "one whole frame of the 5 000"
    );
    assert_eq!((b.at, b.frames), (0, 0), "empty: the app drops it");
    assert!(gone && untouched, "only open takes are closed, once");
}

/// #1245: a punched take cut by a device close ends there; armed again with the same punch while it's closed
/// (the app carrying it on), it goes on from the reopened device's first block and ends by itself at the
/// punch-out plus its latency, on that block's edge.
#[test]
fn a_punched_take_cut_by_a_close_goes_on_to_its_punch_out() {
    let dir = std::env::temp_dir().join(format!("pf-jam-punch-close-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let latency = super::Latency {
        take: 100.0,
        output: 0,
        measured: 0.0,
    };
    let arm = |c: &mut Control, name: &str| {
        c.arm(
            vec![JamArmTake {
                strip: 0,
                path: dir.join(name),
                dry: false,
            }],
            0.0,
            |_| true,
            |_| None,
        );
        c.request(Request::JamRecord {
            on: true,
            until: Some(1_000.0),
            from: None,
        });
    };
    let mut c = Control::start().unwrap();
    let (e, mut p) = c.player();
    c.opened(e, latency);
    arm(&mut c, "a.flac");
    c.request(Request::JamPlay { from: 0.0, lead: 0.0 });
    for _ in 0..3 {
        // the taps the engine would keep: dropped here, off the audio thread
        let taps = assert_no_alloc(|| {
            let (taps, _) = p.begin();
            p.render(None, None, None, 128);
            taps
        });
        drop(taps);
    }
    c.closed(Some(640));
    let first = done_of(&dir.join("a.flac"));
    arm(&mut c, "b.flac");
    let (e, mut p) = c.player();
    c.opened(e, latency);
    let mut blocks = 0;
    loop {
        let (taps, on) = assert_no_alloc(|| {
            let (taps, on) = p.begin();
            if on {
                p.render(None, None, None, 128);
            }
            (taps, on)
        });
        drop(taps);
        if !on {
            break;
        }
        blocks += 1;
        assert!(blocks < 100, "it never ended");
    }
    c.tick();
    let second = done_of(&dir.join("b.flac"));
    let _ = std::fs::remove_dir_all(&dir);
    // no engine fed the rings: every frame tapped shows as dropped
    assert_eq!((first.at, first.dropped), (0, 384), "{first:?}");
    // from 640 to the stop at 1 100 is 460 frames: the fourth block's edge
    assert_eq!((second.at, second.dropped, blocks), (640, 512, 4), "{second:?}");
}

/// #1363's review: a `.done` that can't be written (a full disk; here a folder in its place) keeps the `.rec`, by
/// which the app lands the take later, whether the engine closes it or the client after a crash.
#[test]
fn a_take_whose_done_cant_be_written_keeps_its_rec() {
    let dir = std::env::temp_dir().join(format!("pf-jam-full-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let place = JamTakeDone {
        at: 4_800,
        head: 0,
        frames: 0,
        latency: 0.0,
        cycle: None,
        dropped: 0,
        gap: None,
        moved: 0.0,
        error: None,
    };
    let mut left = Vec::new();
    for crashed in [false, true] {
        let path = dir.join(format!("{crashed}.flac"));
        std::fs::create_dir_all(beside(&path, "done").join("x")).unwrap();
        let out = TakeOut::open(tapped(rtrb::RingBuffer::new(2).1, &[]), path.clone(), true, 0);
        out.keep_place(Some(&place));
        if crashed {
            drop(out);
            recover(&path);
        } else {
            out.close(place.clone());
        }
        left.push(rec_file(&path).exists());
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(left, [true, true]);
}

/// #1121: a dry copy's file starts with its lag of silence, then what was tapped; its `.done` counts both.
#[test]
fn a_dry_copy_starts_its_lag_late() {
    let dir = std::env::temp_dir().join(format!("pf-jam-dry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("d.flac");
    let (mut ring, from) = rtrb::RingBuffer::new(2 * 1_000);
    for _ in 0..2 * 1_000 {
        ring.push(0.5).unwrap();
    }
    let mut out = TakeOut::open(tapped(from, &[]), path.clone(), true, 100);
    out.drain();
    out.close(JamTakeDone {
        at: 0,
        head: 0,
        frames: 0,
        latency: 0.0,
        cycle: None,
        dropped: 0,
        gap: None,
        moved: 0.0,
        error: None,
    });
    let d = done_of(&path);
    let audio = pf_files::decode(std::fs::read(&path).unwrap(), Some("flac")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((d.frames, audio.samples.len()), (1_100, 1_100));
    assert!(audio.samples[..100].iter().all(|&x| x == 0.0));
    assert!(audio.samples[100..].iter().all(|&x| x == 0.5));
}

/// #1448: a disk that stalls longer than the ring holds drops frames; silence takes their place, so what comes after
/// them stays in time, and the `.done` says where.
#[test]
fn frames_dropped_mid_take_leave_silence_and_what_follows_in_time() {
    let dir = std::env::temp_dir().join(format!("pf-jam-gap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("g.flac");
    let (mut ring, from) = rtrb::RingBuffer::new(2 * 1_000);
    for k in 0..2 * 1_000 {
        ring.push(if k < 2 * 600 { 0.5 } else { 0.25 }).unwrap();
    }
    let gap = |at, frames| pf_audio::Gap { at, frames };
    let mut out = TakeOut::open(tapped(from, &[gap(600, 300), gap(900, 50)]), path.clone(), true, 100);
    out.drain();
    out.close(JamTakeDone {
        at: 0,
        head: 0,
        frames: 0,
        latency: 0.0,
        cycle: None,
        dropped: 350,
        gap: None,
        moved: 0.0,
        error: None,
    });
    let d = done_of(&path);
    let audio = pf_files::decode(std::fs::read(&path).unwrap(), Some("flac")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((d.frames, audio.samples.len(), d.gap), (1_450, 1_450, Some(700)));
    let part = |from: usize, to: usize, x: f32| assert!(audio.samples[from..to].iter().all(|&s| s == x), "{from}");
    part(0, 100, 0.0); // its lag
    part(100, 700, 0.5);
    part(700, 1_000, 0.0);
    part(1_000, 1_300, 0.25); // the 300 up to the second
    part(1_300, 1_350, 0.0);
    part(1_350, 1_450, 0.25);
}

/// #1448: Stop, and the interface goes before the callback took it: the take closes with its own numbers, though the
/// next one is armed and rolling at once.
#[test]
fn a_take_stopped_as_its_device_goes_closes_with_its_own_numbers() {
    let dir = std::env::temp_dir().join(format!("pf-jam-gone-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let arm = |c: &mut Control, name: &str, from: f64| {
        let take = JamArmTake {
            strip: 0,
            path: dir.join(name),
            dry: false,
        };
        c.arm(vec![take], 0.0, |_| true, |_| None);
        c.request(Request::JamRecord {
            on: true,
            until: None,
            from: None,
        });
        c.request(Request::JamPlay { from, lead: 0.0 });
    };
    let mut c = Control::start().unwrap();
    let (e, mut p) = c.player();
    c.opened(e, super::Latency::default());
    arm(&mut c, "a.flac", 4_800.0);
    p.begin();
    p.render(None, None, None, 128);
    c.request(Request::JamStop); // never reaches the callback
    c.closed(Some(4_928));
    let (e, mut p) = c.player();
    c.opened(e, super::Latency::default());
    arm(&mut c, "b.flac", 48_000.0);
    p.begin();
    p.render(None, None, None, 256);
    let first = done_of(&dir.join("a.flac"));
    assert_eq!((first.at, first.dropped), (4_800, 128), "{first:?}");
    // the same with the device there: Stop, and the next take, all in one block
    c.request(Request::JamStop);
    arm(&mut c, "c.flac", 96_000.0);
    p.begin();
    p.render(None, None, None, 64);
    let second = done_of(&dir.join("b.flac"));
    assert_eq!((second.at, second.dropped), (48_000, 256), "{second:?}");
    c.request(Request::JamStop);
    p.begin();
    let last = done_of(&dir.join("c.flac"));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((last.at, last.dropped), (96_000, 64), "{last:?}");
}

/// #1448: the app arms the next take right after a punch-out ended the last, and the main thread looks before its
/// Record: it isn't closed for the last one's end, nor started by a device opening in between.
#[test]
fn a_take_armed_after_a_punch_out_waits_for_its_own_record() {
    let dir = std::env::temp_dir().join(format!("pf-jam-after-punch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let arm = |c: &mut Control, name: &str| {
        let take = JamArmTake {
            strip: 0,
            path: dir.join(name),
            dry: false,
        };
        c.arm(vec![take], 0.0, |_| true, |_| None);
    };
    let record = |until| Request::JamRecord {
        on: true,
        until,
        from: None,
    };
    let mut c = Control::start().unwrap();
    let (e, mut p) = c.player();
    c.opened(e, super::Latency::default());
    arm(&mut c, "a.flac");
    c.request(record(Some(256.0)));
    c.request(Request::JamPlay { from: 0.0, lead: 0.0 });
    while p.begin().1 {
        p.render(None, None, None, 128);
    }
    c.tick();
    arm(&mut c, "b.flac");
    c.tick();
    assert!(c.writer.is_some(), "closed before it recorded");
    c.request(record(None));
    p.begin();
    p.render(None, None, None, 128);
    c.tick();
    c.request(Request::JamStop);
    p.begin();
    let second = done_of(&dir.join("b.flac"));
    assert_eq!(second.dropped, 128, "{second:?}");

    arm(&mut c, "c.flac");
    c.request(record(Some(256.0)));
    c.request(Request::JamPlay { from: 0.0, lead: 0.0 });
    while p.begin().1 {
        p.render(None, None, None, 128);
    }
    c.tick();
    c.closed(None);
    arm(&mut c, "d.flac");
    let (e, mut p) = c.player();
    c.opened(e, super::Latency::default());
    assert!(!p.begin().1, "no Record yet");
    c.tick();
    c.request(record(None));
    p.begin();
    p.render(None, None, None, 64);
    c.request(Request::JamStop);
    p.begin();
    let last = done_of(&dir.join("d.flac"));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(last.dropped, 64, "{last:?}");
}

/// #1448: a decoder's panic on one file costs that file, which is told once, and never the songs after it.
#[test]
fn a_file_that_panics_the_decoder_is_told_and_the_next_song_loads() {
    let dir = std::env::temp_dir().join(format!("pf-jam-panics-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (good, bad) = (dir.join("a.wav"), dir.join("panics.wav"));
    let bytes = pf_files::wav_bytes(&[vec![0.5; 480]], pf_files::Depth::Int24, 48_000, &mut || 0.0).unwrap();
    std::fs::write(&good, &bytes).unwrap();
    std::fs::write(&bad, &bytes).unwrap();
    let mut c = Control::start().unwrap();
    let mut load = |files: &[&std::path::PathBuf]| {
        let piece = |path: &&std::path::PathBuf| crate::wire::JamPiece {
            path: (*path).clone(),
            start: 0.0,
            at: 0.0,
            len: 1e9,
            gain: 1.0,
            fade_in: 0.0,
            fade_out: 0.0,
        };
        let track = crate::wire::JamTrack {
            gain: 1.0,
            pan: 0.0,
            mono: false,
            mute: false,
            stem: None,
            rack: 0,
            notes: Vec::new(),
            pieces: files.iter().map(piece).collect(),
        };
        c.song = None;
        c.request(Request::JamSong {
            tracks: vec![track],
            private: false,
        });
        let end = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let unread = c.tick();
            if let Some(song) = &c.song {
                return (unread, song.tracks[0].pieces.len());
            }
            assert!(std::time::Instant::now() < end, "the song never came");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    assert_eq!(load(&[&bad, &good]), (vec![bad.clone()], 1), "the rest of it plays");
    assert_eq!(load(&[&good, &bad]), (Vec::new(), 1), "told once");
    assert_eq!(load(&[&good]), (Vec::new(), 1));
    assert_eq!(load(&[&bad]), (vec![bad.clone()], 0), "new to this song again");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_long_file_streams_and_holds_where_a_jump_lands() {
    let path = std::env::temp_dir().join(format!("pf-jam-stream-{}.wav", std::process::id()));
    let long = vec![vec![0.25f32; 11 * 48_000]];
    let bytes = pf_files::wav_bytes(&long, pf_files::Depth::Int24, 48_000, &mut || 0.0).unwrap();
    std::fs::write(&path, bytes).unwrap();
    let p = |start: f64, at: f64| crate::wire::JamPiece {
        path: path.clone(),
        start,
        at,
        len: 1e9,
        gain: 1.0,
        fade_in: 0.0,
        fade_out: 0.0,
    };
    let t = crate::wire::JamTrack {
        gain: 1.0,
        pan: 0.0,
        mono: false,
        mute: false,
        stem: None,
        rack: 0,
        notes: Vec::new(),
        // two pieces at one place on the playhead share a stream; a third elsewhere has its own
        pieces: vec![p(48_000.0, 0.0), p(148_000.0, 100_000.0), p(0.0, 0.0)],
    };
    let mut loader = super::Loader::new(Some(crate::stream::Pool::start().unwrap()));
    let song = loader.song(std::slice::from_ref(&t));
    let stream = |i: usize| match &song.tracks[0].pieces[i].audio {
        crate::stream::Source::Stream(s) => Arc::clone(s),
        crate::stream::Source::Whole(_) => panic!("a long file streams"),
    };
    assert!(Arc::ptr_eq(&stream(0), &stream(1)) && !Arc::ptr_eq(&stream(0), &stream(2)));
    assert_eq!(song.tracks[0].pieces[0].len, 11 * 48_000, "cut at the file's end");
    let cue = |i: usize| stream(i).cue_at.load(std::sync::atomic::Ordering::Relaxed);
    song.cue(96_000, None);
    assert_eq!(
        (cue(0), cue(2)),
        (48_000, 96_000),
        "the frames the playhead reads there"
    );
    song.cue(0, None);
    assert_eq!(cue(0), 0, "before a piece: its first frame");
    song.cue(10_000_000, None);
    assert_eq!(cue(0), crate::stream::NONE, "past it: nothing");
    let again = loader.song(std::slice::from_ref(&t));
    let crate::stream::Source::Stream(s) = &again.tracks[0].pieces[0].audio else {
        panic!()
    };
    assert!(Arc::ptr_eq(s, &stream(0)), "kept across songs");
    // the transport cues them: the cycle's start, and a seek's frames decoded first
    let mut c = Control::start().unwrap();
    c.song = Some(Arc::new(again));
    c.request(Request::JamLoop {
        span: Some((60_000.0, 200_000.0)),
    });
    assert_eq!(cue(0), 12_000, "the cycle's start");
    c.request(Request::JamSeek { to: 150_000.0 });
    assert_eq!(cue(0), 12_000, "still the cycle's start");
    assert_eq!(
        stream(0).need.load(std::sync::atomic::Ordering::Relaxed),
        102_000,
        "the seek's frames first"
    );
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn the_loader_keeps_decoded_files_and_skips_bad_ones() {
    let dir = std::env::temp_dir().join(format!("pf-jam-loader-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let wav = dir.join("a.wav");
    let bytes = pf_files::wav_bytes(&[vec![0.5; 480]], pf_files::Depth::Int24, 48_000, &mut || 0.0);
    std::fs::write(&wav, bytes.unwrap()).unwrap();
    let piece = |path: std::path::PathBuf| crate::wire::JamPiece {
        path,
        start: 0.0,
        at: 0.0,
        len: 1e9,
        gain: 1.0,
        fade_in: 0.0,
        fade_out: 0.0,
    };
    let t = crate::wire::JamTrack {
        gain: 1.0,
        pan: 0.0,
        mono: false,
        mute: false,
        stem: None,
        rack: 0,
        notes: Vec::new(),
        pieces: vec![piece(wav.clone()), piece(dir.join("gone.wav"))],
    };
    let mut loader = super::Loader::default();
    let song = loader.song(std::slice::from_ref(&t));
    assert_eq!(song.tracks[0].pieces.len(), 1, "the missing file is left out");
    assert_eq!(song.tracks[0].pieces[0].len, 480, "cut at the file's end");
    let whole = |s: &Song| match &s.tracks[0].pieces[0].audio {
        crate::stream::Source::Whole(a) => Arc::clone(a),
        crate::stream::Source::Stream(_) => panic!("a short file is held whole"),
    };
    let a = whole(&song);
    std::fs::remove_file(&wav).unwrap();
    let again = loader.song(std::slice::from_ref(&t));
    assert!(Arc::ptr_eq(&a, &whole(&again)), "decoded once");
    let muted = crate::wire::JamTrack { mute: true, ..t };
    assert!(loader.song(&[muted]).tracks.is_empty());
    assert!(loader.files.is_empty(), "nothing plays it now");
    let _ = std::fs::remove_dir_all(&dir);
}

mod group;

/// One long file on two tracks, each read by its rack's own read-ahead (#1553): a stream follows one reader.
#[test]
fn a_long_file_on_two_racked_tracks_streams_to_both_read_aheads() {
    let path = std::env::temp_dir().join(format!("pf-jam-two-readers-{}.wav", std::process::id()));
    let long = vec![vec![0.25f32; 11 * 48_000]];
    let bytes = pf_files::wav_bytes(&long, pf_files::Depth::Int24, 48_000, &mut || 0.0).unwrap();
    std::fs::write(&path, bytes).unwrap();
    let t = |stem: usize| crate::wire::JamTrack {
        gain: 1.0,
        pan: 0.0,
        mono: false,
        mute: false,
        stem: Some(stem),
        rack: 0,
        notes: Vec::new(),
        pieces: vec![crate::wire::JamPiece {
            path: path.clone(),
            start: 0.0,
            at: 0.0,
            len: 1e9,
            gain: 1.0,
            fade_in: 0.0,
            fade_out: 0.0,
        }],
    };
    let mut loader = super::Loader::new(Some(crate::stream::Pool::start().unwrap()));
    let song = loader.song(&[t(0), t(1)]);
    let [a, b] = [0, 1].map(|i| song.tracks[i].pieces[0].audio.clone());
    // two seconds in real time, the second track 9,600 frames ahead; the first half second is the start
    let (from, mut wrong) = (std::time::Instant::now(), 0);
    for block in 0..1_500u64 {
        let at = block * crate::stream::CHUNK as u64;
        for (source, ahead) in [(&a, 0), (&b, 9_600)] {
            let mut out = [[0f32; crate::stream::CHUNK]; 2];
            source.read(at + ahead, crate::stream::CHUNK, &mut out);
            if at >= 24_000 {
                wrong += out[0].iter().filter(|&&x| (x - 0.25).abs() > 1e-3).count();
            }
        }
        let due = std::time::Duration::from_micros((block + 1) * 4_000 / 3);
        std::thread::sleep(due.saturating_sub(from.elapsed()));
    }
    assert_eq!(wrong, 0, "frames starved");
    std::fs::remove_file(&path).unwrap();
}
