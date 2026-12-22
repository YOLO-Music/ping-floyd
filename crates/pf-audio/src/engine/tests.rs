//! Offline renders through the engine with no device (ADR-052). Every callback runs under `assert_no_alloc`.
#![allow(clippy::float_cmp)] // exact values are the point of these tests

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use assert_no_alloc::assert_no_alloc;
use pf_dsp::soft_clip;

use super::{Command, Controller, Edit, Engine, Event, Gap, Graph, Tap};
use crate::strip::HALF_FADE;
use crate::{AudioCallback, Db, InputRoute, Insert, MAX_BLOCK, Mix, Planar, SlotOrder, SlotRef, Strip, StripIndex};

const N: usize = 64;

/// A gain with a soft bypass.
struct Gain(f32, bool);
impl Insert for Gain {
    fn process(&mut self, audio: &mut Planar<'_>) {
        if !self.1 {
            audio.channels_mut().flatten().for_each(|s| *s *= self.0);
        }
    }
    fn set_bypass(&mut self, on: bool) {
        self.1 = on;
    }
}

fn gain(g: f32) -> Box<dyn Insert> {
    Box::new(Gain(g, false))
}

struct Clip(f32);
impl Insert for Clip {
    fn process(&mut self, audio: &mut Planar<'_>) {
        audio
            .channels_mut()
            .flatten()
            .for_each(|s| *s = s.clamp(-self.0, self.0));
    }
    fn set_bypass(&mut self, _: bool) {}
}

/// Delays both channels by its reported latency, as a look-ahead plug-in does.
struct Latent {
    line: Vec<f32>,
    frames: usize,
    at: usize,
}
impl Latent {
    fn new(frames: usize) -> Self {
        Self {
            line: vec![0.0; 2 * frames],
            frames,
            at: 0,
        }
    }
}
impl Insert for Latent {
    fn process(&mut self, audio: &mut Planar<'_>) {
        let n = audio.frames();
        for (c, channel) in audio.channels_mut().take(2).enumerate() {
            let line = &mut self.line[c * self.frames..(c + 1) * self.frames];
            for (i, x) in channel.iter_mut().enumerate() {
                std::mem::swap(x, &mut line[(self.at + i) % self.frames]);
            }
        }
        self.at = (self.at + n) % self.frames;
    }
    fn latency_frames(&self) -> usize {
        self.frames
    }
    fn set_bypass(&mut self, _: bool) {} // bypassed, it delays the dry signal: the same thing
}

/// A plug-in gone wrong.
struct Broken;
impl Insert for Broken {
    fn process(&mut self, audio: &mut Planar<'_>) {
        const OUT: [f32; 6] = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1000.0, -1000.0, 0.5];
        for channel in audio.channels_mut() {
            for (i, x) in channel.iter_mut().enumerate() {
                *x = OUT[i % OUT.len()];
            }
        }
    }
    fn set_bypass(&mut self, _: bool) {}
}

/// Outputs 1.0 until it is ever handed a non-finite sample, then NaN for good, as a filter's state would.
struct Fragile(bool);
impl Insert for Fragile {
    fn process(&mut self, audio: &mut Planar<'_>) {
        for channel in audio.channels_mut() {
            self.0 |= channel.iter().any(|x| !x.is_finite());
            channel.fill(if self.0 { f32::NAN } else { 1.0 });
        }
    }
    fn set_bypass(&mut self, _: bool) {}
}

