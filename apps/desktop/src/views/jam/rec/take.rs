//! A take from Record to its landing: the lock, the count-in, what the engine heard, Stop and the upload.
use super::super::JamView;
use super::super::waiting::clock;
use super::arm::any_gone;
use super::unheard;
use super::{DONE_WAIT, LOCK_WAIT, Next, OFFSET_MAX, Phase, Take, cant_record, cut_off, next};
use gpui::Context;
use pf_core::jam::engine::TrackPlan;
use pf_core::jam::files::{dry_file, take_file};
use pf_core::jam::pass::Span;
use pf_core::jam::record::{self, Transport};
use pf_core::jam::state::JamCmd;
use pf_core::jam::take::Sidecar;
use pf_engine::{JamArmTake, JamTakeDone};
use serde_json::Value;
use std::time::{Duration, Instant};

/// A Bluetooth-looking device name (today's native-pick `BLUETOOTH`).
pub(super) fn bluetooth(name: &str) -> bool {
    let n = name.to_lowercase();
    ["bluetooth", "airpods", "hands-free", "handsfree", "(bt)"]
        .iter()
        .any(|w| n.contains(w))
        || n.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with("buds"))
}

impl JamView {
    /// Record (R): takes the lock, or stops the take, or gives up waiting for the lock.
    pub(in crate::views::jam) fn record(&mut self, cx: &mut Context<Self>) {
        match self.rec.phase {
            Phase::Idle => self.rec_start(cx),
            Phase::Locking(_) => {
                self.send(JamCmd::Unlock);
                self.rec.phase = Phase::Idle;
            }
            Phase::Recording { .. } => self.play_stop(cx),
            Phase::Stopping { .. } => {}
        }
        cx.notify();
    }

