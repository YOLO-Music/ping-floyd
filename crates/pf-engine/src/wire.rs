//! The control channel's messages: requests on the child's stdin, events on a pipe of their own (never its
//! stdout, which plug-ins print to). Each is a little-endian `u32` length, then that many bytes of JSON. Audio
//! and meters never go here: they're in shared memory (`shm`).

use std::io::{self, Read, Write};
use std::path::PathBuf;

use pf_audio::{Db, InputRoute, Mix};
use serde::{Deserialize, Serialize};

/// The longest message either side writes or reads. Plug-in states go as base64, so this holds ~48 MB of them.
pub(crate) const MAX_MESSAGE: usize = 64 << 20;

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
    /// Opens the device for a Low latency strip's input the way today's app picks it (`pf_audio_io::policy`): its
    /// ASIO driver, else that very input through Windows audio (exclusive if it runs clean, else shared); Core Audio
    /// on a Mac. Answered by `Picked` then `Opened`, or by `Failed { what: "open" }` in the user's words.
    OpenInput {
        /// The input and how to run it.
        input: InputPick,
    },
    /// Measures the round trip (#934): an impulse out on `output`, found again on `input` (a loopback cable from
    /// that output to that input), in frames on the device's clock. Answered by [`EngineEvent::RoundTrip`].
    /// The impulse is loud (−6 dBFS): only on a cable, never into speakers.
    Measure {
        /// The output channel.
        output: usize,
        /// The input channel.
        input: usize,
    },
    /// Closes the device. Sent while an open blocks (Windows audio's ~2 s exclusive check), it cancels that open.
    Close,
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
    /// A strip's gate on or off and its threshold, live (no rebuild). A strip built without one gets it
    /// through a graph swap that carries every plug-in.
    Gate {
        /// The strip's index.
        strip: usize,
        /// Its settings.
        gate: GateSpec,
    },
    /// Protect from clipping on both tracks to friends (on by default), as today's master Protect lamp.
    Protect {
        /// On.
        on: bool,
    },
    /// The track bus (the backing track and the jam song, never its click) onto the instrument track to friends,
    /// the device's round trip later so it reaches them in time with what you play to it (off by default).
    TrackSend {
        /// On.
        on: bool,
    },
    /// The jam song's level on this computer, heard and Into the call (1 by default; 0 is its Mute). Not its click,
    /// the backing track, takes or exports.
    SongOut {
        /// Linear, at most 2 (+6 dB).
        gain: f32,
    },
    /// A lone plain mic goes to friends as it is: no Protect, no soft clip on the voice track (off by default).
    Direct {
        /// On.
        on: bool,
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
    /// A new order for one strip's slots (a drag within the strip): slot `i` takes what was in `order[i]`.
    Reorder {
        /// The strip's index.
        strip: usize,
        /// Each of 0 to 14 once.
        order: Vec<usize>,
    },
    /// Swaps two slots, on one strip or two (a drag to another strip): the running plug-ins move, state and
    /// editor and all.
    Move {
        /// One slot, as (strip, slot).
        from: (usize, usize),
        /// The other.
        to: (usize, usize),
    },
    /// The jam room's song, replacing the one playing: its files are decoded off the audio thread and swapped in
    /// at a block boundary; the transport's position and play state are kept. It plays on the monitor pair.
    JamSong {
        /// Its tracks.
        tracks: Vec<JamTrack>,
        /// Only you hear it, whatever [`Request::TrackSend`] says: Mix mode.
        #[serde(default)]
        private: bool,
    },
    /// Plays the song from sample `from` (48 kHz), after `lead` samples of count-in (the click alone, the
    /// playhead held at `from`).
    JamPlay {
        /// Where, in samples.
        from: f64,
        /// The count-in before it, in samples.
        #[serde(default)]
        lead: f64,
    },
    /// Stops it where it is.
    JamStop,
    /// Moves the playhead, playing or not.
    JamSeek {
        /// Where, in samples.
        to: f64,
    },
    /// The cycle the playhead loops: once it reaches `.1` from before it, it goes back to `.0`. `None`: off.
    JamLoop {
        /// From and to, in samples.
        span: Option<(f64, f64)>,
    },
    /// Rebounce (#1134): strip `strip`'s rack, as it sounds now, rendered offline from a file into a new one,
    /// apart from the live strip. Answered on the disk: `out` once whole, or `<out>.err` saying why not.
    JamRender(JamRender),
    /// The metronome on the monitor pair (never in a take or the call): on while `on`, and always through a
    /// count-in. Beats from sample 0, the first of each bar higher.
    JamClick {
        /// Plays while the song plays.
        on: bool,
        /// Tempo.
        bpm: f64,
        /// Beats a bar.
        beats: u32,
        /// 0 to 1.
        level: f64,
    },
    /// Plays the song from sample `from` so that sample is heard at `at` (ms since the epoch on this computer's clock: a
    /// play for everyone, scheduled from the room's time). A moment already past starts at once, `from` moved on by
    /// how late it is.
    JamPlayAt {
        /// Where, in samples.
        from: f64,
        /// When it is heard.
        at: f64,
    },
    /// The click for everyone: beats on a grid whose first is heard at `at` (ms since the epoch on this computer's
    /// clock), `bpm` apart, the first of each `beats` higher. Heard on the monitor pair, song playing or not; `on`
    /// false ends it.
    JamGroupClick {
        /// Sounding.
        on: bool,
        /// Beat 0's time.
        at: f64,
        /// Tempo.
        bpm: f64,
        /// Beats a bar.
        beats: u32,
        /// 0 to 1.
        level: f64,
    },
    /// The strips a take records (after their inserts, before the fader), each into its own 24-bit FLAC; empty:
    /// disarmed. Each take's file is written as it records, and `<file>.done` (a [`JamTakeDone`]) once it's closed.
    JamArm {
        /// The takes.
        takes: Vec<JamArmTake>,
        /// Samples added to the latency each take lands by (the user's recording offset), on top of what Measure
        /// found on this device (kept per device in the state folder).
        #[serde(default)]
        adjust: f64,
    },
    /// Records the armed strips while the song plays (a count-in included, as its first `head` samples), or ends
    /// the take. A stop ends it too.
    JamRecord {
        /// Recording.
        on: bool,
        /// The punch-out on the playhead (samples): the take ends by itself, on a block's edge, once every armed
        /// strip has recorded what was played up to it (its latency past it). Then `<file>.done` comes unasked.
        #[serde(default)]
        until: Option<f64>,
        /// The record point on the playhead (samples), when a pre-roll plays up to it; `None`: where the count-in ends.
        #[serde(default)]
        from: Option<f64>,
    },
    /// A stereo source beside the device in aux slot `slot` (0 to [`crate::AUX`] − 1), which strips read as
    /// [`InputSpec::Aux`]: an app's sound (Add app) or another device's input (the DAW strip's virtual cable). It runs
    /// while a device is open, on a clock of its own (steered into the device's); `None` empties the slot. Answered by
    /// [`EngineEvent::AuxRunning`], or `Failed { what: "aux", at: Some((slot, 0)) }` in the user's words.
    Aux {
        /// The slot.
        slot: usize,
        /// What plays into it.
        source: Option<AuxSource>,
    },
    /// Friends, Hear, the app's sounds and the jam song on another device's output pair instead of the open
    /// device's (`Monitor`'s `first_output` is then unused; `Monitor`'s `on` still holds). `None`: back on the open
    /// device. It runs while a device is open; answered by [`EngineEvent::OutputRunning`], or
    /// `Failed { what: "output" }`, which plays on the open device meanwhile.
    Output {
        /// Where.
        output: Option<OutputSpec>,
    },
    /// The backing track (the mixer's Song strip, #1134): `path` decoded off the audio thread and played on the
    /// monitor pair, Hear or not, paused at its top; `None` removes it. Its playhead, length, status and peak are in
    /// shared memory ([`crate::Backing`]).
    Backing {
        /// The audio file.
        path: Option<std::path::PathBuf>,
    },
    /// The backing track's transport and level. Play at its end starts it over; without `looped` its end stops it.
    BackingSet {
        /// Plays.
        playing: bool,
        /// Its end goes back to its top.
        looped: bool,
        /// Linear, 0 to 4; a change glides over a block.
        gain: f32,
    },
    /// Moves the backing track's playhead.
    BackingSeek {
        /// Where, in samples at 48 kHz.
        to: u64,
    },
}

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

