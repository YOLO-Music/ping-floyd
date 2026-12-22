//! Room admins' channel renames (#667): the field in the list, and what this app keeps under a channel's name.
use gpui::{Context, Window};
use pf_core::{ChatVm, Command};
use pf_proto::AdminReq;

use super::Shell;
use crate::widgets::rename::Rename;

/// The channel whose name is being retyped.
pub(super) struct Renaming {
    voice: bool,
    name: String,
    field: Rename,
}

impl Shell {
    pub(super) fn start_channel_rename(
        &mut self,
        voice: bool,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = if voice { "Voice channel name" } else { "Channel name" };
        let field = Rename::new(label, &name, window, cx, Self::end_channel_rename);
        self.renaming = Some(Renaming { voice, name, field });
        cx.notify();
    }

    fn end_channel_rename(&mut self, keep: bool, _: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.renaming.take() else { return };
        if keep && let Some(to) = r.field.value(cx) {
            let name = r.name;
            self.send_command(Command::Admin(if r.voice {
                AdminReq::RenameVoice { name, to }
            } else {
                AdminReq::RenameChannel { name, to }
            }));
        }
        cx.notify();
    }

    /// The field to draw in `name`'s row, while it's being renamed.
    pub(super) fn renaming(&self, voice: bool, name: &str) -> Option<&Rename> {
        let r = self.renaming.as_ref()?;
        (r.voice == voice && r.name == name).then_some(&r.field)
    }

    /// Before `new` replaces our chat: moves a renamed channel's draft, bell, mute and alerts to its new name. The
    /// `(from, to)` pairs that moved.
    pub(super) fn follow_renames(&mut self, new: &ChatVm) -> Vec<(String, String)> {
        let moved = moves(&self.chat, new);
        if moved.is_empty() {
            return moved;
        }
        let url = self.here_url();
        for (from, to) in &moved {
            self.rename_draft(from, to);
            if let Some(url) = &url {
                self.notify_ui.core.rename(url, from, to);
            }
        }
        moved
    }
}

/// The renamed channels `old` still holds under an earlier name.
fn moves(old: &ChatVm, new: &ChatVm) -> Vec<(String, String)> {
    let has = |v: &ChatVm, name: &str| v.channels.iter().any(|c| c.name == name);
    (new.channels.iter())
        .filter(|c| !has(old, &c.name))
        .filter_map(|c| {
            // the latest of its earlier names that we hold (`was`: oldest first)
            let from = c.was.as_deref()?.lines().rev().find(|n| has(old, n))?;
            Some((from.to_owned(), c.name.clone()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use pf_core::{ChannelVm, ChatVm};

    use super::moves;

    fn chat(name: &str, was: Option<&str>) -> ChatVm {
        ChatVm {
            channels: vec![ChannelVm {
                was: was.map(str::to_owned),
                name: name.into(),
                topic: String::new(),
                messages: Vec::new(),
                read: pf_proto::Ms(0),
                unread: 0,
                mentions: 0,
                typing: Vec::new(),
                pins: Vec::new(),
            }],
            ..ChatVm::default()
        }
    }

    #[test]
    fn the_app_moves_from_whichever_earlier_name_it_last_saw() {
        let hall = chat("hall", Some("general\nlobby"));
        let from = |old: &str| moves(&chat(old, None), &hall);
        assert_eq!(
            from("general"),
            [("general".to_owned(), "hall".to_owned())],
            "two renames in one go"
        );
        assert_eq!(
            from("lobby"),
            [("lobby".to_owned(), "hall".to_owned())],
            "it saw the first"
        );
        assert!(from("hall").is_empty(), "it saw both");
    }
}