    fn rec_start(&mut self, cx: &mut Context<Self>) {
        let say = |s: &mut Self, m: &str| s.status = Some(m.to_owned());
        if let Some(no) = cant_record(self.player.device_state()) {
            return say(self, no);
        }
        if self.read_only() {
            return say(self, "Offline: recording waits for the room.");
        }
        let (Some(src), Some(_)) = (self.src.clone(), &self.dir) else {
            return;
        };
        if self.mix.on {
            self.set_mix(false, cx); // a take is recorded against the song as everyone hears it: back to Jam
        }
        // an armed input that isn't there any more: say so, never record another in its place
        let strips = self.player.strips();
        if any_gone(&self.rec.arms, &strips) {
            return say(
                self,
                "An input you armed is no longer in the mixer: nothing was recorded. Press R on the one to record.",
            );
        }
        if self.armed().is_empty() {
            // nothing armed: the first Low latency strip (what you hear is what you record), else the first, onto a
            // new track (today's default arm)
            let Some(key) = self.player.default_strip() else {
                return say(self, "Add an input in the mixer to record.");
            };
            self.rec.arms = vec![(key, None)];
        }
        let routes: Vec<Option<Value>> = self.armed().into_iter().map(|a| a.2).collect();
        if routes.is_empty() {
            // whatever the cause: a take with no file must never roll
            return say(
                self,
                "No input could be armed: nothing was recorded. Press R on an input.",
            );
        }
        // a track of ours the room hasn't answered for: its number may turn out a friend's
        if routes.iter().any(Option::is_some) && self.id_waits() {
            return;
        }
        let locks = self.vm.open.as_ref().map_or_else(Vec::new, |o| o.locks.clone());
        if let Some(no) = record::refusal(&src, &routes, &locks) {
            return say(self, &no);
        }
        self.status = None;
        (self.rec.lost, self.rec.silence) = (false, false);
        self.bt_hint();
        #[allow(clippy::cast_possible_truncation)] // at most the mixer's strips
        let takes = routes.len() as u32;
        self.send(JamCmd::Lock {
            tracks: routes.into_iter().flatten().collect(),
            takes,
        });
        self.rec.phase = Phase::Locking(Instant::now());
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                if !this.update(cx, Self::rec_tick).unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Bluetooth adds 100–300 ms the system often doesn't report (today's #534): said once, on Record with a
    /// Bluetooth-looking mic or output.
    fn bt_hint(&mut self) {
        let Some(vm) = self.player.mixer_vms().map(|v| v.borrow().clone()) else {
            return;
        };
        let picked = vm.devices.iter().chain(&vm.output_devices).filter(|d| d.picked);
        if self.rec.bt_said || !picked.into_iter().any(|d| bluetooth(&d.name)) {
            return;
        }
        self.rec.bt_said = true;
        self.rec_save();
        self.status = Some(
            "Bluetooth adds delay: use wired headphones or Low latency for recording. How to record: \
             github.com/YOLO-Music/ping-floyd#how-to-record"
                .into(),
        );
    }

    /// The lock is ours: arm, then record from the record point (counting in, pre-rolling, or where it plays).
    fn rec_begin(&mut self) -> Phase {
        let (Some(song), Some(dir)) = (self.song.clone(), self.dir.clone()) else {
            self.send(JamCmd::Unlock);
            return Phase::Idle;
        };
        if let Some(no) = cant_record(self.player.device_state()) {
            self.status = Some(no.into()); // it stopped while we waited for the lock
            self.send(JamCmd::Unlock);
            return Phase::Idle;
        }
        let span = |(start, end)| Span { start, end };
        let t = Transport {
            now: self.now(),
            playing: self.transport.playing(),
            bar: song.bar(),
            count_in: self.count_in(),
            snap: self.snap,
            cycle: self.loop_span().map(span),
            punch: self.rec.range.filter(|_| self.rec.punch).map(span),
        };
        let st = record::start(&t);
        tracing::info!(now = t.now, playing = t.playing, from = st.from, lead = st.lead, cut = ?st.cut.map(|c| (c.start, c.end)), "take starts");
        // the count-in and pre-roll click whether Click is on or not, up to the record point
        self.rec.click_until = st.cut.map(|c| c.start).filter(|p| st.restart && *p > st.from);
        if let Err(e) = std::fs::create_dir_all(dir.join("takes")) {
            self.status = Some(format!("Couldn't record: {e}"));
            self.send(JamCmd::Unlock);
            return Phase::Idle;
        }
        #[allow(clippy::cast_possible_truncation)] // samples
        let start = st.cut.map_or(t.now, |c| c.start).round() as i64;
        let takes = self.rec_arm(&song.id, &dir, start, st.cut, &[]);
        // the engine ends a punch by itself, its strips' latency past the punch-out (#1120)
        let until = record::punch_out(t.punch, t.cycle);
        self.record_from(st, t.playing, until);
        Phase::Recording {
            takes,
            until,
            cut: st.cut,
        }
    }

    /// Asks the engine to record, restarting the song where the take needs it. A song already playing restarts before
    /// the Record: a block between the two would tap from the old playhead. Stopped, the Record goes first, so the take
    /// has its first frame.
    pub(super) fn record_from(&mut self, st: record::Start, playing: bool, until: Option<f64>) {
        let from = st.cut.map(|c| c.start);
        if !playing {
            self.player.record(true, until, from);
        }
        if st.restart {
            self.player.cycle(self.loop_span());
            self.transport.pos = st.from;
            self.transport.play(Instant::now(), f64::INFINITY);
            self.player.play_lead(st.from, st.lead);
            self.head_was = None;
        }
        if playing {
            self.player.record(true, until, from);
        }
    }

    /// Arms the armed strips, each into a new take (and its dry copy where that's on), whose sidecars go to the room;
    /// `after`: each strip's take before these (a device reopen cut it), whose new track they join.
    pub(super) fn rec_arm(
        &mut self,
        song: &str,
        dir: &std::path::Path,
        start: i64,
        cut: Option<Span>,
        after: &[(String, String)],
    ) -> Vec<Take> {
        let (mut takes, mut arm) = (Vec::new(), Vec::new());
        // one id for all a recording makes, its pieces after a device reopen too (they come with `after`)
        if after.is_empty() {
            self.rec.asking = self.rec.ask_upload.then(record::take_id);
        }
        for (strip, key, track) in self.armed() {
            let join = (track.is_none())
                .then(|| after.iter().find(|a| a.0 == key).map(|a| a.1.clone()))
                .flatten();
            let id = record::take_id();
            let Some(path) = take_file(dir, &id, "flac") else {
                continue;
            };
            let dry = (self
                .player
                .strip_vm(&key)
                .is_some_and(|(_, v)| v.record_dry == Some(true)))
            .then(|| dry_file(dir, &id, "flac"))
            .flatten()
            .filter(|d| d.parent().is_some_and(|p| std::fs::create_dir_all(p).is_ok()));
            self.send(JamCmd::TakeArmed(Sidecar {
                id: id.clone(),
                room: String::new(),
                song: song.to_owned(),
                track: track.unwrap_or(Value::Null),
                start,
                punch: cut,
                strip: key.clone(),
                ext: "flac".into(),
                dry: dry.as_ref().map(|_| id.clone()),
                passes: Vec::new(),
                done: false,
                offline: false,
                join,
                ask: self.rec.asking.clone(),
            }));
            arm.push(JamArmTake {
                strip,
                path: path.clone(),
                dry: false,
            });
            if let Some(d) = dry {
                arm.push(JamArmTake {
                    strip,
                    path: d.clone(),
                    dry: true,
                });
                takes.push(Take {
                    id: id.clone(),
                    key: key.clone(),
                    path: d,
                    done: false,
                    dry: true,
                });
            }
            takes.push(Take {
                id,
                key,
                path,
                done: false,
                dry: false,
            });
        }
        let ms = self.player.device().and_then(|d| self.rec.offsets.get(&d).copied());
        self.player.arm(arm, ms.unwrap_or(0.0) * 48.0);
        takes
    }

    /// The offset field changed: kept for this device once it reads as a number (a lone "-" doesn't yet; empty is
    /// none). Past ±1000 the field shows the limit it keeps.
    pub(super) fn rec_offset(&mut self, text: &str) {
        let text = text.trim();
        let typed = if text.is_empty() { Ok(0.0) } else { text.parse::<f64>() };
        let (Some(dev), Ok(typed)) = (self.player.device(), typed) else {
            return;
        };
        let ms = if typed.is_finite() {
            typed.clamp(-OFFSET_MAX, OFFSET_MAX)
        } else {
            0.0
        };
        if ms != typed {
            self.rec.offset_shown.take(); // the next render writes what's kept
        }
        if ms == 0.0 {
            self.rec.offsets.remove(&dev);
        } else {
            self.rec.offsets.insert(dev, ms);
        }
        self.rec_save();
    }

    /// Stop was pressed while recording: the engine's stop ends the take, its files close.
    pub(in crate::views::jam) fn rec_stopped(&mut self) {
        match std::mem::take(&mut self.rec.phase) {
            Phase::Recording { takes, .. } => {
                self.rec.phase = Phase::Stopping {
                    takes,
                    since: Instant::now(),
                };
            }
            // a lock granted late would hold the tracks and keep us muted in voice
            Phase::Locking(_) => self.send(JamCmd::Unlock),
            // already saving (the song is closing): the tick still lands it and unlocks
            p => self.rec.phase = p,
        }
    }

    /// The engine died and comes back stopped (#1245's leftovers), or a take's device went: the transport stops where
    /// it was, as today's, and a take under way ends with what reached the disk (its `.done`) and lands.
    pub(in crate::views::jam) fn engine_check(&mut self) {
        self.say_unread(&self.player.unread());
        let recording = matches!(self.rec.phase, Phase::Recording { .. });
        let died = self.player.engine_died();
        // a play for everyone goes on with the others, unheard here
        let theirs = !died && !recording && self.vm.together.play.as_ref().is_some_and(|p| p.joined);
        if theirs {
            if self.transport.playing() {
                self.status = unheard(self.player.device_state(), self.status.take());
            }
            return;
        }
        let Some(why) = cut_off(died, recording, self.player.device_state()) else {
            return;
        };
        if self.transport.playing() {
            let at = self.now();
            self.transport.stop(Instant::now(), self.loop_span());
            self.transport.pos = at;
            self.player.stop(); // the engine doesn't play on by itself once a device opens
            self.status = Some(why.into());
        }
        if recording {
            self.player.stop(); // the engine doesn't play on by itself once a device opens
            self.status = Some(why.into());
            self.rec.lost = true;
            self.rec_stopped();
        }
    }

    /// Names the tracks with a file the engine couldn't read: they play silence there.
    pub(in crate::views::jam) fn say_unread(&mut self, files: &[std::path::PathBuf]) {
        let Some(song) = self.song.as_ref().filter(|_| !files.is_empty()) else {
            return;
        };
        let bad = |t: &&TrackPlan| t.pieces.iter().any(|p| files.iter().any(|f| *f == *p.path));
        let names: Vec<_> = (self.player.tracks().iter().filter(bad))
            .filter_map(|t| song.tracks.iter().find(|s| s.id == t.id))
            .map(|t| format!("“{}”", t.name))
            .collect();
        if names.is_empty() {
            return; // the song changed since
        }
        let said = format!("A file on {} can't be read, so it's silent.", names.join(", "));
        // never over why a take was lost, or where one is silent
        self.status = Some(match self.status.take().filter(|_| self.rec.lost || self.rec.silence) {
            Some(lost) => format!("{lost} {said}"),
            None => said,
        });
    }

    /// Lands each take whose `<file>.done` the engine wrote (a dry copy only says if it failed).
    pub(super) fn rec_landed(&mut self, takes: &mut [Take]) {
        for t in takes.iter_mut().filter(|t| !t.done) {
            let mut f = t.path.clone().into_os_string();
            f.push(".done");
            let Ok(b) = std::fs::read(&f) else { continue };
            t.done = true;
            let _ = std::fs::remove_file(&f);
            match serde_json::from_slice::<JamTakeDone>(&b) {
                Ok(d) => {
                    #[allow(clippy::cast_precision_loss)] // samples
                    let passes =
                        |frames: u64| record::passes(d.at as f64, d.head as f64, frames as f64, d.latency, d.cycle);
                    tracing::info!(at = d.at, head = d.head, frames = d.frames, latency = d.latency, cycle = ?d.cycle, dropped = d.dropped, "take landed");
                    if let Some(e) = &d.error {
                        let what = if t.dry { "A take's dry copy" } else { "A take" };
                        self.status = Some(format!("{what} couldn't be saved: {e}"));
                        self.rec.lost = true;
                    } else if self.rec.lost || self.rec.silence {
                        // already says something worse
                    } else if let Some(gap) = d.gap.and_then(|g| passes(g).pop()) {
                        // (one in the count-in is never heard)
                        let what = if t.dry { "this take's dry copy" } else { "this take" };
                        self.status = Some(format!(
                            "The disk was too slow for a moment, so {what} has a short silence at {}.",
                            clock(gap.start + gap.length)
                        ));
                        self.rec.silence = true;
                    } else if d.moved >= 48.0 {
                        self.status = Some(format!(
                            "Your headphones changed while recording: from there on, this take is up to {:.0} ms out of time.",
                            d.moved / 48.0
                        ));
                    }
                    if t.dry {
                        continue;
                    }
                    let passes = passes(d.frames);
                    self.send(JamCmd::TakeDone {
                        id: t.id.clone(),
                        passes,
                    });
                }
                Err(e) => {
                    self.status = Some(format!("A take couldn't be read back: {e}"));
                    self.rec.lost = true;
                }
            }
        }
    }

    /// Every 50 ms while a take is under way; false once it's over.
    pub(super) fn rec_tick(&mut self, cx: &mut Context<Self>) -> bool {
        self.engine_check();
        let phase = match std::mem::take(&mut self.rec.phase) {
            Phase::Idle => return false,
            Phase::Locking(since) if self.vm.open.as_ref().is_some_and(|o| o.locks.iter().any(|l| l.mine)) => {
                let _ = since;
                self.rec_begin()
            }
            Phase::Locking(since) if since.elapsed() > LOCK_WAIT => {
                self.send(JamCmd::Unlock); // also a lock that comes after we stopped waiting
                if self.vm.status.is_none() {
                    self.status = Some("Couldn't start recording: the room server didn't answer.".into());
                }
                Phase::Idle
            }
            // the engine ended the take by itself: at the punch-out (it lands, playing goes on), or at a device close
            // or an engine restart before it
            Phase::Recording { mut takes, until, cut } => {
                self.rec_landed(&mut takes);
                let ended = !takes.is_empty() && takes.iter().all(|t| t.done);
                let next = next(
                    ended,
                    self.transport.playing(),
                    self.player.goes_on(),
                    until,
                    self.now(),
                );
                match (next, self.song.clone(), self.dir.clone()) {
                    (Next::GoOn, Some(song), Some(dir)) => {
                        // a strip's pieces onto a new track all land on the one its first made
                        let after: Vec<(String, String)> = takes
                            .iter()
                            .filter(|t| !t.dry)
                            .map(|t| (t.key.clone(), t.id.clone()))
                            .collect();
                        #[allow(clippy::cast_possible_truncation)] // samples
                        let start = self.now().round() as i64;
                        let takes = self.rec_arm(&song.id, &dir, start, until.and(cut), &after);
                        self.player.record(true, until, until.and(cut).map(|c| c.start));
                        Phase::Recording { takes, until, cut }
                    }
                    (Next::Over, ..) => {
                        self.send(JamCmd::Unlock);
                        Phase::Idle
                    }
                    _ => Phase::Recording { takes, until, cut },
                }
            }
            Phase::Stopping { mut takes, since } => {
                self.rec_landed(&mut takes);
                if takes.iter().all(|t| t.done) || since.elapsed() > DONE_WAIT {
                    if !takes.iter().all(|t| t.done) {
                        self.status = Some("A take didn't finish: the audio engine stopped answering.".into());
                        self.rec.lost = true;
                    }
                    self.send(JamCmd::Unlock);
                    Phase::Idle
                } else {
                    Phase::Stopping { takes, since }
                }
            }
            p @ Phase::Locking(_) => p,
        };
        let going = !matches!(phase, Phase::Idle);
        // the mixer holds a Shared/exclusive switch (a device reopen) until the take ends
        self.player.mixer(pf_core::MixerCommand::Taking(matches!(
            phase,
            Phase::Recording { .. } | Phase::Stopping { .. }
        )));
        self.rec.phase = phase;
        if !going && let Some(id) = self.rec.then_open.take().filter(|_| !self.rec.lost) {
            self.open_asked(&id, cx);
        }
        cx.notify();
        going
    }
}
