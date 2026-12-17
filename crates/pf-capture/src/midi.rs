//! MIDI in.

use std::sync::mpsc::Receiver;
use std::time::Instant;

use crate::{CaptureError, Running, platform};

/// A MIDI input port's id: opaque, platform-made.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MidiPortId(pub(crate) String);

impl MidiPortId {
    /// The id as text, for logs and saved prefs.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// An id read back from saved prefs; `open_midi` says `NotFound` if it's gone.
    pub fn from_saved(id: String) -> Self {
        Self(id)
    }
}

/// A MIDI input port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MidiPort {
    /// Pass to `open_midi`.
    pub id: MidiPortId,
    /// Its name, as the OS gives it.
    pub name: String,
}

/// One MIDI message with when it arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MidiEvent {
    /// When the OS received it, on the same clock as `Instant::now()`.
    pub at: Instant,
    /// The message's bytes; `len` of them are used.
    /// shortcut: short messages only (sysex is dropped), until something needs sysex.
    pub bytes: [u8; 3],
    /// 1 to 3.
    pub len: u8,
}

impl MidiEvent {
    /// The message's bytes.
    pub fn message(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len).min(3)]
    }
}

/// An open MIDI input: events arrive on `events` until `running` is dropped.
#[derive(Debug)]
pub struct MidiInput {
    /// Events in arrival order; the oldest are kept and new ones dropped when 1024 are unread.
    pub events: Receiver<MidiEvent>,
    /// Drop it to close the port.
    pub running: Running,
}

/// The MIDI input ports.
pub fn midi_inputs() -> Result<Vec<MidiPort>, CaptureError> {
    platform::midi_inputs()
}

/// Opens MIDI input `id`.
pub fn open_midi(id: &MidiPortId) -> Result<MidiInput, CaptureError> {
    platform::open_midi(id)
}
