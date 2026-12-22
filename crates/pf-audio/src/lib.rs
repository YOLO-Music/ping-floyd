//! The real-time audio engine: strips with 15 insert slots, the monitor and call buses, meters, and the
//! saved-rack format (ADR-013, ADR-030, ADR-032). Headless: devices are `pf-audio-io`'s, plug-ins `pf-plugins`'.

mod engine;
mod insert;
mod meter;
mod planar;
mod rack;
mod stream;
mod strip;

pub use engine::{Command, Controller, Edit, Engine, Event, Gap, Graph, Tags, Tap, TapOut};

pub use insert::Insert;
pub use meter::{Level, MAX_STRIPS, Meters};
pub use pf_dsp::GateParams;
pub use planar::Planar;
pub use rack::{AMP_UID, LegacyRack, Rack, SavedInsert};
pub use stream::{AudioCallback, BufferSize, SampleRate, StreamConfig};
pub use strip::{Db, InputRoute, MAX_BLOCK, Mix, SLOTS, SlotOrder, SlotRef, Strip, StripIndex};

#[cfg(test)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;
