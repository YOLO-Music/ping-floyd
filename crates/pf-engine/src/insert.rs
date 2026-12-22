//! What the engine puts in a slot: a plug-in instance (on the main thread) whose processor runs as a pf-audio
//! [`Insert`], wrapped so the crash marker in shared memory names the instance while it runs.

use std::sync::Arc;
use std::sync::atomic::Ordering::{Relaxed, Release};
use std::sync::atomic::{AtomicU64, AtomicUsize};

use pf_audio::{Insert, Planar, SampleRate};
use pf_plugins::{Plugin, PluginState, Processor};

use crate::instrument::{Seated, TestLoads, TestSynth};
use crate::jam::Seat;
use crate::os::Mapping;

/// The most frames an insert is handed at once: pf-audio's largest block.
pub(crate) const BLOCK: usize = pf_audio::MAX_BLOCK;

/// A plug-in instance on the engine's main thread (VST3, an Audio Unit on the Mac, or under `--test-inserts` a
/// stand-in that misbehaves on cue). Every call is on the main thread, between its message pumps: JUCE plug-ins
/// answer `state()` only there.
pub(crate) trait Instance {
    /// A processor for the audio thread, holding `token` (the last one must be back first).
    fn activate(&mut self, token: Arc<()>) -> Result<Box<dyn Insert>, String>;
    /// Tells it that it renders a file from its next `activate`, not live (VST3 has a mode for it).
    fn offline(&mut self) {}
    /// It's an instrument: from its next `activate` it plays the notes of `seat`. An error if it can't.
    fn plays(&mut self, _seat: Seat) -> Result<(), String> {
        Err("it isn't an instrument".into())
    }
    /// It asked to be set up again (its latency or buses changed) since the last look.
    fn needs_reactivation(&mut self) -> bool;
    /// Blocks its processors put out as silence because the plug-in failed, since it loaded.
    fn silenced_blocks(&self) -> u64;
    /// Its state, if it keeps one.
    fn state(&self) -> Option<PluginState>;
    /// Opens its editor window.
    fn open_editor(&mut self, title: &str) -> Result<(), String>;
}

/// A processor's insert, its latency as the instance reports it now.
fn insert<P: Run + 'static>(processor: P, latency: u32, token: Arc<()>, silenced: &Arc<AtomicU64>) -> Box<dyn Insert> {
    let mut insert = PluginInsert::new(processor, Arc::new(AtomicUsize::new(latency as usize)), token);
    insert.silenced = Arc::clone(silenced);
    Box::new(insert)
}

/// A VST3 plug-in, its [`Instance::silenced_blocks`], and an instrument's notes.
pub(crate) struct Vst3(pub(crate) Plugin, pub(crate) Arc<AtomicU64>, pub(crate) Option<Seat>);

impl Instance for Vst3 {
    fn offline(&mut self) {
        self.0.offline();
    }

    fn plays(&mut self, seat: Seat) -> Result<(), String> {
        self.0.play_notes().map_err(|e| e.to_string())?;
        self.2 = Some(seat);
        Ok(())
    }

    fn activate(&mut self, token: Arc<()>) -> Result<Box<dyn Insert>, String> {
        let processor = self
            .0
            .activate(f64::from(SampleRate::ENGINE.0), BLOCK)
            .map_err(|e| e.to_string())?;
        let latency = self.0.latency_frames();
        Ok(match &self.2 {
            Some(seat) => insert(Seated::new(processor, seat.clone()), latency, token, &self.1),
            None => insert(processor, latency, token, &self.1),
        })
    }

    fn needs_reactivation(&mut self) -> bool {
        self.0.take_restart_flags().needs_reactivation()
    }

    fn silenced_blocks(&self) -> u64 {
        self.1.load(Relaxed)
    }

    fn state(&self) -> Option<PluginState> {
        self.0.state().ok()
    }

    fn open_editor(&mut self, title: &str) -> Result<(), String> {
        self.0.open_editor(title).map_err(|e| e.to_string())
    }
}

/// An Audio Unit (Mac).
#[cfg(target_os = "macos")]
pub(crate) struct Au(pub(crate) pf_plugins::mac::AuPlugin, pub(crate) Arc<AtomicU64>);

#[cfg(target_os = "macos")]
impl Instance for Au {
    fn activate(&mut self, token: Arc<()>) -> Result<Box<dyn Insert>, String> {
        let processor = self
            .0
            .activate(f64::from(SampleRate::ENGINE.0), BLOCK)
            .map_err(|e| e.to_string())?;
        Ok(insert(processor, self.0.latency_frames(), token, &self.1))
    }

    fn needs_reactivation(&mut self) -> bool {
        self.0.take_restart_flags().needs_reactivation()
    }

    fn silenced_blocks(&self) -> u64 {
        self.1.load(Relaxed)
    }

