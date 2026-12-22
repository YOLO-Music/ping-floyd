//! The jam engine as the jam room drives it (#1023): the core's plan (`EngineCmd::SongLoad`/`SongPatch`) kept and sent
//! whole as pf-engine's `JamSong` (the engine decodes only files new to it), the transport's Play, Stop, seek and
//! cycle, and the playhead read back from the engine's shared memory.

use super::held::{self, Held};
use std::collections::HashSet;

use pf_core::jam::engine::{EngineCmd, TrackPlan};
use pf_core::jam::together::Grid;
use pf_core::{MixerCommand, MixerVm, PlaysFor, StripVm};
use pf_engine::{DeviceState, JamArmTake, JamHandle, JamNote, JamPiece, JamTrack, Request};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::watch;

/// The song as the engine has it, and where its commands go (`None`: no engine, the playhead runs on the clock).
#[derive(Default)]
pub struct Player {
    /// What the engine was asked, for the tests.
    #[cfg(test)]
    pub(super) log: std::cell::RefCell<Vec<String>>,
    engine: Option<JamHandle>,
    /// The mixer, which opens the device while a song is open.
    mixer: Option<UnboundedSender<MixerCommand>>,
    /// The mixer's strips, in the engine's order: what a take can record.
    strips: Option<watch::Receiver<MixerVm>>,
    /// The click the engine was last told.
    clicked: Option<(bool, f64, u32, f64)>,
    plan: Vec<TrackPlan>,
    /// The cycle the engine was last told.
    looped: Option<(f64, f64)>,
    /// Your solo (track ids): only these play while any is soloed.
    solo: Vec<serde_json::Value>,
    /// Mix mode: each track or group (its id as JSON text) with a rack plays into this stem, read by the strip with this
    /// id.
    stems: Vec<(String, usize, u32)>,
    /// Track groups (#672): each grouped track (its id as JSON text) and its group's rack.
    grouped: Vec<(String, String)>,
    /// The tracks whose instrument plays here (id as JSON text), and their notes: instead of their bounces.
    notes: Vec<(String, Vec<JamNote>)>,
    /// Mix mode: the song never goes to friends.
    private: bool,
    /// Takes held for an answer: they play here, never for friends (#1515).
    held: Vec<Held>,
    /// Whether the engine's song has them.
    laid: bool,
    /// The song the plan is of (its id).
    song: String,
    /// The engines that had ended by themselves when the transport last looked.
    ended: u32,
}

impl Player {
    /// The engine's jam side and the mixer, either `None` (a test, or no engine started).
    pub fn new(
        engine: Option<JamHandle>,
        mixer: Option<UnboundedSender<MixerCommand>>,
        strips: Option<watch::Receiver<MixerVm>>,
    ) -> Self {
        Self {
            ended: engine.as_ref().map_or(0, JamHandle::ended),
            engine,
            mixer,
            strips,
            ..Self::default()
        }
    }

    /// The core's plan changed: the song goes to the engine whole.
    pub fn plan(&mut self, cmd: EngineCmd) {
        if let EngineCmd::SongLoad { key, .. } = &cmd {
            self.song.clone_from(key);
        }
        if apply(&mut self.plan, cmd) {
            self.send_song();
        }
    }

    /// Your solo (it's your own, never the song's): the song goes again when it changed.
    pub fn solo(&mut self, ids: Vec<serde_json::Value>) {
        if ids != self.solo {
            self.solo = ids;
            self.send_song();
        }
    }

    /// The takes held for an answer, as the core lists them.
    pub(super) fn held(&mut self, held: Vec<Held>) {
        if held != self.held {
            self.held = held;
            self.send_song();
        }
    }

    /// The mixer changed: held takes leave a song that friends now hear through the call, and come back after.
    pub fn call_changed(&mut self) {
        if self.laid == self.to_call() && self.held.iter().any(|h| h.of(&self.song)) {
            self.send_song();
        }
    }

    /// The song goes to friends through the call.
    pub fn to_call(&self) -> bool {
        (self.strips.as_ref()).is_some_and(|v| v.borrow().plays_for == PlaysFor::Call)
    }

    /// Whether a track has something to play.
    pub fn sounds(&self, t: &TrackPlan) -> bool {
        !t.pieces.is_empty() || self.held.iter().any(|h| h.on(&self.song, &t.id))
    }

    fn send_song(&mut self) {
        let song = self.song_now();
        self.send(&song);
    }

