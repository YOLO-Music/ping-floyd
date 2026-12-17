//! What the engine puts in a slot: a plug-in instance (on the main thread) whose processor runs as a pf-audio
//! [`Insert`], wrapped so the crash marker in shared memory names the instance while it runs.

use std::sync::Arc;
use std::sync::atomic::Ordering::Release;

use pf_audio::{Insert, Planar, SampleRate};
use pf_plugins::{Plugin, Processor};

use crate::os::Mapping;

/// The most frames an insert is handed at once: pf-audio's largest block.
pub(crate) const BLOCK: usize = pf_audio::MAX_BLOCK;

/// A plug-in instance on the engine's main thread: VST3 (or, under `--test-inserts`, a stand-in that misbehaves
/// on cue).
pub(crate) trait Instance {
    /// A processor for the audio thread, holding `token` (the last one must be back first).
    fn activate(&mut self, token: Arc<()>) -> Result<Box<dyn Insert>, String>;
    /// It asked to be set up again (its latency or buses changed) since the last look.
    fn needs_reactivation(&mut self) -> bool;
    /// Its state, component then controller bytes, if it keeps one.
    fn state(&self) -> Option<(Vec<u8>, Vec<u8>)>;
    /// Opens its editor window.
    fn open_editor(&mut self, title: &str) -> Result<(), String>;
}

/// A VST3 plug-in.
pub(crate) struct Vst3(pub(crate) Plugin);

impl Instance for Vst3 {
    fn activate(&mut self, token: Arc<()>) -> Result<Box<dyn Insert>, String> {
        let processor = self
            .0
            .activate(f64::from(SampleRate::ENGINE.0), BLOCK)
            .map_err(|e| e.to_string())?;
        let latency = self.0.latency_frames() as usize;
        Ok(Box::new(PluginInsert::new(processor, latency, token)))
    }

    fn needs_reactivation(&mut self) -> bool {
        self.0.take_restart_flags().needs_reactivation()
    }

    fn state(&self) -> Option<(Vec<u8>, Vec<u8>)> {
        self.0.state().ok().map(|s| (s.component, s.controller))
    }

    fn open_editor(&mut self, title: &str) -> Result<(), String> {
        self.0.open_editor(title).map_err(|e| e.to_string())
    }
}

/// Any insert, with the crash marker set around each call into it.
pub(crate) struct Marked {
    pub(crate) inner: Box<dyn Insert>,
    pub(crate) shared: Arc<Mapping>,
    /// The instance's id in `last-plugins.json`.
    pub(crate) id: u32,
}

