//! The main loop's work: commands to the callback, plug-in states, retiring what was replaced, and events to the app.

use super::{Host, ROUND_TRIPS, STATE_POLL, Slot, at, set_state, state_of};
use crate::callback::{IDLE, MAX_TRACK_DELAY, NONE_BACK};
use crate::insert::{Marked, Silent};
use crate::shm::{DEVICE_CLOSED, DEVICE_OPENING};
use crate::wire::{self, EngineEvent, LIVE_PLUGINS, LivePlugin, LivePlugins, Request};
use pf_audio::{Command, Edit, Event, StripIndex};
use pf_audio_io::policy::Stopped;

use pf_plugins::PluginState;
use std::io;
use std::sync::Arc;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::time::Instant;

impl Host {
    /// From the timer: the requests that load nothing, in order, and the meters. Anything after one that needs
    /// the main loop waits for it too, so order holds.
    pub(super) fn light(&mut self) {
        while let Ok(message) = self.rx.try_recv() {
            let light = match &message {
                Ok(
                    Request::Mix { .. }
                    | Request::Monitor { .. }
                    | Request::Protect { .. }
                    | Request::TrackSend { .. }
                    | Request::SongOut { .. }
                    | Request::Direct { .. }
                    | Request::JamSong { .. }
                    | Request::JamPlay { .. }
                    | Request::JamPlayAt { .. }
                    | Request::JamGroupClick { .. }
                    | Request::JamStop
                    | Request::JamKey { .. }
                    | Request::JamKeysUp
                    | Request::JamSeek { .. }
                    | Request::JamLoop { .. }
                    | Request::JamClick { .. }
                    | Request::JamRecord { .. }
                    | Request::Backing { .. }
                    | Request::BackingSet { .. }
                    | Request::BackingSeek { .. },
                )
                | Err(_) => true,
                Ok(Request::Gate { strip, .. }) => self.gates.get(*strip).is_some_and(Option::is_some),
                Ok(Request::Bypass { strip, slot, .. }) => self.built(*strip, *slot),
                Ok(_) => false,
            };
            if light && self.deferred.is_empty() {
                self.handle_message(message);
            } else {
                self.deferred.push_back(message);
            }
        }
        self.tick(false);
    }

    pub(super) fn send(&mut self, command: Command) {
        self.pending.push_back(command);
        self.flush();
    }

    fn flush(&mut self) {
        let Some(run) = &mut self.run else {
            self.pending.clear(); // nothing runs: the next open builds from the specs
            return;
        };
        while let Some(command) = self.pending.pop_front() {
            if let Err(command) = run.controller.send(command) {
                self.pending.push_front(command);
                return;
            }
        }
    }

