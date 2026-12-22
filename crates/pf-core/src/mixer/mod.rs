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
use tokio::sync::{mpsc, watch};

use crate::helpers::presets::{Json, input_of};
use crate::platform::{MaybeSend, Storage};
use crate::vm::Revised;

pub use device::{AudioDevice, DeviceChoiceVm, InputChoiceVm};
pub use device_list::{DeviceGroup, DeviceRow, device_groups};
pub use scenes::{RacksVm, SavedVm, SceneCommand};
pub use vm::{AddGuess, AudioDeviceVm, GateVm, JamStripVm, MasterVm, MixerVm, SlotVm, StripVm, Track};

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
}

/// What the mixer window asks (ADR-026).
#[derive(Clone, Debug, PartialEq)]
pub enum MixerCommand {
    /// Add input: a device input (`id`, its `label`), as a Low latency strip or a mic strip.
    AddInput {
        id: String,
        label: String,
        low_latency: bool,
    },
    /// Add input › Vocal: a mic you sing into, no noise suppression or gate, Low latency on an interface. It goes
    /// with your voice until an amp is put on it.
    AddVocal,
    /// The strip's processing back to a new strip's, fader 0 dB and pan centred; its source, name and colour stay.
    ResetStrip(StripId),
    /// Its × (never the last strip).
    Remove(StripId),
    /// Move a strip to place `to` (its grip: a drag, ← →, or its menu).
    Move {
        strip: StripId,
        to: usize,
    },
    Fader {
        strip: StripId,
        db: f32,
    },
    /// −1 (left) to 1 (right).
    Pan {
        strip: StripId,
        pan: f32,
    },
    /// −24 to +24 dB.
    Trim {
        strip: StripId,
        db: f32,
    },
    Send {
        strip: StripId,
        on: bool,
    },
    Mute {
        strip: StripId,
        on: bool,
    },
    Listen {
        strip: StripId,
        on: bool,
    },
    Solo {
        strip: StripId,
        on: bool,
    },
    /// The Low latency lamp: on puts the strip on the instrument track (and unmutes it, as today).
    LowLatency {
        strip: StripId,
        on: bool,
    },
    /// A mic strip's noise gate.
    Gate {
        strip: StripId,
        on: bool,
    },
    /// A mic strip's noise suppression: Off, Standard or Strong (`RNNoise`). A DAW (music) strip keeps its own choice.
    Noise {
        strip: StripId,
        mode: NoiseMode,
    },
    /// A mic strip's Auto level (a slow gain rider; on unless turned off, as today).
    AutoLevel {
        strip: StripId,
        on: bool,
    },
    /// Its threshold, dBFS (−100 to 0); moves live.
    Threshold {
        strip: StripId,
        db: f32,
    },
    /// Record a dry copy (the strip's DRY chip): its jam takes also keep the input before the rack. Off unless
    /// turned on, saved with the input as today's `recordDry`.
    RecordDry {
        strip: StripId,
        on: bool,
    },
    /// Up to 24 characters; empty goes back to the default name.
    Name {
        strip: StripId,
        name: String,
    },
    /// One of [`COLORS`]' names, or `None` for the one by its place.
    Color {
        strip: StripId,
        color: Option<String>,
    },
    /// Protect from clipping, on the master (To call).
    Protect(bool),
    /// The Song's Plays for pick (the Song strip's and the jam bar's, today's `playsFor`). Not saved. Ignored
    /// during a play for everyone (the jam bar ends the play first: `Together(false)`).
    PlaysFor(PlaysFor),
    /// The jam song's own volume on this computer, dB ([`FLOOR_DB`] is −∞, at most [`SONG_MAX_DB`]): what you hear of it
    /// and what goes Into the call. Saved. Never its click, the backing track, takes or exports.
    SongVolume(f32),
    /// The same for its Mute. Saved.
    SongMute(bool),
    /// A play for everyone runs (or ended): the song plays for Everyone meanwhile (friends play their own copy: no
    /// track send), and back to the pick before after, unless another was picked meanwhile.
    Together(bool),
    /// Put a scanned plug-in in a slot (empty, or replace), or empty it with `None`.
    Place {
        at: SlotAt,
        uid: Option<String>,
    },
    Bypass {
        at: SlotAt,
        on: bool,
    },
    /// A slot dragged onto another: within a strip the ones between shift over; onto another strip the two swap;
    /// `copy` (Alt/Option-drag) puts a copy there, state and all.
    MoveInsert {
        from: SlotAt,
        to: SlotAt,
        copy: bool,
    },
    /// Open a slot's plug-in editor (the engine's own window).
    OpenEditor(SlotAt),
    /// The scan's plug-ins, for the slot picker.
    Plugins(Vec<Plugin>),
    /// Send the whole state again: the engine just started.
    Resync,
    /// The mixer's window opened: it holds the device open.
    Shown,
    /// The mixer's window closed: Hear and Solo go off, as nothing shows them (today's close stops its mix), and
    /// it lets go of the device.
    Closed,
    /// A call started (or ended): it holds the device open too.
    InCall(bool),
    /// You left the voice channel, or moved to another: Plays for goes back to Just me.
    LeftChannel,
    /// Your voice channel: `None` out of one, else whether someone else is in it. ([`MixerCommand::InCall`] can't
    /// say: a cue holds it too.)
    InChannel(Option<bool>),
    /// The voice channel's Mute is on, as [`MixerVm::mute_the_call`] asked: the lone strip's own Mute goes.
    CallMuted,
    /// The call's Deafen: Hear and Solo are silent under it, and come back after.
    Deafened(bool),
    /// A plug-in's state changed in the engine (a knob in its editor): kept with its slot, if `uid` still sits there.
    SlotState {
        strip: usize,
        slot: usize,
        uid: String,
        state: String,
    },
    /// The engine couldn't load the insert at strip `strip` (its place), slot `slot`: the plug-in `uid` (`None`: the
    /// slot's, whatever it holds).
    InsertFailed {
        strip: usize,
        slot: usize,
        uid: Option<String>,
        reason: String,
    },
    /// The plug-in at strip `strip` (its place), slot `slot` crashed the engine twice, so the engine bypassed it:
    /// it's kept off (saved), until you turn it back on.
    Crashed {
        strip: usize,
        slot: usize,
        name: String,
        uid: String,
    },
    /// Measure the round trip: a loud click out on Out 1, found again on the device strip's input (a cable).
    Measure,
    /// The engine opened the device: its name, its API's, and why exclusive mode was passed over; an ASIO driver's
    /// input and output channels, as no list has it.
    Picked {
        device: String,
        path: String,
        refused: Option<String>,
        driver: Option<(u16, u16)>,
    },
    /// The driver's reported latency (input plus output) in frames at 48 kHz, or `None` if it reports nothing.
    Reported(Option<u32>),
    /// Open the device with this many frames per callback (64, 128 or 256).
    Buffer(u32),
    /// Windows: Use shared mode / Try exclusive mode on the Low latency input's device, kept per device (today's `native.shared`).
    Shared(bool),
    /// The device kept missing its deadline (more than 5 dropouts in a minute): the buffer goes up one size and
    /// stays so, as today's Mac falls back to its larger buffer.
    Dropouts,
    /// A strip's rack latency, by its place, in frames at 48 kHz (the engine's word, after a plug-in reports it).
    StripLatency {
        strip: usize,
        frames: u32,
    },
    /// The audio engine can't run (why, in the user's words), or runs again (`None`).
    EngineDown(Option<String>),
    /// Retry, on the engine's or the device's red line: the device opens again (which starts a stopped engine).
    Retry,
    /// The grace after the last hold let go ran out ([`Mixer::idle`]): the device closes, and the engine sleeps.
    Sleep,
    /// The device couldn't open, or stopped by itself (in the user's words): closed until an input changes.
    DeviceProblem(String),
    /// The device asked for by this id, or by this label where the open had none (`None`: not said), couldn't open. A
    /// late one, of an open another replaced since, is nothing.
    OpenFailed {
        label: Option<String>,
        reason: String,
    },
    /// A round trip in frames (`None`: no click came back), or why it couldn't be measured.
    Measured(Result<Option<u32>, String>),
    /// A song is open in the jam room (or none is): it holds the device open too, so the song plays.
    Jam(bool),
    /// A jam take is under way (or ended): a Shared/exclusive switch waits for its end, so the take isn't cut.
    Taking(bool),
    /// The engine's devices, for the device picker.
    Devices(Vec<AudioDevice>),
    /// The engine couldn't list them: the last good list holds.
    DevicesFailed,
    /// Run the strips on this device (its id, as listed).
    Device(String),
    /// A strip's input on the device: one channel, or `None` for In 1 + 2.
    Channel {
        strip: StripId,
        channel: Option<u16>,
    },
    /// Where friends and Hear play: the output pair from this channel (0: Out 1 + 2) of the device they play on.
    Output(u16),
    /// One strip's input device (its id, as listed): beside the one the others run on (today's Other input).
    StripDevice {
        strip: StripId,
        id: String,
    },
    /// How late the song goes into the call, frames at 48 kHz: the device's round trip, as the engine knows it.
    TrackDelay(u32),
    /// Where friends and Hear play: another device (its id, as listed), or `None` for the device the strips run on.
    OutputDevice(Option<String>),
    /// The engine plays there (`None`), or why it can't (it fell back to the device the strips run on).
    OutputProblem(Option<String>),
    /// Add app: a strip of an app's sound, by its process name (`pf_capture::Source.app`).
    AddApp(String),
    /// Aux slot `slot`'s app plays (`None`), or why it can't.
    AppProblem {
        slot: usize,
        problem: Option<String>,
    },
    /// Add input › DAW / Music: a stereo pair on the device for a DAW's output (an interface's Loopback, or a
    /// virtual cable), no gate, as today's music strip.
    AddDaw,
    /// Scenes and strip presets.
    Scene(SceneCommand),
    /// The jam room's racks: one per track of `song` that is kept or has saved inserts (empty: none). Each is strip `n` of the jam's,
    /// after the mixer's own while there's room (16 in all), its slots saved as `rack:jam-<song>-<track>`.
    JamRacks {
        song: String,
        tracks: Vec<JamRack>,
    },
    /// Mix's Wet/Dry flips (#1134): jam track `track`'s regions that play Dry, kept in its rack's file so they last
    /// across a song close.
    JamDry {
        track: String,
        clips: Vec<Value>,
    },
}

