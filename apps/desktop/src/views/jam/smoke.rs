//! Test copies only (`--smoke`, `--mute-audio`): the jam room's steps for a script, since a check has no mouse.
use gpui::Context;
use pf_core::PlaysFor;
use serde_json::Value;

use super::JamView;
use super::side::Side;

impl JamView {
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
            _ => {}
        }
        cx.notify();
    }
}