    /// The main thread's round. `full` in the main loop; from the timer (maybe inside a modal loop, an editor's
    /// window procedure below us) only what touches no plug-in instance.
    pub(super) fn tick(&mut self, full: bool) {
        self.shared.beat.fetch_add(1, Relaxed);
        self.flush();
        for file in self.jam.tick() {
            self.emit(&EngineEvent::Failed {
                what: "song".into(),
                at: None,
                reason: "it can't be decoded".into(),
                uid: Some(file.to_string_lossy().into_owned()),
            });
        }
        self.backing.tick(&self.shared);
        let mut events = Vec::new();
        let mut stopped = None;
        if let Some(run) = &mut self.run {
            run.controller.collect_garbage();
            run.plugs.collect();
            while let Some(event) = run.controller.event() {
                match event {
                    Event::Latency { strip, frames } => {
                        self.jam.chain(strip.0, frames);
                        events.push(EngineEvent::Latency { strip: strip.0, frames });
                    }
                }
            }
            let meters = run.controller.meters();
            for i in 0..self.strips.len() {
                if let Some(level) = meters.strip(StripIndex(i)) {
                    self.shared.meters.put_strip(i, level);
                }
            }
            self.shared.meters.put_buses(meters.call_peak(), meters.monitor_peak());
            let reduction = run.controller.take_protect_reduction_db();
            // off, its idle kernel may still read a reduction: the lamp shows none
            self.shared
                .meters
                .put_protect(if self.protect { reduction } else { 0.0 });
            self.shared.meters.put_dropouts(run.stream.stats().dropouts);
            stopped = Stopped::of(&*run.stream).map(|s| (s, run.name.clone(), run.api));
        }
        for e in &events {
            self.emit(e);
        }
        if !full {
            return;
        }
        if let Some((stopped, name, api)) = stopped {
            // before its takes are closed: the app carries a take on only when the device comes back
            let back = self.opening.is_some() && stopped.reopens_by_itself();
            let device = if back { DEVICE_OPENING } else { DEVICE_CLOSED };
            self.shared.device.store(device, Release);
            self.slow(Self::close);
            match self.opening.clone() {
                Some(again) if stopped.reopens_by_itself() => self.handle(again), // its driver reset
                _ => {
                    // closed until the user picks it again
                    self.opening = None;
                    self.emit(&EngineEvent::Ended {
                        reason: stopped.says(&name, api),
                    });
                }
            }
        }
        let answer = if self.measuring {
            self.probe.answer.swap(IDLE, Acquire)
        } else {
            IDLE
        };
        if answer != IDLE {
            self.measuring = false;
            let frames = (answer != NONE_BACK).then(|| u32::try_from(answer).unwrap_or(u32::MAX));
            if let (Some(f), Some(key)) = (frames, self.run.as_ref().map(|r| r.key.clone())) {
                let missed = self.jam.measured(f64::from(f));
                self.track_delay(f64::from(f));
                let mut trips = self.round_trips();
                trips.insert(key, missed);
                // best effort: without it this device's takes are placed by Measure only until a relaunch
                if let Ok(json) = serde_json::to_vec(&trips) {
                    let path = self.state_dir.join(ROUND_TRIPS);
                    let tmp = path.with_extension("json.tmp");
                    if std::fs::write(&tmp, json).is_ok() {
                        let _ = std::fs::rename(&tmp, &path);
                    }
                }
            }
            self.emit(&EngineEvent::RoundTrip { frames });
        }
        self.check_sides();
        self.reactivate();
        if self.polled.elapsed() >= STATE_POLL {
            self.polled = Instant::now();
            self.poll_states();
        }
        self.retire();
    }

    /// A plug-in that asked to be set up again (its latency or buses changed): its slot goes silent, and once
    /// its processor is back it's activated again into a new insert, which brings its new latency to the
    /// strip's compensation and its bypass delay.
    pub(super) fn reactivate(&mut self) {
        let mut edits = Vec::new();
        let mut failed = Vec::new();
        for (i, rack) in self.live.iter_mut().enumerate() {
            for (k, slot) in rack.iter_mut().enumerate() {
                let Some(s) = slot else { continue };
                if !s.reactivate && s.instance.needs_reactivation() {
                    s.reactivate = true;
                    edits.push(Edit::Place {
                        at: at(i, k),
                        insert: Some(Box::new(Silent)),
                    });
                } else if s.reactivate && Arc::strong_count(&s.token) == 1 {
                    s.reactivate = false;
                    match s.instance.activate(Arc::clone(&s.token)) {
                        Ok(inner) => {
                            let marked = Marked {
                                inner,
                                shared: Arc::clone(&self.shared),
                                id: s.id,
                            };
                            edits.push(Edit::Place {
                                at: at(i, k),
                                insert: Some(Box::new(marked)),
                            });
                            if self
                                .strips
                                .get(i)
                                .and_then(|st| st.slots.get(k)?.as_ref())
                                .is_some_and(|sp| sp.bypass)
                            {
                                edits.push(Edit::Bypass { at: at(i, k), on: true });
                            }
                        }
                        Err(reason) => {
                            failed.push((i, k, s.uid.clone(), reason));
                            edits.push(Edit::Place {
                                at: at(i, k),
                                insert: None,
                            });
                        }
                    }
                }
            }
        }
        for edit in edits {
            self.send(Command::Edit(edit));
        }
        for (i, k, uid, reason) in failed {
            self.unbuild(i, k);
            self.fail_insert(i, k, Some(uid), reason);
        }
    }

