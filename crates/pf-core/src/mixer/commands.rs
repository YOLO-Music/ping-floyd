//! Each command applied to the mixer, and what it changes in the engine.

use serde_json::Value;

use crate::platform::Storage;

use super::{
    BUFFERS, COLORS, EngineChange, FLOOR_DB, GATE_DB, Input, JAM_DRY, LOW_LATENCY_TYPE, MAX_STRIPS, Mixer,
    MixerCommand, NoiseMode, PlaysFor, Sent, StripId, clean_name, device, from_db, new_input, song_db,
};

impl Mixer {
    pub(super) fn at(&self, id: StripId) -> Option<usize> {
        self.strips.iter().position(|s| s.id == id)
    }

    /// A slot's strip by id, the jam's racks too: its engine place.
    pub(super) fn slot_at(&self, id: StripId) -> Option<usize> {
        self.at(id)
            .or_else(|| (self.jam_shown().iter().position(|s| s.id == id)).map(|k| self.strips.len() + k))
    }

    /// Applies one command, saves what it changed, and gives what the engine must hear.
    pub fn apply(&mut self, cmd: MixerCommand, st: &impl Storage) -> Vec<EngineChange> {
        let mut out = self.apply_one(cmd, st);
        out.extend(self.sync());
        out
    }

    /// The aux slots' apps and the output device, where they changed since the engine was last told.
    pub fn sync(&mut self) -> Vec<EngineChange> {
        let mut out = Vec::new();
        for (k, source) in self.aux_slots().into_iter().enumerate() {
            if source != self.sent.aux[k] {
                self.sent.aux[k].clone_from(&source);
                self.app_problems[k] = None;
                out.push(EngineChange::Aux { slot: k, source });
            }
        }
        let output = self.output_device().map(|id| (id, self.other_output()));
        if let Some(on) = &mut self.take_output {
            *on = output.as_ref().map_or_default(|(id, _)| id.clone());
        }
        if output != self.sent.output {
            self.sent.output.clone_from(&output);
            self.output_problem = None;
            out.push(EngineChange::Output(output));
        }
        let direct = self.direct();
        if direct != self.sent.direct {
            self.sent.direct = direct;
            out.push(EngineChange::Direct(direct));
        }
        let track = self.track_sends();
        if track != self.sent.track_send {
            self.sent.track_send = track;
            out.push(EngineChange::TrackSend { on: track });
        }
        if self.song != self.sent.song {
            self.sent.song = self.song;
            let (db, muted) = self.song;
            let gain = if muted { 0.0 } else { from_db(db) as f32 };
            out.push(EngineChange::SongOut { gain });
        }
        out
    }

