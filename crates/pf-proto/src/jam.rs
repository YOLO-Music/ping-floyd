use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ClipId, Ms, SongId, TrackId};

/// A built-in sound, or a VST3 instrument, on an instrument track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(rename_all = "lowercase", rename_all_fields = "camelCase")]
#[serde(tag = "kind")]
pub enum Instrument {
    Keys,
    Bass,
    Pad,
    Drums,
    Plugin {
        name: String,
        vendor: String,
        cid: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rt: Option<bool>,
    },
}

/// A browser strip's EQ, kept only while not flat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Eq {
    pub low: f64,
    pub mid: f64,
    pub freq: f64,
    pub high: f64,
    pub hp: f64,
}

/// The dry copy of a take, kept on its recorder's computer; once its maker uploads it (#476), the stored file too.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Dry {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drive: Option<bool>,
}

/// A loop take's pass, and a take folder's lane (which carries its own file).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Lane {
    pub start: u32,
    #[serde(rename = "in")]
    pub in_: u32,
    pub length: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drive: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dry: Option<Dry>,
}

/// Plays `lane` from `from` (samples from the clip's start) to the next piece.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct CompPiece {
    pub lane: u32,
    pub from: u32,
}

/// A clip (an audio region), or a MIDI region (`notes`, flat `[tick, dur, key, vel, ...]`) with its bounce as the file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Clip {
    pub id: ClipId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ts: Option<Ms>,
    pub start: u32,
    #[serde(rename = "in")]
    pub in_: u32,
    pub length: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lanes: Option<Vec<Lane>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gain: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_in: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_out: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comp: Option<Vec<CompPiece>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drive: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dry: Option<Dry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<Vec<i32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Track {
    pub id: TrackId,
    pub name: String,
    pub by: String,
    pub gain: f64,
    pub pan: f64,
    pub stereo: bool,
    pub mute: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eq: Option<Eq>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<Instrument>,
    pub clips: Vec<Clip>,
}

/// A dragged region, where it would land (#697): samples on the song's timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JamDragAt {
    pub track: u32,
    pub start: u32,
    pub length: u32,
}

/// A ruler marker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Marker {
    pub id: u32,
    pub at: u32,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Done {
    pub by: String,
    pub ts: Ms,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct NoteReply {
    pub by: String,
    pub ts: Ms,
    pub text: String,
}

/// A song note (`comment`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Comment {
    pub id: u32,
    pub by: String,
    pub ts: Ms,
    pub at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub len: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<TrackId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<ClipId>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<Done>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replies: Option<Vec<NoteReply>>,
}

/// What `mine` lists: a song or comment id (a number for tracks, clips and comments, the uuid for the song) or a take's blob.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(untagged)]
pub enum MineId {
    Num(u32),
    Str(String),
}

/// A song as a member gets it (`jamSong`, no `byKey`). Positions are 48 kHz samples.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Song {
    pub id: SongId,
    pub name: String,
    pub bpm: u32,
    pub beats: u32,
    pub by: String,
    pub ts: Ms,
    pub changed: Ms,
    pub next: u32,
    pub tracks: Vec<Track>,
    /// Track groups (#672). Each one's tracks sit together in `tracks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<Vec<Group>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markers: Option<Vec<Marker>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comments: Option<Vec<Comment>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The key the song is in, shown only (#629).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Bars counted in before a take (0, 1, 2); absent: each person's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count_in: Option<u32>,
    /// The loop a member starts with.
    #[serde(default, rename = "loop", skip_serializing_if = "Option::is_none")]
    pub loop_: Option<LoopBars>,
    /// `creator`: only the song's maker and room admins record and edit; absent: everyone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editors: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mine: Option<Vec<MineId>>,
}

/// A track group (#672): a header over some of the song's tracks. No group inside another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct Group {
    pub id: u32,
    pub name: String,
    pub color: u32,
    pub tracks: Vec<TrackId>,
}

/// A loop in whole bars from 0, `to` excluded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct LoopBars {
    pub from: u32,
    pub to: u32,
}

/// A song that is gone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct SongGone {
    pub id: SongId,
    pub deleted: bool,
}

/// `jamSong.song`: the song, or a tombstone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(untagged)]
pub enum SongBody {
    Gone(SongGone),
    Song(Box<Song>),
}

/// One row of the song list (`jams`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct JamListItem {
    pub id: SongId,
    pub name: String,
    pub bpm: u32,
    pub beats: u32,
    pub by: String,
    pub ts: Ms,
    pub changed: Ms,
    pub track_count: u32,
}

/// A loop pass's place in an upload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct LanePlace {
    pub start: u32,
    #[serde(rename = "in")]
    pub in_: u32,
    pub length: u32,
}

/// `{t:'jam', do:'upload'}`: a take or import (`name`, `ext`, `size`, `start`, `in`, `length`, ...), a MIDI bounce (`bounce`
/// with `pre`, `tail`, `end`, `v`), or a take moved to the Drive (`clip` with `blob`). `req` is the client's own tag.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Upload {
    pub song: SongId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<TrackId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<u32>,
    #[serde(rename = "in")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lanes: Option<Vec<LanePlace>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub into: Option<ClipId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dry: Option<Dry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounce: Option<ClipId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pre: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<ClipId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub req: Option<u32>,
}

