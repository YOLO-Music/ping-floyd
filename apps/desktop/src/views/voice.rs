//! Who is talking. The voice channels and the voice panel are drawn by `call_view` and `frame.rs`; the call by `call_view`.
use std::collections::BTreeSet;

use gpui::Context;
use pf_proto::MemberId;

use super::Shell;

impl Shell {
    pub(super) fn set_speaking(&mut self, v: BTreeSet<MemberId>, cx: &mut Context<Self>) {
        self.speaking = v;
        cx.notify();
    }
}