    #[allow(clippy::too_many_lines)] // one arm per command
    fn apply_one(&mut self, cmd: MixerCommand, st: &impl Storage) -> Vec<EngineChange> {
        use MixerCommand as C;
        // during a take nothing changes what is recorded: the inputs, the strips and the open device stay
        if self.taking.0 && self.changes_a_take(&cmd) {
            return vec![];
        }
        let out = match cmd {
            C::Buffer(b) => {
                if !BUFFERS.contains(&b) || b == self.buffer {
                    return vec![];
                }
                self.buffer = b;
                self.buffer_note = None;
                st.set("buffer", &b.to_string());
                self.gone_drivers.clear(); // a driver may refuse one size and take another
                let mut out = vec![self.layout()];
                out.extend(self.reopen());
                return out;
            }
            C::Shared(on) => {
                let Some((_, open)) = self.wanted() else { return vec![] };
                self.shared_inputs.retain(|l| *l != open.label);
                if on {
                    self.shared_inputs.push(open.label);
                }
                st.set(
                    "shared",
                    &serde_json::to_string(&self.shared_inputs).unwrap_or_default(),
                );
                return self.reopen();
            }
            C::Dropouts => {
                let Some(&b) = BUFFERS.iter().find(|&&b| b > self.buffer) else {
                    return vec![];
                };
                self.buffer_note = Some(format!(
                    "Dropouts at {}: the buffer went up to {b} ({:.1} ms later)",
                    self.buffer,
                    f64::from(b - self.buffer) / 48.0
                ));
                self.buffer = b;
                // kept, as today's `safeHint` keeps the safer buffer from the next launch; a pick undoes it
                st.set("buffer", &b.to_string());
                return self.reopen();
            }
            C::StripLatency { strip, frames } => {
                if let Some(s) = self.strips.get_mut(strip) {
                    s.latency = frames;
                }
                return vec![];
            }
            C::EngineDown(why) => {
                self.engine_problem = why;
                return vec![];
            }
            C::Protect(on) => {
                self.protect = on;
                st.set("protect", if on { "on" } else { "off" });
                return vec![EngineChange::Protect { on }];
            }
            C::PlaysFor(p) => {
                // during a play for everyone only the jam bar can leave it (it ends the play, then picks)
                if self.plays_was.is_none() || p == PlaysFor::Everyone {
                    self.plays_for = p;
                }
                return vec![];
            }
            C::LeftChannel => {
                self.plays_for = PlaysFor::Me; // a pick lasts while you stay in that channel
                self.plays_was = None;
                return vec![];
            }
            C::InChannel(company) => {
                self.channel = company;
                return vec![];
            }
            C::SongVolume(db) => {
                self.song.0 = song_db(db);
                st.set("songVolume", &self.song.0.to_string());
                return vec![];
            }
            C::SongMute(on) => {
                self.song.1 = on;
                st.set("songMute", if on { "on" } else { "off" });
                return vec![];
            }
            C::Together(true) => {
                self.plays_was.get_or_insert(self.plays_for);
                self.plays_for = PlaysFor::Everyone;
                return vec![];
            }
            C::Together(false) => {
                if let Some(was) = self.plays_was.take()
                    && self.plays_for == PlaysFor::Everyone
                {
                    self.plays_for = was;
                }
                return vec![];
            }
            C::Resync => {
                self.sent = Sent::default(); // a new engine: nothing told yet
                return self.start();
            }
            C::Shown
            | C::Closed
            | C::InCall(_)
            | C::Jam(_)
            | C::Measure
            | C::Retry
            | C::Sleep
            | C::Picked { .. }
            | C::Reported(_)
            | C::TrackDelay(_)
            | C::DeviceProblem(_)
            | C::OpenFailed { .. }
            | C::Measured(_) => return self.device_command(cmd, st),
            C::Taking(_)
            | C::Devices(_)
            | C::DevicesFailed
            | C::Device(_)
            | C::Channel { .. }
            | C::StripDevice { .. }
            | C::Output(_)
            | C::AddDaw
            | C::OutputDevice(_)
            | C::OutputProblem(_)
            | C::AddApp(_)
            | C::AppProblem { .. } => {
                return self.picker_command(cmd, st);
            }
            C::Scene(c) => return self.scene_command(c, st),
            C::JamRacks { song, tracks } => return self.jam_racks(&song, tracks, st),
            C::JamDry { track, clips } => {
                let n = self.strips.len();
                if let Some(k) = self.jam.iter().position(|s| s.input.id == track) {
                    self.jam[k].input.rest.insert(JAM_DRY.into(), Value::Array(clips));
                    self.save_rack(n + k, st);
                }
                return Vec::new();
            }
            C::Plugins(list) => {
                // a new scan: saved slots whose plug-in wasn't known yet load now (the engine keeps unchanged racks)
                let changed = self.plugins != list;
                self.plugins = list;
                self.scanned = true;
                let moved = self.adopt(st);
                return if changed || moved { vec![self.layout()] } else { vec![] };
            }
            C::SlotState { id, slot, uid, state } => {
                let places = self.strips.len() + self.jam_shown().len();
                let Some(strip) = (0..places).find(|&i| self.place(i).is_some_and(|s| s.id.0 == id)) else {
                    return vec![]; // its strip is gone
                };
                if let Some(Some(s)) = self.place_mut(strip).and_then(|s| s.slots.get_mut(slot))
                    && s.saved.uid == uid
                {
                    // its first is only how it loaded
                    if s.saved.state.as_ref().is_some_and(|old| *old != state) {
                        s.turns += 1;
                    }
                    s.saved.state = Some(state);
                    self.save_rack(strip, st);
                }
                return vec![];
            }
            // by place, then by uid: a notice landing after a move never marks the plug-in that moved in
            C::InsertFailed {
                strip,
                slot,
                uid,
                reason,
            } => {
                if let Some(Some(s)) = self.place_mut(strip).and_then(|s| s.slots.get_mut(slot))
                    && uid.as_ref().is_none_or(|u| *u == s.saved.uid)
                {
                    s.failed = Some(reason);
                }
                return vec![];
            }
            // by uid too, as InsertFailed: a notice landing after the slot changed marks nothing
            C::Crashed { strip, slot, name, uid } => {
                if let Some(Some(s)) = self.place_mut(strip).and_then(|s| s.slots.get_mut(slot))
                    && s.saved.uid == uid
                {
                    s.saved.bypass = true;
                    s.failed = Some(format!("{name} crashed the engine twice, so it's kept off"));
                    self.save_rack(strip, st);
                }
                return vec![];
            }
            C::AddVocal => {
                let low = self.current_device().is_some_and(|d| device::is_interface(&d.name));
                if !self.add(String::new(), String::new(), low, st) {
                    return vec![];
                }
                if let Some(s) = self.strips.last_mut() {
                    s.input.rest.insert("vocal".into(), true.into());
                    s.input.rest.insert("ns".into(), "off".into());
                    s.input.rest.insert("nsMusic".into(), "off".into());
                }
                vec![self.layout()]
            }
            C::ResetStrip(id) => return self.reset_strip(id, st),
            C::Deafened(on) => {
                if self.deafened == on {
                    return vec![];
                }
                self.deafened = on;
                return vec![self.monitor_change()];
            }
            C::CallMuted => {
                if !self.mute_the_call() {
                    return vec![];
                }
                self.strips[0].input.muted = false;
                vec![self.layout()]
            }
            C::AddInput { id, label, low_latency } => {
                if !self.add(id, label, low_latency, st) {
                    return vec![];
                }
                vec![self.layout()]
            }
            C::Remove(id) => match self.at(id) {
                Some(i) if self.strips.len() > 1 => {
                    let gone = self.strips.remove(i);
                    if let Some(k) = gone.rack_key() {
                        st.remove(&k);
                    }
                    self.settle_lone();
                    vec![self.layout(), self.monitor_change()]
                }
                _ => return vec![],
            },
            C::Move { strip, to } => match self.at(strip) {
                Some(i) if i != to.min(self.strips.len() - 1) => {
                    let s = self.strips.remove(i);
                    self.strips.insert(to.min(self.strips.len()), s);
                    vec![self.layout()]
                }
                _ => return vec![],
            },
            C::LowLatency { strip, on } => {
                let Some(i) = self.at(strip) else { return vec![] };
                let s = &mut self.strips[i];
                if s.low_latency() == on || s.aux().is_some() {
                    return vec![];
                }
                s.input.kind = on.then(|| LOW_LATENCY_TYPE.to_owned());
                if on {
                    s.input.muted = false;
                }
                self.settle_lone();
                vec![self.layout()]
            }
            C::Gate { strip, on } => return self.gate(strip, st, |i| i.gate = on),
            C::Noise { strip, mode } => return self.noise(strip, mode, st),
            // today's `agc`, saved only when off
            C::AutoLevel { strip, on } => {
                return self.gate(strip, st, |i| {
                    if on {
                        i.rest.remove("agc");
                    } else {
                        i.rest.insert("agc".into(), Value::Bool(false));
                    }
                });
            }
            C::Threshold { strip, db } => {
                return self.gate(strip, st, |i| i.threshold = Some(db.clamp(-100.0, 0.0)));
            }
            C::Place { .. } | C::Bypass { .. } | C::MoveInsert { .. } | C::OpenEditor(_) => {
                return self.slot_command(cmd, st);
            }
            C::Name { strip, name } => return self.looks(strip, st, |i| i.name = clean_name(&name)),
            C::RecordDry { strip, on } => {
                return self.looks(strip, st, |i| {
                    if on {
                        i.rest.insert("recordDry".into(), Value::Bool(true));
                    } else {
                        i.rest.remove("recordDry");
                    }
                });
            }
            C::Color { strip, color } => {
                let color = color.filter(|c| COLORS.iter().any(|(n, _)| n == c));
                return self.looks(strip, st, |i| i.color = color);
            }
            C::Fader { .. } | C::Mute { .. } if self.lone_plain() => return vec![],
            mix => return self.mix(&mix, st),
        };
        self.save_inputs(st);
        // an input added, removed, moved or made Low latency may move the device
        let mut out = out;
        out.extend(self.reopen());
        out
    }