    fn song_now(&mut self) -> Request {
        let laid = (!self.to_call())
            .then(|| held::lay(&self.plan, &self.held, &self.song))
            .flatten();
        self.laid = laid.is_some();
        let tracks = laid
            .as_ref()
            .unwrap_or(&self.plan)
            .iter()
            .map(|t| {
                let mut j = track(t);
                j.mute |= !self.solo.is_empty() && !self.solo.contains(&t.id);
                let id = t.id.to_string();
                let stem = |key: &str| self.stems.iter().find(|s| s.0 == key).map(|s| (s.1, s.2));
                // without a rack of its own, into its group's
                let group = || self.grouped.iter().find(|(t, _)| *t == id).and_then(|(_, g)| stem(g));
                if let Some((n, rack)) = stem(&id).or_else(group) {
                    (j.stem, j.rack) = (Some(n), rack);
                }
                if let Some((_, n)) = self.notes.iter().find(|(k, _)| *k == id && j.stem.is_some()) {
                    j.notes.clone_from(n);
                    j.pieces.clear();
                }
                j
            })
            .collect();
        Request::JamSong {
            tracks,
            // with a held take in it the song is never a friend's, not even while Plays for is changing
            private: self.private || self.laid,
        }
    }

    /// Whether only you hear the song (Mix mode), whatever Plays for says.
    pub fn private(&mut self, on: bool) {
        if on != self.private {
            self.private = on;
            self.send_song();
        }
    }

    /// The racks' stems (track id as JSON text, stem, strip id): the song goes again when they changed.
    pub fn stems(&mut self, stems: Vec<(String, usize, u32)>) {
        if stems != self.stems {
            self.stems = stems;
            self.send_song();
        }
    }

    /// The groups' tracks: the song goes again when they changed.
    pub fn grouped(&mut self, grouped: Vec<(String, String)>) {
        if grouped != self.grouped {
            self.grouped = grouped;
            self.send_song();
        }
    }

    /// The notes each instrument track plays here: the song goes again when they changed.
    pub fn notes(&mut self, notes: Vec<(String, Vec<JamNote>)>) {
        if notes != self.notes {
            self.notes = notes;
            self.send_song();
        }
    }

    /// Key `key` of stem `stem`'s instrument goes down (`velocity` 0: up), now.
    pub fn key(&self, stem: usize, key: u8, velocity: u8) {
        self.send(&Request::JamKey { stem, key, velocity });
    }

    /// Every key held live is let go of.
    pub fn keys_up(&self) {
        self.send(&Request::JamKeysUp);
    }

    /// The inserts on for each track or group with a rack (its id as JSON text); stem 0's strip is the engine's `first`.
    pub fn racks(&self, first: usize) -> Vec<(String, pf_engine::Rack)> {
        let Some(engine) = &self.engine else { return Vec::new() };
        (self.stems.iter())
            .filter_map(|(track, stem, _)| Some((track.clone(), engine.rack(first + stem)?)))
            .collect()
    }

    /// The id of the song the engine plays.
    pub fn song(&self) -> &str {
        &self.song
    }

    /// The song's tracks as the engine plays them.
    pub fn tracks(&self) -> &[TrackPlan] {
        &self.plan
    }

    /// Tells the mixer (Mix mode's racks, its slots).
    pub fn mixer(&self, cmd: MixerCommand) {
        if let Some(m) = &self.mixer {
            let _ = m.send(cmd);
        }
    }

    /// The mixer's view, as it changes.
    pub fn mixer_vms(&self) -> Option<watch::Receiver<MixerVm>> {
        self.strips.clone()
    }

    /// A song opened (or closed): the device opens for it (or may close).
    pub fn hold(&self, open: bool) {
        if let Some(m) = &self.mixer {
            let _ = m.send(MixerCommand::Jam(open));
        }
    }

    /// Play from sample `from`.
    pub fn play(&self, from: f64) {
        self.play_lead(from, 0.0);
    }

    /// Play from sample `from` after `lead` samples of the click alone (a count-in before the song's start).
    pub fn play_lead(&self, from: f64, lead: f64) {
        self.send(&Request::JamPlay { from, lead });
    }

    /// Play from sample `from` so it is heard at `at` (ms since the epoch on this computer): a play for everyone.
    pub fn play_at(&self, from: f64, at: f64) {
        self.send(&Request::JamPlayAt { from, at });
    }

