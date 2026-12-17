//! A shared app's sound: 48 kHz stereo into an engine ring.

use crate::{CaptureError, Running, Source, platform};

/// The app audio's sample rate.
pub const APP_AUDIO_RATE_HZ: u32 = 48_000;
/// The app audio's channels, interleaved L R.
pub const APP_AUDIO_CHANNELS: usize = 2;

/// A running app-audio capture: samples arrive in `ring` until `running` is dropped.
#[derive(Debug)]
pub struct AudioStream {
    /// Interleaved stereo f32 at 48 kHz; when the reader falls behind, new samples are dropped.
    pub ring: rtrb::Consumer<f32>,
    /// Drop it to stop.
    pub running: Running,
}

/// Starts capturing the sound of `source`: a window's app (its process tree) only, or for a screen
/// everything but Ping Floyd. Never Ping Floyd's own output, so friends don't hear themselves.
pub fn start_app_audio(source: &Source) -> Result<AudioStream, CaptureError> {
    platform::start_app_audio(source)
}

/// The ring for an `AudioStream`: half a second.
pub(crate) fn audio_ring() -> (rtrb::Producer<f32>, rtrb::Consumer<f32>) {
    rtrb::RingBuffer::new(APP_AUDIO_RATE_HZ as usize / 2 * APP_AUDIO_CHANNELS)
}
