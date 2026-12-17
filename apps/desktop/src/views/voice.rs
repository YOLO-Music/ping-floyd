//! Voice: the speaking feed and the links from the calls. The voice channels, the dock and the call itself are `call_view`'s
//! (#1011); Mute friends' instruments and Audio quality are in User settings' App section.
use std::collections::{BTreeMap, BTreeSet};

use gpui::Context;
use pf_proto::MemberId;

use super::Shell;
use super::call_model::log_delays;

impl Shell {
    pub(super) fn set_speaking(&mut self, v: BTreeSet<MemberId>, cx: &mut Context<Self>) {
        self.voice_ui.feed.speaking = v;
        cx.notify();
    }

    pub(super) fn set_links(&mut self, v: BTreeMap<MemberId, pf_rtc::Link>, cx: &mut Context<Self>) {
        let feed = &mut self.voice_ui.feed;
        feed.links = v.into_iter().map(|(id, l)| (id, l.into())).collect();
        log_delays(feed, super::call_view::now_ms());
        cx.notify();
    }
}
