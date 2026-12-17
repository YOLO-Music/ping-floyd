//! Voice: the voice channels and the voice bar (join, Mute, Deafen, Leave, Audio quality) in the sidebar, and
//! the call grid: a tile per person in our voice channel, its ring lit while they talk. No video or share yet.
use std::collections::BTreeSet;

use gpui::{
    Context, ElementId, InteractiveElement, IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement,
    Styled, div, px, rgb,
};
use pf_core::{AudioQuality, Command};
use pf_proto::{MemberId, Voice};

use super::{PANEL, Shell};

/// The speaking ring's green.
const RING: u32 = 0x00a6_e3a1;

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
        self.voice_ui.feed.speaking.clone_from(&v);
        self.speaking = v;
        cx.notify();
    }

    pub(super) fn set_connected(&mut self, v: BTreeSet<MemberId>, cx: &mut Context<Self>) {
        self.voice_ui.feed.connected = v;
        cx.notify();
    }

    /// The sidebar's voice part: each voice channel to join, and in voice the voice bar.
    pub(super) fn render_voice_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let call = self.room.call.clone();
        let mut bar = div().flex().flex_col().gap_1().child("Voice");
        for (i, name) in self.room.voice_channels.iter().enumerate() {
            let here = call.voice.as_deref() == Some(name);
            let t = cx.weak_entity();
            let channel = name.clone();
            let label = if here {
                format!("🔊 {name} (connected)")
            } else {
                format!("🔊 {name}")
            };
            bar = bar.child(button(("voice", i), label, None).on_click(move |_, _, cx| {
                t.update(cx, |s, _| s.send_command(Command::SetVoice(Some(channel.clone()))))
                    .ok();
            }));
        }
        if call.voice.is_none() {
            return bar;
        }
        let mic = |muted: bool, deafened: bool| {
            move |s: &mut Self, _: &mut Context<Self>| {
                s.send_command(Command::SetMic { muted, deafened });
            }
        };
        let (muted, deafened) = (call.muted, call.deafened);
        let t = cx.weak_entity();
        let toggle_mute = mic(!muted, deafened && !muted); // unmuting also undeafens, as today
        bar = bar.child(
            button("mute", if muted { "Unmute" } else { "Mute" }, Some(muted)).on_click(move |_, _, cx| {
                t.update(cx, |s, cx| toggle_mute(s, cx)).ok();
            }),
        );
        let t = cx.weak_entity();
        let toggle_deafen = mic(muted, !deafened);
        bar = bar.child(
            button("deafen", if deafened { "Undeafen" } else { "Deafen" }, Some(deafened)).on_click(move |_, _, cx| {
                t.update(cx, |s, cx| toggle_deafen(s, cx)).ok();
            }),
        );
        let t = cx.weak_entity();
        bar = bar.child(button("leave-voice", "Leave voice", None).on_click(move |_, _, cx| {
            t.update(cx, |s, _| s.send_command(Command::SetVoice(None))).ok();
        }));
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

    /// The call grid: a tile per person in our voice channel (us first), named, with Muted or Deafened, and a
    /// ring while they talk. `None` out of voice.
    pub(super) fn render_call_grid(&self) -> Option<impl IntoElement + use<>> {
        let channel = self.room.call.voice.clone()?;
        let mut grid = div()
            .id("call-grid")
            .role(Role::Group)
            .aria_label("Call")
            .flex()
            .flex_wrap()
            .gap_2()
            .p_2();
        let mut people: Vec<_> = (self.people.members.iter())
            .filter(|p| p.voice == Voice::In(channel.clone()))
            .collect();
        people.sort_by_key(|p| !p.is_me);
        for p in people {
            let talking = self.speaking.contains(&p.id);
            let state = match (p.deafened, p.muted) {
                (true, _) => " · Deafened",
                (false, true) => " · Muted",
                _ => "",
            };
            let you = if p.is_me { " (you)" } else { "" };
            let label = format!("{}{you}{state}{}", p.name, if talking { " · talking" } else { "" });
            grid = grid.child(
                div()
                    .id(("tile", p.id.0 as usize))
                    .role(Role::Group)
                    .aria_label(SharedString::from(label))
                    .w(px(160.))
                    .h(px(90.))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .items_center()
                    .bg(rgb(PANEL))
                    .border_2()
                    .border_color(rgb(if talking { RING } else { PANEL }))
                    .child(format!("{}{you}", p.name))
                    .child(state.trim_start_matches(" · ").to_string()),
            );
        }
        Some(grid)
    }
}
