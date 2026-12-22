//! What the UI asks of the jam room.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::jam::edit::Dir;

use crate::jam::js::same;
use crate::jam::news::{self, News};
use crate::jam::pass::Pass;
use crate::jam::rules::over_limits;
use crate::jam::storage::{self, Unused};
use crate::jam::take::Sidecar;

use super::{Effects, JamEvent, JamState, Open};
use crate::jam::vm::Layout;

/// Something can't start yet: an edit of ours is unanswered, so an id it needs may be a guess.
pub const SAVING: &str = "Saving your last edit: try again in a moment.";

/// What the UI asks of the jam room.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum JamCmd {
    /// Where the jam room keeps its files (`None`: nothing on disk, as on the web), and the layout the app kept.
    Init {
        dir: Option<PathBuf>,
        layout: Layout,
    },
    /// As `Init`, for a second room beside the first: the takes a crash left were queued at launch already, and one just
    /// ending must not go twice.
    Attach {
        dir: Option<PathBuf>,
        layout: Layout,
    },
    Open(String),
    Close,
    New {
        name: Option<String>,
        bpm: Option<f64>,
        beats: Option<u32>,
    },
    /// Where the regions we're dragging in the open song would land, for the others in it (#697); none: let go.
    Drag(Vec<pf_proto::JamDragAt>),
    Dup(String),
    /// A copy of a track of the open song (#667), made by the room: not undoable, delete it instead.
    DupTrack(Value),
    Delete(String),
    /// One edit on the open song: today's op without `t` and `song` (`{do:'clip', track, clip, start}`).
    Op(Value),
    /// Several, all or none (one batch where the room has it).
    Ops(Vec<Value>),
    Undo,
    Redo,
    /// The record lock: always with its tracks (none: only new ones), and the takes it records.
    Lock {
        tracks: Vec<Value>,
        takes: u32,
    },
    Unlock,
    Layout(Layout),
    /// "Free up space": delete the ticked takes, as one change.
    FreeUp(Vec<Unused>),
    /// A region with a news tag was played over or selected: its tag goes.
    Seen {
        clip: Value,
    },
    /// A take is armed: its sidecar is its truth from now on (jam-next.md §2.1).
    TakeArmed(Sidecar),
    /// The engine closed a take's file with these passes: it goes to the outbox.
    TakeDone {
        id: String,
        passes: Vec<Pass>,
    },
    /// The app's upload of an outbox entry ended: the blob (or the Drive file's id), or the room's or network's words.
    Uploaded {
        out: i64,
        result: Result<String, String>,
    },
    /// A download failed, with the words for why (a stalled one says so): it isn't tried again by itself, the user's
    /// Retry (`RetryFetch`) does.
    FetchFailed {
        blob: String,
        why: String,
    },
    /// Download again a file that failed.
    RetryFetch(String),
    /// A download ended.
    Fetched {
        blob: String,
        ok: bool,
    },
    /// A file onto the open song (a new track named `name`, or onto `track`), `length` samples at `start`: it goes up
    /// through the outbox (offline too), and into the cache once it lands. The app has checked it's audio. `song`: the
    /// one it was for; not added if another is open by now.
    Import {
        song: String,
        path: PathBuf,
        ext: String,
        name: String,
        start: f64,
        length: f64,
        track: Option<Value>,
    },
    /// A MIDI region's bounce, rendered into `path` (WAV): it goes up through the outbox and replaces the region's
    /// sound once it lands. `end` is the file's length in samples, its synth tail past the region's end.
    Bounce {
        path: PathBuf,
        job: crate::jam::pass::BounceJob,
        tail: f64,
        end: f64,
    },
    /// Rebounce (#1134): a region's sound through its track's rack, rendered into `path` (WAV), goes up as a new take
    /// in the region's folder (`into`), at `start` for `length` samples.
    Rebounce {
        /// The song it was rendered for: dropped if another is open now.
        song: String,
        path: PathBuf,
        track: Value,
        into: Value,
        start: f64,
        length: f64,
        /// The dry take it played: the new take names it (its `dry`), so the old sound stays one click away.
        dry: Option<String>,
    },
    /// Mix's Wet/Dry flips and Re-amp: the open song's regions that play their dry copy (empty: all Wet).
    Dry(Vec<Value>),
    /// Upload the dry take with this key, so everyone can flip its regions to Dry (#476): its maker only.
    UploadDry(String),
    /// Move N takes to Google Drive (the room has one linked): the open song's files in the room's own storage, one at a
    /// time through the outbox, skipping takes on someone else's locked track.
    MoveToDrive,
    /// Stop moving after the file under way.
    CancelMove,
    /// A take the room won't take (its song is gone, over a cap): its file and row go, once the user saved it or chose
    /// Discard. The id is its `TransferVm::id`.
    Discard(i64),
    /// "Upload takes: ask each time" (#1515): upload, or discard, what one recording made (`WaitingVm::id`).
    Answer {
        recording: String,
        upload: bool,
    },
    /// Upload again a take the room refused (a Drive was linked since).
    Retry(i64),
    /// Click for everyone in the voice channel: `bpm` and `beats` (a song's jam voice follows the song's; none: the open
    /// song's).
    Click {
        bpm: Option<f64>,
        beats: Option<u32>,
    },
    /// Anyone stops the click.
    StopClick,
    /// Play the open song for everyone in the voice channel, from sample `from`, cycling `loop_` (bars from 0,
    /// `to` not in it) if set.
    PlayEveryone {
        from: f64,
        loop_: Option<(f64, f64)>,
    },
    /// Anyone stops the play.
    StopPlay,
    /// Join the play the room has (the song is open here).
    JoinPlay,
    /// The song stops for us alone (Plays for Just me, the song closed): the others play on.
    LeavePlay,
    /// The call is deafened (or not): the click for everyone is silent while it is.
    Deafened(bool),
}