    fn state(&self) -> Option<PluginState> {
        self.0.state().ok()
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

/// A hosted plug-in's processor for the audio thread: VST3's or an Audio Unit's, which both give finite output (a
/// failed block is silence).
pub(crate) trait Run: Send {
    fn run(&mut self, input: &[&[f32]], output: &mut [&mut [f32]]) -> Result<(), pf_plugins::Error>;
    /// Blocks it put out as silence because the plug-in failed.
    fn silenced(&self) -> u64 {
        0
    }
}

impl Run for Processor {
    fn run(&mut self, input: &[&[f32]], output: &mut [&mut [f32]]) -> Result<(), pf_plugins::Error> {
        self.process(input, output)
    }

    fn silenced(&self) -> u64 {
        self.silenced_blocks()
    }
}

#[cfg(target_os = "macos")]
impl Run for pf_plugins::mac::AuProcessor {
    fn run(&mut self, input: &[&[f32]], output: &mut [&mut [f32]]) -> Result<(), pf_plugins::Error> {
        self.process(input, output)
    }

    fn silenced(&self) -> u64 {
        self.silenced_blocks()
    }
}

/// Frames of dry input a plug-in insert keeps for its bypass (341 ms at 48 kHz; 128 KiB per insert, allocated at
/// load). A latency change re-activates the plug-in into a new insert, so this only bounds an absurd latency.
const RING: usize = 16_384;

/// A plug-in's processor. `token` tells the engine when this is gone, so it can release (or re-activate) the
/// instance after it (the processor must go first); fields drop in order.
pub(crate) struct PluginInsert<P> {
    processor: P,
    latency: Arc<AtomicUsize>,
    /// The block's input, copied out so the plug-in writes the block in place.
    scratch: Vec<f32>,
    /// The dry input (left then right), fed every block so a soft bypass is seamless, read `latency` behind.
    ring: Vec<f32>,
    pos: usize,
    bypassed: bool,
    /// Counts the processor's failed blocks.
    silenced: Arc<AtomicU64>,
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
            silenced: Arc::default(),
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
        let before = self.processor.silenced();
        let _ = self.processor.run(&[&l_in[..n], &r_in[..n]], &mut outs);
        (self.silenced).fetch_add(self.processor.silenced() - before, Relaxed);
        // Soft bypass (pf_audio::Insert): the plug-in still ran, so its tails die out, but the block is the dry
        // input delayed by the plug-in's latency, so bypassing never moves the strip's timing.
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
    /// Times it was asked whether it needs setting up again.
    asks: u32,
    /// The "model" is in.
    ready: bool,
    loaded: std::time::Instant,
    seat: Option<Seat>,
}

impl TestInstance {
    /// Loads one; some misbehave right here, as a plug-in's load would.
    pub(crate) fn load(class: &str, component: &[u8]) -> Result<Self, String> {
        match class {
            "abort-load" => std::process::abort(),
            "print" => {
                // A chatty plug-in: far more than a pipe holds, on both streams.
                let line = "plug-in says: loading presets, scanning models, checking licence ...\n";
                #[allow(clippy::print_stdout, clippy::print_stderr)] // what this stand-in is for
                for _ in 0..4_000 {
                    print!("{line}");
                    eprint!("{line}");
                }
            }
            "slow-load" => std::thread::sleep(std::time::Duration::from_millis(600)), // an amp sim's
            "slower-load" => std::thread::sleep(std::time::Duration::from_millis(2_500)),
            "abort" | "echo" | "latency" | "hiss" | "late" | "model" | "restless" | "growing" | "fickle" | "fails"
            | "hang-audio" | "hang-editor" | "modal" | "synth" | "kit" | "loads" => {}
            _ => return Err(format!("no test plug-in {class}")),
        }
        let latency = component
            .get(..4)
            .and_then(|b| b.try_into().ok())
            .map_or(0, u32::from_le_bytes);
        Ok(Self {
            class: class.into(),
            latency,
            asked: false,
            asks: 0,
            ready: false,
            loaded: std::time::Instant::now(),
            seat: None,
        })
    }
}

impl Instance for TestInstance {
    fn plays(&mut self, seat: Seat) -> Result<(), String> {
        if !matches!(self.class.as_str(), "synth" | "kit" | "loads" | "abort") {
            return Err(pf_plugins::Error::Missing("note input").to_string());
        }
        self.seat = Some(seat);
        Ok(())
    }

    fn activate(&mut self, token: Arc<()>) -> Result<Box<dyn Insert>, String> {
        let silent = self.class == "kit" && self.latency == 0; // no kit picked in its window yet
        if let ("synth" | "kit", Some(seat), false) = (self.class.as_str(), &self.seat, silent) {
            let synth = Seated::new(TestSynth::new(self.latency as usize), seat.clone());
            return Ok(insert(synth, self.latency, token, &Arc::default()));
        }
        if let ("loads", Some(seat)) = (self.class.as_str(), &self.seat) {
            let synth = Seated::new(TestLoads::new(self.latency), seat.clone()); // its state: for how many ms
            return Ok(insert(synth, 0, token, &Arc::default()));
        }
        Ok(match self.class.as_str() {
            "abort" => Box::new(TestAbort),
            "hang-audio" => Box::new(TestHang),
            class @ ("echo" | "hiss") => Box::new(TestEcho {
                hiss: if class == "hiss" { 0.002 } else { 0.0 },
                line: vec![[0.0; 2]; 4_800],
                pos: 0,
                _token: token,
            }),
            class => Box::new(TestPass {
                latency: self.latency as usize,
                slow: (class == "late" && self.latency == 0) || (class == "model" && !self.ready),
                silent: class == "model" && !self.ready,
                _token: token,
            }),
        })
    }

    fn silenced_blocks(&self) -> u64 {
        u64::from(self.class == "fails") // from its first block
    }

    fn needs_reactivation(&mut self) -> bool {
        // a model that takes longer to load than an Export waits: its latency comes once the render runs
        if self.class == "late" && self.latency == 0 && self.loaded.elapsed().as_millis() > 1_200 {
            self.latency = 64;
            return true;
        }
        // the same, but only its sound changes; and two that never settle, one with a new latency each time
        if self.class == "model" && !self.ready && self.loaded.elapsed().as_millis() > 1_200 {
            self.ready = true;
            return true;
        }
        if self.class == "growing" {
            self.latency += 64;
        }
        // one that is later only once the last run ended: an Export asks twice a run
        self.asks += 1;
        if self.class == "fickle" && self.asks == 6 {
            self.latency += 64;
        }
        if matches!(self.class.as_str(), "restless" | "growing" | "fickle") {
            return true;
        }
        std::mem::take(&mut self.asked)
    }

    fn state(&self) -> Option<PluginState> {
        // a plug-in that answers only on the thread that pumps its messages, as JUCE's do
        let main = std::thread::current().name() == Some("main");
        (matches!(self.class.as_str(), "latency" | "synth" | "kit") && main).then(|| PluginState {
            component: self.latency.to_le_bytes().to_vec(),
            controller: Vec::new(),
        })
    }

    fn open_editor(&mut self, _title: &str) -> Result<(), String> {
        match self.class.as_str() {
            // a knob turned in its editor: lookahead on, so its latency and state change
            "latency" | "synth" | "kit" => {
                self.latency += 64;
                self.asked = true;
            }
            "hang-editor" => loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
            },
            "modal" => crate::os::test_modal_loop_soon(std::time::Duration::from_millis(3_000)), // past the watchdog's 2 s
            _ => {}
        }
        Ok(())
    }
}

/// Test-only: passes audio through, reporting a latency.
struct TestPass {
    latency: usize,
    /// Takes its time over each block.
    slow: bool,
    /// Its model isn't in yet.
    silent: bool,
    _token: Arc<()>,
}

impl Insert for TestPass {
    fn process(&mut self, audio: &mut Planar<'_>) {
        if self.slow {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        if self.silent {
            audio.channels_mut().for_each(|c| c.fill(0.0));
        }
    }

    fn latency_frames(&self) -> usize {
        self.latency
    }

    fn set_bypass(&mut self, _: bool) {}
}

/// Test-only: the audio, and once more at half level 100 ms later: a tail past the end; and an amp's hiss, for good.
struct TestEcho {
    hiss: f32,
    line: Vec<[f32; 2]>,
    pos: usize,
    _token: Arc<()>,
}

impl Insert for TestEcho {
    fn process(&mut self, audio: &mut Planar<'_>) {
        let mut channels = audio.channels_mut();
        let (Some(l), Some(r)) = (channels.next(), channels.next()) else {
            return;
        };
        for (l, r) in l.iter_mut().zip(r) {
            let late = std::mem::replace(&mut self.line[self.pos], [*l, *r]);
            self.pos = (self.pos + 1) % self.line.len();
            // noise enough: its level is all that counts
            let hiss = self.hiss * ((self.pos * 7919 % 2003) as f32 / 1001.5 - 1.0);
            *l += 0.5 * late[0] + hiss;
            *r += 0.5 * late[1] + hiss;
        }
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

    #[test]
    fn a_marked_plugin_insert_runs_without_allocating_and_clears_the_marker() {
        let (_, shared) = crate::os::create_fresh().unwrap();
        let shared = Arc::new(shared);
        let inner = PluginInsert::new(Minus, Arc::new(AtomicUsize::new(2)), Arc::new(()));
        let mut marked = Marked {
            inner: Box::new(inner),
            shared: Arc::clone(&shared),
            id: 9,
        };
        let mut data = vec![0.5; 16];
        let mut planar = Planar::try_new(&mut data, 8).unwrap();
        assert_no_alloc::assert_no_alloc(|| marked.process(&mut planar));
        assert_eq!(data, [-1.0; 16]);
        assert_eq!(shared.running.load(std::sync::atomic::Ordering::Acquire), 0);
        assert_eq!(marked.latency_frames(), 2);
    }
}
