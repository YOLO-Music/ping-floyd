//! What the app asks of the engine.

use super::{
    AuxSource, BackendKind, DeviceSpec, GateSpec, InputPick, JamArmTake, JamRender, JamTrack, MixSpec, OutputSpec,
    SlotSpec, StripSpec,
};
use serde::{Deserialize, Serialize};

/// What the app asks of the engine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub enum Request {
    /// Lists one backend's devices; answered by `EngineEvent::Devices`.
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
    /// that output to that input), in frames on the device's clock. Answered by `EngineEvent::RoundTrip`.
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
    /// A key played live (a MIDI keyboard) on the instrument of the strip that reads jam stem `stem`, song playing or
    /// not. Not played after a restart.
    JamKey {
        /// The stem.
        stem: usize,
        /// Its MIDI key, 0 to 127.
        key: u8,
        /// How hard, 1 to 127; 0: let go.
        velocity: u8,
    },
    /// Lets go of every key played live: its keyboard went away, or plays another track now.
    JamKeysUp,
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
    /// disarmed. Each take's file is written as it records, and `<file>.done` (a `JamTakeDone`) once it's closed.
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
    /// `InputSpec::Aux`: an app's sound (Add app) or another device's input (the DAW strip's virtual cable). It runs
    /// while a device is open, on a clock of its own (steered into the device's); `None` empties the slot. Answered by
    /// `EngineEvent::AuxRunning`, or `Failed { what: "aux", at: Some((slot, 0)) }` in the user's words.
    Aux {
        /// The slot.
        slot: usize,
        /// What plays into it.
        source: Option<AuxSource>,
    },
    /// Friends, Hear, the app's sounds and the jam song on another device's output pair instead of the open
    /// device's (`Monitor`'s `first_output` is then unused; `Monitor`'s `on` still holds). `None`: back on the open
    /// device. It runs while a device is open; answered by `EngineEvent::OutputRunning`, or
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
