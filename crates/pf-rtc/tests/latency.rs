//! The port of today's `npm run latency`: one-way delay from A's call bus to B's received track as the engine reads
//! it, two `Calls` on localhost. A sends a 20 ms 1 kHz burst every 500 ms, each burst's first sample stamped with
//! the wall time it entered the call bus; B reads its ring 128 frames at a time on the clock, as the engine's
//! callback does, and stamps the block a burst starts in. So it covers re-blocking, Opus, the network, `NetEq` and
//! the ring before the engine (`TARGET`), not the sound cards. It also reports how low the ring ran while playing:
//! that dip is the WebRTC timer's jitter `TARGET` has to cover.
//!
//! `#[ignore]`d (40 s, timing-sensitive): `cargo test -p pf-rtc --release --test latency -- --ignored --nocapture`.
//! `SECS` sets each measurement's length; `TRIALS` adds one more run with those field trials (`TRIALS=` for none).
#![cfg(any(windows, target_os = "macos"))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stdout,
    clippy::cast_possible_wrap
)]

use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use pf_proto::{ClientMsg, MemberId, ServerMsg};
use pf_rtc::{CHANNELS, Calls, Config, FIELD_TRIALS, FRAME, Incoming, Input, Mode, Output, TARGET, ring};
use rtrb::RingBuffer;

const RATE: f64 = 48_000.0;
const BURST: usize = 960; // 20 ms
const EVERY: usize = 24_000; // 500 ms

/// A's call bus: bursts in real time, 10 ms at a time; each burst's start time goes to `sent`.
fn bursts(mut bus: rtrb::Producer<f32>, sent: mpsc::Sender<Instant>, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let start = Instant::now();
        let mut n = 0usize;
        while !stop.load(Ordering::Relaxed) {
            let due = start + Duration::from_secs_f64((n + FRAME) as f64 / RATE);
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            for i in n..n + FRAME {
                let at = i % EVERY;
                if at == 0 {
                    let _ = sent.send(start + Duration::from_secs_f64(i as f64 / RATE));
                }
                let s = if at < BURST {
                    (TAU * 1000.0 * at as f32 / 48_000.0).sin() * 0.8
                } else {
                    0.0
                };
                let _ = bus.push(s);
                let _ = bus.push(s);
            }
            n += FRAME;
        }
    });
}

struct Run {
    delays_ms: Vec<f64>,
    /// The fewest frames the ring held just before a read, once playing.
    low: usize,
    /// Reads that found the ring dry once playing.
    dry: usize,
}

/// Reads B's ring on the clock for `secs`, stamping each burst's first block.
fn listen(incoming: &mut Incoming, sent: &mpsc::Receiver<Instant>, secs: f64) -> Run {
    let mut block = [0f32; 128 * CHANNELS];
    let start = Instant::now();
    let (mut read, mut armed, mut playing) = (0usize, false, false);
    let mut run = Run {
        delays_ms: Vec::new(),
        low: usize::MAX,
        dry: 0,
    };
    let mut starts = Vec::new();
    while start.elapsed().as_secs_f64() < secs {
        std::thread::sleep(Duration::from_millis(1));
        let due = (start.elapsed().as_secs_f64() * RATE) as usize;
        while read + 128 <= due {
            if playing {
                run.low = run.low.min(incoming.frames());
            }
            incoming.read(&mut block);
            read += 128;
            let now = Instant::now();
            playing |= block.iter().any(|s| *s != 0.0);
            if playing && block[block.len() - 1] == 0.0 && incoming.frames() == 0 {
                run.dry += 1;
            }
            match block.chunks(CHANNELS).position(|f| f[0].abs() > 0.1) {
                Some(_) if armed => {
                    armed = false;
                    starts.push(now);
                }
                Some(_) => {}
                None => armed = true,
            }
        }
    }
    let sent: Vec<Instant> = sent.try_iter().collect();
    // pair each heard burst with the latest sent before it (bursts are 500 ms apart, the delay far less)
    for heard in starts {
        if let Some(s) = sent.iter().rev().find(|s| **s < heard) {
            run.delays_ms.push((heard - *s).as_secs_f64() * 1000.0);
        }
    }
    run
}

fn measure(trials: &str, secs: f64) -> Run {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let stop = Arc::new(AtomicBool::new(false));
    let (tracks_tx, tracks) = mpsc::channel();
    let (sent_tx, sent) = mpsc::channel();
    let mut sides = Vec::new();
    for me in [1u32, 2] {
        let (bus, voice) = RingBuffer::new(FRAME * CHANNELS * 10);
        if me == 1 {
            bursts(bus, sent_tx.clone(), Arc::clone(&stop));
        }
        let tracks = tracks_tx.clone();
        let config = Config {
            me: MemberId(me),
            ice_servers: Vec::new(),
            voice: Box::new(voice),
            reference: None,
            received: Box::new(move |_, _| {
                let (sink, incoming) = ring();
                let _ = tracks.send((me, incoming));
                Box::new(sink)
            }),
            mode: Mode::Music,
            field_trials: trials.into(),
            loopback: true,
        };
        sides.push(Calls::start(config).unwrap());
    }
    let (b, b_out) = sides.pop().unwrap();
    let (a, a_out) = sides.pop().unwrap();
    let (a, b) = (Arc::new(a), Arc::new(b));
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
    // B hears A (A hears B's silence too; only B's ring is read)
    let mut incoming = loop {
        let (at, incoming) = tracks
            .recv_timeout(Duration::from_secs(20))
            .expect("a track within 20 s");
        if at == 2 {
            break incoming;
        }
    };
    std::thread::sleep(Duration::from_secs(2)); // past the jitter buffer's start, as SETTLE does today
    let _ = sent.try_iter().count();
    let run = listen(&mut incoming, &sent, secs);
    stop.store(true, Ordering::Relaxed);
    run
}

fn report(name: &str, run: &Run) {
    let mut d = run.delays_ms.clone();
    d.sort_by(f64::total_cmp);
    let mean = d.iter().sum::<f64>() / d.len().max(1) as f64;
    println!(
        "{name}: {} bursts, one-way mean {mean:.1} ms, min {:.1}, median {:.1}, max {:.1}; ring low {} frames \
         (TARGET {TARGET}), dry reads {}",
        d.len(),
        d.first().unwrap_or(&0.0),
        d.get(d.len() / 2).unwrap_or(&0.0),
        d.last().unwrap_or(&0.0),
        run.low,
        run.dry
    );
}

#[test]
#[ignore = "40 s of real-time calls; run by hand with --nocapture"]
fn one_way_delay_through_the_engine_ring() {
    let secs = std::env::var("SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(20.0);
    let run = measure(FIELD_TRIALS, secs);
    report("default", &run);
    assert!(run.delays_ms.len() as f64 >= secs * 2.0 - 4.0, "bursts lost");
    if let Ok(trials) = std::env::var("TRIALS") {
        report(&trials, &measure(&trials, secs));
    }
}
