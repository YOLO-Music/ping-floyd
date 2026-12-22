//! What the room holds and hears from the core, and the commands it sends.
use super::files::note_uploads;
use super::model::{RATE, Transport};
use super::xfer::Xfer;
use super::{Ask, JamView, held, popout, rec, side};
use gpui::Context;
use pf_core::Command;
use pf_core::jam::net::Progress;
use pf_core::jam::state::{JamCmd, JamEvent};
use pf_core::jam::together::TogetherEvent;
use pf_core::jam::vm::JamVm;
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::oneshot;

/// Milliseconds since the epoch, the engine's clock for `JamPlayAt`.
pub(super) fn wall_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

impl JamView {
    /// You asked for song `id` (`None`: one still to be made). The open one shows at once, another when it arrives;
    /// a song you didn't ask for (a friend's Play) opens quietly: no window opens, rises or takes the focus.
    pub(in crate::views) fn show(&mut self, id: Option<&str>, cx: &mut Context<Self>) {
        self.asked = id.is_none() || self.song_id.as_deref() != id;
        if !self.asked {
            cx.emit(popout::Opened);
        }
    }

    #[allow(clippy::too_many_lines)] // one view model, taken in step by step
    pub(super) fn set_vm(&mut self, v: JamVm, cx: &mut Context<Self>) {
        let id = v.open.as_ref().map(|o| o.id.clone());
        let since = v.open.as_ref().map_or(0, |o| o.since);
        let id_changed = id != self.song_id || since != self.since;
        self.since = since;
        self.peaks.retain(|_, p| p.is_some()); // a waveform not there yet is looked for again
        if id_changed {
            // another song: nothing of the last one's view carries over
            self.player.stop();
            self.rec_stopped();
            self.song_id = id;
            self.hold_device();
            self.mix_sync(); // off for a song closed; a new one's racks follow its plan
            self.ids_seen = 0;
            self.sel.clear();
            self.roll.open = None;
            self.roll.touched.clear();
            self.making = None;
            self.track = None;
            self.bars = None; // the menu's boxes were the last song's
            self.lcd.scrub = None; // the typing box goes in `lcd_follow_selection`, which has the window
            self.folders.clear();
            // clip ids are per song: another's would light the wrong region
            self.bounces.failed.clear();
            self.bounces.running.clear();
            self.bounces.due.clear(); // they'd be tagged with the new song when they flush
            self.mix.dry.clear(); // flips are per song (the core starts each song Wet)
            self.mix.dry_sent.clear();
            self.mix.adding = None;
            self.mix.told.clear();
            self.mix.window = None;
            self.bounces.made.clear();
            self.player.keys_up();
            self.reset_note_box(cx);
            self.transport = Transport::default();
            self.cycle = None;
            self.cycle_on = false;
            self.geo.x0 = 0.0;
            self.y0 = 0.;
            self.drag = None;
            self.reorder = None;
            self.ask = None; // ids count from 1 in every song: an old question would hit the new one's
            self.size_drag = None;
            self.live.clear();
            self.xfer = Xfer::default();
            self.saved.clear();
            self.naming = None;
            self.mark = None;
            self.lane = None;
            self.news_at = 0;
            self.sc.picked = None;
            self.sc.compose = side::Compose::New;
            self.sc.scrolled = None;
            self.solo.clear();
            self.player.solo(Vec::new());
            self.rec.range = None;
            self.rec.punch = false;
            self.rec.arm_next = None;
            self.export = None;
            self.menu = None;
            if let (Some(d), Some(id)) = (&self.dir, &self.song_id) {
                let folder = pf_core::jam::files::bounce_dir(d, &v.room, id);
                std::thread::spawn(move || super::bounce::sweep(&folder, std::time::SystemTime::now()));
            }
            let id = self.song_id.clone();
            self.rec_load(id.as_deref());
            if std::mem::take(&mut self.asked) && id.is_some() {
                cx.emit(popout::Opened);
            }
        }
        // another song opened than the one waited for: we no longer mean to join
        if id_changed && self.song_id.is_some() && self.join_wait != self.song_id {
            self.join_wait = None;
        }
        // a song opened to join a play for everyone: once its doc is here
        if let Some(w) = &self.join_wait
            && v.open.as_ref().is_some_and(|o| &o.id == w && o.song.is_some())
        {
            self.join_wait = None;
            self.send(JamCmd::JoinPlay);
        }
        self.follow_ids(&v);
        let src = v.open.as_ref().and_then(|o| o.song.clone());
        if src.as_ref().map(Arc::as_ptr) != self.src.as_ref().map(Arc::as_ptr) {
            let was = self.song.take();
            self.song = src.as_deref().map(|s| self.parsed(s));
            // a group's tracks or name change its racks, with nothing new for the engine to play
            let groups = |s: &Option<std::rc::Rc<super::model::Song>>| s.as_ref().map(|s| s.groups.clone());
            if groups(&was) != groups(&self.song) {
                self.mix_sync();
            }
            if let (Some(p), Some(s)) = (&self.export, &src) {
                let s = s.clone();
                p.update(cx, |p, cx| p.set_song(s, cx));
            }
            self.src = src;
            self.default_loop();
            self.find_dry();
            // a changed song may name files whose peaks have landed since
            self.peaks.retain(|_, p| p.is_some());
            if let Some(s) = &self.song {
                self.sel.retain(|k| s.find(k).is_some());
            }
            if self.lifted().is_none() {
                self.reorder = None; // the lifted track is gone
            }
            self.prune_arms();
            self.roll_follow();
            self.mix_sync(); // a track's sound may have changed
        }
        self.arm_new(&v);
        self.region_made(&v);
        // answered: the next one is a line again
        self.waits_open &= !v.waiting.is_empty();
        self.player.held(held::held(&v.waiting));
        self.mix_sync(); // a held take is something for its track's rack to play
        if let (Some(Ask::Track(op, seen)), Some(id)) = (&mut self.ask, &self.song_id) {
            note_uploads(seen, &v.transfers, id, &op["track"]);
        }
        if let (Some(n), Some(s)) = (self.go_bar, self.song.clone())
            && self.vm_open_is(&v)
        {
            self.go_bar = None;
            self.seek(f64::from(n.saturating_sub(1)) * s.bar());
            self.geo.x0 = (self.geo.x0).min(0.0);
        }
        // playing along with (or starting) a play for everyone, the track Send is off: friends play their own copy, so the song
        // through the call too would be twice, and late
        let joined = |v: &JamVm| v.together.play.as_ref().is_some_and(|p| p.joined || p.mine);
        if joined(&v) != joined(&self.vm) {
            self.player.mixer(pf_core::MixerCommand::Together(joined(&v)));
        }
        self.vm = v;
        self.settled(cx);
        self.follow_instruments(cx);
        cx.notify();
    }

