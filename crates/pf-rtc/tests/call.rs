//! Next ↔ Next, headless: two `Calls` in one process on localhost, signalled through each other as the room would
//! relay them. Each sends a tone from a fake engine call bus; each must hear the other's, both ways, and the
//! instrument track must arrive labelled as the instrument. Nothing is played: the audio only goes into rings.
#![cfg(any(windows, target_os = "macos"))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use libwebrtc::audio_source::native::NativeAudioSource;
use libwebrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;
use libwebrtc::prelude::AudioSourceOptions;
use libwebrtc::prelude::{
    AnswerOptions, I420Buffer, IceCandidate, MediaStreamTrack, OfferOptions, PeerConnection, PeerConnectionFactory,
    PeerConnectionState, RtcConfiguration, RtpSender, RtpTransceiverDirection, SdpType, SessionDescription as Sdp,
    SignalingState, VideoFrame, VideoResolution, VideoRotation,
};
use libwebrtc::video_source::native::NativeVideoSource;
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use pf_proto::{ClientMsg, MemberId, ServerMsg, SessionDescription, Signal};
use pf_rtc::{
    CHANNELS, Calls, Config, FRAME, Frame, Incoming, Input, Link, Mode, Output, Path, Picture, Pixels, TARGET,
    TrackKind, VideoFeed, VideoKind, VideoSend, ring,
};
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

/// Takes 2 s of what a received track has delivered, as it arrives. Not by the clock: under load WebRTC's
/// frames come late, and a clocked reader with ~15 ms in hand plays that lateness as silence (#1109).
fn listen(incoming: &mut Incoming) -> Vec<f32> {
    let mut all = Vec::new();
    let end = Instant::now() + Duration::from_secs(20);
    while all.len() < 96_000 * CHANNELS && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
        // `read` plays only from a primed ring: waiting for the prime, it never pads with silence
        let frames = incoming.frames();
        if frames >= TARGET {
            let mut block = vec![0f32; frames * CHANNELS];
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

/// One test's calls at a time, as the app runs one `Calls` per process: four tests making seven factories at once
/// segfaulted the macOS runner within half a second (run 49967703041), where one test alone had passed.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner) // a failed test mustn't fail the rest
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
        field_trials: pf_rtc::FIELD_TRIALS.into(),
        loopback: true,
    };
    Calls::start(config).unwrap()
}

#[test]
fn next_calls_next_both_ways_with_an_instrument_track() {
    let _one = one_at_a_time();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let stop = Arc::new(AtomicBool::new(false));
    let (tracks_tx, tracks) = mpsc::channel();
    let (a, a_out) = side(1, 440.0, &stop, tracks_tx.clone());
    let (b, b_out) = side(2, 880.0, &stop, tracks_tx);
    let (a, b) = (Arc::new(a), Arc::new(b));
    let open = Arc::new(AtomicBool::new(true));
    let relays = vec![
        relay(&runtime, a_out, 1, Some(Arc::clone(&b)), (&open, &stop), None),
        relay(&runtime, b_out, 2, Some(Arc::clone(&a)), (&open, &stop), None),
    ];
    a.send(Input::Members(vec![MemberId(2)])).unwrap();
    b.send(Input::Members(vec![MemberId(1)])).unwrap();
    let (instrument, instrument_bus) = RingBuffer::new(FRAME * CHANNELS * 10);
    tone(instrument, 660.0, Arc::clone(&stop));
    a.send(Input::Instrument(Box::new(instrument_bus))).unwrap();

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
            (2, TrackKind::Instrument) => (660.0, 440.0),
            (1, TrackKind::Voice) => (880.0, 440.0),
            other => panic!("unexpected track {other:?}"),
        };
        assert_eq!(from, MemberId(3 - at));
        let (yes, no) = (median_level(&heard, want), median_level(&heard, not));
        // sent at 0.3; Opus at 510 kbps keeps it within a dB or two
        assert!(
            yes > 0.15 && no < 0.05,
            "{at} heard {want} Hz at {yes:.3} and {not} Hz at {no:.3}"
        );
    }
    hang_up(&runtime, &stop, relays, vec![a, b]);
}

/// An older app's second audio track comes with no label: it plays beside the voice. And an instrument track with
/// nothing to send (every Send off) sends nothing, then goes on, on the same connection.
#[test]
fn an_unlabelled_second_track_plays_and_one_turned_off_sends_nothing_without_a_new_offer() {
    let _one = one_at_a_time();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let stop = Arc::new(AtomicBool::new(false));
    let (tracks_tx, tracks) = mpsc::channel();
    let (a, a_out) = side(1, 440.0, &stop, tracks_tx.clone());
    let (b, b_out) = side(2, 880.0, &stop, tracks_tx);
    let (a, b) = (Arc::new(a), Arc::new(b));
    let open = Arc::new(AtomicBool::new(true));
    let (seen_tx, seen) = mpsc::channel();
    let relays = vec![
        relay(&runtime, a_out, 1, None, (&open, &stop), Some(seen_tx)),
        relay(&runtime, b_out, 2, Some(Arc::clone(&a)), (&open, &stop), None),
    ];
    // a's side of the room: everything but its labels; counts its offers
    let offers = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let (to, count) = (Arc::clone(&b), Arc::clone(&offers));
    let room = std::thread::spawn(move || {
        while let Ok(s) = seen.recv() {
            if offer(&s) {
                count.fetch_add(1, Ordering::Relaxed);
            }
            match s {
                Seen::Signal(Signal::Label { .. }) => {}
                Seen::Signal(data) => {
                    let from = MemberId(1);
                    let _ = to.send(Input::Server(ServerMsg::Signal { from, data }));
                }
                _ => {}
            }
        }
    });
    let (instrument, bus) = RingBuffer::new(FRAME * CHANNELS * 10);
    tone(instrument, 660.0, Arc::clone(&stop));
    a.send(Input::Instrument(Box::new(bus))).unwrap();
    a.send(Input::Members(vec![MemberId(2)])).unwrap();
    b.send(Input::Members(vec![MemberId(1)])).unwrap();
    let mut second = loop {
        let (at, _, kind, incoming) = tracks.recv_timeout(Duration::from_secs(20)).expect("a track");
        if (at, kind) == (2, TrackKind::Instrument) {
            break incoming;
        }
    };
    std::thread::sleep(Duration::from_millis(500));
    let heard = median_level(&listen(&mut second), 660.0);
    assert!(heard > 0.15, "{heard}");
    let before = offers.load(Ordering::Relaxed);
    for (on, what) in [(false, "off"), (true, "on")] {
        a.send(Input::Sending {
            voice: true,
            instrument: on,
        })
        .unwrap();
        std::thread::sleep(Duration::from_secs(1));
        let old = second.frames();
        second.read(&mut vec![0.0; old * CHANNELS]);
        let heard = listen(&mut second);
        let level = if heard.is_empty() {
            0.0
        } else {
            median_level(&heard, 660.0)
        };
        assert_eq!(level > 0.15, on, "{what}: {level}");
        assert!(on || level < 0.001, "{what}: {level}");
    }
    assert_eq!(offers.load(Ordering::Relaxed), before, "no renegotiation");
    // the relay lets go of `seen`, so the room ends, and lets go of b
    hang_up(&runtime, &stop, relays, vec![a]);
    room.join().unwrap();
    hang_up(&runtime, &stop, vec![], vec![b]);
}

