//! Test copies only (`--smoke`, `--mute-audio`): the jam room's steps for a script, since a check has no mouse.
use gpui::Context;
use pf_core::PlaysFor;
use pf_core::jam::state::JamCmd;
use serde_json::Value;

use super::JamView;
use super::side::Side;

impl JamView {
    /// Where bar `n` (from 1) starts, in samples.
    fn bar_at(&self, n: f64) -> f64 {
        (n - 1.0).max(0.0) * self.song.as_ref().map_or(0.0, |s| s.bar())
    }

    fn smoke_bars(&self, st: &Value) -> Option<(f64, f64)> {
        Some((self.bar_at(st["from"].as_f64()?), self.bar_at(st["to"].as_f64()?)))
    }

    /// `plays-for` (`to`: me, call, everyone), `play` (the transport's Play or Stop, `from` the playhead's place first), `notes` (open the panel) and `note`
    /// (`text`, added at the playhead, as Enter in the note box does).
    pub(in crate::views) fn smoke_step(&mut self, st: &Value, cx: &mut Context<Self>) {
        match st["do"].as_str().unwrap_or_default() {
            "plays-for" => {
                let p = match st["to"].as_str() {
                    Some("everyone") => PlaysFor::Everyone,
                    Some("call") => PlaysFor::Call,
                    _ => PlaysFor::Me,
                };
                self.pick_plays_for(p, cx);
            }
            "play" => {
                if let Some(from) = st["from"].as_f64() {
                    self.transport.pos = from; // e.g. 0: from the top
                }
                self.play_stop(cx);
            }
            "notes" => self.side = Side::Notes,
            "note" => {
                self.side = Side::Notes;
                self.note_submit(st["text"].as_str().unwrap_or_default(), cx);
            }
            // recording by script: the playhead (`bar`), Loop and Punch (`from`, `to` bars; neither: off), count-in
            // (`bars`), an input (`strip`) armed on a track (`track`; none: a new one), Record (again stops), Undo
            "jam-at" => self.seek(self.bar_at(st["bar"].as_f64().unwrap_or(1.0))),
            "jam-loop" => {
                let span = self.smoke_bars(st);
                self.cycle_on = span.is_some();
                self.cycle = span.or(self.cycle);
            }
            "jam-punch" => {
                let span = self.smoke_bars(st);
                self.rec.punch = span.is_some();
                self.rec.range = span.or(self.rec.range);
            }
            "jam-count" => {
                self.rec.count_in = st["bars"].as_u64().and_then(|b| u32::try_from(b).ok()).unwrap_or(0);
            }
            "jam-arm" => {
                let strip = st["strip"].as_u64().and_then(|i| usize::try_from(i).ok()).unwrap_or(0);
                let track = st["track"].as_u64().and_then(|i| usize::try_from(i).ok());
                let track = track.and_then(|i| Some(self.song.as_ref()?.tracks.get(i)?.id.clone()));
                if let Some((key, _)) = self.player.strips().into_iter().nth(strip) {
                    self.rec.arms.retain(|a| a.0 != key);
                    self.rec.arms.push((key, track));
                    self.rec_save();
                }
            }
            "jam-rec" => self.record(cx),
            "jam-undo" => self.send(JamCmd::Undo),
            "jam-dump" => tracing::info!(
                status = ?self.status,
                taking = self.taking(),
                playing = self.transport.playing(),
                arms = ?self.rec.arms,
                strips = ?self.player.strips(),
                locks = ?self.vm.open.as_ref().map(|o| &o.locks),
                song = %self.vm.open.as_ref().and_then(|o| o.song.as_deref()).map_or_else(String::new, ToString::to_string),
                "smoke dump"
            ),
            _ => {}
        }
        cx.notify();
    }
}