    /// The click for everyone on its grid (`None`: stopped).
    pub fn group_click(&self, grid: Option<Grid>, level: f64) {
        self.send(&Request::JamGroupClick {
            on: grid.is_some(),
            at: grid.map_or(0.0, |g| g.at),
            bpm: grid.map_or(120.0, |g| g.bpm),
            beats: grid.map_or(4, |g| g.beats),
            level,
        });
    }

    /// The engine's device; `None` with no engine (none between a crash and the restart).
    pub fn device_state(&self) -> Option<DeviceState> {
        self.engine.as_ref().and_then(JamHandle::device)
    }

    /// The mixer's strips as (key, name), in the engine's order.
    pub fn strips(&self) -> Vec<(String, String)> {
        self.strips.as_ref().map_or_else(Vec::new, |s| {
            s.borrow()
                .strips
                .iter()
                .map(|s| (s.arm.clone(), s.name.clone()))
                .collect()
        })
    }

    /// Strip `key`'s place in the engine's order and its view.
    pub fn strip_vm(&self, key: &str) -> Option<(usize, StripVm)> {
        let vm = self.strips.as_ref()?.borrow();
        let (i, s) = vm.strips.iter().enumerate().find(|(_, s)| s.arm == key)?;
        Some((i, s.clone()))
    }

    /// The strip Record takes with none armed: the first Low latency one, else the first.
    pub fn default_strip(&self) -> Option<String> {
        let vm = self.strips.as_ref()?.borrow();
        (vm.strips.iter().find(|s| s.low_latency))
            .or(vm.strips.first())
            .map(|s| s.arm.clone())
    }

    /// The device the strips run on (its name), if one is picked.
    pub fn device(&self) -> Option<String> {
        let vm = self.strips.as_ref()?.borrow();
        vm.devices.iter().find(|d| d.picked).map(|d| d.name.clone())
    }

    /// Arms these strips (by place), each into its file; `adjust`: samples more of latency to place them by (the
    /// recording offset).
    pub fn arm(&self, takes: Vec<JamArmTake>, adjust: f64) {
        self.send(&Request::JamArm { takes, adjust });
    }

    /// Records the armed strips while the song plays, or ends the take; `until`: a punch-out, where the engine ends
    /// it by itself (past it by the strips' latency); `from`: the record point, if a pre-roll plays up to it.
    pub fn record(&self, on: bool, until: Option<f64>, from: Option<f64>) {
        self.send(&Request::JamRecord { on, until, from });
    }

    /// The metronome (and the count-in's tempo), sent only when it changed.
    pub fn click(&mut self, on: bool, bpm: f64, beats: u32, level: f64) {
        if self.clicked != Some((on, bpm, beats, level)) {
            self.clicked = Some((on, bpm, beats, level));
            self.send(&Request::JamClick { on, bpm, beats, level });
        }
    }

    /// Stop where it is.
    pub fn stop(&self) {
        self.send(&Request::JamStop);
    }

    /// Jump to sample `to` while playing.
    pub fn seek(&self, to: f64) {
        self.send(&Request::JamSeek { to });
    }

    /// The cycle (`None`: off), sent only when it changed.
    pub fn cycle(&mut self, span: Option<(f64, f64)>) {
        if span != self.looped {
            self.looped = span;
            self.send(&Request::JamLoop { span });
        }
    }

    /// Whether an engine ended by itself (a crash, a hang) since the last ask: the next starts stopped.
    pub fn engine_died(&mut self) -> bool {
        let Some(n) = self.engine.as_ref().map(JamHandle::ended) else {
            return false;
        };
        std::mem::replace(&mut self.ended, n) != n
    }

    /// The song's files the engine couldn't read since the last ask.
    pub fn unread(&self) -> Vec<std::path::PathBuf> {
        self.engine.as_ref().map_or_else(Vec::new, JamHandle::unread)
    }

    /// The engine the transport plays on still runs (none ended that [`Self::engine_died`] hasn't told yet), with a
    /// device or one coming back: a take cut short goes on there.
    pub fn goes_on(&self) -> bool {
        self.device_state().is_some_and(|d| d != DeviceState::Closed)
            && self.engine.as_ref().is_some_and(|e| e.ended() == self.ended)
    }

    /// Where the engine plays, while it plays (a device that isn't open never does).
    pub fn playing_at(&self) -> Option<f64> {
        let (at, on) = self.engine.as_ref()?.position();
        on.then_some(at)
    }