impl JamState {
    // ---- commands ----

    #[allow(clippy::too_many_lines)] // one arm a command
    pub fn command(&mut self, c: JamCmd, now: u64) -> Effects {
        let mut fx = Effects::default();
        match c {
            JamCmd::Init { dir, layout } => {
                self.layout = layout;
                self.init(dir);
                self.recover(now);
            }
            JamCmd::Attach { dir, layout } => {
                self.layout = layout;
                self.init(dir);
            }
            JamCmd::Open(id) => self.open_song(&id, &mut fx),
            JamCmd::Close => self.close(now),
            JamCmd::Drag(at) => {
                if let Some(o) = self.open.as_ref().filter(|_| self.online) {
                    fx.send.push(json!({ "t": "jamDrag", "song": o.id, "at": at }));
                }
            }
            JamCmd::New { name, bpm, beats } => {
                let m = json!({ "t": "jam", "do": "new", "name": name, "bpm": bpm, "beats": beats });
                self.direct(m, now, &mut fx);
            }
            JamCmd::Dup(song) => self.direct(json!({ "t": "jam", "do": "dupsong", "song": song }), now, &mut fx),
            JamCmd::DupTrack(track) if self.guess_here(&track) => {}
            JamCmd::DupTrack(track) => {
                if let Some(song) = self.open.as_ref().map(|o| o.id.clone()) {
                    self.direct(
                        json!({ "t": "jam", "do": "duptrack", "song": song, "track": track }),
                        now,
                        &mut fx,
                    );
                }
            }
            JamCmd::Delete(song) => self.direct(json!({ "t": "jam", "do": "delsong", "song": song }), now, &mut fx),
            JamCmd::Op(op) => self.edit(&[op], now),
            JamCmd::Ops(ops) => self.edit(&ops, now),
            JamCmd::FreeUp(picked) => self.edit(&storage::delete_ops(&picked), now),
            JamCmd::Undo => self.step(Dir::Undo, now),
            JamCmd::Redo => self.step(Dir::Redo, now),
            JamCmd::Lock { tracks, .. } if tracks.iter().any(|t| self.guess_here(t)) => {}
            JamCmd::Lock { tracks, takes } => {
                self.takes = takes;
                // no take, no lock: the song would roll with nothing recording it
                if let Some(o) = self.open.as_ref().filter(|_| takes > 0) {
                    self.unlock_owed = false;
                    self.asked = Some((o.id.clone().into(), tracks.clone()));
                    let m = json!({ "t": "jam", "do": "lock", "song": o.id, "tracks": tracks, "takes": takes });
                    self.direct(m, now, &mut fx);
                }
            }
            JamCmd::Unlock => {
                // ours is let go here at once: the room may not hear of it until we are back
                let me = self.me.as_ref().and_then(|m| serde_json::to_value(m).ok());
                self.locks.retain(|l| Some(&l.id) != me.as_ref());
                self.unlock_owed = true;
                self.asked = None;
                self.take = None;
                self.touch();
                // offline, `welcome` sends it: nothing to say over what the take said
                if self.online {
                    self.direct(json!({ "t": "jam", "do": "unlock" }), now, &mut fx);
                }
            }
            JamCmd::Layout(l) => {
                self.layout = l.clone();
                fx.events.push(JamEvent::Layout(l));
            }
            JamCmd::Seen { clip } => {
                if let Some(o) = &mut self.open {
                    o.news.changes.retain(|c| !same(Some(&c.clip), Some(&clip)));
                }
            }
            JamCmd::TakeArmed(s) => self.armed(s),
            JamCmd::TakeDone { id, passes } => self.take_done(&id, passes, now),
            JamCmd::Uploaded { out, result } => self.uploaded(out, result, now, &mut fx),
            JamCmd::Import {
                song,
                path,
                ext,
                name,
                start,
                length,
                track,
            } => {
                self.import(&song, &path, (&ext, &name), start, length, track);
            }
            JamCmd::Bounce { path, job, tail, end } => self.bounce(&path, &job, tail, end),
            JamCmd::FetchFailed { blob, why } => {
                self.prefetch.done(&blob);
                self.prefetch.failed.insert(blob.clone());
                self.fetch_failed.insert(blob, why);
                self.touch();
            }
            JamCmd::RetryFetch(blob) => {
                self.fetch_failed.remove(&blob);
                self.prefetch.failed.remove(&blob);
                if let Some(song) = self.open.as_ref().and_then(|o| o.confirmed.clone()) {
                    self.fetch(&song, &mut fx);
                }
                self.touch();
            }
            JamCmd::Fetched { blob, ok } => {
                if ok {
                    self.fetch_failed.remove(&blob);
                    self.prefetch.failed.remove(&blob);
                    self.cached(&blob);
                }
                self.touch();
                self.prefetch.done(&blob);
            }
            JamCmd::Rebounce {
                song,
                path,
                track,
                into,
                start,
                length,
                dry,
            } => self.rebounce(&song, &path, (&track, &into), (start, length), dry),
            JamCmd::Dry(clips) => self.set_dry(clips),
            JamCmd::UploadDry(key) => self.upload_dry(&key),
            JamCmd::MoveToDrive => self.move_to_drive(),
            JamCmd::CancelMove => self.cancel_move(),
            JamCmd::Discard(out) => self.discard(out),
            JamCmd::Answer { recording, upload } => self.answer(&recording, upload),
            JamCmd::Retry(out) => self.retry(out),
            JamCmd::Click { bpm, beats } => self.start_click(bpm, beats, now, &mut fx),
            JamCmd::StopClick => self.together_send(json!({ "t": "click" }), &mut fx),
            JamCmd::PlayEveryone { from, loop_ } => {
                let song = self.open.as_ref().map(|o| o.id.clone());
                match song {
                    Some(id) if self.voice.is_some() => {
                        let m = self.together.send_play(&id, from, loop_, now);
                        self.together_send(m, &mut fx);
                    }
                    _ => self.together.set_note(Some(
                        "Join a voice channel first: the song plays for everyone in it.".into(),
                    )),
                }
            }
            JamCmd::StopPlay => self.together_send(json!({ "t": "play" }), &mut fx),
            JamCmd::JoinPlay => {
                if let Some(e) = self.together.join(now) {
                    fx.events.push(JamEvent::Together(e));
                    self.engine_click(&mut fx);
                }
            }
            JamCmd::LeavePlay => {
                self.together.leave_play();
                self.engine_click(&mut fx);
            }
            JamCmd::Deafened(on) => {
                if self.together.set_deafened(on) && self.together.click().is_some() {
                    self.engine_click(&mut fx);
                }
            }
        }
        self.refresh(now, &mut fx);
        fx
    }