/// Another device's output pair, for [`Request::Output`].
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

/// What a rebounce renders.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JamRender {
    /// The strip whose rack (its slots not bypassed, in order) it runs through.
    pub strip: usize,
    /// A 48 kHz audio file (mono or stereo).
    pub source: PathBuf,
    /// Its first frame.
    pub from: u64,
    /// Frames of it.
    pub length: u64,
    /// Frames of silence after, for the rack's tails.
    pub tail: u64,
    /// The 24-bit stereo WAV it makes (a new file).
    pub out: PathBuf,
}

/// One armed strip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JamArmTake {
    /// The strip's index.
    pub strip: usize,
    /// Its FLAC (a new file under the jam folder).
    pub path: PathBuf,
    /// The strip's dry copy (its input after the trim, before the rack), delayed by the rack's latency so it lines
    /// up with the take frame for frame; its `.done` says the take's latency.
    #[serde(default)]
    pub dry: bool,
}

/// What `<file>.done` says of a closed take: where its frames sat on the playhead, so the app places it
/// (pf-core's `passes_of`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JamTakeDone {
    /// The playhead at the take's first frame after its count-in.
    pub at: u64,
    /// Its count-in frames, first in the file.
    pub head: u64,
    /// Every frame in the file.
    pub frames: u64,
    /// How late a played note is in it, in samples: the device's input and output latency, the converters' and
    /// the strip's inserts', and the adjust.
    pub latency: f64,
    /// The cycle while it recorded.
    pub cycle: Option<(f64, f64)>,
    /// Frames lost (the writer fell behind): its timing can't be trusted past them.
    pub dropped: u64,
    /// The most the output moved while it recorded, in samples (headphones dropped out, or came back): what was played
    /// then is that far from its place. `latency` is the one it started with.
    #[serde(default)]
    pub moved: f64,
    /// Why it couldn't be written, if it couldn't.
    pub error: Option<String>,
}

