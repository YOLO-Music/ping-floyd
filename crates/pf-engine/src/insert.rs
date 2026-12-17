//! What the engine puts in a slot: a hosted plug-in's processor as a pf-audio [`Insert`], wrapped so the crash
//! marker in shared memory names the slot while it runs.

use std::sync::Arc;
use std::sync::atomic::Ordering::Release;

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

    fn set_bypass(&mut self, on: bool) {
        self.inner.set_bypass(on);
    }

    fn reset(&mut self) {
        self.inner.reset();
    }
}

/// A VST3 plug-in's processor. `token` tells the engine when this is gone, so it can release the `Plugin`
/// after it (the processor must go first); fields drop in order.
pub(crate) struct PluginInsert {
    processor: Processor,
    latency: usize,
    /// The block's input, copied out so the plug-in writes the block in place.
    scratch: Vec<f32>,
    /// The dry input delayed by `latency` (left then right), fed every block so a soft bypass is seamless.
    ring: Vec<f32>,
    pos: usize,
    bypassed: bool,
    _token: Arc<()>,
}

impl PluginInsert {
    pub(crate) fn new(processor: Processor, latency: usize, token: Arc<()>) -> Self {
        Self {
            processor,
            latency,
            scratch: vec![0.0; 2 * BLOCK],
            ring: vec![0.0; 2 * latency],
            pos: 0,
            bypassed: false,
            _token: token,
        }
    }
}

impl Insert for PluginInsert {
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
        let mut outs = [l, r];
        let _ = self.processor.process(&[&l_in[..n], &r_in[..n]], &mut outs);
        // Soft bypass (pf_audio::Insert): the plug-in still ran, so its tails die out, but the block is the dry
        // input delayed by the plug-in's latency, so bypassing never moves the strip's timing.
        let [l, r] = outs;
        let lat = self.latency;
        for i in 0..n {
            let (dl, dr) = if lat == 0 {
                (l_in[i], r_in[i])
            } else {
                let out = (self.ring[self.pos], self.ring[lat + self.pos]);
                self.ring[self.pos] = l_in[i];
                self.ring[lat + self.pos] = r_in[i];
                self.pos = (self.pos + 1) % lat;
                out
            };
            if self.bypassed {
                l[i] = dl;
                r[i] = dr;
            }
        }
    }

    fn latency_frames(&self) -> usize {
        self.latency
    }

    fn set_bypass(&mut self, on: bool) {
        self.bypassed = on;
    }

    fn reset(&mut self) {
        self.ring.fill(0.0);
        self.pos = 0;
    }
}

/// Test-only: takes the engine process down from inside the audio callback, as a crashing plug-in would.
pub(crate) struct TestAbort;

impl Insert for TestAbort {
    fn process(&mut self, _audio: &mut Planar<'_>) {
        std::process::abort();
    }

    fn set_bypass(&mut self, _: bool) {}
}