    /// A track of the open song whose id is still a guess, and says so: what goes to the room at once can't name it.
    fn guess_here(&mut self, track: &Value) -> bool {
        let guess = self.open.as_ref().is_some_and(|o| self.is_guess(&o.id, track));
        if guess {
            self.status = Some(SAVING.into());
        }
        guess
    }

    /// Not an edit of the open song (the list's, the lock): sent as is (with a req, so a refusal finds its words), the
    /// room's answer is the truth. It spends the ration like an edit.
    pub(super) fn direct(&mut self, mut m: Value, now: u64, fx: &mut Effects) {
        if !self.online {
            self.status = Some("Offline: that waits for the room.".into());
            return;
        }
        // the name/bpm/beats of a new song are optional: absent, not null
        self.req = self.req.wrapping_add(1).max(1);
        if let Some(o) = m.as_object_mut() {
            o.retain(|_, v| !v.is_null());
            o.insert("req".into(), json!(self.req));
        }
        self.sent_at.push_back(now);
        fx.send.push(m);
    }

    pub(super) fn open_song(&mut self, id: &str, fx: &mut Effects) {
        if self.open.as_ref().is_some_and(|o| o.id == id) {
            return;
        }
        // the one open is closed; its unsent edits stay queued and still go
        if let Some(o) = self.open.take() {
            self.keep_seen(&o, 0);
        }
        self.drags.clear();
        // this device's copy shows at once (offline: the only one, read-only); the room's replaces it
        let row = self.db.0.as_ref().map(|d| d.song(&self.room, id));
        let row = self.db_ok(row).flatten();
        let parse = |s: &str| serde_json::from_str::<Value>(s).ok();
        // one left with ops waiting is newer than this device's copy
        let confirmed = (self.left.remove(id))
            .or_else(|| row.as_ref().and_then(|r| parse(&r.json)))
            .filter(|c| over_limits(c).is_none());
        let seen = row.as_ref().and_then(|r| r.seen.as_deref()).and_then(parse);
        let news = confirmed
            .as_ref()
            .map_or_else(News::default, |c| news::diff(seen.as_ref(), c));
        self.move_seq += 1;
        self.open = Some(Open {
            since: self.move_seq,
            id: id.to_owned(),
            confirmed,
            seen,
            news,
            dirty: true,
            ..Open::default()
        });
        self.status =
            (!self.online && row.is_none()).then(|| "Offline, and this song isn't on this device.".to_owned());
        if self.online {
            fx.send.push(json!({ "t": "jam", "do": "open", "song": id }));
        }
    }
}
