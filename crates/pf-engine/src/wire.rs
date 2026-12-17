//! The control pipe's messages (the child's stdin and stdout): each a little-endian `u32` length, then that many
//! bytes of JSON. Audio and meters never go here: they're in shared memory (`shm`).

use std::io::{self, Read, Write};
use std::path::PathBuf;

use pf_audio::{Db, InputRoute, Mix};
use serde::{Deserialize, Serialize};

/// The longest message either side takes: a plug-in state as a JSON byte array can be several MB.
const MAX_MESSAGE: usize = 64 << 20;

/// What the app asks of the engine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub enum Request {
    /// Lists one backend's devices; answered by [`EngineEvent::Devices`].
    Devices {
        /// Which backend.
        backend: BackendKind,
    },
    /// Opens a device (closing the one open) and runs the strips on it.
    Open {
        /// The device and how to run it.
        device: DeviceSpec,
    },
    /// Every strip, replacing the running ones: built off the audio thread and swapped in at a block boundary.
    Strips {
        /// The strips, in order.
        strips: Vec<StripSpec>,
    },
    /// One strip's mix.
    Mix {
        /// The strip's index.
        strip: usize,
        /// Its mix.
        mix: MixSpec,
    },
    /// The monitor master and the output pair it plays on (friends' audio plays there too).
    Monitor {
        /// Monitor on.
        on: bool,
        /// The pair's first output channel.
        first_output: usize,
    },
    /// Puts an insert in a slot, or empties it.
    Place {
        /// The strip's index.
        strip: usize,
        /// The slot, 0 to 14.
        slot: usize,
        /// The new insert, or `None` to remove.
        insert: Option<SlotSpec>,
    },
    /// Bypasses or restores one slot.
    Bypass {
        /// The strip's index.
        strip: usize,
        /// The slot.
        slot: usize,
        /// Bypassed.
        on: bool,
    },
    /// Opens a slot's plug-in editor in a window of the engine's own, as pf-host did.
    OpenEditor {
        /// The strip's index.
        strip: usize,
        /// The slot.
        slot: usize,
    },
}

/// What the engine tells the app.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum EngineEvent {
    /// The shared memory is mapped and requests are read.
    Ready,
    /// A backend's devices.
    Devices {
        /// The backend.
        backend: BackendKind,
        /// Its devices.
        devices: Vec<DeviceEntry>,
    },
    /// The device runs.
    Opened {
        /// What its driver reports as input plus output latency, if anything.
        reported_latency_frames: Option<u32>,
    },
    /// A strip's insert chain now delays it by `frames`.
    Latency {
        /// The strip.
        strip: usize,
        /// Its chain's latency.
        frames: usize,
    },
    /// Something asked couldn't be done; `reason` is the underlying error.
    Failed {
        /// What was asked: "open", "devices", "insert", "editor" or "strips".
        what: String,
        /// The strip and slot it was about, if any.
        at: Option<(usize, usize)>,
        /// Why.
        reason: String,
    },
}

/// A device API.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BackendKind {
    /// No hardware: a thread at the device's pace, a 440 Hz tone on input 1. Tests and the bench.
    Null,
    /// WASAPI shared (Windows).
    Wasapi,
    /// WASAPI exclusive (Windows).
    WasapiExclusive,
    /// ASIO (Windows, built with the `asio` feature).
    Asio,
    /// Core Audio (Mac).
    CoreAudio,
}

/// A device and how to run it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSpec {
    /// Its backend.
    pub backend: BackendKind,
    /// The backend's id for it.
    pub id: String,
    /// Its rate in hertz.
    pub sample_rate: u32,
    /// Frames per callback: 64, 128 or 256.
    pub buffer: u32,
    /// Input channels.
    pub inputs: u16,
    /// Output channels.
    pub outputs: u16,
}

/// A device in a backend's list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceEntry {
    /// What [`DeviceSpec::id`] takes.
    pub id: String,
    /// The driver's name for it.
    pub name: String,
    /// Input channels.
    pub inputs: u16,
    /// Output channels.
    pub outputs: u16,
    /// Native rates in hertz.
    pub sample_rates: Vec<u32>,
    /// Buffer sizes in frames it really delivers.
    pub buffer_sizes: Vec<u32>,
}

