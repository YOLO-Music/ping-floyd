//! The mixer (#957, ADR-030): its state, the commands the mixer window sends, what it asks of the audio engine, and
//! the [`MixerVm`] the window draws. One owner, the mixer task (ADR-025). What it asks of the engine is plain data
//! ([`EngineChange`]) that `pf-desktop` maps onto `pf-engine`'s wire: `pf-core` never depends on the audio crates
//! (ADR-020), so it compiles to wasm.
//!
//! Saved as today: the inputs under `inputs` (mixer.js's fields, ADR-040), Protect under `protect` (`on`/`off`).
//! Each strip's 15 slots are Next's own, under `rack:<key>` (pf-audio's `Rack` JSON).

mod device;
mod device_list;
mod scenes;
pub(crate) use scenes::uuid;
mod vm;

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::presets::Json;

pub use device::{AudioDevice, DeviceChoiceVm, InputChoiceVm};
pub use device_list::{DeviceGroup, DeviceRow, device_groups};
pub use scenes::{RacksVm, SavedVm, SceneCommand};
pub use vm::{AddGuess, AudioDeviceVm, GateVm, JamStripVm, MasterVm, MixerVm, SlotVm, StripVm, Track};

mod command;
mod commands;
mod devices;
mod engine;
mod jam;
mod saving;
mod slots;
mod task;
pub use command::MixerCommand;
pub use engine::{
    AuxSource, BUFFERS, EngineChange, EngineInput, EngineMix, EngineOpen, EngineSlot, EngineStrip, JamRack, JamRoute,
};
use engine::{from_db, song_db, to_db};
use saving::{JAM_DRY, LOW_LATENCY_TYPE, clean_name, new_input, new_key};
pub use task::{MixerCore, spawn_mixer};

/// Who the Song (the backing track and the jam song) plays for: today's `rtc.playsFor` 'me', 'call', 'all'.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaysFor {
    /// Only you hear it.
    #[default]
    Me,
    /// Friends hear your copy through the call (the engine delays it by your interface's round trip).
    Call,
    /// Every app in your voice channel plays its own copy, in sync: never through the call too.
    Everyone,
}

/// Insert slots per strip (ADR-030, Logic's count).
pub const SLOTS: usize = 15;
/// The fader's bottom, dB: shown as −∞, sent as silence (fader.ts `FLOOR`).
pub const FLOOR_DB: f32 = -60.0;
/// The top of the jam song's own volume, dB.
pub const SONG_MAX_DB: f32 = 6.0;
/// A mic strip's noise suppression (today's `ns`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoiseMode {
    Off,
    /// The call's own noise suppression (the engine's AEC stage); nothing more on the strip.
    Standard,
    /// `RNNoise` on the strip (adds 10 ms).
    Strong,
}

impl NoiseMode {
    /// As saved.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Standard => "standard",
            Self::Strong => "strong",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        [Self::Off, Self::Standard, Self::Strong]
            .into_iter()
            .find(|m| m.as_str() == s)
    }
}

/// A gate's threshold until one is set (mixer.js).
pub const GATE_DB: f32 = -50.0;
/// Most strips one engine runs (pf-audio's `MAX_STRIPS`).
pub const MAX_STRIPS: usize = 16;
/// The engine's aux slots (pf-engine's `AUX`): at most this many apps play at once (Add app).
const AUX: usize = 4;
/// How long a device with no mic on it stays open once nothing holds it (today's `rtc.grace`).
const GRACE: Duration = Duration::from_secs(30);
/// How long a mic stays open after a call lets go: a redial's roster comes back within it.
const REDIAL: Duration = Duration::from_secs(5);
/// Built-ins the owner cut (#869): a saved slot holding one shows unavailable, bypassed, until removed (#993).
pub(crate) const CUT: &[(&str, &str)] = &[
    ("builtin:reverb", "Reverb"),
    ("builtin:delay", "Delay"),
    ("builtin:eq", "EQ"),
    ("builtin:compressor", "Compressor"),
];
/// Strip colours (mixer.js `STRIP_COLORS`); no colour picked: one by its place.
pub const COLORS: &[(&str, &str)] = &[
    ("red", "#f23f43"),
    ("orange", "#f0883e"),
    ("yellow", "#f2c94c"),
    ("green", "#3ecf6e"),
    ("teal", "#2dbdb6"),
    ("blue", "#00a8fc"),
    ("purple", "#a970ff"),
    ("pink", "#ec6cb9"),
];

/// A strip, stable while the mixer runs (its place can change).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StripId(pub u32);

/// One insert slot of one strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotAt {
    pub strip: StripId,
    /// 0 to 14.
    pub slot: usize,
}

/// A plug-in the scan found, as the slot picker lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plugin {
    /// As racks save it (`VST3-…`, an AU's).
    pub uid: String,
    pub name: String,
    pub vendor: String,
    /// The uids today's app gave it (its scan's, and `amp` for TONE3000): a slot saved with one becomes this one.
    pub aliases: Vec<String>,
    /// It plays notes: a track's sound in the jam room, never an insert.
    pub instrument: bool,
}