/// Reports whatever latency the test sets, as a plug-in adapter's cached value.
struct Reports(Arc<AtomicUsize>);
impl Insert for Reports {
    fn process(&mut self, _: &mut Planar<'_>) {}
    fn latency_frames(&self) -> usize {
        self.0.load(Relaxed)
    }
    fn set_bypass(&mut self, _: bool) {}
}

fn send(c: &mut Controller, command: Command) {
    assert!(c.send(command).is_ok(), "command ring full");
}

fn engine_with(strips: Vec<Strip>) -> (Engine, Controller) {
    let (engine, mut c) = Engine::new();
    send(&mut c, Command::Graph(Box::new(Graph::try_new(strips).unwrap())));
    send(
        &mut c,
        Command::Monitor {
            on: true,
            first_output: 0,
        },
    );
    (engine, c)
}

fn listening() -> Mix {
    Mix {
        listen: true,
        ..Mix::default()
    }
}

/// One callback: `input` holds `ins` channels, the output 2; gives the output's left channel.
fn block(engine: &mut Engine, input: &mut [f32], ins: usize) -> Vec<f32> {
    let frames = input.len() / ins;
    let mut output = vec![0.0; 2 * frames];
    let inp = Planar::try_new(input, frames).unwrap();
    let mut out = Planar::try_new(&mut output, frames).unwrap();
    assert_no_alloc(|| engine.process(&inp, &mut out));
    output.truncate(frames);
    output
}

/// The call bus's left channel since the last read.
fn call_left(c: &mut Controller) -> Vec<f32> {
    let ring = c.call_out();
    let mut left = Vec::new();
    while let (Ok(l), Ok(_)) = (ring.pop(), ring.pop()) {
        left.push(l);
    }
    left
}

fn sine(block: usize) -> Vec<f32> {
    (0..N)
        .map(|i| 0.4 * (std::f32::consts::TAU * 440.0 * (block * N + i) as f32 / 48_000.0).sin())
        .collect()
}

fn largest_step(x: &[f32]) -> f32 {
    x.windows(2).fold(0.0, |m, w| m.max((w[1] - w[0]).abs()))
}

#[test]
fn reordering_two_inserts_equals_the_reversed_order_without_a_click() {
    let strip = |a: Box<dyn Insert>, b: Box<dyn Insert>| {
        Strip::new(InputRoute::Mono(0), listening())
            .with_insert(0, a)
            .with_insert(1, b)
    };
    let (mut moved, mut c) = engine_with(vec![strip(gain(2.0), Box::new(Clip(0.5)))]);
    let (mut reference, _rc) = engine_with(vec![strip(Box::new(Clip(0.5)), gain(2.0))]);
    let (mut a, mut b) = (Vec::new(), Vec::new());
    for i in 0..40 {
        if i == 20 {
            let order = SlotOrder::moving(0, 1).unwrap();
            send(
                &mut c,
                Command::Edit(Edit::Reorder {
                    strip: StripIndex(0),
                    order,
                }),
            );
        }
        a.extend(block(&mut moved, &mut sine(i), 1));
        b.extend(block(&mut reference, &mut sine(i), 1));
    }
    let settled = 26 * N; // 2 × HALF_FADE frames of crossfade, plus the block it lands on
    assert_eq!(
        a[settled..],
        b[settled..],
        "after the crossfade it is exactly the reversed order"
    );
    assert_ne!(a[10 * N..20 * N], b[10 * N..20 * N], "the two orders sound different");
    let steady = largest_step(&a[2 * N..20 * N]).max(largest_step(&b[2 * N..]));
    let loudest = a.iter().fold(0.0_f32, |m, x| m.max(x.abs()));
    assert!(
        largest_step(&a[2 * N..]) <= steady + loudest / HALF_FADE as f32 + 1e-6,
        "no click above the crossfade's"
    );
}

#[test]
fn the_nan_guard_holds_every_strip_within_64() {
    let strip = Strip::new(InputRoute::Mono(0), listening()).with_insert(0, Box::new(Broken));
    let (mut engine, mut c) = engine_with(vec![strip]);
    let mut monitor = Vec::new();
    for _ in 0..4 {
        monitor.extend(block(&mut engine, &mut [0.0; N], 1));
    }
    let call = call_left(&mut c);
    let settled = &call[N..];
    // held to ±64, then Protect and the soft clip: never past the clip's −1 dBFS ceiling
    assert!(settled.iter().all(|x| x.is_finite() && x.abs() <= 0.89));
    assert_eq!(settled[..5], [0.0, 0.0, 0.0, soft_clip(1.0), -soft_clip(1.0)]);
    assert!(monitor.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
}

#[test]
fn only_the_monitor_is_clamped_to_full_scale() {
    let hot = Mix {
        fader: Db(18.0),
        ..listening()
    };
    let (mut engine, mut c) = engine_with(vec![Strip::new(InputRoute::Mono(0), hot)]);
    let mut monitor = Vec::new();
    for _ in 0..3 {
        monitor = block(&mut engine, &mut [0.9; 4 * N], 1);
    }
    assert!(monitor.iter().all(|&x| x == 1.0));
    let call = call_left(&mut c);
    assert_eq!(
        call[call.len() - 1],
        soft_clip(1.0),
        "Protect lands it on full scale, then the soft clip"
    );
    assert!(
        c.meters().call_peak() > 1.0,
        "the meter reads before Protect: an over shows"
    );
    assert!(c.take_protect_reduction_db() < -17.0, "≈ the 18 dB fader plus 0.9");
    assert_eq!(c.meters().monitor_peak(), 1.0);
    assert_eq!(c.meters().monitor_peak(), 1.0, "a second reader sees the same peak");
}

#[test]
fn latency_compensation_lines_up_the_call_path_but_not_the_monitor() {
    let slow = Strip::new(InputRoute::Mono(0), listening()).with_insert(0, Box::new(Latent::new(100)));
    let fast = Strip::new(InputRoute::Mono(0), listening());
    let (mut engine, mut c) = engine_with(vec![slow, fast]);
    let mut monitor = Vec::new();
    for i in 0..8 {
        let mut input = [0.0; N];
        if i == 2 {
            input[0] = 0.5;
        }
        monitor.extend(block(&mut engine, &mut input, 1));
    }
    assert_eq!(
        c.event(),
        Some(Event::Latency {
            strip: StripIndex(0),
            frames: 100
        })
    );
    let hits = |x: &[f32]| {
        x.iter()
            .enumerate()
            .filter(|(_, v)| **v != 0.0)
            .map(|(i, v)| (i, *v))
            .collect::<Vec<_>>()
    };
    let at = 2 * N;
    assert_eq!(
        hits(&call_left(&mut c)),
        [(at + 100, soft_clip(1.0))],
        "both strips land together"
    );
    assert_eq!(
        hits(&monitor),
        [(at, 0.5), (at + 100, 0.5)],
        "the monitor isn't delayed"
    );
}

#[test]
fn solo_is_monitor_only_and_mute_only_takes_a_strip_off_the_call() {
    let strips = (0..3).map(|ch| Strip::new(InputRoute::Mono(ch), listening())).collect();
    let (mut engine, mut c) = engine_with(strips);
    let mut input = [[0.1; N], [0.2; N], [0.4; N]].concat();
    let mut run = |c: &mut Controller, changes: &[(usize, Mix)]| {
        for &(strip, mix) in changes {
            send(
                c,
                Command::Mix {
                    strip: StripIndex(strip),
                    mix,
                },
            );
        }
        let mut monitor = 0.0;
        for _ in 0..2 {
            monitor = block(&mut engine, &mut input, 3)[N - 1];
        }
        (monitor, *call_left(c).last().unwrap())
    };
    let close = |(m, k): (f32, f32), (em, ek): (f32, f32)| (m - em).abs() < 1e-6 && (k - ek).abs() < 1e-6;
    assert!(close(run(&mut c, &[]), (0.7, soft_clip(0.7))));
    let solo = Mix {
        solo: true,
        ..listening()
    };
    assert!(
        close(run(&mut c, &[(1, solo)]), (0.2, soft_clip(0.7))),
        "solo: only it on the monitor, the call unchanged"
    );
    assert!(
        close(run(&mut c, &[(1, Mix { mute: true, ..solo })]), (0.2, 0.5)),
        "mute: off the call, still heard (practising privately)"
    );
    let off = Mix {
        listen: false,
        ..Mix::default()
    };
    let unsent = Mix {
        send: false,
        ..listening()
    };
    assert!(close(
        run(&mut c, &[(1, listening()), (0, off), (2, unsent)]),
        (0.6, 0.3)
    ));
}

#[test]
fn a_graph_swap_keeps_carried_inserts_and_drops_the_rest_off_the_audio_thread() {
    let strip = Strip::new(InputRoute::Mono(0), listening()).with_insert(0, gain(0.5));
    let (mut engine, mut c) = engine_with(vec![strip]);
    let last = |engine: &mut Engine| {
        let mut out = Vec::new();
        for _ in 0..2 {
            out = block(engine, &mut [1.0; N], 1);
        }
        out[N - 1]
    };
    assert_eq!(last(&mut engine), 0.5);
    let carried = Strip::new(InputRoute::Mono(0), listening()).carrying(StripIndex(0));
    let added = Strip::new(InputRoute::Mono(0), Mix::default());
    send(
        &mut c,
        Command::Graph(Box::new(Graph::try_new(vec![added, carried]).unwrap())),
    );
    assert_eq!(last(&mut engine), 0.5, "the insert moved with its strip");
    assert_eq!(c.meters().strip(StripIndex(1)).unwrap().peak, 0.5);
    send(
        &mut c,
        Command::Graph(Box::new(
            Graph::try_new(vec![Strip::new(InputRoute::Mono(0), listening())]).unwrap(),
        )),
    );
    assert_eq!(last(&mut engine), 1.0, "a strip not carried starts empty");
    let gone = c.meters().strip(StripIndex(1)).unwrap();
    assert_eq!(
        (gone.peak, gone.rms, gone.input_peak),
        (0.0, 0.0, 0.0),
        "a removed strip's meter clears"
    );
    c.collect_garbage(); // the old graphs and the gain drop here
}

#[test]
fn place_bypass_and_move_edits_land_after_the_crossfade() {
    let strips = vec![
        Strip::new(InputRoute::Mono(0), listening()),
        Strip::new(InputRoute::Mono(0), Mix::default()),
    ];
    let (mut engine, mut c) = engine_with(strips);
    let mut edit = |c: &mut Controller, edit: Edit| {
        send(c, Command::Edit(edit));
        let mut out = Vec::new();
        for _ in 0..6 {
            out = block(&mut engine, &mut [1.0; N], 1);
        }
        out[N - 1]
    };
    let at = SlotRef {
        strip: StripIndex(0),
        slot: 3,
    };
    assert_eq!(
        edit(
            &mut c,
            Edit::Place {
                at,
                insert: Some(gain(0.5))
            }
        ),
        0.5
    );
    assert_eq!(edit(&mut c, Edit::Bypass { at, on: true }), 1.0);
    assert_eq!(edit(&mut c, Edit::Bypass { at, on: false }), 0.5);
    let away = SlotRef {
        strip: StripIndex(1),
        slot: 0,
    };
    assert_eq!(
        edit(&mut c, Edit::Move { from: at, to: away }),
        1.0,
        "moved to the other strip"
    );
    assert_eq!(edit(&mut c, Edit::Move { from: away, to: at }), 0.5, "and back");
    assert_eq!(edit(&mut c, Edit::Place { at, insert: None }), 1.0);
    let nowhere = SlotRef {
        strip: StripIndex(9),
        slot: 0,
    };
    assert_eq!(
        edit(
            &mut c,
            Edit::Place {
                at: nowhere,
                insert: Some(gain(0.0))
            }
        ),
        1.0
    );
    c.collect_garbage();
}

/// Records the largest block it was handed.
struct Largest(Arc<AtomicUsize>);
impl Insert for Largest {
    fn process(&mut self, audio: &mut Planar<'_>) {
        self.0.fetch_max(audio.frames(), Relaxed);
    }
    fn set_bypass(&mut self, _: bool) {}
}

#[test]
fn any_device_period_renders_whole_up_to_the_maximum_without_allocating() {
    // 64: F64; 480: shared WASAPI's own period; then the maximum, and past it (split in two renders)
    for frames in [64, 480, MAX_BLOCK, MAX_BLOCK + 480] {
        let largest = Arc::new(AtomicUsize::new(0));
        let strip = Strip::new(InputRoute::Mono(0), listening())
            .with_insert(0, gain(0.5))
            .with_insert(1, Box::new(Largest(largest.clone())));
        let (mut engine, mut c) = engine_with(vec![strip]);
        let mut monitor = Vec::new();
        let mut call = Vec::new();
        for _ in 0..3 {
            monitor = block(&mut engine, &mut vec![0.8; frames], 1); // asserts no allocation
            call = call_left(&mut c);
        }
        assert_eq!(monitor.len(), frames);
        assert!(
            monitor.iter().all(|&x| (x - 0.4).abs() < 1e-6),
            "{frames}: steady at 0.4"
        );
        assert_eq!(call.len(), frames, "{frames}: the whole period on the call bus");
        assert!((call[frames - 1] - 0.4).abs() < 1e-6);
        assert_eq!(
            largest.load(Relaxed),
            frames.min(MAX_BLOCK),
            "{frames}: one render up to the maximum"
        );
        assert_eq!(c.meters().call_dropped_frames(), 0);
    }
}

fn hits(x: &[f32]) -> Vec<(usize, f32)> {
    x.iter()
        .enumerate()
        .filter(|(_, v)| **v != 0.0)
        .map(|(i, v)| (i, *v))
        .collect()
}

/// A bypassed insert still runs (soft bypass), so a latent one keeps the strips lined up on the call.
#[test]
fn a_bypassed_latent_insert_keeps_the_call_lined_up() {
    let slow = Strip::new(InputRoute::Mono(0), listening()).with_insert(0, Box::new(Latent::new(100)));
    let fast = Strip::new(InputRoute::Mono(0), listening());
    let (mut engine, mut c) = engine_with(vec![slow, fast]);
    let at = SlotRef {
        strip: StripIndex(0),
        slot: 0,
    };
    for on in [true, false] {
        send(&mut c, Command::Edit(Edit::Bypass { at, on }));
        for _ in 0..8 {
            block(&mut engine, &mut [0.0; N], 1); // the crossfade and the line's old contents pass
        }
        call_left(&mut c);
        let mut input = [0.0; N];
        input[0] = 0.5;
        block(&mut engine, &mut input, 1);
        for _ in 0..3 {
            block(&mut engine, &mut [0.0; N], 1);
        }
        assert_eq!(
            hits(&call_left(&mut c)),
            [(100, soft_clip(1.0))],
            "bypass {on}: both land together"
        );
    }
}

/// The NaN guard runs after every insert, so one plug-in's NaN never reaches the next one's state.
#[test]
fn the_nan_guard_runs_between_inserts() {
    let strip = Strip::new(InputRoute::Mono(0), listening())
        .with_insert(0, Box::new(Broken))
        .with_insert(1, Box::new(Fragile(false)));
    let (mut engine, mut c) = engine_with(vec![strip]);
    for _ in 0..4 {
        block(&mut engine, &mut [0.0; N], 1);
    }
    assert!(call_left(&mut c)[N..].iter().all(|&x| x == soft_clip(1.0)));
}

/// Another strip's latency change moves this strip's call delay through a crossfade, never in one jump.
#[test]
fn a_latency_change_crossfades_the_other_strips_call_delay() {
    let latency = Arc::new(AtomicUsize::new(0));
    let unsent = Mix {
        send: false,
        ..listening()
    };
    let strips = vec![
        Strip::new(InputRoute::Mono(0), listening()),
        Strip::new(InputRoute::Mono(0), listening()),
        Strip::new(InputRoute::Mono(0), unsent).with_insert(0, Box::new(Reports(latency.clone()))),
    ];
    let (mut engine, mut c) = engine_with(strips);
    let mut call = Vec::new();
    for i in 0..60 {
        if i == 30 {
            latency.store(1_000, Relaxed);
        }
        block(&mut engine, &mut sine(i), 1);
        call.extend(call_left(&mut c));
    }
    let steady = largest_step(&call[2 * N..30 * N]);
    let loudest = call.iter().fold(0.0_f32, |m, x| m.max(x.abs()));
    assert!(loudest > 0.7);
    assert!(
        largest_step(&call[2 * N..]) <= steady + 2.0 * loudest / HALF_FADE as f32 + 1e-6,
        "no jump above the crossfade's"
    );
    let told: Vec<_> = std::iter::from_fn(|| c.event()).collect();
    let latency = |strip, frames| Event::Latency {
        strip: StripIndex(strip),
        frames,
    };
    assert_eq!(
        told,
        [latency(0, 0), latency(1, 0), latency(2, 0), latency(2, 1_000)],
        "each strip once as it starts, then the change"
    );
}

/// A strip carried to another place says its latency again there, and one that has none says 0: the word of the old
/// layout may still be on its way, and is wrong for whoever sits in that place now.
#[test]
fn every_strip_tells_its_latency_again_after_a_layout_change() {
    let late = Arc::new(AtomicUsize::new(64));
    let amp = Strip::new(InputRoute::Mono(0), listening()).with_insert(0, Box::new(Reports(late)));
    let (mut engine, mut c) = engine_with(vec![amp]);
    block(&mut engine, &mut [0.0; N], 1); // its event stays unread
    let strips = vec![
        Strip::new(InputRoute::Mono(0), listening()),
        Strip::new(InputRoute::Mono(0), listening()).carrying(StripIndex(0)),
    ];
    send(&mut c, Command::Graph(Box::new(Graph::try_new(strips).unwrap())));
    block(&mut engine, &mut [0.0; N], 1);
    block(&mut engine, &mut [0.0; N], 1);
    let told: Vec<_> = std::iter::from_fn(|| c.event()).collect();
    let latency = |strip, frames| Event::Latency {
        strip: StripIndex(strip),
        frames,
    };
    assert_eq!(told, [latency(0, 64), latency(0, 0), latency(1, 64)]);
}

/// Fader and Send glide as one ramp of their product, so changing both at once leaks nothing (pf-host #530).
#[test]
fn send_on_with_the_fader_down_leaks_nothing_onto_the_call() {
    let off = Mix {
        send: false,
        ..listening()
    };
    let (mut engine, mut c) = engine_with(vec![Strip::new(InputRoute::Mono(0), off)]);
    for _ in 0..3 {
        block(&mut engine, &mut [1.0; N], 1);
    }
    let down = Mix {
        fader: Db(-100.0),
        ..listening()
    };
    send(
        &mut c,
        Command::Mix {
            strip: StripIndex(0),
            mix: down,
        },
    );
    for _ in 0..3 {
        block(&mut engine, &mut [1.0; N], 1);
    }
    let call = call_left(&mut c);
    assert_eq!(call.len(), 6 * N);
    assert!(call.iter().all(|&x| x == 0.0));
}

/// A full event ring doesn't lose a latency change: it's told once there's room.
#[test]
fn a_latency_change_is_reported_once_the_event_ring_has_room() {
    let latency = Arc::new(AtomicUsize::new(0));
    let strip = Strip::new(InputRoute::Mono(0), listening()).with_insert(0, Box::new(Reports(latency.clone())));
    let (mut engine, mut c) = engine_with(vec![strip]);
    for frames in 1..=300 {
        latency.store(frames, Relaxed);
        block(&mut engine, &mut [0.0; N], 1);
    }
    let mut last = None;
    while let Some(event) = c.event() {
        last = Some(event);
    }
    assert_ne!(
        last,
        Some(Event::Latency {
            strip: StripIndex(0),
            frames: 300
        }),
        "the ring filled first"
    );
    block(&mut engine, &mut [0.0; N], 1);
    assert_eq!(
        c.event(),
        Some(Event::Latency {
            strip: StripIndex(0),
            frames: 300
        })
    );
}

/// Garbage nobody collects never holds up a fader, the monitor or an edit: `send` makes room.
#[test]
fn uncollected_garbage_never_holds_up_the_mix() {
    let (mut engine, mut c) = engine_with(vec![Strip::new(InputRoute::Mono(0), listening())]);
    for _ in 0..300 {
        let strip = Strip::new(InputRoute::Mono(0), listening()).carrying(StripIndex(0));
        send(&mut c, Command::Graph(Box::new(Graph::try_new(vec![strip]).unwrap())));
        block(&mut engine, &mut [1.0; N], 1);
    }
    let at = SlotRef {
        strip: StripIndex(0),
        slot: 0,
    };
    send(
        &mut c,
        Command::Edit(Edit::Place {
            at,
            insert: Some(gain(0.5)),
        }),
    );
    let mut out = Vec::new();
    for _ in 0..6 {
        out = block(&mut engine, &mut [1.0; N], 1);
    }
    assert_eq!(out[N - 1], 0.5, "the edit landed and the strip came back");
    send(
        &mut c,
        Command::Monitor {
            on: false,
            first_output: 0,
        },
    );
    block(&mut engine, &mut [1.0; N], 1);
    assert_eq!(
        block(&mut engine, &mut [1.0; N], 1),
        vec![0.0; N],
        "Deafen went through"
    );
}

#[test]
fn a_strip_on_the_instrument_track_reaches_its_own_ring_and_not_the_call_bus() {
    let voice = Strip::new(InputRoute::Mono(0), Mix::default());
    let guitar = Strip::new(InputRoute::Mono(1), Mix::default()).on_instrument_track();
    let (mut engine, mut c) = engine_with(vec![voice, guitar]);
    let mut instrument = c.take_instrument_out();
    let mut input: Vec<f32> = [vec![0.25; N], vec![0.5; N]].concat();
    for _ in 0..4 {
        block(&mut engine, &mut input, 2);
    }
    let call = call_left(&mut c);
    let mut left = Vec::new();
    while let (Ok(l), Ok(_)) = (instrument.pop(), instrument.pop()) {
        left.push(l);
    }
    // after the sends' first glide: the voice alone on the call, the guitar alone on its track
    assert_eq!(call.len(), 4 * N);
    assert_eq!(left.len(), 4 * N);
    assert!(call[N..].iter().all(|&s| s == 0.25), "{:?}", &call[N..N + 4]);
    assert!(left[N..].iter().all(|&s| s == 0.5), "{:?}", &left[N..N + 4]);
}

/// Protect and the soft clip on both call buses (#992): a +12 dBFS strip reaches friends at the clip's −1 dBFS
/// ceiling on either track; off, the soft clip alone shapes it. Quiet audio passes both bit-exact.
#[test]
fn protect_and_the_soft_clip_finish_both_call_buses() {
    let hot = Mix {
        fader: Db(12.0),
        ..Mix::default()
    };
    let voice = Strip::new(InputRoute::Mono(0), hot);
    let instrument = Strip::new(InputRoute::Mono(1), hot).on_instrument_track();
    let (mut engine, mut c) = engine_with(vec![voice, instrument]);
    let mut track = c.take_instrument_out();
    let mut input = [vec![1.0; N], vec![0.1; N]].concat(); // the voice +12 dBFS, the instrument −8 dBFS
    for _ in 0..3 {
        block(&mut engine, &mut input, 2);
    }
    let call = call_left(&mut c);
    assert_eq!(call[call.len() - 1], soft_clip(1.0), "Protect, then the clip");
    let mut left = Vec::new();
    while let (Ok(l), Ok(_)) = (track.pop(), track.pop()) {
        left.push(l);
    }
    let quiet = 0.1 * 10_f32.powf(12.0 / 20.0);
    assert!((left[left.len() - 1] - quiet).abs() < 1e-6, "under −6 dBFS: as it was");
    assert!(c.take_protect_reduction_db() < -11.0);

    // the instrument hot too: Protect holds it as well
    let mut input = [vec![1.0; N], vec![1.0; N]].concat();
    for _ in 0..3 {
        block(&mut engine, &mut input, 2);
    }
    left.clear();
    while let (Ok(l), Ok(_)) = (track.pop(), track.pop()) {
        left.push(l);
    }
    assert_eq!(left[left.len() - 1], soft_clip(1.0));

    send(&mut c, Command::Protect { on: false });
    for _ in 0..8 {
        block(&mut engine, &mut input, 2); // past the 5 ms crossfade
    }
    let call = call_left(&mut c);
    let over = soft_clip(10_f32.powf(12.0 / 20.0));
    assert!((call[call.len() - 1] - over).abs() < 1e-6, "off: only the clip");
    assert!(over > soft_clip(1.0));

    send(&mut c, Command::Direct { on: true });
    block(&mut engine, &mut input, 2);
    let call = call_left(&mut c);
    assert_eq!(
        call[call.len() - 1],
        1.0,
        "direct: no soft clip, only full scale's hard stop"
    );
    let mut quiet = [vec![0.1; N], vec![0.1; N]].concat();
    block(&mut engine, &mut quiet, 2);
    let call = call_left(&mut c);
    let gained = 0.1 * 10_f32.powf(12.0 / 20.0);
    assert!(
        (call[call.len() - 1] - gained).abs() < 1e-6,
        "under full scale: as it is"
    );
}

/// A mic strip's gate (#992): with the threshold at the top silence arrives, off it passes, and it moves live.
#[test]
fn a_mic_strips_gate_closes_at_the_top_and_opens_when_turned_off() {
    let params = pf_dsp::GateParams::default();
    params.threshold.set(0.0);
    let mic = Strip::new(InputRoute::Mono(0), listening()).with_gate(params.clone(), true);
    let (mut engine, mut c) = engine_with(vec![mic]);
    let mut input = [0.1; N];
    for _ in 0..8 {
        block(&mut engine, &mut input, 1);
    }
    assert!(
        call_left(&mut c).iter().all(|&x| x == 0.0),
        "the threshold at the top: silence"
    );
    params.threshold.set(-50.0);
    for _ in 0..8 {
        block(&mut engine, &mut input, 1);
    }
    assert_eq!(*call_left(&mut c).last().unwrap(), 0.1, "lowered live: open");
    params.threshold.set(0.0);
    send(
        &mut c,
        Command::Gate {
            strip: StripIndex(0),
            on: false,
        },
    );
    for _ in 0..8 {
        block(&mut engine, &mut input, 1);
    }
    assert_eq!(*call_left(&mut c).last().unwrap(), 0.1, "off: the strip passes as is");
}

/// Auto level brings a quiet mic up, publishes the gain it applies, and passes it as is once turned off live.
#[test]
fn a_mic_strips_auto_level_rides_a_quiet_input_up_and_shows_its_gain() {
    let mic = Strip::new(InputRoute::Mono(0), listening()).with_auto_level(true);
    let (mut engine, mut c) = engine_with(vec![mic]);
    let mut input = [0.01; 480]; // −40 dBFS
    let mut out = Vec::new();
    for _ in 0..1_000 {
        out = block(&mut engine, &mut input, 1); // 10 s
        call_left(&mut c);
    }
    let db = c.meters().strip(StripIndex(0)).unwrap().auto_db;
    assert!(db > 15.0, "came up {db} dB");
    let want = 0.01 * 10_f32.powf(db / 20.0);
    assert!(
        (out[479] - want).abs() < want * 0.01,
        "{} is the input × the gain shown",
        out[479]
    );
    send(
        &mut c,
        Command::AutoLevel {
            strip: StripIndex(0),
            on: false,
        },
    );
    for _ in 0..2 {
        out = block(&mut engine, &mut input, 1);
    }
    assert!((out[479] - 0.01).abs() < 1e-6, "off: the strip passes as is");
    assert_eq!(c.meters().strip(StripIndex(0)).unwrap().auto_db, 0.0);
}

/// A new layout keeps a carried mic strip's gate as it was: open mid-word stays open, no dip.
#[test]
fn a_carried_strips_gate_stays_open_through_a_new_layout() {
    let params = pf_dsp::GateParams::default();
    let mic = Strip::new(InputRoute::Mono(0), listening()).with_gate(params.clone(), true);
    let (mut engine, mut c) = engine_with(vec![mic]);
    let mut input = [0.1; N];
    for _ in 0..8 {
        block(&mut engine, &mut input, 1);
    }
    assert_eq!(*call_left(&mut c).last().unwrap(), 0.1, "open");
    let carried = Strip::new(InputRoute::Mono(0), listening())
        .with_gate(params, true)
        .carrying(StripIndex(0));
    send(&mut c, Command::Graph(Box::new(Graph::try_new(vec![carried]).unwrap())));
    block(&mut engine, &mut input, 1);
    assert!(call_left(&mut c).iter().all(|&x| x == 0.1), "no dip at the swap");
}

#[test]
fn a_tap_copies_its_strip_after_the_inserts_and_before_the_fader_only_while_tapping() {
    let quiet = Mix {
        fader: Db(-60.0),
        ..listening()
    };
    let strips = vec![
        Strip::new(InputRoute::Mono(0), listening()),
        Strip::new(InputRoute::Mono(0), quiet).with_insert(0, gain(0.5)),
    ];
    let (mut engine, _c) = engine_with(strips);
    let (tap, wet) = Tap::new(1, false, 2 * N);
    let (dry_tap, dry) = Tap::new(1, true, 2 * N);
    let (mut out, mut gaps, mut dry) = (wet.audio, wet.gaps, dry.audio);
    let mut taps = vec![tap, dry_tap];
    engine.swap_taps(&mut taps);
    assert!(taps.is_empty(), "the engine's empty set came back");
    for _ in 0..2 {
        block(&mut engine, &mut [0.8; N], 1); // the trim's ramp from silence settles
    }
    assert!(out.is_empty(), "not tapping: nothing copied");
    engine.set_tapping(true);
    let ramp: Vec<f32> = (0..N).map(|i| i as f32 / N as f32).collect();
    block(&mut engine, &mut ramp.clone(), 1);
    let got: Vec<f32> = std::iter::from_fn(|| out.pop().ok()).collect();
    assert_eq!(got.len(), 2 * N, "interleaved stereo");
    assert!(
        got.iter().enumerate().all(|(i, &x)| x == ramp[i / 2] * 0.5),
        "after the insert's half, not the fader's −60 dB"
    );
    let raw: Vec<f32> = std::iter::from_fn(|| dry.pop().ok()).collect();
    assert!(
        raw.iter().enumerate().all(|(i, &x)| x == ramp[i / 2]),
        "the dry copy: the input itself, before the insert"
    );
    block(&mut engine, &mut [0.8; N], 1);
    while dry.pop().is_ok() {}
    while out.pop().is_ok() {}
    for _ in 0..3 {
        block(&mut engine, &mut [0.8; N], 1);
    }
    engine.set_tapping(false);
    block(&mut engine, &mut [0.8; N], 1);
    assert_eq!(out.slots(), 4 * N, "two blocks fit; the third was dropped");
    assert!(gaps.is_empty(), "nothing after it yet");
    // room again: the next block comes after word of the one that's missing
    while out.pop().is_ok() {}
    engine.set_tapping(true);
    block(&mut engine, &mut [0.8; N], 1);
    assert_eq!(out.slots(), 2 * N);
    let gap = Gap {
        at: 4 * N as u64,
        frames: N as u64,
    };
    assert_eq!((gaps.pop().ok(), gaps.pop().ok()), (Some(gap), None));
}

/// Strong noise suppression on a mic strip: steady hiss goes down while it's on, passes as is once off, and the
/// callback never allocates.
#[test]
fn strong_noise_suppression_takes_hiss_down_and_off_passes_it_as_is() {
    // `nnnoiseless`'s FFT planner is per thread and allocates the first time it runs there: warm this one
    pf_dsp::Fx::new(pf_dsp::Denoise::new()).process(&mut [0.1; 1_000], None);
    let mic = Strip::new(InputRoute::Mono(0), listening()).with_denoise(true);
    let (mut engine, mut c) = engine_with(vec![mic]);
    let mut x = 11_u32; // xorshift32
    // two frames of a tone first, as sound arriving: RNNoise settles on steady hiss within a second after that
    let all: Vec<f32> = (0..3021 * N)
        .map(|i| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            let hiss = 0.1 * ((x >> 8) as f32 / 8_388_608.0 - 1.0);
            if i < 1_000 {
                0.2 * (i as f32 * 0.0287).sin()
            } else {
                hiss
            }
        })
        .collect();
    let hiss = |n: usize| all[n * N..(n + 1) * N].to_vec();
    let energy = |v: &[f32]| v.iter().map(|s| s * s).sum::<f32>();
    let (mut raw, mut heard) = (0.0, 0.0);
    for n in 0..3000 {
        let mut input = hiss(n);
        let _mon = block(&mut engine, &mut input, 1);
        let out = call_left(&mut c);
        if n >= 2500 {
            raw += energy(&hiss(n));
            heard += energy(&out);
        }
    }
    assert!(heard < raw * 0.2, "hiss down at least 7 dB: {heard} vs {raw}");
    send(
        &mut c,
        Command::Noise {
            strip: StripIndex(0),
            on: false,
        },
    );
    for n in 3000..3020 {
        let mut input = hiss(n);
        block(&mut engine, &mut input, 1);
        call_left(&mut c);
    }
    let mut input = hiss(3020);
    block(&mut engine, &mut input, 1);
    assert_eq!(call_left(&mut c), hiss(3020), "off: the strip passes as is");
}

/// Strong noise suppression's 10 ms is the strip's latency while it's on, so the compensation lines it up; off, it
/// goes (a bypassed one passes the input as is).
#[test]
fn strong_noise_suppressions_delay_is_reported_while_on() {
    pf_dsp::Denoise::warm_thread();
    let mic = Strip::new(InputRoute::Mono(0), listening()).with_denoise(true);
    let (mut engine, mut c) = engine_with(vec![mic]);
    block(&mut engine, &mut [0.0; N], 1);
    let told = |frames| {
        Some(Event::Latency {
            strip: StripIndex(0),
            frames,
        })
    };
    assert_eq!(c.event(), told(pf_dsp::Denoise::LATENCY));
    send(
        &mut c,
        Command::Noise {
            strip: StripIndex(0),
            on: false,
        },
    );
    block(&mut engine, &mut [0.0; N], 1);
    assert_eq!(c.event(), told(0));
}

/// A Strong strip warms its thread the block it arrives (the stream's start: it may allocate there), so its
/// first frame of sound, later, allocates nothing.
#[test]
fn a_strong_strip_warms_its_thread_as_it_arrives() {
    std::thread::spawn(|| {
        let mic = Strip::new(InputRoute::Mono(0), listening()).with_denoise(true);
        let (mut engine, _c) = engine_with(vec![mic]);
        let (mut input, mut output) = ([0.0; N], [0.0; 2 * N]);
        engine.process(
            &Planar::try_new(&mut input, N).unwrap(),
            &mut Planar::try_new(&mut output, N).unwrap(),
        );
        for n in 0..20 {
            let mut sound: Vec<f32> = (0..N).map(|i| 0.2 * ((n * N + i) as f32 * 0.03).sin()).collect();
            block(&mut engine, &mut sound, 1);
        }
    })
    .join()
    .unwrap();
}

#[test]
fn a_jam_tracks_rack_is_heard_with_the_monitor_off_never_sent_and_never_delays_the_call() {
    let send_mix = Mix {
        send: true,
        listen: true,
        ..Mix::default()
    };
    let voice = Strip::new(InputRoute::Mono(0), send_mix);
    let jam = Strip::new(InputRoute::Mono(1), send_mix)
        .with_insert(0, Box::new(Latent::new(64)))
        .on_jam_track();
    let (mut engine, mut c) = engine_with(vec![voice, jam]);
    send(
        &mut c,
        Command::Monitor {
            on: false,
            first_output: 0,
        },
    );
    let mut heard = Vec::new();
    for _ in 0..8 {
        let mut input = [vec![0.25_f32; N], vec![0.5_f32; N]].concat();
        heard.extend(block(&mut engine, &mut input, 2));
    }
    let call = call_left(&mut c);
    assert!(
        call[..N].iter().all(|&x| x > 0.0),
        "the voice isn't delayed by the jam rack's 64 frames"
    );
    assert!(
        call[4 * N..].iter().all(|&x| (x - call[4 * N]).abs() < 1e-6),
        "only the voice on the call"
    );
    assert!(
        heard[7 * N..]
            .iter()
            .all(|&x| (x - heard[7 * N]).abs() < 1e-6 && x > 0.4),
        "the jam track is heard with the monitor off, the voice isn't: {}",
        heard[7 * N]
    );
}

#[test]
fn a_soloed_strip_leaves_the_jam_tracks_racks_playing() {
    let solo = Mix {
        solo: true,
        ..listening()
    };
    let voice = Strip::new(InputRoute::Mono(0), solo);
    let jam = Strip::new(InputRoute::Mono(1), listening()).on_jam_track();
    let (mut engine, _c) = engine_with(vec![voice, jam]);
    let mut heard = Vec::new();
    for _ in 0..8 {
        let mut input = [vec![0.25_f32; N], vec![0.5_f32; N]].concat();
        heard.extend(block(&mut engine, &mut input, 2));
    }
    assert!((heard[8 * N - 1] - 0.75).abs() < 1e-4, "{}", heard[8 * N - 1]);
}

mod bus;