    /// Engine strip `strip`'s peak since the last read (silence with no engine).
    pub fn peak(&self, strip: usize) -> f32 {
        (self.engine.as_ref())
            .and_then(|e| e.strip_level(strip))
            .map_or(0.0, |l| l.peak)
    }

    /// The song's peak after its own volume since the last read, linear.
    pub fn song_peak(&self) -> f32 {
        self.engine.as_ref().map_or(0.0, JamHandle::song_peak)
    }

    /// Engine strip `strip`'s level (RMS after its fader), read without taking the meters' peaks.
    pub fn rms(&self, strip: usize) -> f32 {
        (self.engine.as_ref()).and_then(|e| e.strip_rms(strip)).unwrap_or(0.0)
    }

    fn send(&self, r: &Request) {
        #[cfg(test)]
        self.log.borrow_mut().push(format!("{r:?}"));
        if let Some(e) = &self.engine {
            e.send(r);
        }
    }
}

/// `cmd` onto `plan`; false for an engine command that isn't the song's.
fn apply(plan: &mut Vec<TrackPlan>, cmd: EngineCmd) -> bool {
    match cmd {
        EngineCmd::SongLoad { tracks, .. } => *plan = tracks,
        EngineCmd::SongPatch { upsert, remove, mix } => {
            let gone: HashSet<&str> = remove.iter().map(String::as_str).collect();
            for t in plan.iter_mut() {
                t.pieces.retain(|p| !gone.contains(p.id.as_str()));
            }
            for (id, p) in upsert {
                if let Some(t) = plan.iter_mut().find(|t| t.id == id) {
                    t.pieces.retain(|q| q.id != p.id);
                    t.pieces.push(p);
                }
            }
            for (id, m) in mix {
                if let Some(t) = plan.iter_mut().find(|t| t.id == id) {
                    t.mix = m;
                }
            }
        }
        _ => return false,
    }
    true
}

fn track(t: &TrackPlan) -> JamTrack {
    JamTrack {
        gain: t.mix.gain,
        pan: t.mix.pan,
        mono: t.mix.mono,
        mute: t.mix.mute,
        stem: None,
        rack: 0,
        notes: Vec::new(),
        pieces: t
            .pieces
            .iter()
            .map(|p| JamPiece {
                path: p.path.clone().into(),
                start: p.start,
                at: p.at,
                len: p.len,
                gain: p.gain,
                fade_in: p.fade_in,
                fade_out: p.fade_out,
            })
            .collect(),
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp)]
mod tests {
    use super::*;
    use pf_core::jam::engine::{Mix, plan};
    use serde_json::{Value, json};

    fn song(start: u32, gain: f64, mute: bool) -> Value {
        json!({ "id": "s", "tracks": [
            { "id": 1, "gain": gain, "mute": mute, "clips": [{ "id": 2, "blob": "b1", "ext": "wav", "start": start, "in": 0, "length": 480 }] },
            { "id": 3, "clips": [{ "id": 4, "blob": "b2", "ext": "wav", "start": 0, "in": 0, "length": 480 }] },
        ] })
    }

    /// Record with nothing armed takes the first Low latency strip, else the first (today's default arm).
    #[test]
    fn nothing_armed_records_the_first_low_latency_strip() {
        let one = pf_core::Mixer::load(&pf_core::testing::MemStorage::default())
            .vm()
            .strips[0]
            .clone();
        let strip = |id, low_latency| StripVm {
            id: pf_core::StripId(id),
            arm: format!("arm{id}"),
            low_latency,
            ..one.clone()
        };
        // the answer is a strip's arm, as `strips()` lists it (#1380 review: an id armed nothing, and lost the take)
        let picks = |strips| {
            let vm = MixerVm {
                strips,
                ..MixerVm::default()
            };
            let p = Player::new(None, None, Some(watch::channel(vm).1));
            let key = p.default_strip();
            assert!(key.as_ref().is_none_or(|k| p.strips().iter().any(|s| &s.0 == k)));
            key
        };
        assert_eq!(
            picks(vec![strip(1, false), strip(2, true), strip(3, true)]).as_deref(),
            Some("arm2")
        );
        assert_eq!(picks(vec![strip(1, false), strip(2, false)]).as_deref(), Some("arm1"));
        assert_eq!(picks(vec![]), None);
    }