/// One jam track's mix and pieces (pf-core's `TrackPlan`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JamTrack {
    /// Linear gain.
    pub gain: f64,
    /// -1 (left) to 1 (right), as a balance.
    pub pan: f64,
    /// Down-mixes its stereo pieces to (L + R) / 2.
    pub mono: bool,
    /// Plays nothing.
    pub mute: bool,
    /// What it plays.
    pub pieces: Vec<JamPiece>,
    /// A track with a rack: played into stem `n` (an [`InputSpec::Jam`] strip's input, its rack) instead of the monitor pair.
    #[serde(default)]
    pub stem: Option<usize>,
}

/// A cached file's window on the timeline (pf-core's `Piece`); positions in samples at 48 kHz.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JamPiece {
    /// The file (any format `pf_files::decode` reads).
    pub path: PathBuf,
    /// Where it starts on the timeline.
    pub start: f64,
    /// Where in the file it starts.
    pub at: f64,
    /// How long it plays (cut at the file's end).
    pub len: f64,
    /// Linear gain.
    pub gain: f64,
    /// Linear fade-in from its start, in samples.
    pub fade_in: f64,
    /// Linear fade-out to its end, in samples.
    pub fade_out: f64,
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
        /// The rate those frames are at, in hertz.
        #[serde(default = "engine_rate")]
        sample_rate: u32,
    },
    /// Which device an open picked and how it runs, for "Running on …"; `Opened` follows.
    Picked {
        /// The device's name.
        device: String,
        /// Its device API's name.
        path: String,
        /// Why a better way was passed over (exclusive mode clicked), in plain words.
        refused: Option<String>,
        /// An ASIO driver's input and output channels: no device list has it, so this is all the app hears of it.
        #[serde(default)]
        driver: Option<(u16, u16)>,
    },
    /// A round trip measured: input plus output latency, in frames; `None` when no click came back in a second.
    RoundTrip {
        /// The frames from the impulse going out to it coming back.
        frames: Option<u32>,
    },
    /// How late the track bus goes to friends ([`Request::TrackSend`]): the device's round trip, in frames at 48 kHz.
    TrackDelay {
        /// The frames.
        frames: u32,
    },
    /// A strip's insert chain now delays it by `frames`.
    Latency {
        /// The strip.
        strip: usize,
        /// Its chain's latency.
        frames: usize,
    },
    /// The device stopped by itself (unplugged, or another app moved its rate) and was closed; it stays closed
    /// until the user picks it again (a restart doesn't reopen it). A driver reset never comes here: the engine
    /// reopens that at once.
    Ended {
        /// What the strip says, in plain words ([`pf_audio_io::policy::Stopped::says`]).
        reason: String,
    },
    /// A plug-in's state changed (a knob in its editor): the app keeps it, so a restart and the saved rack bring
    /// it back. Polled every few seconds; only sent when it differs.
    State {
        /// The strip.
        strip: usize,
        /// The slot.
        slot: usize,
        /// The plug-in's uid, so a state never lands on a plug-in placed since.
        uid: String,
        /// Its component's bytes.
        #[serde(with = "base64_bytes")]
        component: Vec<u8>,
        /// Its controller's bytes.
        #[serde(with = "base64_bytes")]
        controller: Vec<u8>,
    },
    /// Something asked couldn't be done; `reason` is the underlying error.
    Failed {
        /// What was asked: "open", "devices", "insert", "editor", "strips", "request", "measure", "state", "aux"
        /// or "output".
        what: String,
        /// The strip and slot it was about, if any; for "aux", the aux slot and 0.
        at: Option<(usize, usize)>,
        /// Why.
        reason: String,
        /// For "insert": the uid of the plug-in that failed, so it marks the slot only if that plug-in still sits
        /// there (a failure can land after a move or a replace). For "open": the device asked for
        /// ([`InputPick::id`], or its label where that's empty), as another open can replace it meanwhile.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uid: Option<String>,
    },
    /// An aux slot's source runs (again, after a device open).
    AuxRunning {
        /// The slot.
        slot: usize,
        /// The app's or the device's name.
        name: String,
    },
    /// The output on another device runs (again, after a device open).
    OutputRunning {
        /// The device's name.
        name: String,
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

/// A Low latency strip's input, for [`Request::OpenInput`]: the engine picks the device and how to open it.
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
    /// Aux slot `n`'s pair ([`Request::Aux`]): silence while it has no source.
    Aux(usize),
    /// Jam stem `n`'s pair: the song's track with [`JamTrack::stem`] `n`, read ahead by this strip's latency (Mix
    /// mode). Such a strip is a jam track's rack: never sent to friends, heard with the monitor off.
    Jam(usize),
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

/// `last-plugins.json` in the engine's state folder: every plug-in instance the engine holds (running, being
/// loaded, or on its way out), rewritten (whole, by a rename) before each change, so the supervisor can name the
/// one the crash marker points at when the engine dies.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LivePlugins {
    /// The engine process that wrote it: a file left by another engine names nothing.
    pub(crate) pid: u32,
    pub(crate) plugins: Vec<LivePlugin>,
}