/// What the engine said of the device, for its strip.
#[derive(Clone, Debug, Default)]
struct Device {
    /// The open asked last; `None` once closed, failed or ended, so the next input change opens it again.
    asked: Option<EngineOpen>,
    /// It went out with no id: its failure comes back with its label.
    by_name: bool,
    /// The device's name, once the engine opened it.
    name: Option<String>,
    running: Option<String>,
    problem: Option<String>,
    round_trip: Option<String>,
    /// What the driver reports (input plus output), frames at 48 kHz, once the engine opened the device.
    reported: Option<u32>,
    /// The engine opened it in WASAPI exclusive mode.
    exclusive: bool,
    /// It's an ASIO driver: its id in [`Mixer::drivers`].
    driver: Option<String>,
}

/// A saved input, mixer.js's fields; the ones the mixer doesn't use yet ride along in `rest`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Input {
    #[serde(default)]
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    color: Option<String>,
    /// `guitar`: Low latency (kept so today's app still reads it).
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    /// The fader, linear.
    #[serde(default = "one")]
    gain: f64,
    /// In 1 or In 2 (0 or 1); none: both. A float: the cleaned JSON keeps numbers as JS does.
    #[serde(default)]
    channel: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    threshold: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trim: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pan: Option<f32>,
    #[serde(default)]
    muted: bool,
    #[serde(default = "yes")]
    send: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    gate: bool,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

impl Input {
    /// A DAW strip: a stereo pair, with its own noise choice.
    fn music(&self) -> bool {
        self.rest.get("music").and_then(Value::as_bool) == Some(true)
    }
}

fn one() -> f64 {
    1.0
}
fn yes() -> bool {
    true
}
#[allow(clippy::trivially_copy_pass_by_ref)] // serde passes a reference
fn is_false(b: &bool) -> bool {
    !b
}

/// A saved slot: pf-audio's `SavedInsert`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Saved {
    uid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    state: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    bypass: bool,
}

/// Next's saved strip (pf-audio's `Rack`, its slots only; the rest kept as it was).
#[derive(Debug, Default, Serialize, Deserialize)]
struct RackFile {
    #[serde(default)]
    slots: Vec<Option<Saved>>,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

#[derive(Clone, Debug)]
struct Slot {
    saved: Saved,
    /// The engine couldn't load it.
    failed: Option<String>,
    /// How often its state changed here (never saved).
    turns: u32,
}

#[derive(Clone, Debug)]
struct Strip {
    id: StripId,
    input: Input,
    slots: [Option<Slot>; SLOTS],
    /// Never saved: Listen on speakers would feed back at launch.
    listen: bool,
    solo: bool,
    /// Its rack's latency, frames at 48 kHz, as the engine last said (never saved).
    latency: u32,
}

impl Strip {
    fn low_latency(&self) -> bool {
        self.input.kind.as_deref() == Some(LOW_LATENCY_TYPE)
    }

    /// Mic strips have the gate; Low latency strips (their sound is the rack's) and apps don't.
    fn has_gate(&self) -> bool {
        !self.low_latency() && self.input.app.is_none() && !self.daw()
    }

    /// What it plays through an aux slot (an app, or a DAW on a virtual cable); `None`: it's on the device.
    fn aux(&self) -> Option<AuxSource> {
        match &self.input.app {
            Some(app) => Some(AuxSource::App(app.clone())),
            None => (self.input.rest.get("cable").and_then(Value::as_str)).map(|id| self.aux_device(id)),
        }
    }

    /// Its input on device `id` as an aux source: a DAW's pair, else In 1 + 2 or the one input picked.
    fn aux_device(&self, id: &str) -> AuxSource {
        AuxSource::Device {
            id: id.to_owned(),
            first: self.input.channel.map_or(0, |c| c as u16),
            mono: !self.daw() && self.input.channel.is_some(),
        }
    }

    /// A DAW (music) strip: today's `music` input, a pair from its channel.
    fn daw(&self) -> bool {
        self.input.rest.get("music").and_then(Value::as_bool) == Some(true)
    }

    /// Add input › Vocal (today's `vocal`): sent with your voice unless an amp is on it.
    fn vocal(&self) -> bool {
        self.input.rest.get("vocal").and_then(Value::as_bool) == Some(true)
    }

    /// Its noise suppression, as saved (a DAW strip's own choice, default Off; else default Standard).
    fn noise(&self) -> NoiseMode {
        let (key, default) = if self.input.music() {
            ("nsMusic", NoiseMode::Off)
        } else {
            ("ns", NoiseMode::Standard)
        };
        // read leniently: a value that isn't one of ours is the default, never a lost input
        let saved = self.input.rest.get(key).and_then(Value::as_str);
        saved.and_then(NoiseMode::parse).unwrap_or(default)
    }

