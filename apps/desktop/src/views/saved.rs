//! Save for later: bookmarked messages on this device (`saved.json` in the settings folder, at most 50, newest first).
use serde::{Deserialize, Serialize};

use super::Shell;
use pf_core::MessageVm;
use pf_proto::{Ms, MsgId};

/// The Saved list's length (as today).
const MAX: usize = 50;

/// A saved message: enough to list it and jump back to it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct SavedMsg {
    pub channel: String,
    pub id: MsgId,
    pub name: String,
    pub text: String,
    pub ts: Ms,
}

impl Shell {
    pub(super) fn load_saved(settings: &std::path::Path) -> Vec<SavedMsg> {
        std::fs::read_to_string(settings.join("saved.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub(super) fn is_saved(&self, m: &MessageVm) -> bool {
        let channel = self.chat.channels.get(self.channel).map(|c| c.name.as_str());
        self.saved_msgs
            .iter()
            .any(|s| Some(s.channel.as_str()) == channel && Some(&s.id) == m.id.as_ref())
    }

    /// Save for later, or Remove from Saved.
    pub(super) fn toggle_saved(&mut self, channel: &str, m: &MessageVm) {
        let Some(id) = m.id.clone() else { return };
        let had = self.saved_msgs.len();
        self.saved_msgs.retain(|s| !(s.channel == channel && s.id == id));
        if self.saved_msgs.len() == had {
            if had >= MAX {
                self.notice = Some(format!("Saved holds {MAX} messages: remove one first."));
                return;
            }
            self.saved_msgs.insert(
                0,
                SavedMsg {
                    channel: channel.to_owned(),
                    id,
                    name: m.name.clone(),
                    text: pf_core::chat::tools::quote_text(&m.text),
                    ts: m.ts.clone(),
                },
            );
        }
        let file = self.settings.join("saved.json");
        if let Err(e) = serde_json::to_string(&self.saved_msgs).map(|s| std::fs::write(file, s)) {
            tracing::warn!("saving Saved: {e}");
        }
    }
}