/// One plug-in instance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LivePlugin {
    /// What the crash marker holds while it runs or loads: never 0, never reused within one engine.
    pub(crate) id: u32,
    pub(crate) uid: String,
    pub(crate) name: String,
    /// Its (strip, slot) in the layout the app last sent; `None` once it's on its way out.
    pub(crate) at: Option<(usize, usize)>,
}

/// The file's name.
pub(crate) const LIVE_PLUGINS: &str = "last-plugins.json";

impl LivePlugins {
    pub(crate) fn find(&self, id: u32) -> Option<&LivePlugin> {
        (id != 0).then(|| self.plugins.iter().find(|p| p.id == id)).flatten()
    }
}

/// Base64 for plug-in states: a JSON number array took ~3.5 bytes a byte.
mod base64_bytes {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(crate) fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(bytes))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(d)?;
        STANDARD.decode(text).map_err(serde::de::Error::custom)
    }
}

impl InputSpec {
    pub(crate) fn to_route(self) -> InputRoute {
        match self {
            // No interface has 65,536 channels: an absurd one saturates to a channel the device lacks (silence).
            Self::Mono(c) => InputRoute::Mono(u16::try_from(c).unwrap_or(u16::MAX)),
            Self::Stereo(c) => InputRoute::Stereo(u16::try_from(c).unwrap_or(u16::MAX - 1)),
            // a slot or stem past the last reads a channel nothing writes: silence
            Self::Aux(k) if k < crate::edge::AUX => InputRoute::Stereo((crate::edge::AUX_BASE + 2 * k) as u16),
            Self::Jam(k) if k < crate::jam::STEMS => InputRoute::Stereo((crate::jam::STEM_BASE + 2 * k) as u16),
            Self::Aux(_) | Self::Jam(_) => InputRoute::Stereo(u16::MAX - 1),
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

/// A message's body, refused (`InvalidInput`, nothing written) past what [`read`] takes.
pub(crate) fn encode<T: Serialize>(message: &T) -> io::Result<Vec<u8>> {
    let body = serde_json::to_vec(message)?;
    if body.len() > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "a {} MB message, over the {} MB limit",
                body.len() >> 20,
                MAX_MESSAGE >> 20
            ),
        ));
    }
    Ok(body)
}

