//! Playing together: the room clock, the click and the play for everyone.

use serde_json::Value;

use crate::jam::together::{ClickVm, Got, PlayVm, TogetherEvent, TogetherVm};

use super::{Effects, JamEvent, JamState};

impl JamState {
    // ---- playing together ----

    pub(super) fn together_send(&mut self, m: Value, fx: &mut Effects) {
        if self.voice.is_some() {
            fx.send.push(m);
        } else {
            self.together
                .set_note(Some("Join a voice channel first: it plays for everyone in it.".into()));
        }
    }

    /// The click grid the engine plays: none while we play a song for everyone (one metronome).
    pub(super) fn engine_click(&self, fx: &mut Effects) {
        let grid = self.together.grid().filter(|_| !self.together.joined());
        fx.events.push(JamEvent::Together(TogetherEvent::Click(grid)));
    }

    /// In a song's jam voice our click is the song's tempo and meter: when they change, the starter sends it again.
    pub(super) fn follow_tempo(&mut self, now: u64, fx: &mut Effects) {
        let (Some(o), Some(k), Some(me)) = (&self.open, self.together.click(), &self.me) else {
            return;
        };
        if self.voice.as_deref() != Some(&format!("jam:{}", o.id)) || k.id != Some(u64::from(me.0)) {
            return;
        }
        let Some(s) = o.shown.as_ref() else { return };
        let bpm = s.get("bpm").and_then(Value::as_f64);
        let beats = s
            .get("beats")
            .and_then(Value::as_u64)
            .and_then(|b| u32::try_from(b).ok());
        let (Some(bpm), Some(beats)) = (bpm, beats) else { return };
        let want = (bpm.round(), beats);
        if want == (k.bpm, k.beats) || self.followed == Some(want) {
            return;
        }
        self.followed = Some(want);
        if let Some(m) = self.together.send_click(bpm, beats, now) {
            fx.send.push(m);
        }
    }

    pub(super) fn start_click(&mut self, bpm: Option<f64>, beats: Option<u32>, now: u64, fx: &mut Effects) {
        let song = self
            .open
            .as_ref()
            .and_then(|o| Some((o.id.as_str(), o.shown.as_deref()?)));
        let own = song.map(|(id, s)| {
            (
                id,
                s.get("bpm").and_then(Value::as_f64),
                s.get("beats")
                    .and_then(Value::as_u64)
                    .and_then(|b| u32::try_from(b).ok()),
            )
        });
        // in a song's jam voice the click is that song's tempo and meter
        let in_jam = own.is_some_and(|(id, ..)| self.voice.as_deref() == Some(&format!("jam:{id}")));
        let (bpm, beats) = match own {
            Some((_, b, m)) if in_jam => (b, m),
            Some((_, b, m)) => (bpm.or(b), beats.or(m)),
            None => (bpm, beats),
        };
        let (bpm, beats) = (bpm.unwrap_or(120.0), beats.unwrap_or(4));
        if self.voice.is_none() {
            self.together.set_note(Some(
                "Join a voice channel first: the click is for everyone in it.".into(),
            ));
        } else if let Some(m) = self.together.send_click(bpm, beats, now) {
            fx.send.push(m);
        }
    }

    pub(super) fn together_frame(&mut self, t: &str, text: &str, now: u64, fx: &mut Effects) {
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return;
        };
        match t {
            "time" => {
                let (next, moved) = self.together.got_time(&v, now);
                fx.send.extend(next);
                if moved && self.together.click().is_some() {
                    self.engine_click(fx);
                }
            }
            "click" if self.voice.is_some() => {
                if self.together.got_click(&v) {
                    self.together.set_note(None);
                    self.engine_click(fx);
                }
            }
            "play" if self.voice.is_some() => match self.together.got_play(&v) {
                Got::Stop => {
                    fx.events.extend(self.together.end().map(JamEvent::Together));
                    self.engine_click(fx);
                }
                Got::New(over) => {
                    if let Some(over) = over {
                        fx.events.push(JamEvent::Together(over));
                        self.engine_click(fx); // not joined any more: the click's grid is back
                    }
                    if let Some(p) = self.together.play() {
                        let mine = p.id.is_some() && p.id == self.me.as_ref().map(|m| u64::from(m.0));
                        let by = p.id.and_then(|i| self.names.get(&i).cloned()).unwrap_or_default();
                        fx.events.push(JamEvent::Together(TogetherEvent::Played {
                            song: p.song.clone(),
                            by,
                            mine,
                        }));
                    }
                }
                Got::Same => {}
            },
            _ => {}
        }
    }

    pub(super) fn together_vm(&self) -> TogetherVm {
        let me = self.me.as_ref().map(|m| u64::from(m.0));
        let by = |id: Option<u64>| id.and_then(|i| self.names.get(&i).cloned()).unwrap_or_default();
        TogetherVm {
            sync_ms: self.together.sync_ms(),
            click: self.together.click().map(|k| ClickVm {
                bpm: k.bpm,
                beats: k.beats,
                mine: k.id.is_some() && k.id == me,
                by: by(k.id),
            }),
            play: self.together.play().map(|p| PlayVm {
                song: p.song.clone(),
                mine: p.id.is_some() && p.id == me,
                by: by(p.id),
                joined: self.together.joined(),
            }),
            note: self.together.note(),
            in_voice: self.voice.is_some(),
        }
    }
}
