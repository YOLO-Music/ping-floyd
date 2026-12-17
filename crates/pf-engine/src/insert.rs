//! What the engine puts in a slot: a hosted plug-in's processor as a pf-audio [`Insert`], wrapped so the crash
//! marker in shared memory names the slot while it runs.

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::{Relaxed, Release};

use pf_audio::{Insert, Planar};
use pf_plugins::Processor;

use crate::os::Mapping;

/// The most frames an insert is handed at once: pf-audio's largest block (2,048 once #944's device periods land).
pub(crate) const BLOCK: usize = 2_048;

/// Any insert, with the crash marker set around each call into it.
pub(crate) struct Marked {
    pub(crate) inner: Box<dyn Insert>,
    pub(crate) shared: Arc<Mapping>,
    pub(crate) tag: u32,
}

impl Insert for Marked {
    fn process(&mut self, audio: &mut Planar<'_>) {
        self.shared.running.store(self.tag, Release);
        self.inner.process(audio);
        self.shared.running.store(0, Release);
    }

    fn latency_frames(&self) -> usize {
        self.inner.latency_frames()
    }

    fn reset(&mut self) {
        self.inner.reset();
    }
}

/// A hosted plug-in's processor for the audio thread: VST3's or an Audio Unit's, which both give finite output (a
/// failed block is silence).
pub(crate) trait Run: Send {
    fn run(&mut self, input: &[&[f32]], output: &mut [&mut [f32]]) -> Result<(), pf_plugins::Error>;
}

impl Run for Processor {
    fn run(&mut self, input: &[&[f32]], output: &mut [&mut [f32]]) -> Result<(), pf_plugins::Error> {
        self.process(input, output)
    }
}

#[cfg(target_os = "macos")]
impl Run for pf_plugins::mac::AuProcessor {
    fn run(&mut self, input: &[&[f32]], output: &mut [&mut [f32]]) -> Result<(), pf_plugins::Error> {
        self.process(input, output)
    }
}

/// A plug-in's processor. `token` tells the engine when this is gone, so it can release the instance after it
/// (the processor must go first); `latency` is the instance's, which the engine updates when the plug-in says it
/// changed; fields drop in order.
pub(crate) struct PluginInsert<P> {
    processor: P,
    latency: Arc<AtomicUsize>,
    /// The block's input, copied out so the plug-in writes the block in place.
    scratch: Vec<f32>,
    _token: Arc<()>,
}

impl<P> PluginInsert<P> {
    pub(crate) fn new(processor: P, latency: Arc<AtomicUsize>, token: Arc<()>) -> Self {
        Self {
            processor,
            latency,
            scratch: vec![0.0; 2 * BLOCK],
            _token: token,
        }
    }
}

impl<P: Run> Insert for PluginInsert<P> {
    fn process(&mut self, audio: &mut Planar<'_>) {
        let n = audio.frames();
        if n > BLOCK {
            return; // can't happen with pf-audio's blocks; passes the audio through rather than overrun
        }
        let (l_in, r_in) = self.scratch.split_at_mut(BLOCK);
        let mut channels = audio.channels_mut();
        let (Some(l), Some(r)) = (channels.next(), channels.next()) else {
            return;
        };
        l_in[..n].copy_from_slice(l);
        r_in[..n].copy_from_slice(r);
        // An error leaves what the plug-in wrote; nothing to log from here (ADR-032).
        let _ = self.processor.run(&[&l_in[..n], &r_in[..n]], &mut [l, r]);
    }

    fn latency_frames(&self) -> usize {
        self.latency.load(Relaxed)
    }
}

/// Test-only: takes the engine process down from inside the audio callback, as a crashing plug-in would.
pub(crate) struct TestAbort;

impl Insert for TestAbort {
    fn process(&mut self, _audio: &mut Planar<'_>) {
        std::process::abort();
    }
}
