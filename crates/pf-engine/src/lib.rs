//! The audio engine as its own process, as pf-host was (#947): `pf-engine` owns the device, the strips, their
//! plug-ins and editors, so a plug-in or driver crash restarts only it while the app's call stays up. The app
//! drives it through [`Client`]: requests and events over pipes, audio and meters in shared memory, and a supervisor that
//! restarts it with the full state (ADR-024, ADR-030, ADR-032).

mod backing;
mod callback;
mod client;
mod convert;
mod edge;
mod error;
mod host;
mod insert;
mod instrument;
mod jam;
mod null;
mod os;
mod rack;
mod render;
mod shm;
mod stream;
mod voices;
mod wire;

pub use client::{Backing, CallReader, Client, Config, DeviceState, FriendWriter, Friends, JamHandle, Notice};
pub use edge::AUX;
pub use error::Error;
pub use host::serve;
/// Calls back when the Mac's default output changes (Core Audio's thread, not the audio thread).
#[cfg(target_os = "macos")]
pub use pf_audio_io::mac::{DefaultOutputWatch, watch_default_output};
/// Calls back when Windows' default output changes (a Windows notification thread, not the audio thread).
#[cfg(windows)]
pub use pf_audio_io::windows::{DefaultOutputWatch, watch_default_output};
pub use rack::{MAX_TAIL, Rack};
pub use shm::{FRIEND_RING, FRIENDS, PRIME_FRAMES, STALL_FRAMES, VOICES};
pub use voices::{Kind, Played, Sound, Voices};
pub use wire::{
    AuxSource, BackendKind, DeviceEntry, DeviceSpec, EngineEvent, GateSpec, InputPick, InputSpec, InsertSpec,
    JamArmTake, JamNote, JamPiece, JamRender, JamTakeDone, JamTrack, MixSpec, OutputSpec, Request, SlotSpec, StripSpec,
    loopback_pair,
};

#[cfg(test)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;
