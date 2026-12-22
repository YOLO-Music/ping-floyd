//! Which tracks are armed, and on which strips: picking, keeping and dropping an arm.
use super::super::JamView;
use super::super::model::Track;
#[cfg(test)]
use super::Phase;
use gpui::Context;
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Instant;

/// What `rec.json` in the jam folder keeps across launches: Click, Count-in, each song's arms and
/// each device's recording offset.
#[derive(Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[allow(clippy::struct_excessive_bools)] // each its own setting
pub(crate) struct Kept {
    pub(crate) click: bool,
    pub(crate) count_in: u32,
    /// Song id → its arms (strip key, the track's id or none for a new track).
    pub(crate) songs: BTreeMap<String, Vec<(String, Option<Value>)>>,
    #[serde(default)]
    pub(crate) offsets: BTreeMap<String, f64>,
    #[serde(default)]
    pub(crate) bt_said: bool,
    /// Follow the playhead is off (it starts on).
    #[serde(default)]
    pub(crate) follow_off: bool,
    /// Song id → each track's last input (track id → strip key), for a group's R.
    #[serde(default)]
    pub(crate) inputs: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default)]
    pub(crate) click_level: Option<f64>,
    #[serde(default)]
    pub(crate) ask_upload: bool,
}

/// + Track with an input: the strip, the tracks there were, and when to give up (the room or we refused it).
pub(in crate::views::jam) struct ArmNext {
    pub key: String,
    pub had: Vec<Value>,
    pub until: Instant,
}

/// Whether an arm's strip is no longer in the mixer (none while the engine has no strips to tell by).
pub(super) fn any_gone(arms: &[(String, Option<Value>)], strips: &[(String, String)]) -> bool {
    !strips.is_empty() && arms.iter().any(|a| !strips.iter().any(|s| s.0 == a.0))
}

/// Takes out the arms whose strip the mixer no longer has: true when there were any.
pub(super) fn drop_gone(arms: &mut Vec<(String, Option<Value>)>, strips: &[(String, String)]) -> bool {
    let n = arms.len();
    arms.retain(|a| strips.iter().any(|s| s.0 == a.0));
    arms.len() != n
}

/// A track head's recording parts: its R, what an armed input adds beside it, and "No signal".
pub(in crate::views::jam) struct Arm {
    pub(in crate::views::jam) r: gpui::AnyElement,
    pub(in crate::views::jam) extras: Vec<gpui::AnyElement>,
    pub(in crate::views::jam) quiet: Option<gpui::AnyElement>,
}

pub(super) fn kept(dir: &std::path::Path) -> Kept {
    crate::rooms::read_json(&dir.join("rec.json"))
}

/// Arms whose track isn't `there` record onto a new one; whether any did.
pub(super) fn unroute(arms: &mut [(String, Option<Value>)], there: impl Fn(&Value) -> bool) -> bool {
    let gone = arms.iter_mut().filter(|a| a.1.as_ref().is_some_and(|t| !there(t)));
    gone.map(|a| a.1 = None).count() > 0
}

impl JamView {
    /// A song opened: Click, Count-in and its arms as they were last.
    pub(in crate::views::jam) fn rec_load(&mut self, song: Option<&str>) {
        let Some(dir) = &self.dir else { return };
        let k = kept(dir);
        self.rec.click = k.click;
        self.rec.click_level = k.click_level;
        self.rec.ask_upload = k.ask_upload;
        self.rec.count_in = k.count_in.min(2);
        self.rec.arms = song.and_then(|s| k.songs.get(s).cloned()).unwrap_or_default();
        self.rec.inputs = song.and_then(|s| k.inputs.get(s).cloned()).unwrap_or_default();
        self.rec.offsets = k.offsets;
        self.rec.offset_shown.take(); // the field shows what was kept
        self.rec.bt_said = k.bt_said;
        self.follow = !k.follow_off;
    }

    /// Keeps Click, Count-in and this song's arms for the next launch (written whole, then renamed).
    pub(in crate::views::jam) fn rec_save(&mut self) {
        for (key, track) in &self.rec.arms {
            if let Some(t) = track {
                self.rec.inputs.insert(t.to_string(), key.clone());
            }
        }
        let (Some(dir), Some(song)) = (&self.dir, &self.song_id) else {
            return;
        };
        let mut k = kept(dir);
        k.click = self.rec.click;
        k.click_level = self.rec.click_level;
        k.ask_upload = self.rec.ask_upload;
        k.count_in = self.rec.count_in;
        k.offsets.clone_from(&self.rec.offsets);
        k.bt_said = self.rec.bt_said;
        k.follow_off = !self.follow;
        // a guessed track is kept as a new one, and by its id once the room has answered (`settled`)
        let real = |t: &Value| !self.is_guess(t);
        let arms: Vec<_> = (self.rec.arms.iter())
            .map(|(key, t)| (key.clone(), t.clone().filter(real)))
            .collect();
        let mut inputs = self.rec.inputs.clone();
        inputs.retain(|t, _| serde_json::from_str(t).is_ok_and(|t| real(&t)));
        self.rec.save_due = arms != self.rec.arms || inputs != self.rec.inputs;
        if arms.is_empty() {
            k.songs.remove(song);
        } else {
            k.songs.insert(song.clone(), arms);
        }
        k.inputs.insert(song.clone(), inputs);
        let ok = serde_json::to_vec(&k).map_err(std::io::Error::other).and_then(|b| {
            std::fs::create_dir_all(dir)?;
            crate::rooms::write_atomic(&dir.join("rec.json"), &b)
        });
        if let Err(e) = ok {
            tracing::warn!("couldn't keep the jam room's arms: {e}");
        }
    }

