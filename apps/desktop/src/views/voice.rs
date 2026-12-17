//! Voice: the speaking feed from the calls, and the call settings that have no home of their own yet (Mute friends'
//! instruments, Audio quality). The voice channels, the dock and the call itself are `call_view`'s (#1011).
use std::collections::{BTreeMap, BTreeSet};

use gpui::{
    Context, ElementId, InteractiveElement, IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement,
    Styled, div, rgb,
};
use pf_core::{AudioQuality, Command};
use pf_proto::MemberId;

use super::Shell;
use super::call_model::log_delays;

/// A labelled button with a name made at run time (a channel's, a person's).
fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    pressed: Option<bool>,
) -> gpui::Stateful<gpui::Div> {
    let label = label.into();
    let mut b = div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .focusable()
        .tab_stop(true)
        .px_3()
        .py_1()
        .bg(rgb(if pressed == Some(true) {
            0x00f3_8ba8
        } else {
            0x0089_b4fa
        }))
        .text_color(rgb(0x001e_1e2e));
    if let Some(on) = pressed {
        b = b.aria_toggled(on.into());
    }
    b.child(label)
}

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

    /// In voice: Mute friends' instruments and Audio quality.
    /// shortcut: placeholders until the mixer (#957, "Mute instr.") and User settings' Voice and audio (#978) show them
    pub(super) fn render_voice_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let call = self.room.call.clone();
        let mut bar = div().flex().flex_col().gap_1();
        if call.voice.is_none() {
            return bar;
        }
        let t = cx.weak_entity();
        let off = call.instruments_off;
        bar = bar.child(
            button("instruments-off", "Mute friends' instruments", Some(off)).on_click(move |_, _, cx| {
                t.update(cx, |s, _| s.send_command(Command::SetInstrumentsOff(!off)))
                    .ok();
            }),
        );
        let mut quality = div().flex().flex_col().gap_1().child("Audio quality");
        for (id, label, q) in [
            ("quality-max", "Max", AudioQuality::Max),
            ("quality-high", "High", AudioQuality::High),
            ("quality-saver", "Data saver", AudioQuality::DataSaver),
        ] {
            let t = cx.weak_entity();
            quality = quality.child(button(id, label, Some(call.quality == q)).on_click(move |_, _, cx| {
                t.update(cx, |s, _| s.send_command(Command::SetAudioQuality(q))).ok();
            }));
        }
        bar.child(quality)
    }
}