    /// Reads each plug-in's state on this, its UI thread, and tells the app of each that changed.
    fn poll_states(&mut self) {
        let mut changed = Vec::new();
        for (i, rack) in self.live.iter().enumerate() {
            for (k, slot) in rack.iter().enumerate() {
                let Some(s) = slot else { continue };
                let Some(state) = s.instance.state() else { continue };
                let spec = self.strips.get(i).and_then(|st| st.slots.get(k)?.as_ref());
                if spec.is_some_and(|sp| sp.uid == s.uid && state_of(&sp.insert).as_ref() != Some(&state)) {
                    changed.push((i, k, s.uid.clone(), state));
                }
            }
        }
        for (i, k, uid, state) in changed {
            if let Some(sp) = self.strips.get_mut(i).and_then(|st| st.slots.get_mut(k)?.as_mut()) {
                set_state(&mut sp.insert, &state);
            }
            self.emit_state(i, k, uid, state);
        }
    }

    pub(super) fn emit_state(&mut self, strip: usize, slot: usize, uid: String, state: PluginState) {
        let event = EngineEvent::State {
            id: self.strips.get(strip).map_or(0, |s| s.id),
            strip,
            slot,
            uid,
            component: state.component,
            controller: state.controller,
        };
        if let Err(e) = self.try_emit(&event) {
            // too big to send: the app keeps the last one it had (and saves that)
            self.fail("state", Some((strip, slot)), e.to_string());
        }
    }

    /// Releases the plug-ins whose processor has come back and been dropped (the processor must go first).
    pub(super) fn retire(&mut self) {
        let before = self.retired.len();
        self.retired.retain(|s| Arc::strong_count(&s.token) > 1);
        if self.retired.len() != before {
            self.write_live(None);
        }
    }

    /// Rewrites `last-plugins.json` whole, through a rename: a crash mid-write leaves the last good one.
    pub(super) fn write_live(&self, loading: Option<LivePlugin>) {
        let entry = |s: &Slot, at| LivePlugin {
            id: s.id,
            uid: s.uid.clone(),
            name: s.name.clone(),
            at,
        };
        let mut plugins: Vec<LivePlugin> = Vec::new();
        for (i, rack) in self.live.iter().enumerate() {
            for (k, slot) in rack.iter().enumerate() {
                plugins.extend(slot.iter().map(|s| entry(s, Some((i, k)))));
            }
        }
        plugins.extend(self.retired.iter().map(|s| entry(s, None)));
        plugins.extend(loading);
        let live = LivePlugins {
            pid: std::process::id(),
            plugins,
        };
        // best effort: without the file the supervisor just can't name a plug-in
        if let Ok(json) = serde_json::to_vec(&live) {
            let path = self.state_dir.join(LIVE_PLUGINS);
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }

    /// The track bus waits the device's round trip (`frames`: input plus output) before it goes to friends.
    // shortcut: a rack's own latency isn't added (the guitar is that much later still); add it if anyone hears it
    pub(super) fn track_delay(&mut self, frames: f64) {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped to the line's frames
        let frames = frames.clamp(0.0, MAX_TRACK_DELAY as f64) as usize;
        self.track_send.delay.store(frames, Relaxed);
        self.emit(&EngineEvent::TrackDelay { frames: frames as u32 });
    }

    /// What Measure found each device's report misses ([`ROUND_TRIPS`]); none when it can't be read.
    pub(super) fn round_trips(&self) -> std::collections::BTreeMap<String, f64> {
        std::fs::read(self.state_dir.join(ROUND_TRIPS))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn try_emit(&mut self, event: &EngineEvent) -> io::Result<()> {
        wire::write(&mut self.events, event)
    }

    pub(super) fn emit(&mut self, event: &EngineEvent) {
        let _ = self.try_emit(event); // the app gone: stdin closes next and we quit
    }

    pub(super) fn fail(&mut self, what: &str, at: Option<(usize, usize)>, reason: String) {
        let uid = match &self.opening {
            Some(Request::OpenInput { input }) if what == "open" => {
                Some(if input.id.is_empty() { &input.label } else { &input.id }.clone())
            }
            _ => None,
        };
        self.emit(&EngineEvent::Failed {
            what: what.into(),
            at,
            reason,
            uid,
        });
    }

    /// An insert that couldn't load, with the uid of the plug-in that was asked for.
    pub(super) fn fail_insert(&mut self, strip: usize, slot: usize, uid: Option<String>, reason: String) {
        self.emit(&EngineEvent::Failed {
            what: "insert".into(),
            at: Some((strip, slot)),
            reason,
            uid,
        });
    }
}