/// Writes one message body from [`encode`].
pub(crate) fn write_body(out: &mut impl Write, body: &[u8]) -> io::Result<()> {
    let len = u32::try_from(body.len()).map_err(|_| io::Error::other("message too long"))?;
    out.write_all(&len.to_le_bytes())?;
    out.write_all(body)?;
    out.flush()
}

/// Writes one message; one [`read`] would refuse is refused here instead (`InvalidInput`, nothing written).
pub(crate) fn write<T: Serialize>(out: &mut impl Write, message: &T) -> io::Result<()> {
    write_body(out, &encode(message)?)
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

fn engine_rate() -> u32 {
    48_000
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;

    use super::{BackendKind, EngineEvent, InsertSpec, MAX_MESSAGE, Request, SlotSpec, StripSpec, read, write};

    #[test]
    fn messages_round_trip_length_prefixed() {
        let sent = [
            Request::Monitor {
                on: true,
                first_output: 2,
            },
            Request::Strips {
                strips: vec![StripSpec {
                    id: 0,
                    input: super::InputSpec::Mono(0),
                    mix: super::MixSpec::default(),
                    slots: vec![None],
                    instrument: true,
                    gate: Some(super::GateSpec {
                        on: true,
                        threshold_db: -42.5,
                        strong: true,
                        auto_level: true,
                    }),
                }],
            },
            Request::Move {
                from: (0, 1),
                to: (1, 0),
            },
            Request::Gate {
                strip: 1,
                gate: super::GateSpec {
                    on: false,
                    threshold_db: -60.0,
                    strong: false,
                    auto_level: false,
                },
            },
            Request::Protect { on: false },
            Request::TrackSend { on: true },
            Request::SongOut { gain: 0.5 },
            Request::OpenInput {
                input: super::InputPick {
                    label: "Default - Microphone (Yeti)".into(),
                    id: "y1".into(),
                    others: vec!["Line (Focusrite USB Audio)".into()],
                    backend: BackendKind::Wasapi,
                    output: None,
                    shared: true,
                    browser_mics: Vec::new(),
                    friends_output: "Speakers".into(),
                    sample_rate: 48_000,
                    buffer: 128,
                    inputs: 2,
                    outputs: 2,
                },
            },
            Request::Close,
            Request::Measure { output: 1, input: 0 },
            Request::Devices {
                backend: BackendKind::Null,
            },
            Request::JamSong {
                private: false,
                tracks: vec![super::JamTrack {
                    gain: 0.5,
                    pan: -0.25,
                    mono: true,
                    mute: false,
                    stem: None,
                    pieces: vec![super::JamPiece {
                        path: "jam/cache/b1.wav".into(),
                        start: 960.0,
                        at: 10.0,
                        len: 480.0,
                        gain: 1.0,
                        fade_in: 48.0,
                        fade_out: 0.0,
                    }],
                }],
            },
            Request::JamPlay {
                from: 96_000.0,
                lead: 0.0,
            },
            Request::JamStop,
            Request::JamSeek { to: 12.5 },
            Request::JamLoop {
                span: Some((0.0, 192_000.0)),
            },
            Request::JamLoop { span: None },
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
    fn aux_sources_and_the_output_elsewhere_round_trip() {
        let sent = [
            Request::Aux {
                slot: 1,
                source: Some(super::AuxSource::App { name: "Spotify".into() }),
            },
            Request::Aux {
                slot: 0,
                source: Some(super::AuxSource::Device {
                    backend: BackendKind::Wasapi,
                    id: "{0.0.1.00000000}.{cable}".into(),
                    first_input: 0,
                    mono: false,
                }),
            },
            Request::Aux { slot: 2, source: None },
            Request::Output {
                output: Some(super::OutputSpec {
                    backend: BackendKind::Wasapi,
                    id: "{0.0.0.00000000}.{speakers}".into(),
                    first_output: 0,
                }),
            },
            Request::Output { output: None },
        ];
        let mut pipe = Vec::new();
        for m in &sent {
            write(&mut pipe, m).unwrap();
        }
        let mut input = pipe.as_slice();
        for m in &sent {
            assert_eq!(read::<Request>(&mut input).unwrap().as_ref(), Some(m));
        }
    }

    #[test]
    fn an_insert_failure_carries_its_uid_and_older_events_read_without_one() {
        let failed = EngineEvent::Failed {
            what: "insert".into(),
            at: Some((0, 1)),
            reason: "gone".into(),
            uid: Some("ABCD".into()),
        };
        let text = serde_json::to_string(&failed).unwrap();
        assert!(text.contains(r#""uid":"ABCD""#), "{text}");
        assert_eq!(serde_json::from_str::<EngineEvent>(&text).unwrap(), failed);
        // without one it's as before, so an older reader takes it and it reads back
        let other = EngineEvent::Failed {
            what: "open".into(),
            at: None,
            reason: "busy".into(),
            uid: None,
        };
        let none = serde_json::to_string(&other).unwrap();
        assert!(!none.contains("uid"), "{none}");
        assert_eq!(serde_json::from_str::<EngineEvent>(&none).unwrap(), other);
    }

    #[test]
    fn the_loopback_pair_is_found_by_its_inputs_names() {
        let names = |n: &[&str]| n.iter().map(|&s| s.to_owned()).collect::<Vec<_>>();
        assert_eq!(
            super::loopback_pair(&names(&["Mic 1", "Mic 2", "Loopback 1", "Loopback 2"])),
            Some(2)
        );
        assert_eq!(
            super::loopback_pair(&names(&["In 1", "LOOP-BACK L", "Loop-back R"])),
            Some(1)
        );
        assert_eq!(
            super::loopback_pair(&names(&["Loopback", "In 2"])),
            None,
            "one alone isn't a pair"
        );
        assert_eq!(super::loopback_pair(&[]), None);
    }

    #[test]
    fn an_aux_input_reads_its_slot_past_the_device_and_past_the_last_slot_silence() {
        use pf_audio::InputRoute;
        let base = crate::edge::AUX_BASE as u16;
        assert_eq!(super::InputSpec::Aux(0).to_route(), InputRoute::Stereo(base));
        assert_eq!(super::InputSpec::Aux(3).to_route(), InputRoute::Stereo(base + 6));
        assert_eq!(
            super::InputSpec::Aux(4).to_route(),
            InputRoute::Stereo(u16::MAX - 1),
            "no slot: no channel"
        );
        let stems = crate::jam::STEM_BASE as u16;
        assert_eq!(stems, base + 8, "the stems follow the aux slots");
        assert_eq!(super::InputSpec::Jam(1).to_route(), InputRoute::Stereo(stems + 2));
        assert_eq!(super::InputSpec::Jam(16).to_route(), InputRoute::Stereo(u16::MAX - 1));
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
        let e = read::<Request>(&mut input).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput, "{e}"); // not read_exact's end of input
    }

    fn vst3(component: Vec<u8>) -> SlotSpec {
        SlotSpec {
            uid: "vst3:x".into(),
            name: "X".into(),
            insert: InsertSpec::Vst3 {
                bundle: "x.vst3".into(),
                class: "0".repeat(32),
                component,
                controller: vec![1, 2],
            },
            bypass: false,
        }
    }

    #[test]
    fn plugin_state_goes_as_base64_not_a_number_array() {
        let state: Vec<u8> = (0..=255).cycle().take(3_000).collect();
        let json = serde_json::to_string(&vst3(state.clone())).unwrap();
        assert!(json.len() < 4_200, "{} bytes for 3,000", json.len());
        assert!(json.contains("\"controller\":\"AQI=\""), "{json}");
        let back: SlotSpec = serde_json::from_str(&json).unwrap();
        assert_eq!(back, vst3(state));
    }

    #[test]
    fn a_message_too_long_to_read_is_refused_on_write_with_nothing_written() {
        let huge = Request::Place {
            strip: 0,
            slot: 0,
            insert: Some(vst3(vec![0; MAX_MESSAGE / 4 * 3 + 3])), // its base64 just past the limit
        };
        let mut pipe = Vec::new();
        let e = write(&mut pipe, &huge).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
        assert!(pipe.is_empty(), "the stream stays in step");
        let event = EngineEvent::Ready;
        write(&mut pipe, &event).unwrap();
        assert_eq!(read::<EngineEvent>(&mut pipe.as_slice()).unwrap(), Some(event));
    }
}