/// One strip: its input, mix and 15 slots.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StripSpec {
    /// The device input it reads.
    pub input: InputSpec,
    /// Its mix.
    pub mix: MixSpec,
    /// Its slots, top to bottom; past 15 are ignored.
    pub slots: Vec<Option<SlotSpec>>,
}

/// Which device inputs feed a strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InputSpec {
    /// One channel, on both sides.
    Mono(usize),
    /// This channel and the next.
    Stereo(usize),
}

/// A strip's mix (pf-audio's [`Mix`], in dB).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_excessive_bools)] // one lamp each, as Mix
pub struct MixSpec {
    /// Input gain before the inserts, dB.
    pub trim_db: f32,
    /// The fader, dB.
    pub fader_db: f32,
    /// Balance, −1 to 1.
    pub pan: f32,
    /// On the call bus.
    pub send: bool,
    /// On the monitor.
    pub listen: bool,
    /// Solo.
    pub solo: bool,
    /// Mute.
    pub mute: bool,
}

/// What sits in one slot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlotSpec {
    /// The plug-in's uid, as racks save it (pf-audio's `SavedInsert::uid`).
    pub uid: String,
    /// Its name, for the UI and the crash notice.
    pub name: String,
    /// How to make it.
    pub insert: InsertSpec,
    /// Bypassed: a bypassed slot that was never on isn't loaded at all, so a plug-in that crashes the engine
    /// can be bypassed safely.
    #[serde(default)]
    pub bypass: bool,
}

/// How to make an insert.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum InsertSpec {
    /// A VST3 plug-in from a scanned bundle.
    Vst3 {
        /// The bundle's path.
        bundle: PathBuf,
        /// The class id, 32 hex digits.
        class: String,
        /// Its saved state's component bytes, if any.
        #[serde(default)]
        component: Vec<u8>,
        /// Its saved state's controller bytes.
        #[serde(default)]
        controller: Vec<u8>,
    },
    /// An Audio Unit (Mac only; elsewhere the engine answers `Failed`), by its component description.
    /// The fields are Apple's `AudioComponentDescription` names: `kind` is this enum's tag.
    Au {
        /// Its type code (`aufx`, `aumf`), as a big-endian four-char code.
        component_type: u32,
        /// Its subtype code.
        sub_type: u32,
        /// Its manufacturer code.
        manufacturer: u32,
        /// Its saved state: the `ClassInfo` binary plist pf-plugins' `AuPlugin::state` writes, if any.
        #[serde(default)]
        state: Vec<u8>,
    },
    /// Test-only: aborts the engine process on its first block (the crash-marker test). Refused unless the
    /// engine was started with `--test-inserts`.
    TestAbort,
}

/// `last-plugins.json` in the engine's state folder: the plug-ins live in each strip, rewritten before every
/// change, so the supervisor can name the one that was running when the engine died.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LivePlugins {
    /// Per strip, per slot: the plug-in there, unless empty or bypassed (and so not loaded).
    pub(crate) strips: Vec<Vec<Option<LivePlugin>>>,
}

/// One live plug-in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LivePlugin {
    pub(crate) uid: String,
    pub(crate) name: String,
}

/// The file's name.
pub(crate) const LIVE_PLUGINS: &str = "last-plugins.json";

impl LivePlugins {
    pub(crate) fn of(strips: &[StripSpec]) -> Self {
        let live = |s: &Option<SlotSpec>| {
            s.as_ref().filter(|s| !s.bypass).map(|s| LivePlugin {
                uid: s.uid.clone(),
                name: s.name.clone(),
            })
        };
        Self {
            strips: strips.iter().map(|st| st.slots.iter().map(live).collect()).collect(),
        }
    }

    pub(crate) fn at(&self, strip: usize, slot: usize) -> Option<&LivePlugin> {
        self.strips.get(strip)?.get(slot)?.as_ref()
    }
}

