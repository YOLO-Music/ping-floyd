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

    fn set_bypass(&mut self, on: bool) {
        self.inner.set_bypass(on);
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

/// Frames of dry input a plug-in insert keeps for its bypass (341 ms at 48 kHz; 128 KiB per insert, allocated at load).
/// shortcut: a latency the plug-in raises past this after load is bypassed with this much delay while the
/// compensation uses the full figure; upgrade (re-place the insert with a bigger ring) if a plug-in ever does.
const RING: usize = 16_384;

/// A plug-in's processor. `token` tells the engine when this is gone, so it can release the instance after it
/// (the processor must go first); `latency` is the instance's, which the engine updates when the plug-in says it
/// changed; fields drop in order.
pub(crate) struct PluginInsert<P> {
    processor: P,
    latency: Arc<AtomicUsize>,
    /// The block's input, copied out so the plug-in writes the block in place.
    scratch: Vec<f32>,
    /// The dry input (left then right), fed every block so a soft bypass is seamless, read `latency` behind.
    ring: Vec<f32>,
    pos: usize,
    bypassed: bool,
    _token: Arc<()>,
}

impl<P> PluginInsert<P> {
    pub(crate) fn new(processor: P, latency: Arc<AtomicUsize>, token: Arc<()>) -> Self {
        Self {
            processor,
            scratch: vec![0.0; 2 * BLOCK],
            ring: vec![0.0; 2 * RING.max(latency.load(Relaxed) + 1)],
            latency,
            pos: 0,
            bypassed: false,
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
        let mut outs = [l, r];
        let _ = self.processor.run(&[&l_in[..n], &r_in[..n]], &mut outs);
        // Soft bypass (pf_audio::Insert): the plug-in still ran, so its tails die out, but the block is the dry
        // input delayed by the plug-in's latency, so bypassing never moves the strip's timing. The latency can
        // change at run time (the plug-in's restart flags), so the ring is read `lat` behind where it's written.
        let [l, r] = outs;
        let cap = self.ring.len() / 2;
        let lat = self.latency.load(Relaxed).min(cap - 1);
        for i in 0..n {
            self.ring[self.pos] = l_in[i];
            self.ring[cap + self.pos] = r_in[i];
            let k = (self.pos + cap - lat) % cap;
            if self.bypassed {
                l[i] = self.ring[k];
                r[i] = self.ring[cap + k];
            }
            self.pos = (self.pos + 1) % cap;
        }
    }

    fn latency_frames(&self) -> usize {
        self.latency.load(Relaxed)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A plug-in that writes -1 everywhere.
    struct Minus;
    impl Run for Minus {
        fn run(&mut self, _: &[&[f32]], output: &mut [&mut [f32]]) -> Result<(), pf_plugins::Error> {
            for c in output.iter_mut() {
                c.fill(-1.0);
            }
            Ok(())
        }
    }

    fn block(insert: &mut PluginInsert<Minus>, from: f32) -> [Vec<f32>; 2] {
        let mut data: Vec<f32> = (0..8)
            .map(|i| from + i as f32)
            .chain((0..8).map(|i| 100.0 + from + i as f32))
            .collect();
        let mut planar = Planar::try_new(&mut data, 8).unwrap();
        assert_no_alloc::assert_no_alloc(|| insert.process(&mut planar));
        [data[..8].to_vec(), data[8..].to_vec()]
    }

    #[test]
    fn a_bypassed_plugin_passes_its_input_delayed_by_its_latency_even_after_it_changes() {
        let latency = Arc::new(AtomicUsize::new(3));
        let mut insert = PluginInsert::new(Minus, Arc::clone(&latency), Arc::new(()));
        assert_eq!(block(&mut insert, 1.0)[0], [-1.0; 8], "on: the plug-in's output");
        insert.set_bypass(true);
        let [l, r] = block(&mut insert, 9.0);
        assert_eq!(
            l,
            [6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0],
            "3 frames late, fed while it was on too"
        );
        assert_eq!(r[0], 106.0);
        latency.store(0, Relaxed);
        assert_eq!(block(&mut insert, 17.0)[0][0], 17.0, "no latency: dry as it comes");
        latency.store(5, Relaxed);
        assert_eq!(block(&mut insert, 25.0)[0][0], 20.0, "the plug-in's new latency");
        assert_eq!(insert.latency_frames(), 5);
    }
}
