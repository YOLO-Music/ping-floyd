//! What the UI asks of the mixer.

use serde_json::Value;

use super::{AudioDevice, JamRack, NoiseMode, PlaysFor, Plugin, SceneCommand, SlotAt, StripId};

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
    /// One of `COLORS`' names, or `None` for the one by its place.
    Color {
        strip: StripId,
        color: Option<String>,
    },
    /// Protect from clipping, on the master (To call).
    Protect(bool),
    /// The Song's Plays for pick (the Song strip's and the jam bar's, today's `playsFor`). Not saved. Ignored
    /// during a play for everyone (the jam bar ends the play first: `Together(false)`).
    PlaysFor(PlaysFor),
    /// The jam song's own volume on this computer, dB (`FLOOR_DB` is −∞, at most `SONG_MAX_DB`): what you hear of it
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
    /// The voice channel's Mute is on, as `MixerVm::mute_the_call` asked: the lone strip's own Mute goes.
    CallMuted,
    /// The call's Deafen: Hear and Solo are silent under it, and come back after.
    Deafened(bool),
    /// A plug-in's state changed in the engine (a knob in its editor): kept with its slot, if `uid` still sits there.
    SlotState {
        /// The strip's own id ([`crate::EngineStrip::id`]), wherever it is by now.
        id: u32,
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
    /// The grace after the last hold let go ran out (`Mixer::idle`): the device closes, and the engine sleeps.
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
