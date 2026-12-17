//! The one shape every device backend has: ASIO, WASAPI, `CoreAudio` and the cpal fallback.

use pf_audio::{AudioCallback, BufferSize, SampleRate, StreamConfig};

use crate::Error;

/// A device's id as its backend names it; stable across restarts so it can be saved.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DeviceId(pub String);

/// A device a backend can open, as the device picker shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    /// What to pass to [`Backend::open`].
    pub id: DeviceId,
    /// The name the driver reports.
    pub name: String,
    /// Input channels.
    pub inputs: u16,
    /// Output channels.
    pub outputs: u16,
    /// Rates the device runs at natively; any other goes through the resampler (ADR-013).
    pub sample_rates: Vec<SampleRate>,
    /// Buffer sizes the device can really deliver, with [`BufferSize::Device`] for a device fixed at
    /// its own period (shared WASAPI, a one-size ASIO driver); the picker offers only these.
    pub buffer_sizes: Vec<BufferSize>,
    /// Each input's name where the driver gives one (ASIO, Core Audio), else empty: an interface's
    /// "Loopback 1" and "Loopback 2" are found by it.
    pub input_names: Vec<String>,
}

/// A device driver API on this OS.
pub trait Backend {
    /// The name shown in settings, which may name a mode: "ASIO", "WASAPI", "WASAPI exclusive",
    /// "Core Audio" or "System (fallback)".
    fn name(&self) -> &'static str;

    /// The devices this backend can open right now.
    ///
    /// # Errors
    /// The driver API failed.
    fn devices(&self) -> Result<Vec<DeviceInfo>, Error>;

    /// Opens `device` and starts calling `callback` on a real-time thread the backend owns,
    /// with MMCSS "Pro Audio" on Windows or the device's audio workgroup on Mac (ADR-032).
    ///
    /// # Errors
    /// The device is gone, busy, or can't run `config`.
    fn open(
        &self,
        device: &DeviceId,
        config: StreamConfig,
        callback: Box<dyn AudioCallback>,
    ) -> Result<Box<dyn Stream>, Error>;
}

/// A running device stream. Dropping it stops the device and joins its thread.
pub trait Stream: Send {
    /// Counters for the dropout row of the comparison (ADR-004).
    fn stats(&self) -> StreamStats;

    /// Input plus output latency the driver reports, in frames, or `None` if it reports nothing.
    /// Virtual devices often report 0, so the engine treats this as a hint and prefers a measured
    /// round trip when it has one (ADR-013).
    fn reported_latency_frames(&self) -> Option<u32> {
        None
    }

    /// The output's own share of [`Stream::reported_latency_frames`], where the driver reports it apart (ASIO,
    /// Core Audio); `None` where it reports only the sum.
    fn reported_output_latency_frames(&self) -> Option<u32> {
        None
    }

    /// Why the stream stopped by itself, once it has: `DeviceGone` (unplugged, invalidated) or
    /// `Driver` (e.g. an ASIO reset request). `None` while it runs. The supervisor polls it beside
    /// [`Stream::stats`] and reopens.
    fn ended(&self) -> Option<Error> {
        None
    }
}

/// What a stream has counted since it started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamStats {
    /// Callbacks that ran past their deadline, plus glitches the OS reported.
    pub dropouts: u64,
    /// Callbacks that panicked and output silence (ADR-024).
    pub faults: u64,
    /// Times another app changed the device's rate mid-stream; the engine reopens the stream.
    pub rate_changes: u64,
}