/// One jam track in Mix mode: its rack's strip plays the track's stem (`EngineInput::Jam`), at its gain and pan.
#[derive(Clone, Debug, PartialEq)]
pub struct JamRack {
    /// The song's track id.
    pub track: String,
    pub name: String,
    pub gain_db: f32,
    /// −1 (left) to 1 (right).
    pub pan: f32,
    /// Load its rack even with no saved insert (Mix shows every track; an insert being added).
    pub keep: bool,
}

/// A strip's mix as the engine takes it.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(clippy::struct_excessive_bools)] // one lamp each, as the engine's
pub struct EngineMix {
    pub trim_db: f32,
    /// −100 or lower is silence.
    pub fader_db: f32,
    pub pan: f32,
    pub send: bool,
    pub listen: bool,
    pub solo: bool,
    pub mute: bool,
}

/// Which device input feeds a strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineInput {
    Mono(u16),
    /// This channel and the next.
    Stereo(u16),
    /// Aux slot `n` (an app's sound); past the last, silence.
    Aux(u16),
    /// Jam stem `n`: a Mix mode track, through this strip's rack.
    Jam(u16),
}

/// One slot's insert as the engine loads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineSlot {
    pub uid: String,
    pub name: String,
    /// Its saved state, base64, as the plug-in gave it.
    pub state: Option<String>,
    pub bypass: bool,
}

/// One strip as the engine builds it.
#[derive(Clone, Debug, PartialEq)]
pub struct EngineStrip {
    /// The mixer's own id for it, the same in every layout.
    pub id: u32,
    pub input: EngineInput,
    pub mix: EngineMix,
    /// On the instrument track instead of the voice track (every Low latency strip).
    pub instrument: bool,
    /// A mic strip's gate: (on, threshold dBFS).
    pub gate: Option<(bool, f32)>,
    /// A mic strip's Strong noise suppression (`RNNoise`), ahead of its gate.
    pub strong: bool,
    /// A mic strip's Auto level, after its gate.
    pub auto_level: bool,
    pub slots: Vec<Option<EngineSlot>>,
}

/// What the mixer asks of the engine; strips are by place, as the engine numbers them.
#[derive(Clone, Debug, PartialEq)]
pub enum EngineChange {
    /// Every strip, replacing the running ones.
    Strips(Vec<EngineStrip>),
    Mix {
        strip: usize,
        mix: EngineMix,
    },
    /// The monitor master: on while any strip listens or is soloed; friends and it play on the output pair from
    /// `first_output`.
    Monitor {
        on: bool,
        first_output: u16,
    },
    Place {
        strip: usize,
        slot: usize,
        insert: Option<EngineSlot>,
    },
    Bypass {
        strip: usize,
        slot: usize,
        on: bool,
    },
    OpenEditor {
        strip: usize,
        slot: usize,
    },
    /// A drag within a strip: slot `i` takes what was in `order[i]` (the running plug-ins move, nothing reloads).
    Reorder {
        strip: usize,
        order: Vec<usize>,
    },
    /// Two slots swap, on two strips, plug-ins and all.
    Move {
        from: (usize, usize),
        to: (usize, usize),
    },
    Protect {
        on: bool,
    },
    /// The track bus (the backing track and the jam song) onto the instrument track to friends.
    TrackSend {
        on: bool,
    },
    /// The jam song's level, heard and sent: linear, 0 while muted.
    SongOut {
        gain: f32,
    },
    Gate {
        strip: usize,
        on: bool,
        threshold_db: f32,
        /// Strong noise suppression.
        strong: bool,
        auto_level: bool,
    },
    /// Open the device the strips run on (replacing the one open), picked as today's app picks it.
    Open(EngineOpen),
    /// Close the device.
    Close,
    /// A lone plain mic goes to friends as it is: no Protect, no soft clip (today's direct mic).
    Direct(bool),
    /// Aux slot `slot` plays this, or nothing.
    Aux {
        slot: usize,
        source: Option<AuxSource>,
    },
    /// Friends and Hear play on another device (its id, the output pair's first channel), or `None` for the device the
    /// strips run on.
    Output(Option<(String, u16)>),
    /// A round trip: a click out on `output`, found again on `input`.
    Measure {
        output: usize,
        input: usize,
    },
}

/// What an aux slot plays: a strip not on the device the strips run on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuxSource {
    /// An app's sound, by its process name (Add app).
    App(String),
    /// Another device than the one the strips run on, by its id: a mic beside the interface, or a DAW strip's virtual
    /// cable (VB-CABLE, `BlackHole`).
    Device {
        id: String,
        /// The pair's first input, or the one input.
        first: u16,
        /// `first` alone, on both sides.
        mono: bool,
    },
}

/// The device the strips run on: the first Low latency strip's input, else the first device strip's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineOpen {
    /// That strip's input as listed (empty: the system's).
    pub label: String,
    /// The listed device's id, so of two with the same name the right one opens (empty: not listed yet).
    pub id: String,
    /// The other strips' inputs, for when no driver matches `label`.
    pub others: Vec<String>,
    /// Never exclusive: no Low latency strip needs it, and a mic is shared with other apps.
    pub shared: bool,
    /// Input channels to open: the device's own, up to 8.
    pub inputs: u16,
    /// Output channels to open: the device's own, up to 8 (friends and Hear play on a pair of them).
    pub outputs: u16,
    /// Frames per callback: one of [`BUFFERS`].
    pub buffer: u32,
}

/// The buffer sizes the picker offers (frames at 48 kHz): smaller is lower latency and less forgiving.
pub const BUFFERS: [u32; 3] = [64, 128, 256];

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

/// A jam rack's Dry flips in its file and its input (today's racks already have a `dry` key of their own).
const JAM_DRY: &str = "jamDry";

#[derive(Clone, Debug)]
struct Slot {
    saved: Saved,
    /// The engine couldn't load it.
    failed: Option<String>,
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

/// Today's saved `type` for a Low latency strip: the current app reads this file too, so the value stays.
const LOW_LATENCY_TYPE: &str = "guitar";

/// 16 random bytes as hex, a strip's rack key.
fn new_key() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b); // shortcut: no randomness only makes keys repeat (all zero), never panics
    format!("{:032x}", u128::from_le_bytes(b))
}

fn to_db(gain: f64) -> f32 {
    if gain <= 0.001 {
        FLOOR_DB
    } else {
        20.0 * gain.log10() as f32
    }
}

/// A song volume within its fader; 0 dB for one that isn't a number.
fn song_db(db: f32) -> f32 {
    if db.is_finite() {
        db.clamp(FLOOR_DB, SONG_MAX_DB)
    } else {
        0.0
    }
}