    /// Refused during a take. Measure clicks out loud; Retry only matters to a device that runs.
    fn changes_a_take(&self, cmd: &MixerCommand) -> bool {
        use MixerCommand as C;
        matches!(
            cmd,
            C::Channel { .. }
                | C::LowLatency { .. }
                | C::Device(_)
                | C::OutputDevice(_)
                | C::StripDevice { .. }
                | C::Buffer(_)
                | C::Measure
                | C::Remove(_)
                | C::Move { .. }
                | C::AddInput { .. }
                | C::AddVocal
                | C::AddDaw
                | C::AddApp(_)
        ) || (matches!(cmd, C::Retry) && self.device.running.is_some())
            // a pair on another device restarts that stream; on the strips' own the callback only writes elsewhere
            || (matches!(cmd, C::Output(_)) && self.output_device().is_some())
    }

    /// Add input, on the device the strips run on (the engine runs one) unless one is named; false at the limit.
    pub(super) fn add(&mut self, mut id: String, mut label: String, low_latency: bool, st: &impl Storage) -> bool {
        if self.strips.len() >= MAX_STRIPS {
            return false;
        }
        if label.is_empty()
            && let Some(s) = self.strips.iter().find(|s| s.aux().is_none())
        {
            id.clone_from(&s.input.id);
            label = s.input.label.clone().unwrap_or_default();
        }
        self.push(new_input(id, label, low_latency), st);
        true
    }

