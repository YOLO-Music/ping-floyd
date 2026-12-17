//! What a device stream runs at, and what it calls on its real-time thread.

use std::num::NonZeroU32;

use crate::Planar;

/// A sample rate in hertz. The engine itself always runs at [`SampleRate::ENGINE`] (ADR-013).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SampleRate(pub u32);

impl SampleRate {
    /// The engine's rate; other device rates are resampled to it.
    pub const ENGINE: Self = Self(48_000);
}

/// Frames per device callback: one the user picks (ADR-013), or the device's own period.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BufferSize {
    /// 64 frames, 1.3 ms at 48 kHz.
    F64,
    /// 128 frames, 2.7 ms at 48 kHz.
    F128,
    /// 256 frames, 5.3 ms at 48 kHz.
    F256,
    /// The device's own fixed period, e.g. 480 frames for shared WASAPI on most interfaces. Only a
    /// backend's device list reports it; the engine renders it as it comes, adding no latency.
    Device(NonZeroU32),
}

impl BufferSize {
    /// The size in frames.
    #[must_use]
    pub const fn frames(self) -> usize {
        match self {
            Self::F64 => 64,
            Self::F128 => 128,
            Self::F256 => 256,
            Self::Device(n) => n.get() as usize,
        }
    }
}

/// What a backend opens a stream with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamConfig {
    /// The device's rate.
    pub sample_rate: SampleRate,
    /// Frames per callback.
    pub buffer: BufferSize,
    /// Input channels delivered to the callback.
    pub inputs: u16,
    /// Output channels the callback fills.
    pub outputs: u16,
}

/// What a device backend drives on its real-time thread: the engine, or a test fake.
///
/// Every call follows ADR-032: no allocating, freeing, locks, I/O or logging.
pub trait AudioCallback: Send {
    /// Called once per device period. `input` and `output` hold the stream's channel counts and
    /// the same number of frames: the stream's [`BufferSize`], whatever its size. The backend runs this inside `catch_unwind` (ADR-024).
    fn process(&mut self, input: &Planar<'_>, output: &mut Planar<'_>);
}
