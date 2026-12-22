//! What the room asks before it acts, since deleting is for everyone.
use super::bar::btn;
use super::{Ask, JamView};
use crate::palette::pal;
use gpui::{
    Context, EventEmitter, InteractiveElement, ParentElement, Role, StatefulInteractiveElement, Styled, div, rgb,
};
use pf_core::Command;
use pf_core::jam::state::JamCmd;
use pf_proto::MsgId;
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

/// What the shell's one question box asks before it goes (#1452).
#[derive(Debug, Clone)]
pub enum Gone {
    /// A message of yours in the song's chat: channel and id.
    Msg(String, MsgId),
    /// The `marker` op that deletes it.
    Marker(Value),
    /// A recording's takes, waiting to be uploaded (#1515).
    Take(String),
}

impl EventEmitter<Gone> for JamView {}

impl Gone {
    pub(in crate::views) fn question(&self) -> &'static str {
        match self {
            Self::Msg(..) => "Delete this message?",
            Self::Marker(_) => "Delete this marker for everyone?",
            Self::Take(_) => "Discard this take? It's only on this computer, and it can't be brought back.",
        }
    }

    pub(in crate::views) fn yes(&self) -> &'static str {
        match self {
            Self::Take(_) => "Discard",
            Self::Msg(..) | Self::Marker(_) => "Delete",
        }
    }
}

impl JamView {
    /// Yes on [`Gone`]'s question.
    pub(in crate::views) fn delete_gone(&mut self, gone: Gone, cx: &mut Context<Self>) {
        match gone {
            Gone::Msg(channel, id) => {
                self.chat_cmd(Command::Delete { channel, id });
                self.sc.picked = None;
            }
            Gone::Marker(op) => self.send(JamCmd::Op(op)),
            Gone::Take(recording) => self.send(JamCmd::Answer {
                recording,
                upload: false,
            }),
        }
        cx.notify();
    }

    pub(super) fn render_ask(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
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
        Some(
            div()
                .flex()
                .gap_2()
                .items_center()
                .p_2()
                .bg(rgb(pal().panel))
                .child(div().id("jam-ask").role(Role::Alert).child(q))
                .child(
                    btn("jam-ask-cancel", "Cancel", "Cancel").on_click(cx.listener(|s, _, _, cx| {
                        s.ask = None;
                        cx.notify();
                    })),
                )
                .children(allowed.then(|| {
                    btn("jam-ask-ok", "Delete", "Delete")
                        .bg(rgb(0x00d2_0f39))
                        .on_click(cx.listener(|s, _, _, cx| {
                            match s.ask.take() {
                                Some(Ask::Takes(ops)) => {
                                    s.sel.clear();
                                    s.ops(ops);
                                }
                                Some(Ask::Song(id)) => s.send(JamCmd::Delete(id)),
                                // the room takes a take by its place: looked up again just before sending
                                Some(Ask::Lane(mut op, take)) => {
                                    if let Some(k) = s.lane_now(&op, &take).map(|l| l.0) {
                                        op["lane"] = json!(k);
                                        s.send(JamCmd::Op(op));
                                    }
                                }
                                Some(Ask::Note(op) | Ask::Track(op, _)) => s.send(JamCmd::Op(op)),
                                None => {}
                            }
                            cx.notify();
                        }))
                })),
        )
    }
}
