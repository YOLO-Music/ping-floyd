//! The mixer's Friends view (My ears): where friends play (the output pair), Mute instr. and Deafen in one row, then
//! a strip per friend in your call with their Voice and Instrument faders and Mutes.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Role, StatefulInteractiveElement as _,
    Styled as _, Window, div, px, rgb,
};
use pf_core::{CallVm, Command, MixerCommand, MixerVm, PeopleVm};
use pf_proto::Voice;
use tokio::sync::{mpsc, watch};

use super::{AMBER, BLUE, LIT, MixerWindow, chip, lamp, sends};
use crate::palette::pal;
use crate::views::call_model::{CallAction, CallFeed};
use crate::views::call_view::OnAction;
use crate::views::ears::{ears_vm, fader_row};
use crate::widgets::a11y::FocusRule;

/// What the Friends view needs of the app: who is here, our call, and where My ears changes go.
#[derive(Clone)]
pub struct FriendsLink {
    /// To the Store: My ears, Mute instr., Deafen.
    pub commands: mpsc::UnboundedSender<Command>,
    /// Who is here, with each friend's My ears.
    pub people: watch::Receiver<pf_core::PeopleVm>,
    /// Our call: the channel, Mute and Deafen, Mute instr.
    pub room: watch::Receiver<pf_core::RoomVm>,
}

/// The view's live copy of the room.
#[derive(Default)]
pub(crate) struct Friends {
    pub people: PeopleVm,
    pub call: CallVm,
}

/// Carries a lone strip's own Mute to the voice channel's (parity "A lone plain input"): mutes the channel you're
/// in, and only once it is muted lets the strip's Mute go. Also tells the mixer about Deafen, which silences Hear and
/// Solo. Runs for the app's life, the mixer open or not.
pub async fn carry_mute(
    mut vm: watch::Receiver<MixerVm>,
    mut friends: FriendsLink,
    mixer: mpsc::UnboundedSender<MixerCommand>,
) {
    let mut deaf = false;
    loop {
        let asked = vm.borrow_and_update().mute_the_call;
        let call = friends.room.borrow_and_update().call.clone();
        if call.deafened != deaf {
            deaf = call.deafened;
            let _ = mixer.send(MixerCommand::Deafened(deaf));
        }
        if asked && call.voice.is_some() {
            // sent even when already muted: a take's Mute would be undone at its end, this one is yours
            let (muted, deafened) = (true, call.deafened);
            let _ = friends.commands.send(Command::SetMic { muted, deafened });
            if call.muted {
                let _ = mixer.send(MixerCommand::CallMuted);
            }
        }
        let changed = tokio::select! {
            r = vm.changed() => r,
            r = friends.room.changed() => r,
        };
        if changed.is_err() {
            break;
        }
    }
}