    /// #1281: a handle to a client whose engine isn't up took Record, and the whole take was lost.
    #[test]
    fn no_engine_running_means_no_recording() {
        let state_dir = std::env::temp_dir().join(format!("pf-jam-no-engine-{}", std::process::id()));
        let (client, notices) = pf_engine::Client::start(pf_engine::Config {
            exe: state_dir.join("none"),
            state_dir: state_dir.clone(),
            args: Vec::new(),
        })
        .unwrap();
        let said = notices.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert!(matches!(said, pf_engine::Notice::SpawnFailed(_)), "{said:?}");
        let player = Player::new(Some(client.jam()), None, None);
        assert!(player.device_state().is_none() && !player.goes_on());
        drop(client);
        let _ = std::fs::remove_dir_all(state_dir);
    }

    /// #1515: a take waiting for its answer is heard here, and friends never get it through the call.
    #[test]
    fn a_held_take_plays_only_while_the_song_isnt_a_friends() {
        let (mixer, vms) = watch::channel(MixerVm::default());
        let mut p = Player::new(None, None, Some(vms));
        let tracks = plan(&song(0, 1.0, false), &[], |_| Some("cache/b.wav".into()));
        p.plan(EngineCmd::SongLoad {
            key: "s".into(),
            tracks,
        });
        let now = |p: &mut Player| match p.song_now() {
            Request::JamSong { tracks, private } => (tracks[1].pieces.len(), private),
            r => panic!("{r:?}"),
        };
        assert_eq!(now(&mut p), (1, false));
        let take = pf_core::jam::vm::WaitingTake {
            track: Some(json!(3)),
            start: 960.0,
            length: 480.0,
            at: 0.0,
            path: "takes/t.wav".into(),
            over: false,
        };
        p.held(held::held(&[pf_core::jam::vm::WaitingVm {
            id: "r".into(),
            song: "s".into(),
            takes: vec![take],
        }]));
        assert_eq!(now(&mut p), (2, true));
        let plays_for = |to| {
            mixer
                .send(MixerVm {
                    plays_for: to,
                    ..MixerVm::default()
                })
                .unwrap();
        };
        plays_for(PlaysFor::Call);
        p.call_changed();
        assert!(!p.laid, "the engine was told at once");
        assert_eq!(now(&mut p), (1, false));
        plays_for(PlaysFor::Me);
        p.call_changed();
        assert_eq!(now(&mut p), (2, true));
        p.held(Vec::new());
        assert_eq!(now(&mut p), (1, false), "answered");
    }

    /// A patch applied to the kept plan gives the plan the core has: what the engine plays matches the song.
    #[test]
    fn a_patch_keeps_the_plan_the_cores() {
        let path = |p: &pf_core::jam::pass::Played| Some(format!("cache/{}.wav", p.blob));
        let (a, b) = (
            plan(&song(0, 1.0, false), &[], path),
            plan(&song(960, 0.5, true), &[], path),
        );
        let mut kept = Vec::new();
        assert!(apply(
            &mut kept,
            EngineCmd::SongLoad {
                key: "s".into(),
                tracks: a.clone()
            }
        ));
        assert_eq!(kept, a);
        let moved = pf_core::jam::engine::patch(&a, &b).unwrap();
        assert!(apply(&mut kept, moved));
        assert_eq!(kept, b);
        assert!(!apply(&mut kept, EngineCmd::Stop), "not the song's");

        let first = track(&kept[0]);
        assert_eq!((first.gain, first.mute, first.pieces.len()), (0.5, true, 1));
        assert_eq!(
            (first.pieces[0].start, first.pieces[0].path.to_str()),
            (960.0, Some("cache/b1.wav"))
        );
        // a track the patch doesn't name keeps its mix
        assert_eq!(
            kept[1].mix,
            Mix {
                gain: 1.0,
                pan: 0.0,
                mono: false,
                mute: false,
                eq: None
            }
        );
    }

    /// A group changes what's sent only once its rack runs: then a track without one plays into it.
    #[test]
    fn a_track_without_a_rack_plays_into_its_groups_once_that_runs() {
        let mut p = Player::default();
        p.plan(EngineCmd::SongLoad {
            key: "s".into(),
            tracks: plan(&song(0, 1.0, false), &[], |_| Some("a.wav".into())),
        });
        let last = |p: &Player| p.log.borrow().last().cloned().unwrap();
        let plain = last(&p);
        p.grouped(vec![("1".into(), "group9".into())]);
        assert_eq!(last(&p), plain, "no rack on the group: the same song");
        p.stems(vec![("group9".into(), 2, 7)]);
        assert_eq!(last(&p).matches("stem: Some(2)").count(), 1, "{}", last(&p));
    }
}
