//! Devices, strips, slots and mixes as they cross the pipe.

use super::base64_bytes;
use pf_audio::{Db, InputRoute, Mix, Strip};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// What plays into an aux slot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AuxSource {
    /// An app's sound by its process name as Add app saves it ("Spotify", an exe's name without `.exe`): its
    /// whole process tree, found by its window when the slot starts (Windows 10 2004+: process loopback; never
    /// Ping Floyd's own tree). On a Mac, `ScreenCaptureKit`'s app audio.
    App {
        /// The process name.
        name: String,
    },
    /// Another device's input pair from `first_input` (one input plays on both sides): a virtual cable
    /// (VB-CABLE, `BlackHole`) or an interface's Loopback endpoint, never exclusive on Windows.
    #[serde(rename_all = "camelCase")]
    Device {
        /// Where it's listed.
        backend: BackendKind,
        /// Its id as listed.
        id: String,
        /// The pair's first input.
        first_input: usize,
        /// `first_input` alone, on both sides.
        #[serde(default)]
        mono: bool,
    },
}

/// Another device's output pair, for `Request::Output`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputSpec {
    /// Where it's listed.
    pub backend: BackendKind,
    /// Its id as listed (a Windows audio output endpoint, a Core Audio device).
    pub id: String,
    /// The pair's first output (one output gets both sides mixed).
    pub first_output: usize,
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
    /// ASIO (Windows).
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

/// A Low latency strip's input, for `Request::OpenInput`: the engine picks the device and how to open it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputPick {
    /// The strip's input as the app lists it ("Analogue 1 + 2 (Focusrite USB Audio)").
    pub label: String,
    /// Its device's id as the app lists it: that one opens, not another with the same name (empty: not listed yet).
    #[serde(default)]
    pub id: String,
    /// The other inputs' labels: with no driver matching `label`, one matching these beats the first.
    #[serde(default)]
    pub others: Vec<String>,
    /// Where its endpoints are listed: `Wasapi` (Windows: ASIO drivers are tried first), `CoreAudio` (Mac);
    /// `Null` in tests.
    pub backend: BackendKind,
    /// The output it plays on, when not its own (Hear on device).
    #[serde(default)]
    pub output: Option<String>,
    /// The user chose Use shared mode.
    #[serde(default)]
    pub shared: bool,
    /// The browser strips' mic labels: one on the same mic keeps it shared.
    #[serde(default)]
    pub browser_mics: Vec<String>,
    /// Where friends play: the same device keeps it shared.
    #[serde(default)]
    pub friends_output: String,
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
    /// Its inputs' names where the driver gives them (ASIO, Core Audio; empty on Windows audio, whose endpoint is
    /// the name): [`loopback_pair`] finds an interface's Loopback in them.
    #[serde(default)]
    pub input_names: Vec<String>,
    /// The system's default output device.
    #[serde(default)]
    pub default_output: bool,
    /// The system's default input device.
    #[serde(default)]
    pub default_input: bool,
}

/// The first input of a device's Loopback pair by its inputs' names (an interface's "Loopback 1" and "Loopback 2",
/// "Loop-back L/R"): where the DAW strip goes. `None` when no two inputs side by side are named so.
#[must_use]
pub fn loopback_pair(names: &[String]) -> Option<usize> {
    let looped = |n: &String| n.to_lowercase().contains("loop");
    names.windows(2).position(|w| looped(&w[0]) && looped(&w[1]))
}

/// One strip: its input, mix and 15 slots.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StripSpec {
    /// The app's own id for it, the same in every layout: a Mute finds the strip while another layout loads.
    #[serde(default)]
    pub id: u32,
    /// The device input it reads.
    pub input: InputSpec,
    /// Its mix.
    pub mix: MixSpec,
    /// Its slots, top to bottom; past 15 are ignored.
    pub slots: Vec<Option<SlotSpec>>,
    /// Sent on the instrument track (its own track to friends, which each turns up or down on its own) instead
    /// of the voice track: every Low latency strip.
    #[serde(default)]
    pub instrument: bool,
    /// A mic strip's noise gate, after its trim and before its slots; `None`: no gate.
    #[serde(default)]
    pub gate: Option<GateSpec>,
}

