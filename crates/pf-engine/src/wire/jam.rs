//! The jam room's songs, renders and takes as they cross the pipe.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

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
    /// A track with a rack: played into stem `n` (an `InputSpec::Jam` strip's input, its rack) instead of the monitor pair.
    #[serde(default)]
    pub stem: Option<usize>,
    /// The `StripSpec::id` of the rack it plays into: it follows that strip to whichever stem the running layout has
    /// it read, and is silent while none does, so a layout still loading never gets it through another strip's
    /// volume. 0: `stem`, whoever reads it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rack: u32,
    /// What its instrument plays: the `InsertSpec::Vst3` with `instrument` in that stem's strip. Without a stem, nothing.
    #[serde(default)]
    pub notes: Vec<JamNote>,
}

/// A note on the timeline; positions in samples at 48 kHz (pf-core's `render_notes`, from the song's start).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct JamNote {
    /// Where it starts.
    pub start: f64,
    /// How long the key is down.
    pub len: f64,
    /// Its MIDI key, 0 to 127 (60: middle C).
    pub key: u8,
    /// How hard, 1 to 127.
    pub velocity: u8,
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

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's shape
fn is_zero(n: &u32) -> bool {
    *n == 0
}