    /// Fader, pan, trim and the lamps: one strip's mix, plus the monitor when Listen or Solo moved.
    pub(super) fn mix(&mut self, cmd: &MixerCommand, st: &impl Storage) -> Vec<EngineChange> {
        use MixerCommand as C;
        let max = self.fader_max();
        let (C::Fader { strip, .. }
        | C::Pan { strip, .. }
        | C::Trim { strip, .. }
        | C::Send { strip, .. }
        | C::Mute { strip, .. }
        | C::Listen { strip, .. }
        | C::Solo { strip, .. }) = cmd
        else {
            return vec![];
        };
        let Some(i) = self.at(*strip) else { return vec![] };
        let s = &mut self.strips[i];
        let num = |v: f32, lo: f32, hi: f32| if v.is_nan() { 0.0 } else { v.clamp(lo, hi) };
        let mut monitor = false;
        match cmd {
            C::Fader { db, .. } => s.input.gain = from_db(num(*db, FLOOR_DB, max)),
            C::Pan { pan, .. } => s.input.pan = Some(num(*pan, -1.0, 1.0)).filter(|p| p.abs() > 0.0),
            C::Trim { db, .. } => s.input.trim = Some(num(*db, -24.0, 24.0)).filter(|t| t.abs() > 0.0),
            C::Send { on, .. } => s.input.send = *on,
            C::Mute { on, .. } => s.input.muted = *on,
            C::Listen { on, .. } => (s.listen, monitor) = (*on, true),
            C::Solo { on, .. } => (s.solo, monitor) = (*on, true),
            _ => {}
        }
        let mut out = vec![EngineChange::Mix {
            strip: i,
            mix: self.engine_mix(&self.strips[i]),
        }];
        if monitor {
            out.push(self.monitor_change());
        } else {
            self.save_inputs(st); // Listen and Solo are never saved
        }
        out
    }

    pub(super) fn gate(&mut self, strip: StripId, st: &impl Storage, f: impl FnOnce(&mut Input)) -> Vec<EngineChange> {
        let Some(i) = self.at(strip).filter(|&i| self.strips[i].has_gate()) else {
            return vec![];
        };
        f(&mut self.strips[i].input);
        let s = &self.strips[i];
        let change = EngineChange::Gate {
            strip: i,
            on: s.input.gate,
            threshold_db: s.input.threshold.unwrap_or(GATE_DB),
            strong: s.noise() == NoiseMode::Strong,
            auto_level: s.auto_level(),
        };
        self.save_inputs(st);
        vec![change]
    }

    pub(super) fn noise(&mut self, strip: StripId, mode: NoiseMode, st: &impl Storage) -> Vec<EngineChange> {
        self.gate(strip, st, |i| {
            let key = if i.music() { "nsMusic" } else { "ns" };
            i.rest.insert(key.into(), Value::String(mode.as_str().into()));
        })
    }

    pub(super) fn looks(&mut self, strip: StripId, st: &impl Storage, f: impl FnOnce(&mut Input)) -> Vec<EngineChange> {
        if let Some(i) = self.at(strip) {
            f(&mut self.strips[i].input);
            self.save_inputs(st);
        }
        vec![]
    }
}
