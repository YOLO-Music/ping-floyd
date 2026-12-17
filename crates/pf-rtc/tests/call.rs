//! Next ↔ Next, headless: two `Calls` in one process on localhost, signalled through each other as the room would
//! relay them. Each sends a tone from a fake engine call bus; each must hear the other's, both ways, and the
//! guitar track must arrive labelled as the guitar. Nothing is played: the audio only goes into rings.
#![cfg(any(windows, target_os = "macos"))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::f32::consts::TAU;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use pf_proto::{ClientMsg, MemberId, ServerMsg};
use pf_rtc::{CHANNELS, Calls, Config, FRAME, Incoming, Input, Mode, Output, TrackKind, ring};
use rtrb::{Producer, RingBuffer};

/// Pushes `hz` into the ring 10 ms at a time, in real time, like the engine's callback would.
fn tone(mut ring: Producer<f32>, hz: f32, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let (mut phase, mut next) = (0f32, Instant::now());
        while !stop.load(Ordering::Relaxed) {
            next += Duration::from_millis(10);
            if let Some(wait) = next.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            for _ in 0..FRAME {
                let s = phase.sin() * 0.3;
                phase = (phase + TAU * hz / 48_000.0) % TAU;
                let _ = ring.push(s);
                let _ = ring.push(s);
            }
        }
    });
}

/// Amplitude of `hz` in channel 0 of interleaved stereo (Goertzel).
fn level(x: &[f32], hz: f32) -> f32 {
    let k = 2.0 * (TAU * hz / 48_000.0).cos();
    let (mut s1, mut s2, mut n) = (0f32, 0f32, 0f32);
    for f in x.chunks(CHANNELS) {
        let s0 = f[0] + k * s1 - s2;
        s2 = s1;
        s1 = s0;
        n += 1.0;
    }
    2.0 * (s1 * s1 + s2 * s2 - k * s1 * s2).max(0.0).sqrt() / n
}

/// Pulls 2 s from a received track at 48 kHz by the clock, 128 frames at a time, as the engine's callback would.
fn listen(incoming: &mut Incoming) -> Vec<f32> {
    let mut all = Vec::new();
    let mut block = [0f32; 128 * CHANNELS];
    let start = Instant::now();
    while all.len() < 96_000 * CHANNELS {
        std::thread::sleep(Duration::from_millis(2));
        let due = (start.elapsed().as_secs_f64() * 48_000.0) as usize * CHANNELS;
        while all.len() + block.len() <= due {
            incoming.read(&mut block);
            all.extend_from_slice(&block);
        }
    }
    all
}

/// The median of `hz`'s level over 20 ms windows: a gap or a phase jump spoils only its own window.
fn median_level(x: &[f32], hz: f32) -> f32 {
    let mut levels: Vec<f32> = x
        .as_chunks::<{ 960 * CHANNELS }>()
        .0
        .iter()
        .map(|w| level(w, hz))
        .collect();
    levels.sort_by(f32::total_cmp);
    levels[levels.len() / 2]
}

type Heard = mpsc::Sender<(u32, MemberId, TrackKind, Incoming)>;

fn side(
    me: u32,
    hz: f32,
    stop: &Arc<AtomicBool>,
    tracks: Heard,
) -> (Calls, tokio::sync::mpsc::UnboundedReceiver<Output>) {
    let (bus, voice) = RingBuffer::new(FRAME * CHANNELS * 10);
    tone(bus, hz, Arc::clone(stop));
    let config = Config {
        me: MemberId(me),
        ice_servers: Vec::new(),
        voice: Box::new(voice),
        reference: None,
        // in-process rings, as the engine's shared memory would be (#947)
        received: Box::new(move |from, kind| {
            let (sink, incoming) = ring();
            let _ = tracks.send((me, from.clone(), kind, incoming));
            Box::new(sink)
        }),
        mode: Mode::Music,
    };
    Calls::start(config).unwrap()
}

#[test]
fn next_calls_next_both_ways_with_a_guitar_track() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let stop = Arc::new(AtomicBool::new(false));
    let (tracks_tx, tracks) = mpsc::channel();
    let (a, a_out) = side(1, 440.0, &stop, tracks_tx.clone());
    let (b, b_out) = side(2, 880.0, &stop, tracks_tx);
    let (a, b) = (Arc::new(a), Arc::new(b));
    // the room's relay: what one sends `to` the other arrives `from` the sender
    for (mut out, me, other) in [(a_out, 1, Arc::clone(&b)), (b_out, 2, Arc::clone(&a))] {
        runtime.spawn(async move {
            while let Some(o) = out.recv().await {
                if let Output::Send(ClientMsg::Signal { data, .. }) = o {
                    let _ = other.send(Input::Server(ServerMsg::Signal {
                        from: MemberId(me),
                        data,
                    }));
                }
            }
        });
    }
    a.send(Input::Members(vec![MemberId(2)])).unwrap();
    b.send(Input::Members(vec![MemberId(1)])).unwrap();
    let (guitar, guitar_bus) = RingBuffer::new(FRAME * CHANNELS * 10);
    tone(guitar, 660.0, Arc::clone(&stop));
    a.send(Input::Guitar(Box::new(guitar_bus))).unwrap();

    let mut got = Vec::new();
    while got.len() < 3 {
        got.push(
            tracks
                .recv_timeout(Duration::from_secs(20))
                .expect("a track within 20 s"),
        );
    }
    std::thread::sleep(Duration::from_millis(500)); // past the jitter buffer's start
    for (at, from, kind, mut incoming) in got {
        let heard = listen(&mut incoming);
        let (want, not) = match (at, kind) {
            (2, TrackKind::Voice) => (440.0, 880.0),
            (2, TrackKind::Guitar) => (660.0, 440.0),
            (1, TrackKind::Voice) => (880.0, 440.0),
            other => panic!("unexpected track {other:?}"),
        };
        eprintln!(
            "DBG at {at} kind {kind:?} 440={:.3} 660={:.3} 880={:.3} nz={}",
            median_level(&heard, 440.0),
            median_level(&heard, 660.0),
            median_level(&heard, 880.0),
            heard.iter().filter(|s| **s != 0.0).count()
        );
        assert_eq!(from, MemberId(3 - at));
        let (yes, no) = (median_level(&heard, want), median_level(&heard, not));
        // sent at 0.3; Opus at 510 kbps keeps it within a dB or two
        assert!(
            yes > 0.15 && no < 0.05,
            "{at} heard {want} Hz at {yes:.3} and {not} Hz at {no:.3}"
        );
    }
    stop.store(true, Ordering::Relaxed);
}