/// A mic strip's noise gate and noise suppression (today's mixer: Gate on, its threshold, Noise Strong).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GateSpec {
    /// On (off, it passes everything; turned live, it crossfades over 5 ms).
    pub on: bool,
    /// The level that opens it, dBFS (−100 to 0).
    pub threshold_db: f32,
    /// Strong noise suppression (`RNNoise`) ahead of the gate; it adds 10 ms to this strip. Off, it passes as is.
    #[serde(default)]
    pub strong: bool,
    /// Auto level (a slow gain rider) after the gate. Off, it passes as is. Off when missing; pf-core always sends
    /// it (on unless saved off).
    #[serde(default)]
    pub auto_level: bool,
}

/// Which device inputs feed a strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InputSpec {
    /// One channel, on both sides.
    Mono(usize),
    /// This channel and the next.
    Stereo(usize),
    /// Aux slot `n`'s pair (`Request::Aux`): silence while it has no source.
    Aux(usize),
    /// Jam stem `n`'s pair: the song's track with `JamTrack::stem` `n`, read ahead by this strip's latency (Mix
    /// mode). Such a strip is a jam track's rack: never sent to friends, heard with the monitor off.
    Jam(usize),
    /// [`InputSpec::Jam`] whose strip goes into the bus of the second stem (a track group's rack) instead of being
    /// heard itself, read ahead by both racks' latency. With no [`InputSpec::Bus`] on that stem, as [`InputSpec::Jam`].
    JamInto(usize, usize),
    /// A track group's rack: sums stem `n` (the song's tracks in it, each at its own gain and pan) and the strips
    /// sent into it, then its slots. A jam track's rack in every other way.
    Bus(usize),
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
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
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
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum InsertSpec {
    /// A VST3 plug-in from a scanned bundle.
    Vst3 {
        /// The bundle's path.
        bundle: PathBuf,
        /// The class id, 32 hex digits.
        class: String,
        /// Its saved state's component bytes, if any (base64 on the wire).
        #[serde(default, with = "base64_bytes")]
        component: Vec<u8>,
        /// Its saved state's controller bytes (base64 on the wire).
        #[serde(default, with = "base64_bytes")]
        controller: Vec<u8>,
        /// An instrument: plays its track's notes (`JamTrack::notes`, `Request::JamKey`). Only on an
        /// `InputSpec::Jam` strip, and first in it: its sound takes the place of what comes in.
        #[serde(default)]
        instrument: bool,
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
        /// Its saved state: the `ClassInfo` binary plist pf-plugins' `AuPlugin::state` writes, if any (base64 on the
        /// wire).
        #[serde(default, with = "base64_bytes")]
        state: Vec<u8>,
    },
    /// Test-only: aborts the engine process on its first block (the crash-marker test). Refused unless the
    /// engine was started with `--test-inserts`.
    TestAbort,
}

impl InsertSpec {
    pub(crate) fn is_instrument(&self) -> bool {
        matches!(self, Self::Vst3 { instrument: true, .. })
    }
}

impl InputSpec {
    /// The jam stem a jam track's strip reads (a bus strip has no track of its own).
    pub(crate) fn jam_stem(self) -> Option<usize> {
        match self {
            Self::Jam(k) | Self::JamInto(k, _) => Some(k),
            _ => None,
        }
    }

    /// `strip`, reading this input, made a jam track's rack when it is one.
    pub(crate) fn shape(self, strip: Strip) -> Strip {
        match self {
            Self::Jam(_) => strip.on_jam_track(),
            Self::JamInto(_, bus) => strip.into_bus(bus),
            Self::Bus(bus) => strip.summing(bus),
            _ => strip,
        }
    }

    pub(crate) fn to_route(self) -> InputRoute {
        match self {
            // No interface has 65,536 channels: an absurd one saturates to a channel the device lacks (silence).
            Self::Mono(c) => InputRoute::Mono(u16::try_from(c).unwrap_or(u16::MAX)),
            Self::Stereo(c) => InputRoute::Stereo(u16::try_from(c).unwrap_or(u16::MAX - 1)),
            // a slot or stem past the last reads a channel nothing writes: silence
            Self::Aux(k) if k < crate::edge::AUX => InputRoute::Stereo((crate::edge::AUX_BASE + 2 * k) as u16),
            Self::Jam(k) | Self::JamInto(k, _) | Self::Bus(k) if k < crate::jam::STEMS => {
                InputRoute::Stereo((crate::jam::STEM_BASE + 2 * k) as u16)
            }
            Self::Aux(_) | Self::Jam(_) | Self::JamInto(..) | Self::Bus(_) => InputRoute::Stereo(u16::MAX - 1),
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
