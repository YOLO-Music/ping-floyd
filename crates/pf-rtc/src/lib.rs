//! Calls over `libwebrtc` (ADR-014): peers and their signalling, the SDP munge, the engine's call buses
//! re-blocked into 10 ms frames, friends' audio steered onto the engine's clock, and voice mode's AEC3. Also files in
//! chat, each over a data channel of its own (`files`, with `transfer`'s rules).
#![allow(unsafe_code)] // FFI crate (ADR-051)

// LiveKit ships libwebrtc for Windows and Mac among our desktops (Linux is dropped): elsewhere only the
// platform-free parts build, so the workspace still checks on Linux CI.
mod audio;
#[cfg(any(windows, target_os = "macos"))]
mod call;
mod error;
#[cfg(any(windows, target_os = "macos"))]
mod files;
mod frame;
mod inbound;
mod sdp;
pub mod transfer;
mod video;

pub use audio::{Sink, Source};
#[cfg(any(windows, target_os = "macos"))]
pub use call::{Buffer, Calls, Config, FIELD_TRIALS, Input, Link, Mode, Output, Path, Quality, TrackKind};
pub use error::Error;
#[cfg(any(windows, target_os = "macos"))]
pub use files::{Data, Dest, FileInput, FileOutput, Files, Shared};
pub use frame::{CHANNELS, FRAME, SAMPLES, pop_frame};
pub use inbound::{Inbound, Incoming, RING, STALL, TARGET, ring};
pub use sdp::{ice_ufrag, munge_opus, turned};
pub use video::{Frame, Picture, Pixels, VideoFeed, VideoKind, VideoSend, camera_bitrate, share_bitrate};

#[cfg(test)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;
