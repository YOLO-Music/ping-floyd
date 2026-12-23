//! `JamVm` (ADR-026): what the jam room's UI draws. The playhead, meters and peaks come by their own feeds (jam-next.md
//! §1.1); this is the list, the open song as predicted, its locks, news, storage, transfers and the layout.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::news::Change;
use super::storage::{Meter, Unused};

/// The bottom pane (Logic's X for the mixer, E for the editor).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Bottom {
    Mixer,
    Editor,
}

/// Every track's height, or the default (S M L XL, as today's `HEIGHTS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TrackSize {
    S,
    #[default]
    M,
    L,
    Xl,
}

/// The room's panes, remembered per user (the app keeps it: `JamEvent::Layout`, given back at `JamCmd::Init`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    /// The inspector beside the tracks: shown or hidden by you; until then, open in a wide window.
    pub inspector_open: Option<bool>,
    pub bottom: Option<Bottom>,
    /// Show notes is off: no pins, flags or shaded ranges on this device.
    pub hide_notes: bool,
    /// The default height (Settings > Jam room); a song with its own choice below overrides it.
    pub size: TrackSize,
    /// Song id → the height chosen there, kept per song on this device.
    pub sizes: std::collections::BTreeMap<String, TrackSize>,
    /// Song id → track id → that track's own height in px (its bottom edge dragged), over the song's size.
    pub tracks: std::collections::BTreeMap<String, std::collections::BTreeMap<String, u32>>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            inspector_open: None,
            bottom: None,
            hide_notes: false,
            size: TrackSize::M,
            sizes: std::collections::BTreeMap::new(),
            tracks: std::collections::BTreeMap::new(),
        }
    }
}

/// A row of the song list.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SongRowVm {
    pub id: String,
    pub name: String,
    pub by: String,
    pub changed: f64,
    pub tracks: u32,
    pub bpm: u32,
    /// Changed since you last closed it here (a song never opened counts, as today).
    pub news: bool,
    /// Who holds a record lock in it: their names, ours as "You".
    pub recording: Vec<String>,
    /// Kept on this device: it opens offline.
    pub kept: bool,
}

/// Someone's record lock on the open song.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LockVm {
    pub name: String,
    /// The tracks it holds; `None` the whole song (an older app's).
    pub tracks: Option<Vec<Value>>,
    pub mine: bool,
}

/// The open song.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SongVm {
    /// The song's files this computer's cache doesn't have yet (none where there is no cache), so no screen looks at
    /// the disk (ADR-025).
    pub coming: std::collections::BTreeSet<String>,
    pub id: String,
    /// Today's song JSON with every pending edit applied (what the room will say, predicted); `None` until it comes.
    pub song: Option<Arc<Value>>,
    /// How ids my waiting edits had guessed moved, newest last, numbered: what a view holds by id follows. An op may say
    /// the last one its view had seen (`seen`).
    #[serde(skip)]
    pub moves: Vec<(u64, super::state::Renumber)>,
    /// Which opening this is: the same song opened again is another, whose guesses start anew.
    #[serde(skip)]
    pub since: u64,
    /// The room's next id: while edits wait, ours from here up are guesses.
    #[serde(skip)]
    pub next: u64,
    /// From this device's copy: edits wait for the room.
    pub offline: bool,
    /// Edits sent or waiting.
    pub pending: usize,
    pub can_undo: bool,
    pub can_redo: bool,
    pub locks: Vec<LockVm>,
    /// What's new since you were here, in timeline order.
    pub news: Vec<Change>,
    pub meter: Meter,
    /// Your takes nothing plays ("Free up space").
    pub unused: Vec<Unused>,
    /// Takes in the room's own storage that "Move N takes to Google Drive" would move (shown with a Drive linked).
    pub movable: usize,
}

/// A recording whose takes wait to be uploaded or discarded (#1515): only on this computer until then.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitingVm {
    pub id: String,
    pub song: String,
    pub takes: Vec<WaitingTake>,
}

/// One of them: the track it lands on (none: a new one) and where, in song samples.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitingTake {
    pub track: Option<Value>,
    pub start: f64,
    pub length: f64,
    /// Where in its file it begins, and the file: it plays here until it's answered.
    #[serde(rename = "in")]
    pub at: f64,
    pub path: String,
    /// It was recorded over a region and lands in its place.
    pub over: bool,
}

/// A file going up or down.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferVm {
    pub id: String,
    pub name: String,
    pub up: bool,
    /// An upload: the song it belongs to.
    pub song: String,
    /// Waiting to retry, with the room's words for why it didn't go.
    pub error: Option<String>,
    /// An upload: the track it lands on (none: a new one) and where, in song samples (start, length).
    pub track: Option<Value>,
    pub span: Option<(f64, f64)>,
    /// The take's file on this computer, for Save to a file.
    #[serde(skip)]
    pub path: Option<std::path::PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JamVm {
    pub revision: u64,
    /// Where a room blob downloads: `{blob}` is replaced by its id (the page plays the song from these).
    pub blob_url: String,
    /// The room it's of (its address).
    pub room: String,
    pub songs: Vec<SongRowVm>,
    pub open: Option<SongVm>,
    pub layout: Layout,
    pub transfers: Vec<TransferVm>,
    /// Takes held for an answer, this room's, oldest first.
    pub waiting: Vec<WaitingVm>,
    /// The last uploads that landed: (`TransferVm::id`, blob).
    pub sent: Vec<(String, String)>,
    /// The one status line: a refusal, an edit someone's change undid, "Offline: …".
    pub status: Option<String>,
    /// The room has a Google Drive linked: files go there, up to 1 GB each.
    pub drive: bool,
    /// Moving takes to Google Drive: "Moving `at` of `total`…", and whether Cancel was pressed.
    pub moving: Option<MovingVm>,
    /// The room clock, the click and the play for everyone.
    pub together: super::together::TogetherVm,
    /// What others are dragging in the open song (#697): their faint outlines.
    pub drags: Vec<DragVm>,
    /// Who is in each song's jam voice, by song id.
    pub voices: std::collections::BTreeMap<String, Vec<String>>,
    /// The song whose jam voice we are in.
    pub voice: Option<String>,
    /// Our name in the room (an @mention of it is a note for us).
    pub me: String,
    /// A take of ours muted us in voice (today's "muted in voice while recording").
    pub rec_muted: bool,
    /// We are an admin of the room: a lane's × shows on every lane.
    pub admin: bool,
}

/// A friend dragging regions: their name, and where the regions would land.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DragVm {
    pub name: String,
    pub at: Vec<pf_proto::JamDragAt>,
}

/// A move to Google Drive under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovingVm {
    /// The take under way, from 1.
    pub at: usize,
    pub total: usize,
    /// Cancel was pressed: it stops after this take ("Stopping after this take…").
    pub cancel: bool,
}

impl crate::vm::Revised for JamVm {
    fn revision_mut(&mut self) -> &mut u64 {
        &mut self.revision
    }
}