    /// What the core asks of the app for the jam room. A file transfer runs on a thread of its own (blocking HTTP),
    /// its answer goes back to the core, and the waveforms are looked for again: it wrote the peak file of what landed.
    pub fn event(&mut self, e: JamEvent, cx: &mut Context<Self>) {
        match e {
            JamEvent::Bounce(jobs) => self.bounce_later(jobs, cx),
            JamEvent::Fetch { .. } | JamEvent::Upload { .. } => {
                let Some(dir) = self.dir.clone() else { return };
                let key = match &e {
                    JamEvent::Fetch { file, .. } => file.blob.clone(),
                    JamEvent::Upload { path, .. } => path.to_string_lossy().into_owned(),
                    _ => return,
                };
                let progress = Arc::<Progress>::default();
                self.moving.insert(key.clone(), Arc::clone(&progress));
                let (tx, rx) = oneshot::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(pf_core::jam::net::answer(e, &dir, &progress));
                });
                let commands = self.commands.clone();
                cx.spawn(async move |this, cx| {
                    let answer = rx.await;
                    if let Ok(Some(c)) = &answer {
                        let _ = commands.send(Command::Jam(c.clone()));
                    }
                    let _ = this.update(cx, |s, cx| {
                        s.moving.remove(&key);
                        s.peaks.retain(|_, p| p.is_some());
                        cx.notify();
                    });
                })
                .detach();
            }
            JamEvent::Engine(c) => {
                self.player.plan(c);
                self.mix_sync();
                self.follow_instruments(cx);
            }
            JamEvent::Together(t) => self.together(t, cx),
            JamEvent::Layout(_) | JamEvent::Opened(_) => {}
        }
    }

    /// The click and the play for everyone (the core's `TogetherEvent`s): the engine schedules the sound itself.
    pub(super) fn together(&mut self, e: TogetherEvent, cx: &mut Context<Self>) {
        match e {
            TogetherEvent::Click(g) => {
                tracing::info!(?g, "together: the click's grid");
                self.player
                    .group_click(g, self.rec.click_level.unwrap_or(super::settings::CLICK_LEVEL));
                self.click_held = g.is_some();
                self.hold_device();
            }
            TogetherEvent::Played { song, by, mine } => self.played(&song, &by, mine),
            TogetherEvent::Start {
                song,
                from,
                at,
                late_ms,
                loop_,
            } => {
                tracing::info!(song, from, at, late_ms, "together: a play for everyone starts");
                self.start_for_everyone(&song, from, at, late_ms, loop_);
            }
            TogetherEvent::Gone | TogetherEvent::Replaced => {
                self.join_wait = None;
                self.join_offer = None;
                // the play we were in is over, but a take runs on
                if e == TogetherEvent::Replaced && self.transport.playing() && !self.rec.busy() {
                    self.halt();
                }
            }
            TogetherEvent::Stopped => {
                self.join_wait = None;
                self.join_offer = None;
                if self.transport.playing() {
                    self.halt();
                }
            }
        }
        cx.notify();
    }

    /// Test copies (`--smoke`'s select): the first track's first region selected, for the region bar.
    pub(crate) fn demo_select(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.song.as_ref().and_then(|s| s.tracks.first()?.clips.first()) {
            self.sel = BTreeSet::from([c.key.clone()]);
            cx.notify();
        }
    }

    /// Test copies (`--smoke`'s probe): the engine's heard playhead at a wall time, for a two-copy timing check by logs.
    pub(crate) fn probe(&self) {
        tracing::info!(wall_ms = wall_ms(), pos = ?self.player.playing_at(), together = ?self.vm.together, "smoke probe");
    }

    /// A play for everyone that reaches the song's end ends for each app: its starter sends the stop. Also from the
    /// meters' timer, so it ends while the starter looks at another pane (the view isn't drawn then).
    pub(in crate::views) fn end_for_everyone(&mut self) {
        let end = self.song.as_ref().map_or(0.0, |s| s.end());
        let ended = self.transport.playing()
            && !self.rec.busy() // a take may add a part past the last region
            && self.loop_span().is_none()
            && end > 0.0
            && self.now() >= end
            && self.vm.together.play.as_ref().is_some_and(|p| p.joined && p.mine);
        if ended && !self.end_sent {
            self.end_sent = true;
            self.send(JamCmd::StopPlay);
        } else if !self.transport.playing() {
            self.end_sent = false;
        }
    }

    /// The device must be open for the click to sound: held while it runs, as an open song holds it.
    fn hold_device(&self) {
        self.player.hold(self.click_held || self.song_id.is_some());
    }

    /// Someone started a song for everyone: join it, opening it first when nothing here is busy; busy in another
    /// song (an edit on its way, undo history, a selection) it is never switched under you: Join says so first.
    pub(super) fn played(&mut self, song: &str, by: &str, mine: bool) {
        let Some(row) = self.vm.songs.iter().find(|s| s.id == song) else {
            return;
        };
        let name = row.name.clone();
        let open = self.vm.open.as_ref();
        let here = open.is_some_and(|o| o.id == song);
        // a take is never joined over, whichever song plays: it would move your playhead
        let busy = self.rec.busy()
            || open.is_some_and(|o| o.id != song && (o.can_undo || o.pending > 0 || !self.sel.is_empty()));
        if here && !busy {
            self.send(JamCmd::JoinPlay);
        } else if busy {
            self.join_offer = Some((
                song.to_owned(),
                format!(
                    "{} playing {name} for everyone. ",
                    if mine { "You are".into() } else { format!("{by} is") }
                ),
            ));
        } else {
            self.join_wait = Some(song.to_owned());
            self.asked = false;
            self.send(JamCmd::Open(song.to_owned()));
        }
    }

    /// The offer's Join.
    pub(super) fn join(&mut self, song: String, cx: &mut Context<Self>) {
        if self.rec.busy() {
            self.status = Some("Stop your take first, then Join.".into());
            return;
        }
        self.join_offer = None;
        self.show(Some(&song), cx);
        if self.song_id.as_ref() == Some(&song) {
            self.send(JamCmd::JoinPlay);
        } else {
            self.join_wait = Some(song.clone());
            self.send(JamCmd::Open(song));
        }
    }

    /// Play `song` from `from` (plus `late_ms` gone by, wrapped into the loop as everyone's was) so it is heard at `at`
    /// (ms since the epoch on this computer).
    fn start_for_everyone(&mut self, song: &str, from: f64, at: f64, late_ms: f64, loop_: Option<(f64, f64)>) {
        let Some(s) = self.song.clone().filter(|_| self.song_id.as_deref() == Some(song)) else {
            return;
        };
        self.join_offer = None;
        // the starter's loop (bars): everyone wraps at the same bar
        self.cycle_on = loop_.is_some();
        if let Some((a, b)) = loop_ {
            self.cycle = Some((a * s.bar(), b * s.bar()));
        }
        let mut from = from + late_ms / 1000.0 * RATE;
        if let Some((a, b)) = self.loop_span()
            && from >= b
        {
            from = a + (from - a) % (b - a);
        }
        let from = from.round();
        self.player.cycle(self.loop_span());
        if rec::cant_play(self.player.device_state()).is_some() {
            self.player.mixer(pf_core::MixerCommand::Retry); // while it stays closed, `engine_check` says so
        }
        self.player.play_at(from, at);
        // the playhead holds until its moment
        let wait = std::time::Duration::from_secs_f64(((at - wall_ms()) / 1000.0).max(0.0));
        self.transport.pos = from;
        self.transport.since = Some(Instant::now() + wait);
        self.head_was = None;
    }

    pub(super) fn send(&self, c: JamCmd) {
        // the Store ends only when the app closes
        let _ = self.commands.send(Command::Jam(self.as_seen(c)));
    }

    /// Sends region edits: all of them, or none when one is on a track being recorded on (linked edits stay together).
    pub(super) fn ops(&mut self, mut ops: Vec<Value>) {
        if let Some(why) = (self.song.as_deref())
            .filter(|_| ops.iter().any(|o| o.get("clip").is_some()))
            .and_then(|s| self.held(s, &ops))
        {
            self.status = Some(why);
            return;
        }
        match ops.len() {
            0 => {}
            1 => self.send(JamCmd::Op(ops.remove(0))),
            _ => self.send(JamCmd::Ops(ops)),
        }
    }

    /// The playhead: the engine's while it plays the song, else the clock's (no engine, or no device open).
    pub(super) fn now(&self) -> f64 {
        self.player
            .playing_at()
            .filter(|_| self.transport.playing())
            .unwrap_or_else(|| self.transport.at(Instant::now(), self.loop_span()))
    }

    /// Leaves the open song: stops it here (the others play on) and closes it.
    pub fn close_song(&mut self) {
        self.stop_playing();
        self.send(JamCmd::Close);
    }

    /// The transport and a take end, as before the song goes.
    pub(super) fn stop_playing(&mut self) {
        if self.vm.together.play.as_ref().is_some_and(|p| p.joined) {
            self.send(JamCmd::LeavePlay);
        }
        self.transport.stop(Instant::now(), None);
        self.player.stop();
        self.rec_stopped();
    }

    /// The open song.
    pub(in crate::views) fn open_id(&self) -> Option<String> {
        self.song_id.clone()
    }

    /// A song is open (not the song list).
    pub fn has_song(&self) -> bool {
        self.vm.open.is_some()
    }
}