impl InputSpec {
    pub(crate) fn to_route(self) -> InputRoute {
        match self {
            // No interface has 65,536 channels: an absurd one saturates to a channel the device lacks (silence).
            Self::Mono(c) => InputRoute::Mono(u16::try_from(c).unwrap_or(u16::MAX)),
            Self::Stereo(c) => InputRoute::Stereo(u16::try_from(c).unwrap_or(u16::MAX - 1)),
        }
    }
}

impl MixSpec {
    pub(crate) fn to_mix(self) -> Mix {
        Mix {
            trim: Db(self.trim_db),
            fader: Db(self.fader_db),
            pan: self.pan,
            send: self.send,
            listen: self.listen,
            solo: self.solo,
            mute: self.mute,
        }
    }
}

impl Default for MixSpec {
    fn default() -> Self {
        let m = Mix::default();
        Self {
            trim_db: m.trim.0,
            fader_db: m.fader.0,
            pan: m.pan,
            send: m.send,
            listen: m.listen,
            solo: m.solo,
            mute: m.mute,
        }
    }
}

/// Writes one message.
pub(crate) fn write<T: Serialize>(out: &mut impl Write, message: &T) -> io::Result<()> {
    let body = serde_json::to_vec(message)?;
    let len = u32::try_from(body.len()).map_err(|_| io::Error::other("message too long"))?;
    out.write_all(&len.to_le_bytes())?;
    out.write_all(&body)?;
    out.flush()
}

/// Reads one message; `Ok(None)` at a clean end of the stream. A body that isn't a `T` is `InvalidData`, after
/// which the stream is still in step; any other error ends it.
pub(crate) fn read<T: for<'de> Deserialize<'de>>(input: &mut impl Read) -> io::Result<Option<T>> {
    let mut len = [0; 4];
    match input.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_MESSAGE {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "message too long"));
    }
    let mut body = vec![0; len];
    input.read_exact(&mut body)?;
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::{BackendKind, Request, StripSpec, read, write};

    #[test]
    fn messages_round_trip_length_prefixed() {
        let sent = [
            Request::Monitor {
                on: true,
                first_output: 2,
            },
            Request::Strips {
                strips: vec![StripSpec {
                    input: super::InputSpec::Mono(0),
                    mix: super::MixSpec::default(),
                    slots: vec![None],
                }],
            },
            Request::Devices {
                backend: BackendKind::Null,
            },
        ];
        let mut pipe = Vec::new();
        for m in &sent {
            write(&mut pipe, m).unwrap();
        }
        let mut input = pipe.as_slice();
        for m in &sent {
            assert_eq!(read::<Request>(&mut input).unwrap().as_ref(), Some(m));
        }
        assert_eq!(read::<Request>(&mut input).unwrap(), None);
    }

    #[test]
    fn an_audio_unit_slot_round_trips_tagged_au() {
        let slot = super::SlotSpec {
            uid: "au:aufx:dely:appl".into(),
            name: "AUDelay".into(),
            insert: super::InsertSpec::Au {
                component_type: u32::from_be_bytes(*b"aufx"),
                sub_type: u32::from_be_bytes(*b"dely"),
                manufacturer: u32::from_be_bytes(*b"appl"),
                state: vec![0x62, 0x70, 0x6c, 0x69],
            },
            bypass: false,
        };
        let json = serde_json::to_string(&slot).unwrap();
        assert!(json.contains(r#""kind":"au""#), "{json}");
        assert_eq!(serde_json::from_str::<super::SlotSpec>(&json).unwrap(), slot);
        let stateless =
            r#"{"uid":"u","name":"n","insert":{"kind":"au","component_type":1,"sub_type":2,"manufacturer":3}}"#;
        assert!(
            serde_json::from_str::<super::SlotSpec>(stateless).is_ok(),
            "the state is optional"
        );
    }

    #[test]
    fn an_oversized_length_is_refused_before_allocating() {
        let mut input: &[u8] = &u32::MAX.to_le_bytes();
        assert!(read::<Request>(&mut input).is_err());
    }
}