/// `{t:'jam', do, ...}` from a client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(rename_all = "lowercase", rename_all_fields = "camelCase")]
#[serde(tag = "do")]
pub enum JamReq {
    Open {
        song: SongId,
    },
    New {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bpm: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        beats: Option<u32>,
    },
    DupSong {
        song: SongId,
    },
    Edit {
        song: SongId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bpm: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        beats: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        /// `""` clears it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[serde(with = "crate::double_option")]
        #[ts(type = "number | null", optional)]
        count_in: Option<Option<u32>>,
        #[serde(default, rename = "loop", skip_serializing_if = "Option::is_none")]
        #[serde(with = "crate::double_option")]
        #[ts(type = "import('./LoopBars').LoopBars | null", optional)]
        loop_: Option<Option<LoopBars>>,
        /// `everyone` or `creator`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        editors: Option<String>,
    },
    DelSong {
        song: SongId,
    },
    /// A copy of a track beside it (#667), made by the room.
    DupTrack {
        song: SongId,
        track: TrackId,
    },
    /// Track groups (#672): no `group` makes one of `tracks`; else renames, recolours or sets its tracks (`[]`:
    /// ungroup). `order` reorders the tracks in the same step.
    Group {
        song: SongId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tracks: Option<Vec<TrackId>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        order: Option<Vec<TrackId>>,
    },
    AddTrack {
        song: SongId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sound: Option<Instrument>,
    },
    Track {
        song: SongId,
        track: TrackId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gain: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pan: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stereo: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mute: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        eq: Option<Eq>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sound: Option<Instrument>,
    },
    DelTrack {
        song: SongId,
        track: TrackId,
    },
    Order {
        song: SongId,
        tracks: Vec<TrackId>,
    },
    Clip {
        song: SongId,
        track: TrackId,
        clip: ClipId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start: Option<u32>,
        #[serde(rename = "in")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        in_: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lane: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[serde(with = "crate::double_option")]
        #[ts(type = "Array<import('./CompPiece').CompPiece> | null", optional)]
        comp: Option<Option<Vec<CompPiece>>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gain: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fade_in: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fade_out: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notes: Option<Vec<i32>>,
        /// The notes' version `notes` was made on: the room refuses them when it has moved on (#676).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ifv: Option<u32>,
        /// Another track of the song: the region moves there.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<TrackId>,
    },
    /// A new region on the same file (a paste), at `start`, on `to` or the same track.
    Copy {
        song: SongId,
        track: TrackId,
        clip: ClipId,
        start: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<TrackId>,
    },
    Split {
        song: SongId,
        track: TrackId,
        clip: ClipId,
        at: u32,
    },
    Join {
        song: SongId,
        track: TrackId,
        clip: ClipId,
        with: ClipId,
    },
    DelClip {
        song: SongId,
        track: TrackId,
        clip: ClipId,
    },
    DelLane {
        song: SongId,
        track: TrackId,
        clip: ClipId,
        lane: u32,
    },
    Midi {
        song: SongId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<TrackId>,
        start: u32,
        length: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        notes: Vec<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sound: Option<Instrument>,
    },
    Marker {
        song: SongId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        marker: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        del: Option<bool>,
    },
    Comment {
        song: SongId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        comment: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        len: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<TrackId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clip: Option<ClipId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[serde(with = "crate::double_option")]
        #[ts(type = "number | null", optional)]
        color: Option<Option<u32>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        done: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        del: Option<bool>,
    },
    Lock {
        song: SongId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tracks: Option<Vec<TrackId>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        takes: Option<u32>,
    },
    Unlock,
    Upload(Upload),
    /// Upload a take's dry copy (#476): its maker only.
    Dry {
        song: SongId,
        key: String,
        ext: String,
        size: u32,
        req: u32,
    },
    Riff {
        channel: String,
        size: u32,
        length: f64,
        peaks: Vec<f64>,
        req: u32,
    },
    File {
        channel: String,
        size: u32,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        w: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        h: Option<u32>,
        req: u32,
    },
    Uploaded {
        ticket: String,
        file: String,
        req: u32,
    },
}

/// One "started jamming" per song in this long: the room's chat line and the app's alert.
pub const JAM_VOICE_GAP_MS: u64 = 10 * 60_000;

/// The song chat's messages when a song is opened, or `rationed` (the app keeps what it has).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct JamChat {
    pub channel: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "crate::readable::maybe_list")]
    pub msgs: Option<Vec<crate::ChatMessage>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mine: Option<Vec<crate::MsgId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationed: Option<bool>,
    /// Its system lines (#637), beside `msgs`: an app from before them shows none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "crate::readable::maybe_list")]
    pub system: Option<Vec<crate::ChatMessage>>,
}

/// The server's answer to a `jam` upload, `riff` or `file`: a ticket, an error, or (a Drive upload) the finished blob.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct JamTicket {
    pub req: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    /// A Google resumable-upload session (worker only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drive: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