fn from_db(db: f32) -> f64 {
    if db <= FLOOR_DB {
        0.0
    } else {
        10f64.powf(f64::from(db) / 20.0)
    }
}

impl Mixer {
    /// The saved mix, or one default input (the system's mic) when nothing is saved.
    pub fn load(st: &impl Storage) -> Self {
        let inputs: Vec<Input> = st
            .get("inputs")
            .and_then(|t| serde_json::from_str::<Vec<Value>>(&t).ok())
            .unwrap_or_default()
            .iter()
            .filter_map(|v| input_of(&Json::from_value(v)))
            .filter_map(|j| serde_json::from_value(j.to_value()).ok())
            .take(MAX_STRIPS)
            .collect();
        let mut m = Self {
            strips: Vec::new(),
            deafened: false,
            jam: Vec::new(),
            next: 0,
            protect: st.get("protect").as_deref() != Some("off"),
            first_output: st.get("monitorOutput").and_then(|t| t.parse().ok()).unwrap_or(0),
            other_output: (st.get("monitorDeviceOutput").and_then(|t| t.parse().ok())).unwrap_or(0),
            track_delay: None,
            plugins: Vec::new(),
            scanned: false,
            devices: None,
            device: Device::default(),
            drivers: device::saved_drivers(st),
            gone_drivers: std::collections::BTreeMap::new(),
            output_pick: st.get("monitorDevice").filter(|d| !d.is_empty()),
            output_name: st.get("monitorDeviceName").filter(|d| !d.is_empty()),
            output_problem: None,
            app_problems: Default::default(),
            sent: Sent::default(),
            held: (false, false, false),
            channel: None,
            taking: (false, false),
            held_list: None,
            take_output: None,
            twins: (st.get("twins").and_then(|t| serde_json::from_str(&t).ok())).unwrap_or_default(),
            buffer_note: None,
            idle: None,
            call_let_go: false,
            engine_problem: None,
            buffer: st
                .get("buffer")
                .and_then(|b| b.parse().ok())
                .filter(|b| BUFFERS.contains(b))
                .unwrap_or(128),
            shared_inputs: st
                .get("shared")
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default(),
            scenes: Vec::new(),
            presets: Vec::new(),
            account_racks: None,
            racks_saving: None,
            rack_names: std::collections::BTreeMap::new(),
            last_scene: None,
            scene_status: None,
            plays_for: PlaysFor::Me,
            plays_was: None,
            song: (
                (st.get("songVolume").and_then(|t| t.parse().ok())).map_or(0.0, song_db),
                st.get("songMute").as_deref() == Some("on"),
            ),
        };
        m.reread(st);
        let unnamed = inputs.is_empty() || inputs.iter().any(|i| !i.rest.contains_key("arm"));
        for input in inputs {
            m.push(input, st);
        }
        if m.strips.is_empty() {
            m.push(new_input(String::new(), String::new(), false), st);
        }
        m.settle_lone();
        if unnamed {
            m.save_inputs(st); // kept at once, or the next launch would name them anew
        }
        m
    }

    fn push(&mut self, input: Input, st: &impl Storage) {
        let strip = self.strip_of(input, st);
        self.strips.push(strip);
    }

    /// A new strip for `input`, its saved rack loaded (a cut built-in stays, shown unavailable).
    fn strip_of(&mut self, input: Input, st: &impl Storage) -> Strip {
        let mut strip = Strip {
            id: StripId(self.next),
            input,
            slots: [const { None }; SLOTS],
            listen: false,
            solo: false,
            latency: 0,
        };
        self.next += 1;
        // the strip's id restarts with each launch: what outlasts it, for the jam room's arms
        strip.input.rest.entry("arm").or_insert_with(|| new_key().into());
        let rack: RackFile = strip
            .rack_key()
            .and_then(|k| st.get(&k))
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        // a jam rack's Dry flips ride in its file
        if let Some(d) = rack.rest.get(JAM_DRY) {
            strip.input.rest.insert(JAM_DRY.into(), d.clone());
        }
        for (slot, saved) in strip.slots.iter_mut().zip(rack.slots.into_iter().take(SLOTS)) {
            *slot = saved.map(|saved| Slot { saved, failed: None });
        }
        strip
    }

    /// Everything the engine needs after a start (or its restart): the strips, the monitor and Protect.
    pub fn start(&self) -> Vec<EngineChange> {
        vec![
            self.layout(),
            self.monitor_change(),
            EngineChange::Protect { on: self.protect },
        ]
    }

    fn layout(&self) -> EngineChange {
        let jam = self.jam_shown().iter().enumerate().map(|(k, s)| self.jam_strip(k, s));
        EngineChange::Strips(self.strips.iter().map(|s| self.engine_strip(s)).chain(jam).collect())
    }

    /// The jam racks that fit beside the mixer's strips.
    fn jam_shown(&self) -> &[Strip] {
        &self.jam[..self.jam.len().min(MAX_STRIPS.saturating_sub(self.strips.len()))]
    }

    /// Jam rack `k`: stem `k` through its slots, heard and never sent (the engine makes sure of both).
    fn jam_strip(&self, k: usize, s: &Strip) -> EngineStrip {
        EngineStrip {
            id: s.id.0,
            input: EngineInput::Jam(k as u16),
            mix: EngineMix {
                trim_db: 0.0,
                fader_db: to_db(s.input.gain),
                pan: s.input.pan.unwrap_or(0.0),
                send: false,
                listen: true,
                solo: false,
                mute: false,
            },
            instrument: false,
            gate: None,
            strong: false,
            auto_level: false,
            slots: (s.slots.iter())
                .map(|x| x.as_ref().map(|x| self.engine_slot(&x.saved)))
                .collect(),
        }
    }

    /// The racks for `tracks` of `song`: a kept track keeps its strip (its plug-ins run on), a new one loads its
    /// saved rack.
    fn jam_racks(&mut self, song: &str, mut tracks: Vec<JamRack>, st: &impl Storage) -> Vec<EngineChange> {
        // Jam runs only the tracks that have inserts: a strip is one of 16
        tracks.retain(|t| {
            t.keep
                || (st.get(&format!("rack:jam-{song}-{}", t.track)))
                    .and_then(|f| serde_json::from_str::<RackFile>(&f).ok())
                    .is_some_and(|f| f.slots.iter().any(Option::is_some))
        });
        let same = self.jam.len() == tracks.len()
            && (self.jam.iter().zip(&tracks))
                .all(|(s, t)| s.input.key.as_deref() == Some(&format!("jam-{song}-{}", t.track)));
        let mut old = std::mem::take(&mut self.jam);
        for t in tracks {
            let key = format!("jam-{song}-{}", t.track);
            let kept = old.iter().position(|s| s.input.key.as_deref() == Some(&key));
            let mut strip = if let Some(i) = kept {
                old.swap_remove(i)
            } else {
                let mut input = new_input(t.track, String::new(), false);
                input.key = Some(key);
                self.strip_of(input, st)
            };
            strip.input.name = Some(t.name);
            strip.input.gain = from_db(t.gain_db);
            strip.input.pan = Some(t.pan.clamp(-1.0, 1.0));
            self.jam.push(strip);
        }
        if !same {
            return vec![self.layout()];
        }
        // the same racks: only their volumes and pans
        let n = self.strips.len();
        (self.jam_shown().iter().enumerate())
            .map(|(k, s)| EngineChange::Mix {
                strip: n + k,
                mix: self.jam_strip(k, s).mix,
            })
            .collect()
    }

    /// The strip at engine place `i`: the mixer's, then the jam's.
    fn place(&self, i: usize) -> Option<&Strip> {
        self.strips
            .get(i)
            .or_else(|| self.jam_shown().get(i - self.strips.len()))
    }

    fn place_mut(&mut self, i: usize) -> Option<&mut Strip> {
        let n = self.strips.len();
        if i < n {
            self.strips.get_mut(i)
        } else {
            let shown = self.jam_shown().len();
            self.jam[..shown].get_mut(i - n)
        }
    }

    fn monitor(&self) -> bool {
        !self.deafened && self.strips.iter().any(|s| s.listen || s.solo)
    }

    fn monitor_change(&self) -> EngineChange {
        EngineChange::Monitor {
            on: self.monitor(),
            first_output: self.first_output(),
        }
    }

    fn fader_max(&self) -> f32 {
        // +18 dB with a Low latency strip: a quiet capture needs ~+13 to sit with voices (mixer.js)
        if self.strips.iter().any(Strip::low_latency) {
            18.0
        } else {
            6.0
        }
    }

