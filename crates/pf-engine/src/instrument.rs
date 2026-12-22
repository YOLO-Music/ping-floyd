//! A VST3 instrument in a jam strip's slot (#1387): a plug-in insert like any other, whose processor is given its track's
//! notes ([`crate::jam::notes`]) before each block it runs.

use pf_plugins::{Error, Processor};

use crate::insert::Run;
use crate::jam::{Reader, Seat};

/// A processor that plays notes.
pub(crate) trait Plays: Run {
    /// `key` down `offset` frames into the next block (`velocity` 1 to 127) or, at 0, up.
    fn note(&mut self, offset: usize, key: u8, velocity: u8);
    /// Lets go of every key at the next block's start.
    fn all_off(&mut self);
}

impl Plays for Processor {
    fn note(&mut self, offset: usize, key: u8, velocity: u8) {
        Processor::note(self, offset, key, velocity);
    }

    fn all_off(&mut self) {
        self.all_notes_off();
    }
}

/// `processor` playing the notes of `seat`.
pub(crate) struct Seated<P> {
    processor: P,
    seat: Seat,
    reader: Reader,
}

impl<P> Seated<P> {
    pub(crate) fn new(processor: P, seat: Seat) -> Self {
        Self {
            processor,
            seat,
            reader: Reader::default(),
        }
    }
}

impl<P: Plays> Run for Seated<P> {
    fn run(&mut self, input: &[&[f32]], output: &mut [&mut [f32]]) -> Result<(), Error> {
        let frames = output.first().map_or(0, |c| c.len());
        let processor = &mut self.processor;
        self.seat.read(&mut self.reader, frames, |note| match note {
            Some((offset, key, velocity)) => processor.note(offset, key, velocity),
            None => processor.all_off(),
        });
        self.processor.run(input, output)
    }

    fn silenced(&self) -> u64 {
        self.processor.silenced()
    }
}

/// Test-only: an instrument that says what it's told, `latency` frames late: key / 128 on the left at each note-on's
/// frame and on the right at each note-off's, whose tail is half that [`TEST_TAIL`] frames on.
pub(crate) struct TestSynth {
    latency: usize,
    line: Vec<[f32; 2]>,
    pos: usize,
    down: u128,
}

pub(crate) const TEST_TAIL: usize = 4_800;

impl TestSynth {
    pub(crate) fn new(latency: usize) -> Self {
        Self {
            latency,
            line: vec![[0.0; 2]; latency + TEST_TAIL + crate::insert::BLOCK],
            pos: 0,
            down: 0,
        }
    }

    fn say(&mut self, offset: usize, side: usize, x: f32) {
        let len = self.line.len();
        self.line[(self.pos + offset + self.latency) % len][side] += x;
    }
}

impl Plays for TestSynth {
    fn note(&mut self, offset: usize, key: u8, velocity: u8) {
        let (bit, x) = (1 << key, f32::from(key) / 128.0);
        if velocity > 0 {
            self.say(offset, 0, x);
            self.down |= bit;
        } else if self.down & bit != 0 {
            self.say(offset, 1, x);
            self.say(offset + TEST_TAIL, 1, x / 2.0);
            self.down &= !bit;
        }
    }

    fn all_off(&mut self) {
        (0..128).for_each(|key| self.note(0, key, 0));
    }
}

impl Run for TestSynth {
    fn run(&mut self, _: &[&[f32]], output: &mut [&mut [f32]]) -> Result<(), Error> {
        if let [l, r] = output {
            for (l, r) in l.iter_mut().zip(r.iter_mut()) {
                [*l, *r] = std::mem::take(&mut self.line[self.pos]);
                self.pos = (self.pos + 1) % self.line.len();
            }
        }
        Ok(())
    }
}

/// Test-only: [`TestSynth`] that plays nothing until its sounds are in, which takes a thread of its own a while; it
/// never says so.
pub(crate) struct TestLoads {
    synth: TestSynth,
    ready: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl TestLoads {
    pub(crate) fn new(ms: u32) -> Self {
        let ready: std::sync::Arc<std::sync::atomic::AtomicBool> = std::sync::Arc::default();
        let done = std::sync::Arc::clone(&ready);
        std::thread::spawn(move || {
            let mut sounds = Vec::new();
            // by the clock, not a count: a busy computer's sleeps run long
            let until = std::time::Instant::now() + std::time::Duration::from_millis(ms.into());
            while std::time::Instant::now() < until {
                sounds.push(std::hint::black_box(vec![1u8; 512 << 10]));
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            loop {
                std::thread::park(); // they stay in memory
            }
        });
        Self {
            synth: TestSynth::new(0),
            ready,
        }
    }
}

impl Plays for TestLoads {
    fn note(&mut self, offset: usize, key: u8, velocity: u8) {
        if self.ready.load(std::sync::atomic::Ordering::Relaxed) {
            self.synth.note(offset, key, velocity);
        }
    }

    fn all_off(&mut self) {
        self.synth.all_off();
    }
}

impl Run for TestLoads {
    fn run(&mut self, input: &[&[f32]], output: &mut [&mut [f32]]) -> Result<(), Error> {
        self.synth.run(input, output)
    }
}