/// What a side did, for the tests that watch its signalling.
#[derive(Debug)]
enum Seen {
    Signal(Signal),
    Connected,
    Track(TrackKind),
    Stats(Link),
    Video(VideoKind, tokio::sync::mpsc::Receiver<Picture>),
    Watching(bool),
}

/// The room's relay: what `out`'s side sends `to` the other arrives at `other` `from` it. While `open` is off it
/// holds what comes, in order, and lets it all through once it's on again. `seen` gets a copy of everything. It
/// ends with `stop`, letting go of `other` so the test can hang up.
fn relay(
    runtime: &tokio::runtime::Runtime,
    mut out: tokio::sync::mpsc::UnboundedReceiver<Output>,
    me: u32,
    other: Option<Arc<Calls>>,
    (open, stop): (&Arc<AtomicBool>, &Arc<AtomicBool>),
    seen: Option<mpsc::Sender<Seen>>,
) -> tokio::task::JoinHandle<()> {
    let (open, stop) = (Arc::clone(open), Arc::clone(stop));
    runtime.spawn(async move {
        let mut held = Vec::new();
        let mut tick = tokio::time::interval(Duration::from_millis(10));
        while !stop.load(Ordering::Relaxed) {
            tokio::select! {
                o = out.recv() => {
                    let Some(o) = o else { break };
                    let copy = match &o {
                        Output::Send(ClientMsg::Signal { data, .. }) => Some(Seen::Signal(data.clone())),
                        Output::Connected(_) => Some(Seen::Connected),
                        Output::Track { kind, .. } => Some(Seen::Track(*kind)),
                        Output::Stats { link, .. } => Some(Seen::Stats(*link)),
                        Output::Watching { watching, .. } => Some(Seen::Watching(*watching)),
                        _ => None,
                    };
                    let o = match o {
                        Output::Video { kind, frames, .. } => {
                            if let Some(seen) = &seen {
                                let _ = seen.send(Seen::Video(kind, frames));
                            }
                            continue;
                        }
                        o => o,
                    };
                    if let (Some(seen), Some(copy)) = (&seen, copy) {
                        let _ = seen.send(copy);
                    }
                    if let Output::Send(ClientMsg::Signal { data, .. }) = o {
                        held.push(data);
                    }
                }
                _ = tick.tick() => {}
            }
            if open.load(Ordering::Relaxed)
                && let Some(other) = &other
            {
                for data in held.drain(..) {
                    let _ = other.send(Input::Server(ServerMsg::Signal {
                        from: MemberId(me),
                        data,
                    }));
                }
            }
        }
    })
}

/// Ends a test as the app ends its calls: the tones and relays stop, then each `Calls` closes and waits until its
/// peers, call thread and factory are gone. Only dropped, the runtime's end cancelled the calls tasks mid-teardown
/// (the relays held each side, so nothing else ended them), and the next test's factory came up beside the old one:
/// a segfault every few dozen runs (#1109).
fn hang_up(
    runtime: &tokio::runtime::Runtime,
    stop: &AtomicBool,
    relays: Vec<tokio::task::JoinHandle<()>>,
    calls: Vec<Arc<Calls>>,
) {
    stop.store(true, Ordering::Relaxed);
    runtime.block_on(async {
        for r in relays {
            r.await.unwrap();
        }
        for c in calls {
            Arc::into_inner(c).expect("only the test holds it").close().await;
        }
    });
}

fn offer(s: &Seen) -> bool {
    matches!(s, Seen::Signal(Signal::Description { description }) if description.kind == "offer")
}

fn next(seen: &mpsc::Receiver<Seen>, secs: u64, what: &str, f: impl Fn(&Seen) -> bool) -> Instant {
    let end = Instant::now() + Duration::from_secs(secs);
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        if let Ok(s) = seen.recv_timeout(left)
            && f(&s)
        {
            return Instant::now();
        }
    }
    panic!("no {what} within {secs} s");
}

/// The starter's 10 s watchdog: a friend that never answers gets `{reset}` and a fresh offer.
#[test]
fn the_starter_rebuilds_a_call_that_never_connects() {
    let _one = one_at_a_time();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let stop = Arc::new(AtomicBool::new(false));
    let (tracks, _) = mpsc::channel();
    let (a, a_out) = side(1, 440.0, &stop, tracks);
    let (seen_tx, seen) = mpsc::channel();
    let relays = vec![relay(
        &runtime,
        a_out,
        1,
        None,
        (&Arc::new(AtomicBool::new(true)), &stop),
        Some(seen_tx),
    )];
    a.send(Input::Members(vec![MemberId(2)])).unwrap();
    let first = next(&seen, 5, "first offer", offer);
    let reset = next(&seen, 15, "reset", |s| {
        matches!(s, Seen::Signal(Signal::Reset { reset: true }))
    });
    assert!(
        reset - first >= Duration::from_secs(9),
        "reset after {:?}",
        reset - first
    );
    next(&seen, 5, "the rebuilt call's offer", offer);
    hang_up(&runtime, &stop, relays, vec![Arc::new(a)]);
}

/// Only an offer from a member of our voice channel opens our end; a stray answer does nothing.
#[test]
fn a_non_member_offer_and_a_stray_answer_are_refused() {
    let _one = one_at_a_time();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let stop = Arc::new(AtomicBool::new(false));
    let (tracks, _) = mpsc::channel();
    let (a, a_out) = side(1, 440.0, &stop, tracks.clone());
    let (b, b_out) = side(2, 880.0, &stop, tracks);
    let (a, b) = (Arc::new(a), Arc::new(b));
    let (seen_tx, seen) = mpsc::channel();
    let open = Arc::new(AtomicBool::new(true));
    let relays = vec![
        relay(&runtime, a_out, 1, Some(Arc::clone(&b)), (&open, &stop), None),
        relay(&runtime, b_out, 2, None, (&open, &stop), Some(seen_tx)),
    ];
    b.send(Input::Members(vec![])).unwrap(); // b isn't in a's voice channel
    b.send(Input::Server(ServerMsg::Signal {
        from: MemberId(1),
        data: Signal::Description {
            description: SessionDescription {
                kind: "answer".into(),
                sdp: "v=0\r\n".into(),
            },
        },
    }))
    .unwrap();
    a.send(Input::Members(vec![MemberId(2)])).unwrap();
    let said: Vec<Seen> = std::iter::from_fn(|| seen.recv_timeout(Duration::from_secs(3)).ok()).collect();
    assert!(said.is_empty(), "b answered: {said:?}");
    hang_up(&runtime, &stop, relays, vec![a, b]);
}

