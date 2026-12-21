//! pf-rtc's audio boundary: the engine's call buses in ([`Source`]), friends' audio out ([`Sink`]).
//! Interleaved stereo f32 at 48 kHz both ways. In-process they're `rtrb` rings; pf-engine (#947) implements the
//! same two traits on its shared-memory rings.

use rtrb::{Consumer, Producer};

use crate::frame::SAMPLES;

/// What a call sends: pulled 10 ms at a time by the call thread (never the audio thread).
pub trait Source: Send {
    /// Moves exactly one 10 ms frame into `out`, or nothing (false) while less is waiting.
    fn read_frame(&mut self, out: &mut [f32; SAMPLES]) -> bool;
    /// The frame just read as it goes out: the voice after voice mode's echo cancelling (a riff records this).
    fn sent(&mut self, _frame: &[i16; SAMPLES]) {}
}

/// Where a friend's received track goes, steered onto the engine's clock by how full it is.
pub trait Sink: Send {
    /// Samples written and not yet read by the engine.
    fn filled(&self) -> usize;
    /// Writes all of `samples`, or nothing (false) when they don't fit.
    fn write(&mut self, samples: &[f32]) -> bool;
}

impl Source for Consumer<f32> {
    fn read_frame(&mut self, out: &mut [f32; SAMPLES]) -> bool {
        let Ok(chunk) = self.read_chunk(SAMPLES) else {
            return false;
        };
        let (a, b) = chunk.as_slices();
        out[..a.len()].copy_from_slice(a);
        out[a.len()..].copy_from_slice(b);
        chunk.commit_all();
        true
    }
}

impl Sink for Producer<f32> {
    fn filled(&self) -> usize {
        self.buffer().capacity() - self.slots()
    }

    fn write(&mut self, samples: &[f32]) -> bool {
        let Ok(chunk) = self.write_chunk_uninit(samples.len()) else {
            return false;
        };
        chunk.fill_from_iter(samples.iter().copied());
        true
    }
}
