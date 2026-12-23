//! Voice: the speaking feed and the links from the calls. The voice channels, the dock and the call itself are `call_view`'s
//! (#1011); Mute friends' instruments and Audio quality are in User settings' App section.
use std::collections::{BTreeMap, BTreeSet};

use gpui::Context;
use pf_proto::MemberId;

use super::Shell;
use super::call_model::log_delays;
use super::ears::Track;

impl Shell {
    pub(super) fn set_speaking(&mut self, v: BTreeSet<MemberId>, cx: &mut Context<Self>) {
        self.voice_ui.feed.speaking = v;
        cx.notify();
    }

    /// Smoke only: these people speak, for pictures of the ring with no media peer.
    #[cfg(feature = "smoke")]
    pub(super) fn test_speak(&mut self, who: &[&str], cx: &mut Context<Self>) {
        let people = self.voice_people();
        let found = people.members.iter().filter(|m| who.contains(&m.name.as_str()));
        let ids = found.map(|m| people.call_id(&m.id).clone()).collect();
        self.set_speaking(ids, cx);
    }

    /// 30 times a second: only the open popover redraws; the rest of the window only when someone starts or stops
    /// sending an instrument.
    pub(super) fn set_levels(&mut self, v: crate::call::FriendLevels, cx: &mut Context<Self>) {
        let instruments: BTreeSet<MemberId> = (v.keys())
            .filter(|k| k.1 == Track::Instrument)
            .map(|k| k.0.clone())
            .collect();
        let feed = &mut self.voice_ui.feed;
        feed.levels = v;
        if feed.instruments != instruments {
            feed.instruments = instruments;
            cx.notify();
        }
        self.meter_ears(cx);
    }

    pub(super) fn set_links(&mut self, v: BTreeMap<MemberId, pf_rtc::Link>, cx: &mut Context<Self>) {
        let feed = &mut self.voice_ui.feed;
        feed.links = v.into_iter().map(|(id, l)| (id, l.into())).collect();
        log_delays(feed, super::people::now_ms());
        cx.notify();
    }
}