/// Both sides add their instrument track at once, so both offer at once: the polite side (the higher id) rolls
/// its offer back and answers, and both instrument tracks still arrive.
#[test]
fn an_offer_collision_rolls_back_the_polite_side() {
    let _one = one_at_a_time();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let stop = Arc::new(AtomicBool::new(false));
    let (tracks, _) = mpsc::channel();
    let (a, a_out) = side(1, 440.0, &stop, tracks.clone());
    let (b, b_out) = side(2, 880.0, &stop, tracks);
    let (a, b) = (Arc::new(a), Arc::new(b));
    let (a_seen_tx, a_seen) = mpsc::channel();
    let (b_seen_tx, b_seen) = mpsc::channel();
    let open = Arc::new(AtomicBool::new(true));
    let relays = vec![
        relay(
            &runtime,
            a_out,
            1,
            Some(Arc::clone(&b)),
            (&open, &stop),
            Some(a_seen_tx),
        ),
        relay(
            &runtime,
            b_out,
            2,
            Some(Arc::clone(&a)),
            (&open, &stop),
            Some(b_seen_tx),
        ),
    ];
    a.send(Input::Members(vec![MemberId(2)])).unwrap();
    b.send(Input::Members(vec![MemberId(1)])).unwrap();
    next(&a_seen, 20, "a connected", |s| matches!(s, Seen::Connected));
    next(&b_seen, 20, "b connected", |s| matches!(s, Seen::Connected));
    // the real report fills what the link needs: a loopback call is host to host
    next(
        &a_seen,
        5,
        "a's link",
        |s| matches!(s, Seen::Stats(l) if l.connected && l.path == Some(Path::DirectHost)),
    );

    open.store(false, Ordering::Relaxed); // hold both offers so each lands while the other's is out
    for side in [&a, &b] {
        let (bus, ring) = RingBuffer::new(FRAME * CHANNELS * 10);
        tone(bus, 660.0, Arc::clone(&stop));
        side.send(Input::Instrument(Box::new(ring))).unwrap();
    }
    next(&a_seen, 5, "a's offer", offer);
    next(&b_seen, 5, "b's offer", offer);
    open.store(true, Ordering::Relaxed);
    let instrument = |s: &Seen| matches!(s, Seen::Track(TrackKind::Instrument));
    next(&a_seen, 20, "b's instrument at a", instrument);
    next(&b_seen, 20, "a's instrument at b", instrument);
    hang_up(&runtime, &stop, relays, vec![a, b]);
}

/// Both sides turn something on at once, whatever it is: the voices go on both ways (they went silent for the rest of
/// the call, #1622).
#[test]
fn the_voices_outlast_an_offer_collision() {
    let _one = one_at_a_time();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    // (instrument, camera) of a, then of b
    for (a_adds, b_adds) in [
        ((true, false), (true, false)),
        ((false, true), (false, true)),
        ((true, true), (false, true)),
        ((false, true), (true, true)),
        ((true, false), (false, true)),
        ((false, true), (true, false)),
    ] {
        let stop = Arc::new(AtomicBool::new(false));
        let (tracks_tx, tracks) = mpsc::channel();
        let (a, a_out) = side(1, 440.0, &stop, tracks_tx.clone());
        let (b, b_out) = side(2, 880.0, &stop, tracks_tx);
        let (a, b) = (Arc::new(a), Arc::new(b));
        let (a_seen_tx, a_seen) = mpsc::channel();
        let (b_seen_tx, b_seen) = mpsc::channel();
        let open = Arc::new(AtomicBool::new(true));
        let (to_a, to_b) = (Some(Arc::clone(&a)), Some(Arc::clone(&b)));
        let relays = vec![
            relay(&runtime, a_out, 1, to_b, (&open, &stop), Some(a_seen_tx)),
            relay(&runtime, b_out, 2, to_a, (&open, &stop), Some(b_seen_tx)),
        ];
        a.send(Input::Members(vec![MemberId(2)])).unwrap();
        b.send(Input::Members(vec![MemberId(1)])).unwrap();
        let mut voices: Vec<_> = (0..2)
            .map(|_| tracks.recv_timeout(Duration::from_secs(20)).expect("a voice"))
            .collect();
        next(&a_seen, 20, "a connected", |s| matches!(s, Seen::Connected));
        next(&b_seen, 20, "b connected", |s| matches!(s, Seen::Connected));

        open.store(false, Ordering::Relaxed); // hold both offers so each lands while the other's is out
        for (side, (instrument, camera)) in [(&a, a_adds), (&b, b_adds)] {
            if camera {
                let feed = VideoFeed::default();
                frames(feed.clone(), false, Arc::clone(&stop));
                side.send(our_camera(&feed, true)).unwrap();
            }
            if instrument {
                let (bus, ring) = RingBuffer::new(FRAME * CHANNELS * 10);
                tone(bus, 660.0, Arc::clone(&stop));
                side.send(Input::Instrument(Box::new(ring))).unwrap();
            }
        }
        next(&a_seen, 5, "a's offer", offer);
        next(&b_seen, 5, "b's offer", offer);
        open.store(true, Ordering::Relaxed);
        std::thread::sleep(Duration::from_secs(3));
        for (at, _, kind, incoming) in &mut voices {
            assert_eq!(*kind, TrackKind::Voice);
            let old = incoming.frames();
            incoming.read(&mut vec![0.0; old * CHANNELS]);
            let hz = if *at == 1 { 880.0 } else { 440.0 };
            let heard = listen(incoming);
            let level = if heard.is_empty() {
                0.0
            } else {
                median_level(&heard, hz)
            };
            assert!(
                level > 0.15,
                "a adds {a_adds:?}, b adds {b_adds:?}: {at} hears {level:.3}"
            );
        }
        hang_up(&runtime, &stop, relays, vec![a, b]);
    }
}

