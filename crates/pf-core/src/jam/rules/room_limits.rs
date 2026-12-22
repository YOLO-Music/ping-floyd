//! What a room, a member and a song may hold.

use super::{CLIPS, COMMENTS, COMP, Caps, LANES, MARKERS, SEGMENTS, SONG_NOTES, TRACKS, clips_of, jam_files};
use crate::jam::js::{get, list, or0, round, same, str_of, truthy};
use serde_json::Value;

/// Past what a room ever lets a song hold (a relayed song can be anything): the words, or `None` when it fits.
pub(crate) fn over_limits(song: &Value) -> Option<String> {
    let clips = clips_of(song).count() as f64;
    let big = |c: &Value| list(c, "lanes").len() as f64 > LANES || list(c, "comp").len() > COMP;
    (list(song, "tracks").len() as f64 > TRACKS
        || clips > CLIPS
        || segments_of(song) > SEGMENTS
        || notes_in(song) > SONG_NOTES
        || list(song, "markers").len() > MARKERS
        || list(song, "comments").len() > COMMENTS
        || clips_of(song).any(big))
    .then(|| "This song is bigger than a room lets a song be, so it isn't shown.".to_owned())
}

/// The notes in every MIDI region of `song`.
pub fn notes_in(song: &Value) -> f64 {
    clips_of(song).map(|c| list(c, "notes").len() as f64 / 4.0).sum()
}

/// What deleting these files frees, given the songs after the change.
pub(super) fn freed_of(gone: &[Value], songs: &[Value]) -> (Vec<Value>, Vec<Value>) {
    let used: Vec<Value> = jam_files(songs)
        .iter()
        .filter_map(|f| get(f, "blob").cloned())
        .collect();
    let mut free: Vec<&Value> = Vec::new();
    for c in gone
        .iter()
        .filter(|c| !used.iter().any(|u| same(Some(u), get(c, "blob"))))
    {
        match free.iter_mut().find(|o| same(get(o, "blob"), get(c, "blob"))) {
            Some(o) => *o = c,
            None => free.push(c),
        }
    }
    let blob = |c: &&Value| get(c, "blob").cloned().unwrap_or(Value::Null);
    (
        free.iter().filter(|c| !truthy(get(c, "drive"))).map(blob).collect(),
        free.iter().filter(|c| truthy(get(c, "drive"))).map(blob).collect(),
    )
}

pub(super) fn segments_of(song: &Value) -> f64 {
    clips_of(song)
        .map(|c| {
            let k = list(c, "comp").len();
            if k == 0 { 1.0 } else { k as f64 }
        })
        .sum()
}

/// Bytes stored in the room (or by one name): what the caps count.
pub fn jam_used(songs: &[Value], by: Option<&str>, riffs: &[Value], drive: bool) -> f64 {
    let mut files: Vec<Value> = Vec::new();
    for f in jam_files(songs).into_iter().chain(riffs.iter().cloned()) {
        match files.iter_mut().find(|o| same(get(o, "blob"), get(&f, "blob"))) {
            Some(o) => *o = f,
            None => files.push(f),
        }
    }
    files
        .iter()
        .filter(|f| truthy(get(f, "drive")) == drive && by.is_none_or(|b| str_of(f, "by") == Some(b)))
        .map(|f| or0(f, "size"))
        .sum()
}

pub(super) fn mb(x: f64) -> String {
    format!("{} MB", round(x / 1_048_576.0))
}

fn gb(x: f64) -> String {
    format!("{} GB", round(x / 1_073_741_824.0))
}

/// The room's and the member's budgets for `size` more bytes: the refusal, or `None`.
pub fn jam_room(songs: &[Value], size: f64, name: Option<&str>, caps: &Caps, drive: bool) -> Option<String> {
    if drive {
        if jam_used(songs, None, &caps.kept, true) + size > caps.drive_max {
            return Some(format!(
                "The room's Google Drive is full ({} for the room): delete some takes or kept files first.",
                gb(caps.drive_max)
            ));
        }
        if jam_used(songs, name, &caps.kept, true) + size > caps.drive_max / 2.0 {
            return Some(format!(
                "You have {} in the room's Google Drive: delete some of yours first.",
                gb(caps.drive_max / 2.0)
            ));
        }
        return None;
    }
    if jam_used(songs, None, &caps.riffs, false) + size > caps.room_max {
        return Some(format!(
            "The room is full ({} of recordings): delete a song or some takes first.",
            mb(caps.room_max)
        ));
    }
    if jam_used(songs, name, &caps.riffs, false) + size > caps.member_max {
        return Some(format!(
            "You have {} of recordings in this room: delete some of yours first.",
            mb(caps.member_max)
        ));
    }
    None
}