impl MixerWindow {
    /// Follows who is here and our call while the window is open.
    pub(crate) fn follow_friends(link: &FriendsLink, cx: &mut Context<Self>) {
        let (mut people, mut room) = (link.people.clone(), link.room.clone());
        cx.spawn(async move |this, cx| {
            loop {
                let p = people.borrow_and_update().clone();
                let c = room.borrow_and_update().call.clone();
                let alive = this.update(cx, |m, cx| {
                    m.friends = Friends { people: p, call: c };
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
                tokio::select! {
                    r = people.changed() => if r.is_err() { break },
                    r = room.changed() => if r.is_err() { break },
                }
            }
        })
        .detach();
    }

    fn to_core(&self, c: Command) {
        let _ = self.link.commands.send(c); // the Store runs until quit
    }

    /// The call's Mute: To call's lamp, and a lone plain input's.
    pub(crate) fn toggle_call_mute(&mut self) {
        self.to_core(self.friends.call.toggle_mute());
    }

    /// The top row: where friends play, Mute instr. and Deafen.
    fn friends_row(&self, cx: &mut Context<Self>) -> gpui::Div {
        let call = &self.friends.call;
        let this = cx.weak_entity();
        let group = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .role(Role::RadioGroup)
                .aria_label(label)
                .flex()
                .flex_wrap()
                .gap(gpui::rems(1. / 16.))
        };
        let outputs = group("outputs", "Where you hear friends").children(self.vm.outputs.iter().map(|o| {
            let first = o.channel.unwrap_or(0);
            radio(
                ("output", usize::from(first)),
                format!("Hear friends on {}", o.text),
                o.picked,
            )
            .child(o.text.clone())
            .on_click(sends(&this, MixerCommand::Output(first)))
        }));
        // which device friends play on: the strips' own or another (an input-only device has none of its own)
        let devices = group("output-devices", "Which device you hear friends on").children(
            self.vm.output_devices.iter().enumerate().map(|(i, d)| {
                let pick = Some(d.id.clone()).filter(|id| !id.is_empty());
                radio(("output-device", i), d.label.clone(), d.picked)
                    .child(d.name.clone())
                    .on_click(sends(&this, MixerCommand::OutputDevice(pick)))
            }),
        );
        let problem = self.vm.output_problem.clone();
        // today's Hear on row: with a mic heard back (a DAW strip's cable is its own sound), the song bleeds in from speakers
        let wear = self.vm.strips.iter().any(|s| s.listen && !s.cable);
        let (muted, deafened, off) = (call.muted, call.deafened, call.instruments_off);
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(div().text_color(rgb(pal().muted)).child("Output"))
            .when(
                self.vm.output_devices.len() > 1 || self.vm.output_devices.iter().any(|d| !d.id.is_empty()),
                |d| d.child(devices),
            )
            .child(outputs)
            .children(problem.map(|p| div().text_color(rgb(AMBER)).child(p)))
            .when(wear, |d| {
                d.child(
                    div()
                        .id("wear-headphones")
                        .role(Role::Status)
                        .text_size(gpui::rems(12. / 16.))
                        .text_color(rgb(pal().muted))
                        .child("Wear headphones while you record: from speakers the song bleeds into the mic."),
                )
            })
            .child(
                lamp(
                    "instruments-off",
                    "Mute friends' instruments".into(),
                    "Mute instr.",
                    off,
                    LIT,
                )
                .flex_none()
                .px_2()
                .on_click(cx.listener(move |m, _, _, _| m.to_core(Command::SetInstrumentsOff(!off)))),
            )
            .child(
                lamp("deafen", "Deafen".into(), "Deafen", deafened, LIT)
                    .flex_none()
                    .px_2()
                    .on_click(cx.listener(move |m, _, _, _| {
                        m.to_core(Command::SetMic {
                            muted,
                            deafened: !deafened,
                        });
                    })),
            )
    }

    /// The Friends view.
    pub(crate) fn render_friends(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (call, people) = (&self.friends.call, &self.friends.people);
        let view = div()
            .id("friends")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .child(self.friends_row(cx));
        let here: Vec<_> = match &call.voice {
            Some(ch) => (people.members.iter())
                .filter(|p| !p.is_me && p.voice == Voice::In(ch.clone()))
                .collect(),
            None => vec![],
        };
        if here.is_empty() {
            let text = if call.voice.is_some() {
                "Nobody else is in your voice channel yet"
            } else {
                "Join a voice channel: each friend there gets a strip here, only for you"
            };
            return view.child(div().text_color(rgb(pal().muted)).child(text));
        }
        // shortcut: both faders always and no meters; the call's feed (who sends an instrument, their levels) lives
        // in the main window's call view, and comes here with ADR-026's meter feed
        let feed = CallFeed {
            instruments: here.iter().map(|p| p.id.clone()).collect(),
            instruments_off: call.instruments_off,
            ..CallFeed::default()
        };
        let link = self.link.commands.clone();
        let on: OnAction = Rc::new(move |a: CallAction, _, _| {
            if let Some(c) = a.command() {
                let _ = link.send(c);
            }
        });
        let mut strips = div().flex().flex_wrap().gap_2();
        for p in here {
            let Some(vm) = ears_vm(people, &feed, &p.id, 0) else {
                continue;
            };
            let mut strip = div()
                .id(gpui::ElementId::Name(format!("friend-{}", p.id.0).into()))
                .role(Role::Group)
                .aria_label(format!("{}, only for you", vm.name))
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .w(gpui::rems(232. / 16.))
                .bg(rgb(pal().panel))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .size(gpui::rems(22. / 16.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(rgb(vm.color))
                                .text_color(rgb(pf_core::people::ink_on(vm.color)))
                                .child(vm.initial.clone()),
                        )
                        .child(vm.name.clone()),
                );
            for f in &vm.faders {
                let key = format!("mixer-{}", p.id.0); // one id per friend's fader
                strip = strip.child(fader_row(&key, f, &vm.name, vm.ears, None, &on, window, cx));
            }
            strips = strips.child(strip);
        }
        view.child(strips)
    }

    /// Inputs and Friends, as tabs (← → move between them).
    pub(crate) fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tab = |id: &'static str, text: &'static str, on: bool| {
            chip(id, text.into(), text.into())
                .role(Role::Tab)
                .aria_selected(on)
                .bg(rgb(if on { BLUE } else { pal().row }))
                .text_color(rgb(if on { pal().bg } else { pal().text }))
        };
        let friends = self.friends_view;
        div()
            .id("views")
            .role(Role::TabList)
            .aria_label("Mixer views")
            .flex()
            .gap(gpui::rems(1. / 16.))
            .on_key_down(
                cx.listener(|m, e: &gpui::KeyDownEvent, _, cx| match e.keystroke.key.as_str() {
                    "left" => m.show_friends(false, cx),
                    "right" => m.show_friends(true, cx),
                    _ => {}
                }),
            )
            .child(
                tab("view-inputs", "Inputs", !friends).on_click(cx.listener(|m, _, _, cx| m.show_friends(false, cx))),
            )
            .child(
                tab("view-friends", "Friends", friends).on_click(cx.listener(|m, _, _, cx| m.show_friends(true, cx))),
            )
    }