    /// Auto level: on unless saved off (today's `agc: false`).
    fn auto_level(&self) -> bool {
        self.input.rest.get("agc").and_then(Value::as_bool) != Some(false)
    }

    /// Its rack's storage key, once it has one (its first slot gives it one).
    fn rack_key(&self) -> Option<String> {
        self.input.key.as_ref().map(|k| format!("rack:{k}"))
    }
}

/// The mixer's state. [`Mixer::apply`] changes it and says what the engine must hear; [`Mixer::vm`] draws it.
#[allow(clippy::struct_excessive_bools)] // unrelated flags, not one state
pub struct Mixer {
    strips: Vec<Strip>,
    deafened: bool,
    /// The jam's Mix mode racks, after `strips` in the engine (as many as fit); the jam track's id in `input.id`.
    jam: Vec<Strip>,
    /// Each `jam` rack's place among the track groups' racks.
    jam_routes: Vec<JamRoute>,
    next: u32,
    protect: bool,
    /// Where friends and Hear play: the output pair from this channel (0: Out 1 + 2).
    first_output: u16,
    /// The same on [`Self::output_pick`]'s device. Saved.
    other_output: u16,
    /// How late the song goes into the call ([`MixerCommand::TrackDelay`]).
    track_delay: Option<u32>,
    plugins: Vec<Plugin>,
    /// A scan's list has arrived.
    scanned: bool,
    /// The engine's input devices; `None` until it lists them.
    devices: Option<Vec<AudioDevice>>,
    device: Device,
    /// The ASIO drivers the engine opened: Windows' list has none. Saved under `drivers`, on this computer only.
    drivers: Vec<AudioDevice>,
    /// The saved drivers that didn't open, and why: their strips are silent until the next list tries them again.
    gone_drivers: std::collections::BTreeMap<String, String>,
    /// Who needs the device open: (the window, a call, the jam room), as today's `rtc.hold`.
    held: (bool, bool, bool),
    channel: Option<bool>,
    /// A jam take is under way, and a Shared switch came during it: the device reopens when it ends.
    taking: (bool, bool),
    /// The devices listed during the take: they count once it ends, so no strip changes its mic mid-take.
    held_list: Option<Vec<AudioDevice>>,
    /// Where friends play during a take ([`Mixer::output_device`]'s answer, empty: the strips' own device): it moves
    /// only once that device is gone.
    take_output: Option<String>,
    /// The ids of devices ever seen connected beside another with the same name (an output's after `out:`): neither is
    /// the other come back.
    /// Saved under `twins`, on this computer only.
    twins: std::collections::HashSet<String>,
    /// Frames per callback the device opens with. Saved under `buffer`.
    buffer: u32,
    /// The inputs (as listed) whose Windows device the user chose to run shared. Saved under `shared`.
    shared_inputs: Vec<String>,
    /// Why the buffer went up by itself (dropouts), until one is picked.
    buffer_note: Option<String>,
    /// Open with nothing holding it: how long it stays so before [`MixerCommand::Sleep`].
    idle: Option<Duration>,
    /// The last hold to let go was the call's (a redial lets go for a moment).
    call_let_go: bool,
    /// Why the audio engine can't run.
    engine_problem: Option<String>,
    /// Where friends and Hear play: the device picked (its id), if not the one the strips run on. Saved.
    output_pick: Option<String>,
    /// Its name, to say which device is unplugged. Saved.
    output_name: Option<String>,
    output_problem: Option<String>,
    /// Why each aux slot's app doesn't play.
    app_problems: [Option<String>; AUX],
    /// What the engine was last told of the aux slots and the output device: only changes are sent.
    sent: Sent,
    /// The saved scenes and strip presets, checked.
    scenes: Vec<Json>,
    presets: Vec<Json>,
    /// The account's effect racks, while its server keeps them.
    account_racks: Option<RacksVm>,
    /// A save of the racks not yet on the server: what to say after its status.
    racks_saving: Option<String>,
    /// Plug-in names saved with them, for one not installed here.
    rack_names: std::collections::BTreeMap<String, String>,
    /// The mix's fingerprint as last saved or loaded as a scene.
    last_scene: Option<String>,
    /// The Scenes panel's last word: saved, loaded, what was left out.
    scene_status: Option<String>,
    /// The Song's Plays for: not saved, back to Me when the call ends.
    plays_for: PlaysFor,
    /// While a play for everyone runs: the pick it replaced, put back after.
    plays_was: Option<PlaysFor>,
    /// The jam song's own volume (dB) and Mute. Saved under `songVolume` and `songMute`.
    song: (f32, bool),
}

/// The aux slots' apps and the output device, as the engine was told.
#[derive(Clone, Debug, Default, PartialEq)]
struct Sent {
    aux: [Option<AuxSource>; AUX],
    output: Option<(String, u16)>,
    direct: bool,
    track_send: bool,
    song: (f32, bool),
}
