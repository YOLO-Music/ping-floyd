//! Screen, window and app-audio share, camera and MIDI in (#985).
//!
//! One platform-neutral API; `windows/` and `mac/` implement the `platform` functions behind it.
#![allow(unsafe_code)] // FFI crate (ADR-051)
#![allow(dead_code)] // shortcut: plumbing unused until a backend lands; narrow to not(any(windows, macos)) then

mod audio;
mod camera;
mod error;
mod midi;
mod running;
mod secure_input;
mod source;
mod video;

#[cfg(target_os = "macos")]
#[path = "mac/mod.rs"]
mod platform;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "unsupported.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows/mod.rs"]
mod platform;

pub use audio::{APP_AUDIO_CHANNELS, APP_AUDIO_RATE_HZ, AudioStream, start_app_audio};
pub use camera::{Camera, CameraId, cameras, start_camera};
pub use error::CaptureError;
pub use midi::{MidiEvent, MidiInput, MidiPort, MidiPortId, midi_inputs, open_midi};
pub use running::Running;
pub use secure_input::secure_input;
pub use source::{Source, SourceId, SourceKind, Thumbnail, list_sources};
pub use video::{Fps, PixelFormat, Pixels, Res, VideoFrame, VideoStream, start_video};