    fn engine_mix(&self, s: &Strip) -> EngineMix {
        let db = to_db(s.input.gain).min(self.fader_max());
        EngineMix {
            trim_db: s.input.trim.unwrap_or(0.0),
            fader_db: if db <= FLOOR_DB { -100.0 } else { db },
            pan: s.input.pan.unwrap_or(0.0),
            send: s.input.send,
            listen: s.listen,
            solo: s.solo,
            mute: s.input.muted,
        }
    }

    fn engine_strip(&self, s: &Strip) -> EngineStrip {
        EngineStrip {
            id: s.id.0,
            // shortcut: In 1/In 2 of the engine's one device; picking a strip's device lands with device settings.
            // today's `music` strip holds a pair from its channel (mixer.js), kept in `rest`
            input: match (s.input.channel, s.input.rest.get("music").and_then(Value::as_bool)) {
                _ if self.aux_of(s).is_some() => EngineInput::Aux(self.aux_slot(s) as u16),
                // unplugged, or not known yet: silence, never another mic
                _ if self.missing(s) || self.not_found_yet(s) => EngineInput::Aux(AUX as u16),
                (None, _) => EngineInput::Stereo(0),
                (Some(c), Some(true)) => EngineInput::Stereo(c as u16),
                (Some(c), _) => EngineInput::Mono(c as u16),
            },
            mix: self.engine_mix(s),
            instrument: self.on_instrument(s),
            gate: s
                .has_gate()
                .then(|| (s.input.gate, s.input.threshold.unwrap_or(GATE_DB))),
            strong: s.has_gate() && s.noise() == NoiseMode::Strong,
            auto_level: s.has_gate() && s.auto_level(),
            slots: s
                .slots
                .iter()
                .map(|x| x.as_ref().map(|x| self.engine_slot(&x.saved)))
                .collect(),
        }
    }

    fn engine_slot(&self, s: &Saved) -> EngineSlot {
        EngineSlot {
            uid: s.uid.clone(),
            name: self.plugin_name(&s.uid),
            state: s.state.clone(),
            bypass: s.bypass,
        }
    }

    /// Today's amp None (a hardware amp you already hear): strip `i`'s amp was taken out, so an instrument strip
    /// left with none turns its Hear off; a vocal's (a mic strip) keeps it.
    fn amp_none(&mut self, i: usize) -> Vec<EngineChange> {
        let Some(s) = self.strips.get(i).filter(|s| s.low_latency() && !s.vocal() && s.listen) else {
            return vec![];
        };
        if (s.slots.iter().flatten()).any(|x| self.is_amp(&x.saved.uid)) {
            return vec![];
        }
        self.strips[i].listen = false;
        vec![
            EngineChange::Mix {
                strip: i,
                mix: self.engine_mix(&self.strips[i]),
            },
            self.monitor_change(),
        ]
    }

    /// An amp: today's amp slot, or TONE3000's plug-in (by its name or maker, as its credit).
    fn is_amp(&self, uid: &str) -> bool {
        let t3000 = |t: &str| t.to_ascii_uppercase().contains("TONE3000");
        uid == "amp" || (self.plugins.iter()).any(|p| p.uid == uid && (t3000(&p.name) || t3000(&p.vendor)))
    }

    /// The scanned plug-in's name; never its id.
    fn plugin_name(&self, uid: &str) -> String {
        self.plugins.iter().find(|p| p.uid == uid).map_or_else(
            || {
                let saved = self.rack_names.get(uid).cloned();
                saved.unwrap_or_else(|| {
                    if self.scanned {
                        "Plug-in not found"
                    } else {
                        "Plug-in loading…"
                    }
                    .to_owned()
                })
            },
            |p| p.name.clone(),
        )
    }

    fn at(&self, id: StripId) -> Option<usize> {
        self.strips.iter().position(|s| s.id == id)
    }

    /// A slot's strip by id, the jam's racks too: its engine place.
    fn slot_at(&self, id: StripId) -> Option<usize> {
        self.at(id)
            .or_else(|| (self.jam_shown().iter().position(|s| s.id == id)).map(|k| self.strips.len() + k))
    }

    /// Applies one command, saves what it changed, and gives what the engine must hear.
    pub fn apply(&mut self, cmd: MixerCommand, st: &impl Storage) -> Vec<EngineChange> {
        let mut out = self.apply_one(cmd, st);
        out.extend(self.sync());
        out
    }

    /// The aux slots' apps and the output device, where they changed since the engine was last told.
    pub fn sync(&mut self) -> Vec<EngineChange> {
        let mut out = Vec::new();
        for (k, source) in self.aux_slots().into_iter().enumerate() {
            if source != self.sent.aux[k] {
                self.sent.aux[k].clone_from(&source);
                self.app_problems[k] = None;
                out.push(EngineChange::Aux { slot: k, source });
            }
        }
        let output = self.output_device().map(|id| (id, self.other_output()));
        if let Some(on) = &mut self.take_output {
            *on = output.as_ref().map_or_default(|(id, _)| id.clone());
        }
        if output != self.sent.output {
            self.sent.output.clone_from(&output);
            self.output_problem = None;
            out.push(EngineChange::Output(output));
        }
        let direct = self.direct();
        if direct != self.sent.direct {
            self.sent.direct = direct;
            out.push(EngineChange::Direct(direct));
        }
        let track = self.track_sends();
        if track != self.sent.track_send {
            self.sent.track_send = track;
            out.push(EngineChange::TrackSend { on: track });
        }
        if self.song != self.sent.song {
            self.sent.song = self.song;
            let (db, muted) = self.song;
            let gain = if muted { 0.0 } else { from_db(db) as f32 };
            out.push(EngineChange::SongOut { gain });
        }
        out
    }

    /// The track bus goes to friends: only while the Song plays Into the call.
    pub(crate) fn track_sends(&self) -> bool {
        self.plays_for == PlaysFor::Call
    }

    /// The instrument track carries something: a Low latency strip sends, or the track bus does.
    pub(crate) fn instrument_sends(&self) -> bool {
        self.track_sends()
            || self
                .strips
                .iter()
                .any(|s| self.on_instrument(s) && s.input.send && !s.input.muted)
    }

    /// On the instrument track: every Low latency strip, but a vocal only once an amp is on it.
    fn on_instrument(&self, s: &Strip) -> bool {
        s.low_latency() && (!s.vocal() || (s.slots.iter().flatten()).any(|x| self.is_amp(&x.saved.uid)))
    }

    /// A single plain input: its Mute is the call's and its fader stays at 0 dB.
    fn lone_plain(&self) -> bool {
        let [s] = self.strips.as_slice() else { return false };
        !s.low_latency() && s.input.app.is_none() && !s.daw()
    }

    fn settle_lone(&mut self) {
        if self.lone_plain() {
            self.strips[0].input.gain = 1.0;
        }
    }

    /// A lone plain input's Mute is the call's, but one it had of its own stays until the call is muted
    /// ([`MixerCommand::CallMuted`]): a muted mic never goes on air by itself.
    pub(super) fn mute_the_call(&self) -> bool {
        self.lone_plain() && self.strips[0].input.muted
    }

    /// A lone plain mic, nothing on it that adds gain: it goes to friends as captured (today's direct mic, whose
    /// capture never passes full scale). Auto level and noise suppression need Protect behind them.
    pub(super) fn direct(&self) -> bool {
        let [s] = self.strips.as_slice() else { return false };
        self.jam_shown().is_empty()
            && s.has_gate()
            && !s.daw()
            && s.input.send
            && !s.input.muted
            && s.input.gain <= 1.0
            && s.input.trim.unwrap_or(0.0) == 0.0
            && s.input.pan.unwrap_or(0.0) == 0.0
            && !s.auto_level()
            && s.noise() == NoiseMode::Off
            && s.slots.iter().flatten().all(|x| x.saved.bypass)
    }

    /// How long the device stays open with nothing holding it, before the mixer wants [`MixerCommand::Sleep`].
    #[must_use]
    pub fn idle(&self) -> Option<Duration> {
        self.idle
    }