    /// A track is being recorded on (someone's lock holds it, or the whole song).
    pub(in crate::views::jam) fn track_recording(&self, t: &Track) -> bool {
        self.vm.open.as_ref().is_some_and(|o| {
            o.locks
                .iter()
                .any(|l| l.tracks.as_ref().is_none_or(|ts| ts.contains(&t.id)))
        })
    }

    /// The track + Track asked for with an input is the room's now: armed with it. Ours only (a friend's added at the
    /// same moment is theirs), and only once nothing of ours is on the way (a guessed id can change).
    pub(in crate::views::jam) fn arm_new(&mut self, v: &pf_core::jam::vm::JamVm) {
        let Some(next) = &self.rec.arm_next else { return };
        if Instant::now() > next.until {
            self.rec.arm_next = None;
            return;
        }
        let (Some(s), Some(o)) = (&self.song, &v.open) else {
            return;
        };
        let new = |t: &&Track| !t.instrument && t.by == v.me && !next.had.contains(&t.id);
        let Some(id) = (o.pending == 0)
            .then(|| s.tracks.iter().find(new))
            .flatten()
            .map(|t| t.id.clone())
        else {
            return;
        };
        let key = next.key.clone();
        self.rec.arm_next = None;
        self.drop_dead_arms();
        self.rec.arms.retain(|a| a.0 != key);
        self.rec.arms.push((key, Some(id)));
        self.rec_save();
    }

    /// An arm choice by hand: arms on strips that are gone go with it (until then Record refuses, and says so).
    pub(in crate::views::jam) fn drop_dead_arms(&mut self) -> bool {
        let strips = self.player.strips();
        !strips.is_empty() && drop_gone(&mut self.rec.arms, &strips)
    }

    #[cfg(test)]
    pub(in crate::views::jam) fn wait_for_lock(&mut self) {
        self.rec.phase = Phase::Locking(Instant::now());
    }

    /// A strip's R in the bar: arm it onto a new track, or disarm it.
    pub(in crate::views::jam) fn press_arm(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.rec.busy() {
            // Record asked for this press after a lost input: it must not turn this one off
            let lost = self.drop_dead_arms();
            if !self.rec.arms.iter().any(|a| a.0 == key) {
                self.rec.arms.push((key.to_owned(), None));
            } else if !lost {
                self.rec.arms.retain(|a| a.0 != key);
            }
            self.rec_save();
        }
        cx.notify();
    }

    /// The strip armed onto track `id`, while the mixer still has it (else its R is not lit).
    pub(in crate::views::jam) fn armed_here(&self, id: &Value) -> Option<String> {
        let strips = self.player.strips();
        (self.rec.arms.iter())
            .find(|a| a.1.as_ref() == Some(id) && strips.iter().any(|s| s.0 == a.0))
            .map(|a| a.0.clone())
    }

    /// An arm on a track the song no longer has moves to a new track: its strip stays the one that records.
    pub(in crate::views::jam) fn prune_arms(&mut self) {
        let Some(s) = self.song.clone() else { return };
        if unroute(&mut self.rec.arms, |t| s.tracks.iter().any(|k| &k.id == t)) {
            self.rec_save();
        }
    }

    /// The armed strips as (engine place, key, track); arms whose strip is gone are left out.
    pub(super) fn armed(&self) -> Vec<(usize, String, Option<Value>)> {
        let strips = self.player.strips();
        self.rec
            .arms
            .iter()
            .filter_map(|(k, t)| Some((strips.iter().position(|s| &s.0 == k)?, k.clone(), t.clone())))
            .collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    #[test]
    fn a_damaged_rec_json_is_set_aside_not_lost() {
        let dir = std::env::temp_dir().join(format!("pf-rec-kept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("rec.json"), b"{nope").unwrap();
        assert_eq!(super::kept(&dir), super::Kept::default());
        let kept = std::fs::read_dir(&dir).unwrap().flatten();
        assert!(
            kept.into_iter()
                .any(|f| f.file_name().to_string_lossy().contains(".bad-"))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
