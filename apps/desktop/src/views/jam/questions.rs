//! What the room asks before it acts, since deleting is for everyone: the shell's one question box (#1452) asks it,
//! in these words.
use super::{Ask, JamView};
use gpui::{Context, EventEmitter};
use pf_core::Command;
use pf_core::jam::state::JamCmd;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// " by Ann" for takes someone else made (an admin may delete them), else nothing.
pub(super) fn whose<'a>(by: impl Iterator<Item = &'a str>, me: &str) -> String {
    let others: BTreeSet<&str> = by.filter(|b| !b.is_empty() && *b != me).collect();
    if others.is_empty() {
        return String::new();
    }
    format!(" by {}", others.into_iter().collect::<Vec<_>>().join(", "))
}

/// The Delete track question, worked out each time it's drawn.
pub(super) fn track_question(name: &str, takes: bool, uploads: usize, recording: bool) -> String {
    if recording {
        return format!("“{name}” is being recorded on: it can be deleted once the take is done.");
    }
    let takes = if takes { " and its takes" } else { "" };
    let coming = match uploads {
        0 => String::new(),
        1 => " A take of yours was still uploading to it: if it has landed, it goes too.".into(),
        n => format!(" {n} takes of yours were still uploading to it: those that have landed go too."),
    };
    format!("Delete “{name}”{takes} for everyone?{coming}")
}

/// Put the question [`JamView::question`] words to the user.
pub struct Asked;

impl EventEmitter<Asked> for JamView {}

impl JamView {
    pub(super) fn ask(&mut self, what: Ask, cx: &mut Context<Self>) {
        self.ask = Some(what);
        cx.emit(Asked);
        cx.notify();
    }

    /// The question's words, worked out each time it's drawn, and whether Delete is offered. None: what it was
    /// about is gone, or another song is open.
    pub(in crate::views) fn question(&self) -> Option<(String, bool)> {
        let mut allowed = true;
        let q = match self.ask.as_ref()? {
            Ask::Takes(ops) => {
                let ids: Vec<&Value> = ops.iter().map(|o| &o["clip"]).collect();
                let by = (self.song.iter().flat_map(|s| s.clips()))
                    .filter(|(_, _, c)| ids.contains(&&c.id))
                    .map(|(_, _, c)| c.by.as_str());
                let whose = whose(by, &self.vm.me);
                if ops.len() == 1 {
                    format!("Delete this take{whose} for everyone?")
                } else {
                    format!("Delete these {} takes{whose} for everyone?", ops.len())
                }
            }
            Ask::Song(_) => "Delete this song for everyone? Its takes and its chat go too.".to_owned(),
            Ask::Note(_) => "Delete this note for everyone?".to_owned(),
            Ask::Msg(..) => "Delete this message?".to_owned(),
            Ask::Marker(_) => "Delete this marker for everyone?".to_owned(),
            // answered meanwhile: nothing left to ask
            Ask::Take(id) => (self.vm.waiting.iter().any(|w| &w.id == id))
                .then(|| "Discard this take? It's only on this computer, and it can't be brought back.".to_owned())?,
            Ask::Track(op, seen) => {
                let s = self.song.as_deref()?;
                let t = s.tracks.iter().find(|t| t.id == op["track"])?;
                allowed = !self.track_recording(t);
                track_question(&t.name, !t.clips.is_empty(), seen.len(), !allowed)
            }
            Ask::Lane(op, take) => {
                let (k, c) = self.lane_now(op, take)?;
                let by = if take.by.is_empty() { &c.by } else { &take.by };
                let whose = whose(std::iter::once(by.as_str()), &self.vm.me);
                format!("Delete Take {}{whose} of this folder for everyone?", k + 1)
            }
        };
        Some((q, allowed))
    }

    /// What the question's action is called.
    pub(in crate::views) fn yes(&self) -> &'static str {
        match self.ask {
            Some(Ask::Take(_)) => "Discard",
            _ => "Delete",
        }
    }

    /// Delete (or Discard), on the question.
    pub(in crate::views) fn answer_yes(&mut self, cx: &mut Context<Self>) {
        match self.ask.take() {
            Some(Ask::Takes(ops)) => {
                self.sel.clear();
                self.ops(ops);
            }
            Some(Ask::Song(id)) => self.send(JamCmd::Delete(id)),
            // the room takes a take by its place: looked up again just before sending
            Some(Ask::Lane(mut op, take)) => {
                if let Some(k) = self.lane_now(&op, &take).map(|l| l.0) {
                    op["lane"] = json!(k);
                    self.send(JamCmd::Op(op));
                }
            }
            Some(Ask::Msg(channel, id)) => {
                self.chat_cmd(Command::Delete { channel, id });
                self.sc.picked = None;
            }
            Some(Ask::Note(op) | Ask::Marker(op) | Ask::Track(op, _)) => self.send(JamCmd::Op(op)),
            Some(Ask::Take(recording)) => self.send(JamCmd::Answer {
                recording,
                upload: false,
            }),
            None => {}
        }
        cx.notify();
    }
}