    /// Each aux slot's source: the ones told keep their slot (a running capture isn't restarted), new ones take a
    /// free slot, in strip order.
    pub(super) fn aux_slots(&self) -> [Option<AuxSource>; AUX] {
        let mut wanted: Vec<AuxSource> = Vec::new();
        for a in self.strips.iter().filter_map(|s| self.aux_of(s)) {
            if !wanted.contains(&a) {
                wanted.push(a);
            }
        }
        let mut slots: [Option<AuxSource>; AUX] = Default::default();
        for (slot, sent) in slots.iter_mut().zip(&self.sent.aux) {
            *slot = sent.clone().filter(|a| wanted.contains(a));
        }
        for a in wanted {
            if !slots.iter().flatten().any(|x| *x == a)
                && let Some(free) = slots.iter_mut().find(|x| x.is_none())
            {
                *free = Some(a);
            }
        }
        slots
    }

    /// An aux strip's slot; [`AUX`] (silence) for a fifth source.
    fn aux_slot(&self, s: &Strip) -> usize {
        let mine = self.aux_of(s);
        self.aux_slots()
            .iter()
            .position(|x| x.is_some() && *x == mine)
            .unwrap_or(AUX)
    }

    #[allow(clippy::too_many_lines)] // one arm per command
    fn apply_one(&mut self, cmd: MixerCommand, st: &impl Storage) -> Vec<EngineChange> {
        use MixerCommand as C;
        // during a take nothing changes what is recorded: the inputs, the strips and the open device stay
        if self.taking.0 && self.changes_a_take(&cmd) {
            return vec![];
        }
        let out = match cmd {
            C::Buffer(b) => {
                if !BUFFERS.contains(&b) || b == self.buffer {
                    return vec![];
                }
                self.buffer = b;
                self.buffer_note = None;
                st.set("buffer", &b.to_string());
                self.gone_drivers.clear(); // a driver may refuse one size and take another
                let mut out = vec![self.layout()];
                out.extend(self.reopen());
                return out;
            }
            C::Shared(on) => {
                let Some((_, open)) = self.wanted() else { return vec![] };
                self.shared_inputs.retain(|l| *l != open.label);
                if on {
                    self.shared_inputs.push(open.label);
                }
                st.set(
                    "shared",
                    &serde_json::to_string(&self.shared_inputs).unwrap_or_default(),
                );
                return self.reopen();
            }
            C::Dropouts => {
                let Some(&b) = BUFFERS.iter().find(|&&b| b > self.buffer) else {
                    return vec![];
                };
                self.buffer_note = Some(format!(
                    "Dropouts at {}: the buffer went up to {b} ({:.1} ms later)",
                    self.buffer,
                    f64::from(b - self.buffer) / 48.0
                ));
                self.buffer = b;
                // kept, as today's `safeHint` keeps the safer buffer from the next launch; a pick undoes it
                st.set("buffer", &b.to_string());
                return self.reopen();
            }
            C::StripLatency { strip, frames } => {
                if let Some(s) = self.strips.get_mut(strip) {
                    s.latency = frames;
                }
                return vec![];
            }
            C::EngineDown(why) => {
                self.engine_problem = why;
                return vec![];
            }
            C::Protect(on) => {
                self.protect = on;
                st.set("protect", if on { "on" } else { "off" });
                return vec![EngineChange::Protect { on }];
            }
            C::PlaysFor(p) => {
                // during a play for everyone only the jam bar can leave it (it ends the play, then picks)
                if self.plays_was.is_none() || p == PlaysFor::Everyone {
                    self.plays_for = p;
                }
                return vec![];
            }
            C::LeftChannel => {
                self.plays_for = PlaysFor::Me; // a pick lasts while you stay in that channel
                self.plays_was = None;
                return vec![];
            }
            C::InChannel(company) => {
                self.channel = company;
                return vec![];
            }
            C::SongVolume(db) => {
                self.song.0 = song_db(db);
                st.set("songVolume", &self.song.0.to_string());
                return vec![];
            }
            C::SongMute(on) => {
                self.song.1 = on;
                st.set("songMute", if on { "on" } else { "off" });
                return vec![];
            }
            C::Together(true) => {
                self.plays_was.get_or_insert(self.plays_for);
                self.plays_for = PlaysFor::Everyone;
                return vec![];
            }
            C::Together(false) => {
                if let Some(was) = self.plays_was.take()
                    && self.plays_for == PlaysFor::Everyone
                {
                    self.plays_for = was;
                }
                return vec![];
            }
            C::Resync => {
                self.sent = Sent::default(); // a new engine: nothing told yet
                return self.start();
            }
            C::Shown
            | C::Closed
            | C::InCall(_)
            | C::Jam(_)
            | C::Measure
            | C::Retry
            | C::Sleep
            | C::Picked { .. }
            | C::Reported(_)
            | C::TrackDelay(_)
            | C::DeviceProblem(_)
            | C::OpenFailed { .. }
            | C::Measured(_) => return self.device_command(cmd, st),
            C::Taking(_)
            | C::Devices(_)
            | C::DevicesFailed
            | C::Device(_)
            | C::Channel { .. }
            | C::StripDevice { .. }
            | C::Output(_)
            | C::AddDaw
            | C::OutputDevice(_)
            | C::OutputProblem(_)
            | C::AddApp(_)
            | C::AppProblem { .. } => {
                return self.picker_command(cmd, st);
            }
            C::Scene(c) => return self.scene_command(c, st),
            C::JamRacks { song, tracks } => return self.jam_racks(&song, tracks, st),
            C::JamDry { track, clips } => {
                let n = self.strips.len();
                if let Some(k) = self.jam.iter().position(|s| s.input.id == track) {
                    self.jam[k].input.rest.insert(JAM_DRY.into(), Value::Array(clips));
                    self.save_rack(n + k, st);
                }
                return Vec::new();
            }
            C::Plugins(list) => {
                // a new scan: saved slots whose plug-in wasn't known yet load now (the engine keeps unchanged racks)
                let changed = self.plugins != list;
                self.plugins = list;
                self.scanned = true;
                let moved = self.adopt(st);
                return if changed || moved { vec![self.layout()] } else { vec![] };
            }
            C::SlotState {
                strip,
                slot,
                uid,
                state,
            } => {
                if let Some(Some(s)) = self.place_mut(strip).and_then(|s| s.slots.get_mut(slot))
                    && s.saved.uid == uid
                {
                    s.saved.state = Some(state);
                    self.save_rack(strip, st);
                }
                return vec![];
            }
            // by place, then by uid: a notice landing after a move never marks the plug-in that moved in
            C::InsertFailed {
                strip,
                slot,
                uid,
                reason,
            } => {
                if let Some(Some(s)) = self.place_mut(strip).and_then(|s| s.slots.get_mut(slot))
                    && uid.as_ref().is_none_or(|u| *u == s.saved.uid)
                {
                    s.failed = Some(reason);
                }
                return vec![];
            }
            // by uid too, as InsertFailed: a notice landing after the slot changed marks nothing
            C::Crashed { strip, slot, name, uid } => {
                if let Some(Some(s)) = self.place_mut(strip).and_then(|s| s.slots.get_mut(slot))
                    && s.saved.uid == uid
                {
                    s.saved.bypass = true;
                    s.failed = Some(format!("{name} crashed the engine twice, so it's kept off"));
                    self.save_rack(strip, st);
                }
                return vec![];
            }
            C::AddVocal => {
                let low = self.current_device().is_some_and(|d| device::is_interface(&d.name));
                if !self.add(String::new(), String::new(), low, st) {
                    return vec![];
                }
                if let Some(s) = self.strips.last_mut() {
                    s.input.rest.insert("vocal".into(), true.into());
                    s.input.rest.insert("ns".into(), "off".into());
                    s.input.rest.insert("nsMusic".into(), "off".into());
                }
                vec![self.layout()]
            }
            C::ResetStrip(id) => return self.reset_strip(id, st),
            C::Deafened(on) => {
                if self.deafened == on {
                    return vec![];
                }
                self.deafened = on;
                return vec![self.monitor_change()];
            }
            C::CallMuted => {
                if !self.mute_the_call() {
                    return vec![];
                }
                self.strips[0].input.muted = false;
                vec![self.layout()]
            }
            C::AddInput { id, label, low_latency } => {
                if !self.add(id, label, low_latency, st) {
                    return vec![];
                }
                vec![self.layout()]
            }
            C::Remove(id) => match self.at(id) {
                Some(i) if self.strips.len() > 1 => {
                    let gone = self.strips.remove(i);
                    if let Some(k) = gone.rack_key() {
                        st.remove(&k);
                    }
                    self.settle_lone();
                    vec![self.layout(), self.monitor_change()]
                }
                _ => return vec![],
            },
            C::Move { strip, to } => match self.at(strip) {
                Some(i) if i != to.min(self.strips.len() - 1) => {
                    let s = self.strips.remove(i);
                    self.strips.insert(to.min(self.strips.len()), s);
                    vec![self.layout()]
                }
                _ => return vec![],
            },
            C::LowLatency { strip, on } => {
                let Some(i) = self.at(strip) else { return vec![] };
                let s = &mut self.strips[i];
                if s.low_latency() == on || s.aux().is_some() {
                    return vec![];
                }
                s.input.kind = on.then(|| LOW_LATENCY_TYPE.to_owned());
                if on {
                    s.input.muted = false;
                }
                self.settle_lone();
                vec![self.layout()]
            }
            C::Gate { strip, on } => return self.gate(strip, st, |i| i.gate = on),
            C::Noise { strip, mode } => return self.noise(strip, mode, st),
            // today's `agc`, saved only when off
            C::AutoLevel { strip, on } => {
                return self.gate(strip, st, |i| {
                    if on {
                        i.rest.remove("agc");
                    } else {
                        i.rest.insert("agc".into(), Value::Bool(false));
                    }
                });
            }
            C::Threshold { strip, db } => {
                return self.gate(strip, st, |i| i.threshold = Some(db.clamp(-100.0, 0.0)));
            }
            C::Place { .. } | C::Bypass { .. } | C::MoveInsert { .. } | C::OpenEditor(_) => {
                return self.slot_command(cmd, st);
            }
            C::Name { strip, name } => return self.looks(strip, st, |i| i.name = clean_name(&name)),
            C::RecordDry { strip, on } => {
                return self.looks(strip, st, |i| {
                    if on {
                        i.rest.insert("recordDry".into(), Value::Bool(true));
                    } else {
                        i.rest.remove("recordDry");
                    }
                });
            }
            C::Color { strip, color } => {
                let color = color.filter(|c| COLORS.iter().any(|(n, _)| n == c));
                return self.looks(strip, st, |i| i.color = color);
            }
            C::Fader { .. } | C::Mute { .. } if self.lone_plain() => return vec![],
            mix => return self.mix(&mix, st),
        };
        self.save_inputs(st);
        // an input added, removed, moved or made Low latency may move the device
        let mut out = out;
        out.extend(self.reopen());
        out
    }

