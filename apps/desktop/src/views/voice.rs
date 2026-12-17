//! Voice: the speaking feed from the calls. The voice channels, the dock and the call itself are `call_view`'s (#1011); Mute
//! friends' instruments and Audio quality are in User settings' App section.
use std::collections::BTreeSet;

use gpui::Context;
use pf_proto::MemberId;

use super::Shell;

impl Shell {
    pub(super) fn set_speaking(&mut self, v: BTreeSet<MemberId>, cx: &mut Context<Self>) {
        self.voice_ui.feed.speaking = v;
        cx.notify();
    }
}
