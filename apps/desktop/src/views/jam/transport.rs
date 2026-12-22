//! Play, stop, the cycle and where the playhead goes, for you or for everyone.
use super::keymap::Do;
use super::model::{CycleMode, RATE, Song, brace_after, nudge_ops};
use super::{JamView, Mark, keymap, model, rec};
use gpui::Context;
use pf_core::jam::state::JamCmd;
use std::time::Instant;

/// Play is everyone's when Plays for is Everyone, or we are in the open song's jam voice (today's togglePlay).
pub(super) fn play_is_everyones(plays_everyone: bool, voice: Option<&str>, song: Option<&str>) -> bool {
    plays_everyone || (song.is_some() && voice == song)
}

impl JamView {
    pub(super) fn loop_span(&self) -> Option<(f64, f64)> {
        self.cycle.filter(|_| self.cycle_on)
    }

    pub(super) fn seek(&mut self, to: f64) {
        self.transport.seek(to, Instant::now());
        if self.transport.playing() {
            self.player.seek(to.max(0.0));
        }
        self.head_was = None;
    }

    /// Plays for is Everyone: the transport's Play plays the song for the voice channel.
    fn plays_everyone(&self) -> bool {
        self.player
            .mixer_vms()
            .is_some_and(|v| v.borrow().plays_for == pf_core::PlaysFor::Everyone)
    }

    /// The jam bar's Plays for pick. Another than Everyone while we play along with everyone: the others play on, it
    /// stops for us (the mixer ends its hold first, as it refuses a pick during one).
    pub(super) fn pick_plays_for(&mut self, p: pf_core::PlaysFor, cx: &mut Context<Self>) {
        if p != pf_core::PlaysFor::Everyone && self.vm.together.play.as_ref().is_some_and(|x| x.joined) {
            self.send(JamCmd::LeavePlay);
            self.player.mixer(pf_core::MixerCommand::Together(false));
            if self.transport.playing() {
                self.halt();
            }
        }
        self.player.mixer(pf_core::MixerCommand::PlaysFor(p));
        cx.notify();
    }

    /// Stops the song where the engine is, and ends a take: a stop that skips the second leaves it running for ever.
    pub(super) fn halt(&mut self) {
        let at = self.now();
        self.transport.stop(Instant::now(), self.loop_span());
        self.transport.pos = at;
        self.player.stop();
        self.rec_stopped();
    }

    pub(super) fn play_stop(&mut self, cx: &mut Context<Self>) {
        let end = self.song.as_ref().map_or(0.0, |s| s.end());
        if self.vm.together.play.as_ref().is_some_and(|p| p.joined) {
            self.send(JamCmd::StopPlay); // Stop stops it for all; the room's answer stops us
            return;
        }
        let ours = play_is_everyones(self.plays_everyone(), self.vm.voice.as_deref(), self.song_id.as_deref());
        if !self.transport.playing() && ours {
            let loop_ = self
                .loop_span()
                .zip(self.song.as_ref())
                .map(|((a, b), s)| (a / s.bar(), b / s.bar()));
            self.send(JamCmd::PlayEveryone {
                from: model::restart(self.transport.pos, end, self.loop_span()), // from the song's end: the top, as solo
                loop_,
            });
            return;
        }
        if self.transport.playing() {
            self.halt();
        } else if let Some(no) = rec::cant_play(self.player.device_state()) {
            self.status = Some(no.into());
            self.player.mixer(pf_core::MixerCommand::Retry); // the next Play finds it open, or another one
        } else {
            self.transport.play_cycled(Instant::now(), end, self.loop_span());
            self.player.cycle(self.loop_span());
            self.player.play(self.transport.pos);
            self.head_was = None;
        }
        cx.notify();
    }

    pub(super) fn toggle_cycle(&mut self) {
        if self.cycle.is_none()
            && let Some(s) = &self.song
        {
            // the first Cycle: four bars from the playhead's
            let bar = s.bar();
            let a = (self.now() / bar).floor() * bar;
            self.cycle = Some((a, a + 4.0 * bar));
        }
        self.cycle_on = !self.cycle_on;
    }

    /// The punch brace as a drag leaves it: whole beats with Snap, else whole bars (today's).
    pub(super) fn punch_after(
        &self,
        s: &Song,
        mode: CycleMode,
        from: f64,
        was: Option<(f64, f64)>,
        now: f64,
    ) -> (f64, f64) {
        brace_after(if self.snap { s.beat() } else { s.bar() }, mode, from, was, now)
    }

    /// ← → and friends: the selection moves (Logic's nudge), or with none the playhead steps along the grid.
    pub(super) fn by_beats(&mut self, beats: f64, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        if self.sel.is_empty() {
            let step = s.beat() * beats.abs();
            let at = self.now() / step;
            let to = if beats < 0.0 {
                (at - 1e-6).ceil() - 1.0
            } else {
                (at + 1e-6).floor() + 1.0
            };
            self.seek(to.max(0.0) * step);
        } else if !self.read_only() {
            self.ops(nudge_ops(&s, &self.sel, beats * s.beat()));
        }
        cx.notify();
    }

    pub(super) fn bar_step(&mut self, fwd: bool, cx: &mut Context<Self>) {
        let bar = self.song.as_ref().map_or(RATE * 2.0, |s| s.bar());
        let at = self.now() / bar;
        let to = if fwd {
            (at + 1e-6).floor() + 1.0
        } else {
            ((at - 1e-6).ceil() - 1.0).max(0.0)
        };
        self.seek(to * bar);
        cx.notify();
    }

    /// Shift + ← → on a take folder's lane marks a swipe from the playhead, a beat a press.
    pub(super) fn mark_by(&mut self, beats: f64, cx: &mut Context<Self>) -> bool {
        let (Some(s), Some((t, c, k))) = (self.song.clone(), self.lane) else {
            return false;
        };
        let from = self.now();
        let m = self.mark.filter(|m| (m.t, m.c, m.k) == (t, c, k)).unwrap_or(Mark {
            t,
            c,
            k,
            from,
            to: from,
        });
        let to = (m.to + beats * s.beat()).max(0.0);
        self.mark = Some(Mark { to, ..m });
        let (a, b) = (s.bar_beat(m.from.min(to)), s.bar_beat(m.from.max(to)));
        self.status = Some(format!(
            "Take {} marked from {}.{} to {}.{}: {} makes it the comp.",
            k + 1,
            a.0,
            a.1,
            b.0,
            b.1,
            Some(keymap::hint(cx, Do::Enter))
                .filter(|k| !k.is_empty())
                .unwrap_or_else(|| "Play on the take".into())
        ));
        cx.notify();
        true
    }
}