    /// Refused during a take. Measure clicks out loud; Retry only matters to a device that runs.
    fn changes_a_take(&self, cmd: &MixerCommand) -> bool {
        use MixerCommand as C;
        matches!(
            cmd,
            C::Channel { .. }
                | C::LowLatency { .. }
                | C::Device(_)
                | C::OutputDevice(_)
                | C::StripDevice { .. }
                | C::Buffer(_)
                | C::Measure
                | C::Remove(_)
                | C::Move { .. }
                | C::AddInput { .. }
                | C::AddVocal
                | C::AddDaw
                | C::AddApp(_)
        ) || (matches!(cmd, C::Retry) && self.device.running.is_some())
            // a pair on another device restarts that stream; on the strips' own the callback only writes elsewhere
            || (matches!(cmd, C::Output(_)) && self.output_device().is_some())
    }

    /// Add input, on the device the strips run on (the engine runs one) unless one is named; false at the limit.
    fn add(&mut self, mut id: String, mut label: String, low_latency: bool, st: &impl Storage) -> bool {
        if self.strips.len() >= MAX_STRIPS {
            return false;
        }
        if label.is_empty()
            && let Some(s) = self.strips.iter().find(|s| s.aux().is_none())
        {
            id.clone_from(&s.input.id);
            label = s.input.label.clone().unwrap_or_default();
        }
        self.push(new_input(id, label, low_latency), st);
        true
    }

    /// The window and calls holding the device, Measure, and what the engine says of the device.
    fn device_command(&mut self, cmd: MixerCommand, st: &impl Storage) -> Vec<EngineChange> {
        use MixerCommand as C;
        match cmd {
            C::Shown => {
                self.held.0 = true;
                self.reopen().into_iter().collect()
            }
            C::Retry => {
                self.engine_problem = None;
                self.device = Device::default(); // forgets the open asked, so it's asked again
                self.reopen()
            }
            C::Sleep if self.idle.is_some() => self.settle(true),
            C::Closed => {
                self.call_let_go = false;
                self.held.0 = false;
                let mut out = self.closed();
                out.extend(self.reopen());
                out
            }
            C::InCall(on) => {
                self.call_let_go = !on;
                self.held.1 = on;
                self.reopen().into_iter().collect()
            }
            C::Jam(on) => {
                self.call_let_go = false;
                self.held.2 = on;
                self.reopen().into_iter().collect()
            }
            C::Measure => {
                let (Some(_), Some((lead, _))) = (&self.device.running, self.wanted()) else {
                    return vec![];
                };
                let (EngineInput::Mono(input) | EngineInput::Stereo(input)) =
                    self.engine_strip(&self.strips[lead]).input
                else {
                    return vec![]; // the lead is never an app
                };
                self.device.round_trip = Some("Measuring…".into());
                // shortcut: the click goes out on Out 1 whatever pair the monitor plays on
                vec![EngineChange::Measure {
                    output: 0,
                    input: usize::from(input),
                }]
            }
            C::Picked {
                device,
                path,
                refused,
                driver,
            } => {
                self.device.driver = driver.map(|(inputs, outputs)| self.keep_driver(&device, inputs, outputs, st));
                self.device.exclusive = path == "WASAPI exclusive";
                self.device.running = Some(format!("Running on {device} · {path}"));
                self.device.name = Some(device);
                self.device.problem =
                    refused.map(|r| format!("Exclusive mode didn't work ({r}), so it runs shared: a little later"));
                vec![]
            }
            C::OpenFailed { label: Some(l), .. }
                if (self.device.asked.as_ref())
                    .is_some_and(|o| l != if self.device.by_name { &*o.label } else { &*o.id }) =>
            {
                vec![]
            }
            C::OpenFailed { reason, .. }
                if let Some(id) = (self.device.asked.as_ref())
                    .map(|o| o.id.clone())
                    .filter(|id| device::is_driver(id)) =>
            {
                // no list says a driver is gone: its open does, and what's left opens
                self.device = Device::default();
                self.gone_drivers.insert(id, reason);
                let mut out = vec![self.layout()];
                out.extend(self.reopen());
                out
            }
            C::DeviceProblem(reason) | C::OpenFailed { reason, .. } => {
                self.device = Device {
                    problem: Some(reason),
                    ..Device::default()
                };
                vec![]
            }
            C::Reported(frames) => {
                self.device.reported = frames;
                vec![]
            }
            C::TrackDelay(frames) => {
                self.track_delay = Some(frames);
                vec![]
            }
            C::Measured(r) => {
                self.device.round_trip = Some(match r {
                    // the engine runs at 48 kHz (ADR-013)
                    Ok(Some(frames)) => format!("Round trip {:.1} ms ({frames} frames)", f64::from(frames) / 48.0),
                    Ok(None) => "No click came back: connect a cable from Out 1 to this input".into(),
                    Err(reason) => reason,
                });
                vec![]
            }
            _ => vec![],
        }
    }

    /// The strip whose input the device is, and how to open it. With only app and cable strips, the system's output
    /// alone (no inputs: the first of them shows it), which clocks them so they play and record (#1323); the same while
    /// every mic is unplugged, so friends are still heard.
    fn wanted(&self) -> Option<(usize, EngineOpen)> {
        let Some(lead) = self.lead() else {
            let first = (self.strips.iter().position(|s| s.aux().is_some()))
                .or_else(|| self.strips.iter().position(|s| self.missing(s)))?;
            let open = EngineOpen {
                label: String::new(),
                id: String::new(),
                others: Vec::new(),
                shared: true,
                inputs: 0,
                outputs: 2,
                buffer: self.buffer,
            };
            return Some((first, open));
        };
        let label = |s: &Strip| s.input.label.clone().unwrap_or_default();
        let others = (self.strips.iter().enumerate())
            .filter(|&(i, s)| i != lead && s.aux().is_none())
            .map(|(_, s)| label(s))
            .filter(|l| !l.is_empty())
            .collect();
        let on = self.lead_device();
        let label = match on {
            Some(d) if device::follows_default(&self.strips[lead].input) => d.name.clone(), // the default's name now
            _ => label(&self.strips[lead]),
        };
        let open = EngineOpen {
            shared: !self.strips[lead].low_latency() || self.shared_inputs.contains(&label),
            label,
            id: on.map_or_else(String::new, |d| d.id.clone()),
            others,
            inputs: self.open_inputs(),
            outputs: self.open_outputs(),
            buffer: self.buffer,
        };
        Some((lead, open))
    }