    /// Switches the view and remembers it; leaving Inputs closes a strip's popover.
    fn show_friends(&mut self, on: bool, cx: &mut Context<Self>) {
        use pf_core::Storage as _;
        if on {
            self.open = None;
            self.adding = false;
            self.name = None;
            // the popover's opener is gone with the Inputs view: the focus stays on the tab (Scenes stays open)
            self.shown = (None, false, self.scenes.is_some());
            self.focus = FocusRule::new(cx);
            self.adding_focus = FocusRule::new(cx);
        }
        self.friends_view = on;
        self.saved.set(VIEW, if on { "friends" } else { "inputs" });
        cx.notify();
    }
}

/// The key the shown view is remembered under.
pub(crate) const VIEW: &str = "mixerView";

/// One chip of a radio group, lit when picked.
fn radio(id: impl Into<gpui::ElementId>, label: String, picked: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::RadioButton)
        .aria_label(label)
        .aria_toggled(if picked {
            accesskit::Toggled::True
        } else {
            accesskit::Toggled::False
        })
        .focusable()
        .tab_stop(true)
        .px_2()
        .h(gpui::rems(22. / 16.))
        .flex()
        .items_center()
        .text_size(gpui::rems(11. / 16.))
        .bg(rgb(if picked { BLUE } else { pal().row }))
        .text_color(rgb(if picked { pal().bg } else { pal().text }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_carried_mute_mutes_the_channel_before_the_strip_lets_go() {
        let (vm, vm_rx) = watch::channel(MixerVm::default());
        let (room, room_rx) = watch::channel(pf_core::RoomVm::default());
        let (commands, mut to_store) = mpsc::unbounded_channel();
        let (mixer, mut to_mixer) = mpsc::unbounded_channel();
        let friends = FriendsLink {
            commands,
            people: watch::channel(PeopleVm::default()).1,
            room: room_rx,
        };
        tokio::spawn(carry_mute(vm_rx, friends, mixer));
        vm.send_modify(|v| v.mute_the_call = true);
        tokio::task::yield_now().await;
        assert!(
            to_store.try_recv().is_err() && to_mixer.try_recv().is_err(),
            "out of voice it waits"
        );
        room.send_modify(|r| r.call.voice = Some("general".into()));
        let asked = to_store.recv().await.unwrap();
        assert!(matches!(
            asked,
            Command::SetMic {
                muted: true,
                deafened: false
            }
        ));
        assert!(to_mixer.try_recv().is_err(), "not before the channel is muted");
        room.send_modify(|r| r.call.muted = true);
        assert_eq!(to_mixer.recv().await, Some(MixerCommand::CallMuted));
    }

    /// Already muted (a take did it, or joining voice mid-take): the strip's Mute still becomes yours, or the take's
    /// end would unmute.
    #[tokio::test]
    async fn a_carried_mute_is_sent_to_a_channel_that_is_already_muted() {
        let (vm, vm_rx) = watch::channel(MixerVm::default());
        let (room, room_rx) = watch::channel(pf_core::RoomVm::default());
        let (commands, mut to_store) = mpsc::unbounded_channel();
        let (mixer, mut to_mixer) = mpsc::unbounded_channel();
        let friends = FriendsLink {
            commands,
            people: watch::channel(PeopleVm::default()).1,
            room: room_rx,
        };
        room.send_modify(|r| (r.call.voice, r.call.muted) = (Some("general".into()), true));
        tokio::spawn(carry_mute(vm_rx, friends, mixer));
        vm.send_modify(|v| v.mute_the_call = true); // the other strip went, leaving a muted mic
        assert!(matches!(
            to_store.recv().await,
            Some(Command::SetMic { muted: true, .. })
        ));
        assert_eq!(to_mixer.recv().await, Some(MixerCommand::CallMuted));
        room.send_modify(|r| r.call.deafened = true);
        loop {
            if to_mixer.recv().await == Some(MixerCommand::Deafened(true)) {
                break;
            }
        }
    }
}