/// Pushes a 640×360 frame of one colour at 30 fps until stopped: NV12 grey (a shade lighter every other frame: a
/// screencast sends nothing while the screen stays still), or BGRA blue.
fn frames(feed: VideoFeed, nv12: bool, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let (w, h) = (640u32, 360u32);
        let grey = |y: u8| [vec![y; (w * h) as usize], vec![128u8; (w * h / 2) as usize]].concat();
        let greys = [grey(198), grey(204)];
        let blue: Vec<u8> = [255u8, 0, 0, 255].repeat((w * h) as usize);
        let mut n = 0;
        while !stop.load(Ordering::Relaxed) {
            n += 1;
            let pixels = if nv12 {
                Pixels::Nv12 {
                    stride: w,
                    data: &greys[n % 2],
                }
            } else {
                Pixels::Bgra {
                    stride: w * 4,
                    data: &blue,
                }
            };
            feed.push(&Frame {
                width: w,
                height: h,
                pixels,
            });
            std::thread::sleep(Duration::from_millis(33));
        }
    });
}

/// The next picture within 20 s, or `None` once the video ended.
fn picture(frames: &mut tokio::sync::mpsc::Receiver<Picture>) -> Option<Picture> {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        match frames.try_recv() {
            Ok(p) => return Some(p),
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => return None,
            Err(_) => {
                assert!(Instant::now() < end, "no picture within 20 s");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

fn watch(from: u32, on: bool) -> Input {
    Input::Server(ServerMsg::Signal {
        from: MemberId(from),
        data: Signal::Watch { watch: on },
    })
}

/// Video (#1002): a's share and camera reach b as a screen and a camera (by the camera's label), as pictures of the
/// colours sent; b's `{watch: false}` reaches a; stopping the share ends b's pictures of it, the camera goes on.
#[test]
fn a_share_and_a_camera_arrive_as_pictures_and_a_stopped_share_ends() {
    let _one = one_at_a_time();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let stop = Arc::new(AtomicBool::new(false));
    let (tracks, _) = mpsc::channel();
    let (a, a_out) = side(1, 440.0, &stop, tracks.clone());
    let (b, b_out) = side(2, 880.0, &stop, tracks);
    let (a, b) = (Arc::new(a), Arc::new(b));
    let (a_seen_tx, a_seen) = mpsc::channel();
    let (b_seen_tx, b_seen) = mpsc::channel();
    let open = Arc::new(AtomicBool::new(true));
    let relays = vec![
        relay(
            &runtime,
            a_out,
            1,
            Some(Arc::clone(&b)),
            (&open, &stop),
            Some(a_seen_tx),
        ),
        relay(
            &runtime,
            b_out,
            2,
            Some(Arc::clone(&a)),
            (&open, &stop),
            Some(b_seen_tx),
        ),
    ];
    let (screen, camera) = (VideoFeed::default(), VideoFeed::default());
    frames(screen.clone(), true, Arc::clone(&stop));
    frames(camera.clone(), false, Arc::clone(&stop));
    let send = |feed: &VideoFeed| {
        Some(VideoSend {
            feed: feed.clone(),
            bitrate: 2_000_000,
            fps: 30,
        })
    };
    let kinds = [(VideoKind::Screen, &screen), (VideoKind::Camera, &camera)];
    for (kind, feed) in kinds {
        a.send(Input::Video { kind, send: send(feed) }).unwrap();
    }
    a.send(Input::Members(vec![MemberId(2)])).unwrap();
    b.send(Input::Members(vec![MemberId(1)])).unwrap();

    let mut got = std::collections::HashMap::new();
    let end = Instant::now() + Duration::from_secs(20);
    while got.len() < 2 {
        let left = end
            .checked_duration_since(Instant::now())
            .expect("both videos within 20 s");
        if let Ok(Seen::Video(kind, frames)) = b_seen.recv_timeout(left) {
            got.insert(kind, frames);
        }
    }
    let mut screen_frames = got.remove(&VideoKind::Screen).expect("a screen");
    let mut camera_frames = got.remove(&VideoKind::Camera).expect("a camera");
    std::thread::sleep(Duration::from_secs(2)); // past the black frames a source sends before its first capture
    let _ = (screen_frames.try_recv(), camera_frames.try_recv());
    let mid = |p: &Picture| {
        let i = ((p.height / 2 * p.width + p.width / 2) * 4) as usize;
        [p.bgra[i], p.bgra[i + 1], p.bgra[i + 2]]
    };
    let s = picture(&mut screen_frames).expect("a screen picture");
    assert_eq!((s.width, s.height), (640, 360));
    let grey = mid(&s);
    assert!(grey.iter().all(|c| (190..=235).contains(c)), "grey: {grey:?}");
    let c = picture(&mut camera_frames).expect("a camera picture");
    let [bl, gr, re] = mid(&c);
    assert!(bl > 180 && gr < 70 && re < 70, "blue: {:?}", [bl, gr, re]);

    a.send(watch(2, false)).unwrap();
    next(&a_seen, 5, "a hears b isn't watching", |s| {
        matches!(s, Seen::Watching(false))
    });
    a.send(watch(2, true)).unwrap();

    a.send(Input::Video {
        kind: VideoKind::Screen,
        send: None,
    })
    .unwrap();
    let end = Instant::now() + Duration::from_secs(15);
    while picture(&mut screen_frames).is_some() {
        assert!(
            Instant::now() < end,
            "the share still sends pictures 15 s after it stopped"
        );
    }
    assert!(picture(&mut camera_frames).is_some(), "the camera goes on");
    hang_up(&runtime, &stop, relays, vec![a, b]);
}

/// The room's socket was down while both added their instrument, so both offers, their labels and candidates are gone
/// (`Store::send` drops them). `Resend`, once everyone is back, sends them again: the lower id's wins, the higher id
/// yields and then offers its own, whichever hears first.
#[test]
fn offers_lost_while_the_room_was_away_go_again_and_still_settle_a_collision() {
    let _one = one_at_a_time();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    // who goes first when the room says everyone is back; `None`: nobody says it, and an offer goes again by itself
    for polite_first in [Some(true), Some(false), None] {
        let stop = Arc::new(AtomicBool::new(false));
        let (tracks, _) = mpsc::channel();
        let (a, a_out) = side(1, 440.0, &stop, tracks.clone());
        let (b, b_out) = side(2, 880.0, &stop, tracks);
        let (a, b) = (Arc::new(a), Arc::new(b));
        let (away, open) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(true)));
        let mut relays = Vec::new();
        let mut rooms = Vec::new();
        let mut seen = Vec::new();
        for (out, me, other) in [(a_out, 1, &b), (b_out, 2, &a)] {
            let (tx, rx) = mpsc::channel();
            relays.push(relay(&runtime, out, me, None, (&open, &stop), Some(tx)));
            let (to, away) = (Arc::clone(other), Arc::clone(&away));
            let (copy_tx, copy) = mpsc::channel();
            rooms.push(std::thread::spawn(move || {
                while let Ok(s) = rx.recv() {
                    if let Seen::Signal(data) = &s
                        && !away.load(Ordering::Relaxed)
                    {
                        let (from, data) = (MemberId(me), data.clone());
                        let _ = to.send(Input::Server(ServerMsg::Signal { from, data }));
                    }
                    let _ = copy_tx.send(s);
                }
            }));
            seen.push(copy);
        }
        a.send(Input::Members(vec![MemberId(2)])).unwrap();
        b.send(Input::Members(vec![MemberId(1)])).unwrap();
        for s in &seen {
            next(s, 20, "connected", |s| matches!(s, Seen::Connected));
        }
        away.store(true, Ordering::Relaxed);
        for side in [&a, &b] {
            let (bus, ring) = RingBuffer::new(FRAME * CHANNELS * 10);
            tone(bus, 660.0, Arc::clone(&stop));
            side.send(Input::Instrument(Box::new(ring))).unwrap();
        }
        for s in &seen {
            next(s, 5, "a lost offer", offer);
        }
        std::thread::sleep(Duration::from_millis(500));
        // a reconnect's new logins end nothing
        for side in [&a, &b] {
            side.send(Input::IceServers(Vec::new())).unwrap();
        }
        away.store(false, Ordering::Relaxed);
        let order = match polite_first {
            Some(true) => vec![&b, &a],
            Some(false) => vec![&a, &b],
            None => vec![],
        };
        for side in order {
            side.send(Input::Resend).unwrap();
            std::thread::sleep(Duration::from_millis(300));
        }
        for s in &seen {
            next(s, 20, "the other's instrument", |s| {
                assert!(!matches!(s, Seen::Signal(Signal::Reset { .. })), "a call was rebuilt");
                matches!(s, Seen::Track(TrackKind::Instrument))
            });
        }
        // the relays let go of `seen`, so the rooms end, and let go of the calls
        stop.store(true, Ordering::Relaxed);
        runtime.block_on(async {
            for r in relays {
                r.await.unwrap();
            }
        });
        for r in rooms {
            r.join().unwrap();
        }
        hang_up(&runtime, &stop, vec![], vec![a, b]);
    }
}

/// The second instrument and the second camera of a call arrive too, whoever was first: libwebrtc would put them in the
/// slot the friend's made, already negotiated, so nothing was offered. And one camera going off leaves the other on.
#[test]
fn the_second_instrument_and_camera_arrive_and_outlast_the_first() {
    let _one = one_at_a_time();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    for (lower_first, instruments) in [(true, true), (false, true), (true, false), (false, false)] {
        let stop = Arc::new(AtomicBool::new(false));
        let (tracks, _) = mpsc::channel();
        let (a, a_out) = side(1, 440.0, &stop, tracks.clone());
        let (b, b_out) = side(2, 880.0, &stop, tracks);
        let (a, b) = (Arc::new(a), Arc::new(b));
        let (a_seen_tx, a_seen) = mpsc::channel();
        let (b_seen_tx, b_seen) = mpsc::channel();
        let open = Arc::new(AtomicBool::new(true));
        let (to_a, to_b) = (Some(Arc::clone(&a)), Some(Arc::clone(&b)));
        let relays = vec![
            relay(&runtime, a_out, 1, to_b, (&open, &stop), Some(a_seen_tx)),
            relay(&runtime, b_out, 2, to_a, (&open, &stop), Some(b_seen_tx)),
        ];
        a.send(Input::Members(vec![MemberId(2)])).unwrap();
        b.send(Input::Members(vec![MemberId(1)])).unwrap();
        next(&a_seen, 20, "a connected", |s| matches!(s, Seen::Connected));
        next(&b_seen, 20, "b connected", |s| matches!(s, Seen::Connected));

        let mut order = [(&a, &b_seen, "a's"), (&b, &a_seen, "b's")]; // who sends, where it arrives
        if !lower_first {
            order.reverse();
        }
        for (side, there, whose) in order.iter().filter(|_| instruments) {
            let (bus, ring) = RingBuffer::new(FRAME * CHANNELS * 10);
            tone(bus, 660.0, Arc::clone(&stop));
            side.send(Input::Instrument(Box::new(ring))).unwrap();
            next(there, 12, &format!("{whose} instrument"), |s| {
                matches!(s, Seen::Track(TrackKind::Instrument))
            });
        }
        let mut cameras = Vec::new();
        for (side, there, whose) in order {
            let feed = VideoFeed::default();
            frames(feed.clone(), false, Arc::clone(&stop));
            let (kind, bitrate, fps) = (VideoKind::Camera, 2_000_000, 30);
            let send = Some(VideoSend { feed, bitrate, fps });
            side.send(Input::Video { kind, send }).unwrap();
            let end = Instant::now() + Duration::from_secs(12);
            cameras.push(loop {
                let left = end.saturating_duration_since(Instant::now());
                let seen = there
                    .recv_timeout(left)
                    .unwrap_or_else(|e| panic!("no {whose} camera within 12 s: {e}"));
                if let Seen::Video(VideoKind::Camera, pictures) = seen {
                    break pictures;
                }
            });
        }
        for (n, camera) in cameras.iter_mut().enumerate() {
            while camera.try_recv().is_ok() {}
            assert!(picture(camera).is_some(), "camera {n} is on while both are");
        }
        let kind = VideoKind::Camera;
        order[0].0.send(Input::Video { kind, send: None }).unwrap();
        let end = Instant::now() + Duration::from_secs(15);
        while picture(&mut cameras[0]).is_some() {
            assert!(
                Instant::now() < end,
                "the first camera still sends 15 s after it stopped"
            );
        }
        while cameras[1].try_recv().is_ok() {}
        assert!(picture(&mut cameras[1]).is_some(), "the second camera goes on");
        hang_up(&runtime, &stop, relays, vec![a, b]);
    }
}

/// A video codec Chrome lists and this libwebrtc only sends, as Chrome writes it: baseline H.264.
fn with_baseline_h264(sdp: &str) -> String {
    let add = |s: &str| {
        let Some((line, rest)) = s.split_once("\r\n").filter(|(l, _)| l.starts_with("video ")) else {
            return s.to_owned();
        };
        let params = "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42001f";
        format!("{line} 102\r\n{rest}a=rtpmap:102 H264/90000\r\na=fmtp:102 {params}\r\n")
    };
    sdp.split("m=").map(add).collect::<Vec<_>>().join("m=")
}

/// A friend as the web and today's app are: a plain connection whose `add_track` takes the slot our track made.
struct WebFriend {
    pc: PeerConnection,
    candidates: tokio::sync::mpsc::UnboundedReceiver<IceCandidate>,
    calls: Calls,
    out: tokio::sync::mpsc::UnboundedReceiver<Output>,
    /// Their camera's pictures at our end, the newest.
    pictures: Option<tokio::sync::mpsc::Receiver<Picture>>,
    /// The calls we had them start over.
    resets: u32,
    /// Theirs yields when both offer at once: the higher id, as in today's app's `handleSignal`.
    polite: bool,
    factory: PeerConnectionFactory,
}

impl WebFriend {
    /// Calls of ours (member `me`) with a web friend (member 2), whom we haven't met yet.
    fn new(me: u32, stop: &Arc<AtomicBool>) -> Self {
        let (tracks, _) = mpsc::channel();
        let (calls, out) = side(me, 440.0, stop, tracks);
        let factory = PeerConnectionFactory::default();
        let (pc, candidates) = Self::connection(&factory);
        Self {
            pc,
            candidates,
            calls,
            out,
            pictures: None,
            resets: 0,
            polite: 2 > me,
            factory,
        }
    }

    fn connection(
        factory: &PeerConnectionFactory,
    ) -> (PeerConnection, tokio::sync::mpsc::UnboundedReceiver<IceCandidate>) {
        let pc = factory.create_peer_connection(RtcConfiguration::default()).unwrap();
        let (tx, candidates) = tokio::sync::mpsc::unbounded_channel();
        pc.on_ice_candidate(Some(Box::new(move |c| drop(tx.send(c)))));
        (pc, candidates)
    }

    fn connected(&mut self) -> bool {
        self.pc.connection_state() == PeerConnectionState::Connected
    }

    /// Their camera on: `add_track`, as the web does.
    fn camera(&self, stop: &Arc<AtomicBool>) -> RtpSender {
        let size = VideoResolution {
            width: 640,
            height: 360,
        };
        let source = NativeVideoSource::new(size, false);
        let track = self.factory.create_video_track("camera", source.clone());
        let ending = Arc::clone(stop);
        std::thread::spawn(move || {
            while !ending.load(Ordering::Relaxed) {
                source.capture_frame(&VideoFrame::new(
                    VideoRotation::VideoRotation0,
                    I420Buffer::new(640, 360),
                ));
                std::thread::sleep(Duration::from_millis(33));
            }
        });
        self.pc.add_track(MediaStreamTrack::Video(track), &["theirs"]).unwrap()
    }

    /// A silent audio track of theirs, as their mic or a share's sound.
    fn voice(&self, id: &str) -> RtpSender {
        let source = NativeAudioSource::new(AudioSourceOptions::default(), 48_000, 2, 0);
        let track = self.factory.create_audio_track(id, source);
        self.pc.add_track(MediaStreamTrack::Audio(track), &[id]).unwrap()
    }

    fn tell(&self, data: Signal) {
        let from = MemberId(2);
        self.calls
            .send(Input::Server(ServerMsg::Signal { from, data }))
            .unwrap();
    }

    fn describe(&self, kind: &str, sdp: &Sdp) {
        let description = SessionDescription {
            kind: kind.into(),
            sdp: with_baseline_h264(&sdp.to_string()),
        };
        self.tell(Signal::Description { description });
    }

    async fn offer(&self) {
        let offer = self.make_offer().await;
        self.describe("offer", &offer);
    }

    /// Their offer, set but not yet sent: lost unless it's described.
    async fn make_offer(&self) -> Sdp {
        // as a browser's: the default would stop receiving
        let options = OfferOptions {
            ice_restart: false,
            offer_to_receive_audio: None,
            offer_to_receive_video: None,
        };
        let offer = self.pc.create_offer(options).await.unwrap();
        self.pc.set_local_description(offer.clone()).await.unwrap();
        offer
    }

    /// A browser's negotiation-needed, as far as these tests go: a track of theirs that no description carries yet.
    async fn offer_what_is_new(&self) {
        let new = self.pc.transceivers().iter().any(|t| {
            t.sender().track().is_some()
                && t.direction() != RtpTransceiverDirection::Stopped
                && (t.mid().is_none()
                    || matches!(
                        t.current_direction(),
                        None | Some(RtpTransceiverDirection::RecvOnly | RtpTransceiverDirection::Inactive)
                    ))
        });
        if new && self.pc.signaling_state() == SignalingState::Stable {
            self.offer().await;
        }
    }

    /// Takes our description as today's app does (`handleSignal`): an offer that collides with theirs is dropped by the
    /// lower id and wins over theirs at the higher; `rollback` takes back their own offer.
    async fn take(&mut self, kind: &str, sdp: &str) {
        for codec in ["VP9/", "AV1/", "H264/", "H265/"] {
            // a list that changes between descriptions can leave their picture dark for good (`Peer::only_vp8`)
            assert!(!sdp.contains(codec), "our {kind} lists {codec}");
        }
        let rollback = || Sdp::parse("", SdpType::Rollback).unwrap();
        match kind {
            // their negotiation-needed fires before the rollback has settled, and its handler fails: nothing is offered
            // until they've answered an offer (measured in Chrome with `renderer/rtc.ts`)
            "rollback" => drop(self.pc.set_remote_description(rollback()).await),
            "answer" => {
                let remote = Sdp::parse(sdp, SdpType::Answer).unwrap();
                // refused when they took their offer back meanwhile: theirs goes again after ours
                drop(self.pc.set_remote_description(remote).await);
            }
            _ => {
                if self.pc.signaling_state() != SignalingState::Stable {
                    if !self.polite {
                        return;
                    }
                    self.pc.set_local_description(rollback()).await.unwrap();
                }
                let remote = Sdp::parse(sdp, SdpType::Offer).unwrap();
                self.pc.set_remote_description(remote).await.unwrap();
                let answer = self.pc.create_answer(AnswerOptions::default()).await.unwrap();
                self.pc.set_local_description(answer.clone()).await.unwrap();
                self.describe("answer", &answer);
                self.offer_what_is_new().await;
            }
        }
    }

    /// Passes the signals on for up to `secs`, until `done`.
    async fn until(&mut self, secs: u64, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(secs);
        while !done(self) {
            assert!(Instant::now() < end, "{what}: not within {secs} s");
            let out = tokio::select! {
                o = self.out.recv() => o.unwrap(),
                Some(c) = self.candidates.recv() => {
                    let candidate = pf_proto::IceCandidate {
                        candidate: c.candidate(),
                        sdp_mid: Some(c.sdp_mid()),
                        sdp_m_line_index: u32::try_from(c.sdp_mline_index()).ok(),
                        username_fragment: None,
                    };
                    self.tell(Signal::Candidate { candidate });
                    continue;
                }
                () = tokio::time::sleep(Duration::from_millis(20)) => continue,
            };
            match out {
                Output::Send(ClientMsg::Signal {
                    data: Signal::Description { description: d },
                    ..
                }) => self.take(&d.kind, &d.sdp).await,
                Output::Send(ClientMsg::Signal {
                    data: Signal::Candidate { candidate: c },
                    ..
                }) => {
                    let (mid, line) = (c.sdp_mid.unwrap(), c.sdp_m_line_index.unwrap().cast_signed());
                    let c = IceCandidate::parse(&mid, line, &c.candidate).unwrap();
                    // those of an offer they dropped don't fit
                    let _ = self.pc.add_ice_candidate(c).await;
                }
                Output::Send(ClientMsg::Signal {
                    data: Signal::Reset { reset: true },
                    ..
                }) => {
                    self.pc.close();
                    (self.pc, self.candidates) = Self::connection(&self.factory);
                    self.resets += 1;
                }
                Output::Video { frames, .. } => self.pictures = Some(frames),
                _ => {}
            }
        }
    }

    /// The video slots our camera arrives in, by what was negotiated (what the web's tiles go by).
    fn receives(&self) -> usize {
        self.hears("video")
    }

    /// The slots of a kind ("audio" or "video") that bring them something of ours.
    fn hears(&self, kind: &str) -> usize {
        (self.pc.transceivers().iter())
            .filter(|t| {
                t.mid().is_some()
                    && t.receiver()
                        .track()
                        .is_some_and(|t| matches!(t, MediaStreamTrack::Video(_)) == (kind == "video"))
            })
            .filter(|t| {
                let now = t.current_direction();
                matches!(
                    now,
                    Some(RtpTransceiverDirection::SendRecv | RtpTransceiverDirection::RecvOnly)
                )
            })
            .count()
    }

    /// A picture taken from now on.
    fn fresh(&mut self) -> bool {
        self.pictures.as_mut().is_some_and(|p| p.try_recv().is_ok())
    }

    fn ended(&mut self) -> bool {
        use tokio::sync::mpsc::error::TryRecvError::Disconnected;
        self.pictures
            .as_mut()
            .is_some_and(|p| matches!(p.try_recv(), Err(Disconnected)))
    }
}

/// A web friend's camera sits in the slot ours (or our share) made. Ours going off leaves theirs on and is over at
/// their end; ours comes back; and theirs going off (`remove_track`, as the web does) is over at ours.
#[test]
fn a_web_friends_camera_in_our_slot_outlasts_ours() {
    let _one = one_at_a_time();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    for kind in [VideoKind::Camera, VideoKind::Screen] {
        let stop = Arc::new(AtomicBool::new(false));
        let mut web = WebFriend::new(1, &stop);
        let ours = VideoFeed::default();
        frames(ours.clone(), kind == VideoKind::Screen, Arc::clone(&stop));
        let send = |on: bool| Input::Video {
            kind,
            send: on.then(|| VideoSend {
                feed: ours.clone(),
                bitrate: 2_000_000,
                fps: 30,
            }),
        };
        runtime.block_on(async {
            web.calls.send(send(true)).unwrap();
            web.calls.send(Input::Members(vec![MemberId(2)])).unwrap();
            web.until(20, "our video at theirs", |w| w.receives() == 1).await;

            let slots = web.pc.transceivers().len();
            let sender = web.camera(&stop);
            assert_eq!(web.pc.transceivers().len(), slots, "it takes our slot");
            web.offer().await;
            web.until(20, "their camera at ours", WebFriend::fresh).await;
            assert_eq!(web.receives(), 1, "both in one slot");

            web.calls.send(send(false)).unwrap();
            web.until(10, "ours over at theirs", |w| w.receives() == 0).await;
            let settled = Instant::now() + Duration::from_millis(500);
            web.until(5, "a moment", |w| {
                w.fresh();
                Instant::now() > settled
            })
            .await;
            web.until(10, "theirs goes on", WebFriend::fresh).await;

            web.calls.send(send(true)).unwrap();
            web.until(10, "ours back at theirs", |w| w.receives() == 1).await;
            web.until(10, "theirs still on", WebFriend::fresh).await;

            web.pc.remove_track(sender).unwrap();
            web.offer().await;
            web.until(10, "theirs over at ours", WebFriend::ended).await;
            assert_eq!(web.receives(), 1, "ours stays");
            stop.store(true, Ordering::Relaxed);
            web.pc.close();
            web.calls.close().await;
        });
    }
}

/// A web friend's camera that went on and off leaves its slot behind, inactive: ours (or our share) coming on after it
/// still arrives, and so does theirs again.
#[test]
fn ours_comes_on_after_a_web_friends_camera_went_off() {
    let _one = one_at_a_time();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    for kind in [VideoKind::Camera, VideoKind::Screen] {
        let stop = Arc::new(AtomicBool::new(false));
        let mut web = WebFriend::new(1, &stop);
        let ours = VideoFeed::default();
        frames(ours.clone(), kind == VideoKind::Screen, Arc::clone(&stop));
        runtime.block_on(async {
            web.calls.send(Input::Members(vec![MemberId(2)])).unwrap();
            web.until(20, "the call", WebFriend::connected).await;
            let sender = web.camera(&stop);
            web.offer().await;
            web.until(20, "their camera at ours", WebFriend::fresh).await;
            web.pc.remove_track(sender).unwrap();
            web.offer().await;
            web.until(10, "theirs over at ours", WebFriend::ended).await;

            let feed = ours.clone();
            let send = Some(VideoSend {
                feed,
                bitrate: 2_000_000,
                fps: 30,
            });
            web.calls.send(Input::Video { kind, send }).unwrap();
            web.until(10, "ours at theirs", |w| w.receives() == 1).await;
            web.camera(&stop);
            web.offer().await;
            web.until(10, "theirs again at ours", WebFriend::fresh).await;
            assert_eq!(web.resets, 0, "in the same call");
            stop.store(true, Ordering::Relaxed);
            web.pc.close();
            web.calls.close().await;
        });
    }
}

/// libwebrtc takes no description after one it failed to apply: the call starts over, whichever end began it, and
/// carries on.
#[test]
fn a_call_that_takes_no_more_descriptions_starts_over() {
    let _one = one_at_a_time();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    for me in [1, 3] {
        let stop = Arc::new(AtomicBool::new(false));
        let mut web = WebFriend::new(me, &stop);
        let feed = VideoFeed::default();
        frames(feed.clone(), false, Arc::clone(&stop));
        runtime.block_on(async {
            web.calls.send(Input::Members(vec![MemberId(2)])).unwrap();
            if me > 2 {
                web.camera(&stop); // theirs to start, with something to offer
                web.offer().await;
            }
            web.until(20, "the call", WebFriend::connected).await;
            let settled = Instant::now() + Duration::from_millis(500);
            web.until(5, "ours connected too", |_| Instant::now() > settled).await;

            let good = web.pc.create_offer(OfferOptions::default()).await.unwrap().to_string();
            let short = |l: &str| {
                if l.starts_with("a=ice-ufrag:") {
                    "a=ice-ufrag:ab"
                } else {
                    l
                }
                .to_owned()
            };
            let sdp = good.split("\r\n").map(short).collect::<Vec<_>>().join("\r\n");
            let kind = "offer".into();
            let description = SessionDescription { kind, sdp };
            web.tell(Signal::Description { description });
            web.until(10, "a new call", |w| w.resets == 1).await;
            web.until(20, "it connects", WebFriend::connected).await;

            let send = Some(VideoSend {
                feed,
                bitrate: 2_000_000,
                fps: 30,
            });
            let kind = VideoKind::Camera;
            web.calls.send(Input::Video { kind, send }).unwrap();
            web.until(10, "our camera at theirs", |w| w.receives() == 1).await;
            assert_eq!(web.resets, 1, "once");
            stop.store(true, Ordering::Relaxed);
            web.pc.close();
            web.calls.close().await;
        });
    }
}

/// Our camera, pushing frames.
fn our_camera(feed: &VideoFeed, on: bool) -> Input {
    let feed = feed.clone();
    let send = on.then(|| VideoSend {
        feed,
        bitrate: 2_000_000,
        fps: 30,
    });
    let kind = VideoKind::Camera;
    Input::Video { kind, send }
}

/// A call today's app started (it's the lower id), connected and quiet.
async fn called_by_theirs(web: &mut WebFriend) {
    web.voice("their-voice");
    web.calls.send(Input::Members(vec![MemberId(2)])).unwrap();
    web.offer().await;
    web.until(20, "the call", WebFriend::connected).await;
    moment(web, 500).await;
}

async fn moment(web: &mut WebFriend, ms: u64) {
    let settled = Instant::now() + Duration::from_millis(ms);
    web.until(30, "a moment", |w| {
        w.fresh();
        Instant::now() > settled
    })
    .await;
}

/// #1589: today's app never sends a lost offer again, and takes no offer of ours while it waits for the answer. When we
/// hear the room is back, or our own offer goes unanswered, it's told to take its offer back (`rollback`), and makes it
/// again.
#[test]
fn todays_apps_lost_offer_is_made_again() {
    let _one = one_at_a_time();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    // whether the room says everyone is back; without it, our camera coming on is what goes unanswered
    for told in [true, false] {
        let stop = Arc::new(AtomicBool::new(false));
        let mut web = WebFriend::new(3, &stop);
        let ours = VideoFeed::default();
        frames(ours.clone(), false, Arc::clone(&stop));
        runtime.block_on(async {
            called_by_theirs(&mut web).await;
            web.camera(&stop);
            drop(web.make_offer().await); // lost
            if told {
                web.calls.send(Input::Resend).unwrap();
            } else {
                web.calls.send(our_camera(&ours, true)).unwrap();
            }
            web.until(30, "their camera at ours", WebFriend::fresh).await;
            if !told {
                web.until(20, "ours at theirs", |w| w.receives() >= 1).await;
            }
            assert_eq!(web.resets, 0, "in the same call");
            stop.store(true, Ordering::Relaxed);
            web.pc.close();
            web.calls.close().await;
        });
    }
}

/// An offer of theirs that was only slow is taken back too when the room says everyone is back: theirs makes it again,
/// and the late one does no harm.
#[test]
fn todays_apps_slow_offer_survives_being_taken_back() {
    let _one = one_at_a_time();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let stop = Arc::new(AtomicBool::new(false));
    let mut web = WebFriend::new(3, &stop);
    runtime.block_on(async {
        called_by_theirs(&mut web).await;
        web.camera(&stop);
        let slow = web.make_offer().await;
        web.calls.send(Input::Resend).unwrap();
        web.describe("offer", &slow);
        web.until(30, "their camera at ours", WebFriend::fresh).await;
        moment(&mut web, 3000).await;
        web.until(5, "theirs still on", WebFriend::fresh).await;
        assert_eq!(web.pc.signaling_state(), SignalingState::Stable);
        assert_eq!(web.resets, 0, "in the same call");
        stop.store(true, Ordering::Relaxed);
        web.pc.close();
        web.calls.close().await;
    });
}

/// #1589: today's app stops the whole slot when its camera goes off (`stopSenders`), ours in it too.
#[test]
fn todays_app_turning_its_camera_off_leaves_ours() {
    let _one = one_at_a_time();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    for (me, camera) in [(1, true), (3, true), (1, false), (3, false)] {
        let stop = Arc::new(AtomicBool::new(false));
        let mut web = WebFriend::new(me, &stop);
        let ours = VideoFeed::default();
        frames(ours.clone(), false, Arc::clone(&stop));
        let (bus, instrument) = RingBuffer::new(FRAME * CHANNELS * 10);
        tone(bus, 660.0, Arc::clone(&stop));
        runtime.block_on(async {
            if me > 2 {
                called_by_theirs(&mut web).await;
            } else {
                web.calls.send(Input::Members(vec![MemberId(2)])).unwrap();
                web.until(20, "the call", WebFriend::connected).await;
                web.voice("their-voice"); // as a real one: its mic sits in our voice's slot
                web.offer().await;
                moment(&mut web, 500).await;
            }
            // our camera, or our instrument: the second of its kind that we send
            let (ours, kind, want) = if camera {
                (our_camera(&ours, true), "video", 1)
            } else {
                (Input::Instrument(Box::new(instrument)), "audio", 2)
            };
            web.calls.send(ours).unwrap();
            web.until(20, "ours at theirs", |w| w.hears(kind) == want).await;
            moment(&mut web, 500).await;
            let slots = web.pc.transceivers().len();
            // their camera, or their share's sound
            let id = if camera {
                web.camera(&stop).track().unwrap().id()
            } else {
                let sound = web.voice("their-share");
                sound.track().unwrap().id()
            };
            assert_eq!(web.pc.transceivers().len(), slots, "it takes our slot");
            web.offer().await;
            moment(&mut web, 2000).await;

            let theirs = web.pc.transceivers();
            let shared = theirs.iter().find(|t| t.sender().track().is_some_and(|t| t.id() == id));
            shared.unwrap().stop().unwrap();
            web.offer().await;
            moment(&mut web, 3000).await;
            let case = format!("ours still at theirs (we are {me}, camera {camera})");
            web.until(10, &case, |w| w.hears(kind) == want).await;
            stop.store(true, Ordering::Relaxed);
            web.pc.close();
            web.calls.close().await;
        });
    }
}
