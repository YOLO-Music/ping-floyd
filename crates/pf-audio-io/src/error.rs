//! What can go wrong opening or running a device.

/// A backend error.
#[derive(Clone, Debug, thiserror::Error)]
pub enum Error {
    /// The device was unplugged or its driver went away.
    #[error("the audio device is gone")]
    DeviceGone,
    /// Another app holds the device exclusively.
    #[error("the audio device is busy")]
    DeviceBusy,
    /// The device can't run the asked rate, buffer size or channel count.
    #[error("the audio device can't run that: {0}")]
    Unsupported(String),
    /// The OS or driver API failed.
    #[error("the audio driver failed: {0}")]
    Driver(String),
}
