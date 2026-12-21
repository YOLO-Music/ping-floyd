//! The call thread: every 10 ms it pops whole frames from the engine's call buses and hands them to WebRTC.
//!
//! `capture_frame` takes a mutex and runs the send path (spike M0a: up to 430 µs), so it never runs in the audio
//! callback; and waking this thread from the callback costs a syscall (`unpark`: up to 35 µs at p99.9), so it
//! keeps its own 10 ms tick instead (ADR-014).

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use libwebrtc::audio_source::native::NativeAudioSource;
use libwebrtc::prelude::AudioFrame;
use tokio::runtime::Handle;

use super::aec::Aec;
use crate::Source;
use crate::frame::{CHANNELS, FRAME, SAMPLES, pop_frame};

const TICK: Duration = Duration::from_millis(10);

/// What the call thread reads and where it sends it.
pub(crate) struct Send {
    pub(crate) voice: Box<dyn Source>,
    pub(crate) voice_source: NativeAudioSource,
    pub(crate) reference: Option<Box<dyn Source>>,
    /// On in voice mode: echo cancelling on the voice track.
    pub(crate) aec: Arc<AtomicBool>,
    /// The instrument bus and its source, once there is one.
    pub(crate) instrument: Receiver<(Box<dyn Source>, NativeAudioSource)>,
    /// The share's sound and its source while it's sent (`None` stops it).
    pub(crate) share: Receiver<Option<(Box<dyn Source>, NativeAudioSource)>>,
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) runtime: Handle,
}

pub(crate) fn spawn(send: Send) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("pf-call".into())
        .spawn(move || run(send))
}

fn run(mut s: Send) {
    // made here: the APM isn't Send
    let mut aec = Aec::new(s.reference.take());
    let mut instrument = None;
    let mut share = None;
    let mut frame = [0i16; SAMPLES];
    let mut next = Instant::now();
    while !s.stop.load(Ordering::Relaxed) {
        next += TICK;
        match next.checked_duration_since(Instant::now()) {
            Some(wait) => std::thread::sleep(wait),
            None if next.elapsed() > 10 * TICK => next = Instant::now(), // slept through a stall: don't race to catch up
            None => {}
        }
        if let Ok(g) = s.instrument.try_recv() {
            instrument = Some(g);
        }
        while let Ok(next) = s.share.try_recv() {
            share = next;
        }
        let on = s.aec.load(Ordering::Relaxed);
        aec.render(on);
        while pop_frame(&mut *s.voice, &mut frame) {
            aec.process(&mut frame, on);
            s.voice.sent(&frame);
            capture(&s.runtime, &s.voice_source, &frame);
        }
        for (ring, source) in instrument.iter_mut().chain(share.iter_mut()) {
            while pop_frame(&mut **ring, &mut frame) {
                ring.sent(&frame);
                capture(&s.runtime, source, &frame);
            }
        }
    }
}

fn capture(runtime: &Handle, source: &NativeAudioSource, data: &[i16; SAMPLES]) {
    let frame = AudioFrame {
        data: Cow::Borrowed(data),
        sample_rate: 48_000,
        num_channels: CHANNELS as u32,
        samples_per_channel: FRAME as u32,
    };
    // direct mode (queue_size_ms 0): the future completes at once
    if let Err(e) = runtime.block_on(source.capture_frame(&frame)) {
        tracing::warn!("capture_frame: {e}");
    }
}