    /// The strip whose input the device is: one on an ASIO driver (it can't play beside another device), else the first
    /// Low latency strip that's plugged in, else the first device strip.
    fn lead(&self) -> Option<usize> {
        let driver = |s: &Strip| s.aux().is_none() && device::is_driver(&s.input.id) && !self.missing(s);
        if let Some(i) = self.strips.iter().position(driver) {
            return Some(i);
        }
        let first = |low: bool| {
            (self.strips.iter()).position(|s| s.aux().is_none() && (!low || s.low_latency()) && !self.missing(s))
        };
        first(true).or_else(|| first(false))
    }

    /// Opens the device the strips want, if it isn't the one asked; closes it once nothing holds it (the window, a
    /// call, the jam room) or no strip wants one.
    fn reopen(&mut self) -> Vec<EngineChange> {
        self.settle(false)
    }

    /// [`Self::reopen`]; with nothing holding it, an open device first idles a while ([`Self::idle`]) unless
    /// `sleep`: today's 30 s grace while no mic is open (an interface isn't closed and opened again between the
    /// song and the mixer), a few seconds after a call (a redial's roster blip), else at once (the OS mic light).
    fn settle(&mut self, sleep: bool) -> Vec<EngineChange> {
        let held = self.held.0 || self.held.1 || self.held.2;
        let want = self.wanted().map(|(_, o)| o).filter(|_| held);
        let mic = self.strips.iter().any(|s| s.aux().is_none() && !s.low_latency());
        let grace = match (mic, self.call_let_go) {
            (false, _) => Some(GRACE),
            (true, true) => Some(REDIAL),
            (true, false) => None,
        };
        self.idle = grace.filter(|_| !sleep && !held && want.is_none() && self.device.asked.is_some());
        if self.idle.is_some() {
            return vec![];
        }
        // the other strips' inputs only help find a device: one added or removed never reopens it (friends hear a gap)
        let alone = |o: &EngineOpen| EngineOpen {
            others: Vec::new(),
            id: String::new(),
            ..o.clone()
        };
        // an open device is never swapped or reconfigured under a take: it reopens when that ends
        if self.taking.0
            && self.device.asked.is_some()
            && want.is_some()
            && want.as_ref().map(alone) != self.device.asked.as_ref().map(alone)
        {
            self.taking.1 = true;
            return vec![];
        }
        if want.as_ref().map(alone) == self.device.asked.as_ref().map(alone) {
            let id = want.as_ref().map_or_default(|o| o.id.clone());
            // of two named alike the engine opens neither by name
            let alike = self
                .lead_device()
                .is_some_and(|on| (self.listed().iter()).any(|d| d.inputs > 0 && d.name == on.name && d.id != on.id));
            match &mut self.device.asked {
                Some(o) if o.id.is_empty() && !alike => o.id = id, // opened by its name, before it was listed
                Some(o) if o.id != id => return self.open_anew(want),
                _ => {}
            }
            return vec![];
        }
        self.open_anew(want)
    }

    /// Opens `want` in place of what was asked last, or closes that.
    fn open_anew(&mut self, want: Option<EngineOpen>) -> Vec<EngineChange> {
        let was = std::mem::take(&mut self.device).asked;
        self.device.asked.clone_from(&want);
        self.device.by_name = want.as_ref().is_some_and(|o| o.id.is_empty());
        match want {
            // the pair again: the new device may not have the last one
            Some(o) => vec![EngineChange::Open(o), self.monitor_change()],
            None => was.map(|_| EngineChange::Close).into_iter().collect(),
        }
    }

    /// Fader, pan, trim and the lamps: one strip's mix, plus the monitor when Listen or Solo moved.
    fn mix(&mut self, cmd: &MixerCommand, st: &impl Storage) -> Vec<EngineChange> {
        use MixerCommand as C;
        let max = self.fader_max();
        let (C::Fader { strip, .. }
        | C::Pan { strip, .. }
        | C::Trim { strip, .. }
        | C::Send { strip, .. }
        | C::Mute { strip, .. }
        | C::Listen { strip, .. }
        | C::Solo { strip, .. }) = cmd
        else {
            return vec![];
        };
        let Some(i) = self.at(*strip) else { return vec![] };
        let s = &mut self.strips[i];
        let num = |v: f32, lo: f32, hi: f32| if v.is_nan() { 0.0 } else { v.clamp(lo, hi) };
        let mut monitor = false;
        match cmd {
            C::Fader { db, .. } => s.input.gain = from_db(num(*db, FLOOR_DB, max)),
            C::Pan { pan, .. } => s.input.pan = Some(num(*pan, -1.0, 1.0)).filter(|p| p.abs() > 0.0),
            C::Trim { db, .. } => s.input.trim = Some(num(*db, -24.0, 24.0)).filter(|t| t.abs() > 0.0),
            C::Send { on, .. } => s.input.send = *on,
            C::Mute { on, .. } => s.input.muted = *on,
            C::Listen { on, .. } => (s.listen, monitor) = (*on, true),
            C::Solo { on, .. } => (s.solo, monitor) = (*on, true),
            _ => {}
        }
        let mut out = vec![EngineChange::Mix {
            strip: i,
            mix: self.engine_mix(&self.strips[i]),
        }];
        if monitor {
            out.push(self.monitor_change());
        } else {
            self.save_inputs(st); // Listen and Solo are never saved
        }
        out
    }

    fn gate(&mut self, strip: StripId, st: &impl Storage, f: impl FnOnce(&mut Input)) -> Vec<EngineChange> {
        let Some(i) = self.at(strip).filter(|&i| self.strips[i].has_gate()) else {
            return vec![];
        };
        f(&mut self.strips[i].input);
        let s = &self.strips[i];
        let change = EngineChange::Gate {
            strip: i,
            on: s.input.gate,
            threshold_db: s.input.threshold.unwrap_or(GATE_DB),
            strong: s.noise() == NoiseMode::Strong,
            auto_level: s.auto_level(),
        };
        self.save_inputs(st);
        vec![change]
    }

    fn noise(&mut self, strip: StripId, mode: NoiseMode, st: &impl Storage) -> Vec<EngineChange> {
        self.gate(strip, st, |i| {
            let key = if i.music() { "nsMusic" } else { "ns" };
            i.rest.insert(key.into(), Value::String(mode.as_str().into()));
        })
    }

    fn looks(&mut self, strip: StripId, st: &impl Storage, f: impl FnOnce(&mut Input)) -> Vec<EngineChange> {
        if let Some(i) = self.at(strip) {
            f(&mut self.strips[i].input);
            self.save_inputs(st);
        }
        vec![]
    }