impl Insert for Marked {
    fn process(&mut self, audio: &mut Planar<'_>) {
        self.shared.running.store(self.id, Release);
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

/// A VST3 plug-in's processor. `token` tells the engine when this is gone, so it can release (or re-activate)
/// the `Plugin` after it (the processor must go first); fields drop in order.
pub(crate) struct PluginInsert {
    processor: Processor,
    /// The block's input, copied out so the plug-in writes the block in place.
    scratch: Vec<f32>,
    dry: DryDelay,
    _token: Arc<()>,
}

impl PluginInsert {
    pub(crate) fn new(processor: Processor, latency: usize, token: Arc<()>) -> Self {
        Self {
            processor,
            scratch: vec![0.0; 2 * BLOCK],
            dry: DryDelay::new(latency),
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
        let [l, r] = outs;
        self.dry.run([&l_in[..n], &r_in[..n]], [l, r]);
    }

    fn latency_frames(&self) -> usize {
        self.dry.latency
    }

    fn set_bypass(&mut self, on: bool) {
        self.dry.bypassed = on;
    }

    fn reset(&mut self) {
        self.dry.reset();
    }
}

/// The soft bypass (pf-audio's `Insert`): the plug-in still runs, so its tails die out, but the block is the dry
/// input delayed by the plug-in's latency, so bypassing never moves the strip's timing. Fed every block.
pub(crate) struct DryDelay {
    /// Left then right, `latency` frames each.
    ring: Vec<f32>,
    pos: usize,
    latency: usize,
    bypassed: bool,
}

impl DryDelay {
    pub(crate) fn new(latency: usize) -> Self {
        Self {
            ring: vec![0.0; 2 * latency],
            pos: 0,
            latency,
            bypassed: false,
        }
    }

    /// Feeds the dry `input`; when bypassed, writes it `latency` frames late over `output`.
    fn run(&mut self, input: [&[f32]; 2], output: [&mut [f32]; 2]) {
        let lat = self.latency;
        let [l_in, r_in] = input;
        let [l, r] = output;
        for i in 0..l_in.len().min(r_in.len()).min(l.len()).min(r.len()) {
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

    fn reset(&mut self) {
        self.ring.fill(0.0);
        self.pos = 0;
    }
}

/// Holds a slot silent while its plug-in is set up again (a latency change): a host's usual brief dropout,
/// never the dry signal flashing through an amp's slot.
pub(crate) struct Silent;

impl Insert for Silent {
    fn process(&mut self, audio: &mut Planar<'_>) {
        for c in audio.channels_mut() {
            c.fill(0.0);
        }
    }

    fn set_bypass(&mut self, _: bool) {}
}

/// Test-only: takes the engine process down from inside the audio callback, as a crashing plug-in would.
pub(crate) struct TestAbort;

impl Insert for TestAbort {
    fn process(&mut self, _audio: &mut Planar<'_>) {
        std::process::abort();
    }

    fn set_bypass(&mut self, _: bool) {}
}

/// The bundle path that makes a test instance under `--test-inserts`; its class says how it misbehaves.
pub(crate) const TEST_BUNDLE: &str = "pf-engine:test";

/// Test-only stand-ins for plug-ins that misbehave, picked by class.
pub(crate) struct TestInstance {
    class: String,
    latency: u32,
    asked: bool,
}

impl TestInstance {
    /// Loads one; some misbehave right here, as a plug-in's load would.
    pub(crate) fn load(class: &str, component: &[u8]) -> Result<Self, String> {
        match class {
            "abort-load" => std::process::abort(),
            "print" => {
                // A chatty plug-in: far more than a pipe holds, on both streams.
                let line = "plug-in says: loading presets, scanning models, checking licence ...\n";
                for _ in 0..4_000 {
                    print!("{line}");
                    eprint!("{line}");
                }
            }
            "abort" | "latency" | "hang-audio" | "hang-editor" | "modal" => {}
            _ => return Err(format!("no test plug-in {class}")),
        }
        let latency = component.get(..4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        Ok(Self {
            class: class.into(),
            latency,
            asked: false,
        })
    }
}

impl Instance for TestInstance {
    fn activate(&mut self, token: Arc<()>) -> Result<Box<dyn Insert>, String> {
        Ok(match self.class.as_str() {
            "abort" => Box::new(TestAbort),
            "hang-audio" => Box::new(TestHang),
            _ => Box::new(TestPass {
                latency: self.latency as usize,
                _token: token,
            }),
        })
    }

    fn needs_reactivation(&mut self) -> bool {
        std::mem::take(&mut self.asked)
    }

    fn state(&self) -> Option<(Vec<u8>, Vec<u8>)> {
        (self.class == "latency").then(|| (self.latency.to_le_bytes().to_vec(), Vec::new()))
    }

    fn open_editor(&mut self, _title: &str) -> Result<(), String> {
        match self.class.as_str() {
            // a knob turned in its editor: lookahead on, so its latency and state change
            "latency" => {
                self.latency += 64;
                self.asked = true;
            }
            "hang-editor" => loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
            },
            "modal" => crate::os::test_modal_loop_soon(std::time::Duration::from_millis(1_500)),
            _ => {}
        }
        Ok(())
    }
}

/// Test-only: passes audio through, reporting a latency.
struct TestPass {
    latency: usize,
    _token: Arc<()>,
}

impl Insert for TestPass {
    fn process(&mut self, _audio: &mut Planar<'_>) {}

    fn latency_frames(&self) -> usize {
        self.latency
    }

    fn set_bypass(&mut self, _: bool) {}
}

/// Test-only: a plug-in deadlocked in its processing.
struct TestHang;

impl Insert for TestHang {
    fn process(&mut self, _audio: &mut Planar<'_>) {
        loop {
            std::thread::park();
        }
    }

    fn set_bypass(&mut self, _: bool) {}
}

#[cfg(test)]
#[allow(clippy::float_cmp)] // exact values are the point
mod tests {
    use assert_no_alloc::assert_no_alloc;

    use super::DryDelay;

    #[test]
    fn the_soft_bypass_delays_the_dry_input_by_the_latency_across_blocks_without_allocating() {
        let mut dry = DryDelay::new(3);
        dry.bypassed = true;
        let input: Vec<f32> = (1..=10).map(|i| i as f32).collect();
        let mut got = Vec::new();
        // uneven blocks, as a device's period split by pf-audio's 2,048 would give
        for chunk in [&input[..4], &input[4..5], &input[5..]] {
            let (mut l, mut r) = (vec![9.0; chunk.len()], vec![9.0; chunk.len()]);
            assert_no_alloc(|| dry.run([chunk, chunk], [&mut l, &mut r]));
            assert_eq!(l, r);
            got.extend(l);
        }
        assert_eq!(got, [0.0, 0.0, 0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0]);

        dry.bypassed = false;
        let mut l = [9.0; 2];
        let mut r = [9.0; 2];
        dry.run([&[1.0, 1.0], &[1.0, 1.0]], [&mut l, &mut r]);
        assert_eq!(l, [9.0; 2], "not bypassed: the plug-in's output stays");
    }
}