    #[allow(clippy::too_many_lines)] // one arm per command
    fn slot_command(&mut self, cmd: MixerCommand, st: &impl Storage) -> Vec<EngineChange> {
        use MixerCommand as C;
        let find = |m: &Self, at: SlotAt| m.slot_at(at.strip).filter(|_| at.slot < SLOTS);
        let out = match cmd {
            C::Place { at, uid } => {
                let Some(i) = find(self, at) else { return vec![] };
                let slot = uid.map(|uid| Slot {
                    saved: Saved {
                        uid,
                        state: None,
                        bypass: false,
                    },
                    failed: None,
                });
                let insert = slot.as_ref().map(|s| self.engine_slot(&s.saved));
                let emptied = slot.is_none();
                let old = std::mem::replace(&mut self.st(i).slots[at.slot], slot);
                self.save_rack(i, st);
                let mut out = vec![EngineChange::Place {
                    strip: i,
                    slot: at.slot,
                    insert,
                }];
                if emptied && old.is_some_and(|x| self.is_amp(&x.saved.uid)) {
                    out.extend(self.amp_none(i));
                }
                if self.strips.get(i).is_some_and(Strip::vocal) {
                    out.push(self.layout());
                }
                out
            }
            C::Bypass { at, on } => {
                let Some(i) = find(self, at) else { return vec![] };
                let Some(s) = &mut self.st(i).slots[at.slot] else {
                    return vec![];
                };
                s.saved.bypass = on;
                if !on {
                    s.failed = None; // turned back on: tried again (a plug-in kept off after crashing)
                }
                self.save_rack(i, st);
                vec![EngineChange::Bypass {
                    strip: i,
                    slot: at.slot,
                    on,
                }]
            }
            C::OpenEditor(at) => match find(self, at) {
                Some(i) if self.st(i).slots[at.slot].is_some() => vec![EngineChange::OpenEditor {
                    strip: i,
                    slot: at.slot,
                }],
                _ => vec![],
            },
            C::MoveInsert { from, to, copy } => {
                let (Some(a), Some(b)) = (find(self, from), find(self, to)) else {
                    return vec![];
                };
                if self.st(a).slots[from.slot].is_none() || (a == b && from.slot == to.slot) {
                    return vec![];
                }
                if copy {
                    let mut slot = self.st(a).slots[from.slot].clone();
                    if let Some(s) = &mut slot {
                        s.failed = None;
                    }
                    let insert = slot.as_ref().map(|s| self.engine_slot(&s.saved));
                    self.st(b).slots[to.slot] = slot;
                    self.save_rack(b, st);
                    let mut out = vec![EngineChange::Place {
                        strip: b,
                        slot: to.slot,
                        insert,
                    }];
                    // a Vocal's track follows its amp
                    if self.strips.get(b).is_some_and(Strip::vocal) {
                        out.push(self.layout());
                    }
                    return out;
                }
                let change = if a == b {
                    // a drag: the dragged one lands at `to`, the ones between shift over
                    let slots = &mut self.st(a).slots;
                    let mut order: Vec<usize> = (0..SLOTS).collect();
                    if from.slot < to.slot {
                        slots[from.slot..=to.slot].rotate_left(1);
                        order[from.slot..=to.slot].rotate_left(1);
                    } else {
                        slots[to.slot..=from.slot].rotate_right(1);
                        order[to.slot..=from.slot].rotate_right(1);
                    }
                    EngineChange::Reorder { strip: a, order }
                } else {
                    let taken = self.st(a).slots[from.slot].take();
                    self.st(a).slots[from.slot] = self.st(b).slots[to.slot].take();
                    self.st(b).slots[to.slot] = taken;
                    self.save_rack(b, st);
                    EngineChange::Move {
                        from: (a, from.slot),
                        to: (b, to.slot),
                    }
                };
                self.save_rack(a, st);
                let mut out = vec![change];
                if [a, b].iter().any(|i| self.strips.get(*i).is_some_and(Strip::vocal)) {
                    out.push(self.layout());
                }
                out
            }
            _ => vec![],
        };
        self.save_inputs(st); // a strip's first slot gives it a rack key
        out
    }

    /// Hear and Solo off on every strip (the window that shows them closed).
    fn closed(&mut self) -> Vec<EngineChange> {
        let mut out = Vec::new();
        for i in 0..self.strips.len() {
            let s = &mut self.strips[i];
            if s.listen || s.solo {
                (s.listen, s.solo) = (false, false);
                out.push(EngineChange::Mix {
                    strip: i,
                    mix: self.engine_mix(&self.strips[i]),
                });
            }
        }
        out.push(self.monitor_change()); // off: nothing listens now
        out
    }

    /// Slots today's app saved, by the uid it gave a plug-in: they take Next's uid for it, and are saved so.
    fn adopt(&mut self, st: &impl Storage) -> bool {
        let mut any = false;
        for i in 0..self.strips.len() {
            let mut moved = false;
            for s in self.strips[i].slots.iter_mut().flatten() {
                if self.plugins.iter().any(|p| p.uid == s.saved.uid) {
                    continue;
                }
                if let Some(p) = self.plugins.iter().find(|p| p.aliases.contains(&s.saved.uid)) {
                    s.saved.uid.clone_from(&p.uid);
                    moved = true;
                }
            }
            if moved {
                self.save_rack(i, st);
            }
            any |= moved;
        }
        any
    }

    /// Strip `i`'s plug-ins placed again, so each loads its saved state (the engine keeps a rack whose plug-ins
    /// match, with their running state).
    fn reload(&self, i: usize) -> impl Iterator<Item = EngineChange> + '_ {
        (self.place(i).into_iter().flat_map(|s| s.slots.iter().enumerate())).filter_map(move |(k, s)| {
            Some(EngineChange::Place {
                strip: i,
                slot: k,
                insert: Some(self.engine_slot(&s.as_ref()?.saved)),
            })
        })
    }

    /// The strip at engine place `i`, which a lookup just found.
    #[allow(clippy::expect_used)] // places come from `slot_at`
    fn st(&mut self, i: usize) -> &mut Strip {
        self.place_mut(i).expect("a strip found by its place")
    }

    fn save_rack(&mut self, i: usize, st: &impl Storage) {
        let Some(s) = self.place_mut(i) else { return };
        // a random key, as today's app (`crypto.randomUUID()`): a strip's place or id would land on another's rack
        let key = format!("rack:{}", s.input.key.get_or_insert_with(new_key));
        let dry = s
            .input
            .rest
            .get(JAM_DRY)
            .filter(|d| d.as_array().is_some_and(|a| !a.is_empty()));
        if s.slots.iter().all(Option::is_none) && dry.is_none() {
            st.remove(&key);
            return;
        }
        let mut file: RackFile = st
            .get(&key)
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        file.slots = s.slots.iter().map(|x| x.as_ref().map(|x| x.saved.clone())).collect();
        match dry {
            Some(d) => file.rest.insert(JAM_DRY.into(), d.clone()),
            None => file.rest.remove(JAM_DRY),
        };
        if let Ok(text) = serde_json::to_string(&file) {
            st.set(&key, &text);
        }
    }

    fn save_inputs(&self, st: &impl Storage) {
        let inputs: Vec<&Input> = self.strips.iter().map(|s| &s.input).collect();
        if let Ok(text) = serde_json::to_string(&inputs) {
            st.set("inputs", &text);
        }
    }
}

fn new_input(id: String, label: String, low_latency: bool) -> Input {
    Input {
        id,
        label: Some(label).filter(|l| !l.is_empty()),
        app: None,
        name: None,
        color: None,
        kind: low_latency.then(|| LOW_LATENCY_TYPE.to_owned()),
        key: None,
        gain: 1.0,
        channel: None,
        threshold: None,
        trim: None,
        pan: None,
        muted: false,
        send: true,
        gate: false,
        rest: Map::new(),
    }
}

fn clean_name(name: &str) -> Option<String> {
    let n: String = name.trim().chars().take(24).collect();
    Some(n.trim().to_owned()).filter(|n| !n.is_empty())
}

/// The mixer window's end of the mixer task.
pub struct MixerCore {
    pub commands: mpsc::UnboundedSender<MixerCommand>,
    pub vm: watch::Receiver<MixerVm>,
    /// What the engine must hear, in order; `pf-desktop` forwards it to `pf-engine`.
    pub engine: mpsc::UnboundedReceiver<EngineChange>,
}

/// Makes the mixer task over the saved mix. It sends the whole state to the engine first, then one change per
/// command. Spawn the future; it ends when `commands` is dropped.
pub fn spawn_mixer<St: Storage>(storage: St) -> (MixerCore, impl Future<Output = ()> + MaybeSend) {
    let (commands, mut rx) = mpsc::unbounded_channel();
    let (engine_tx, engine) = mpsc::unbounded_channel();
    let mut mixer = Mixer::load(&storage);
    let (vm_tx, vm) = watch::channel(mixer.vm());
    let task = async move {
        let mut first = mixer.start();
        first.extend(mixer.sync());
        for c in first {
            let _ = engine_tx.send(c);
        }
        // when the device last began to idle: its grace counts from then, whatever else comes meanwhile
        let mut idle_since: Option<tokio::time::Instant> = None;
        loop {
            idle_since = mixer
                .idle()
                .map(|_| idle_since.unwrap_or_else(tokio::time::Instant::now));
            let grace = async {
                match (idle_since, mixer.idle()) {
                    (Some(at), Some(d)) => tokio::time::sleep_until(at + d).await,
                    _ => std::future::pending().await,
                }
            };
            let cmd = tokio::select! {
                c = rx.recv() => match c {
                    Some(c) => c,
                    None => break,
                },
                () = grace => MixerCommand::Sleep,
            };
            for c in mixer.apply(cmd, &storage) {
                let _ = engine_tx.send(c); // nobody listening: no engine (the web, a test)
            }
            let next = mixer.vm();
            vm_tx.send_if_modified(|old| {
                let rev = old.revision;
                let mut next = next;
                next.revision = rev;
                if next == *old {
                    return false;
                }
                *next.revision_mut() += 1;
                *old = next;
                true
            });
        }
    };
    (MixerCore { commands, vm, engine }, task)
}
