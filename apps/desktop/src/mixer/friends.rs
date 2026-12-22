//! The mixer's Friends view (My ears): where friends play (the output pair), Mute instr. and Deafen in one row, then
//! a strip per friend in your call with their Voice and Instrument faders and Mutes.

use std::time::Instant;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, Window, div, px, rgb,
};
use pf_core::people::color_of;
use pf_core::{CallVm, Command, MixerCommand, MixerVm, PeopleVm, PersonVm};
use pf_proto::Voice;
use tokio::sync::{mpsc, watch};

use super::meter::{Meter, SILENT_DB};
use super::{AMBER, MixerWindow, face, lamp, look, picked_chip, sends, strip, take_locked};
use crate::call::FriendLevels;
use crate::palette::pal;
use crate::views::call_model::CallFeed;
use crate::views::ears::{Track, ears_vm, with_db, with_mute_toggled};
use crate::widgets::a11y::FocusRule;
use crate::widgets::fader::{Travel, fader, scale};

/// What the Friends view needs of the app: who is here, our call, and where My ears changes go.
#[derive(Clone)]
pub struct FriendsLink {
    /// To the Store: My ears, Mute instr., Deafen.
    pub commands: mpsc::UnboundedSender<Command>,
    /// Who is here, with each friend's My ears.
    pub people: watch::Receiver<pf_core::PeopleVm>,
    /// Our call: the channel, Mute and Deafen, Mute instr.
    pub room: watch::Receiver<pf_core::RoomVm>,
    /// Friends' meters, in dB before our fader; an Instrument key: that friend sends one.
    pub levels: watch::Receiver<FriendLevels>,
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

    /// The Friends view: a strip per friend in your call, and "You hear" pinned where Inputs has "To call".
    pub(crate) fn render_friends(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (call, people) = (&self.friends.call, &self.friends.people);
        let compact = strip::compact(window);
        let here: Vec<_> = match &call.voice {
            Some(ch) => (people.members.iter())
                .filter(|p| !p.is_me && p.voice == Voice::In(ch.clone()))
                .collect(),
            None => vec![],
        };
        let strips: Vec<_> = here
            .into_iter()
            .map(|p| self.friend_strip(p, compact, window, cx))
            .collect();
        let empty = strips.is_empty().then(|| {
            let text = if call.voice.is_some() {
                "Nobody else is in your voice channel yet"
            } else {
                "Join a voice channel: each friend there gets a strip here, only for you"
            };
            div().p_2().text_color(rgb(pal().muted)).child(text)
        });
        let lane = super::lane(compact)
            .overflow_x_scroll()
            .children(strips)
            .children(empty);
        super::console(
            false,
            compact,
            crate::widgets::scroll("lane-bar", lane),
            self.you_hear(compact, cx),
        )
    }

    /// A friend's strip: Voice, and Instrument beside it while they send one.
    #[allow(clippy::too_many_lines)] // one strip's element tree, top to bottom
    fn friend_strip(&self, p: &PersonVm, compact: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let full = !compact;
        let color = color_of(&p.name);
        let sends_instrument = self.friend_meters.contains_key(&(p.id.clone(), Track::Instrument));
        let feed = CallFeed {
            instruments: sends_instrument.then(|| p.id.clone()).into_iter().collect(),
            instruments_off: self.friends.call.instruments_off,
            ..CallFeed::default()
        };
        let faders = ears_vm(&self.friends.people, &feed, &p.id, 0).map_or_else(Vec::new, |vm| vm.faders);
        let channels = if sends_instrument { 2. } else { 1. };
        let zoom = strip::zoom(window);
        let width = zoom * if full { strip::WIDTH } else { strip::COMPACT_W };
        let height = self.fader_height(window);
        // the inputs' scale, so 0 dB is at the same height on both tabs; a friend's volume stops at 0 dB
        let travel = Travel {
            top: self
                .vm
                .strips
                .iter()
                .map(|s| f64::from(s.fader_max_db))
                .fold(6., f64::max),
            limit: 0.,
        };
        let now = Instant::now();
        let silent = Meter::default();
        let (mut titles, mut peaks, mut zone, mut values, mut mutes) = (
            strip::pan_row().gap_0(),
            div().flex().flex_none(),
            strip::fader_zone(look::FADER_YIELDS, height).gap_0(),
            div().flex(),
            div().flex(),
        );
        for f in &faders {
            let (track, ears, name) = (f.track, p.ears, p.name.clone());
            let key = (p.id.clone(), track);
            let meter = self.friend_meters.get(&key).unwrap_or(&silent);
            let what = if track == Track::Voice { "voice" } else { "instrument" };
            let id = format!("friend-{}-{what}", p.id.0);
            let part = |part: &str| gpui::ElementId::Name(format!("{id}-{part}").into());
            let column = || div().flex_1().flex().justify_center();
            titles = titles.child(
                column()
                    .text_size(gpui::rems(11. / 16.))
                    .text_color(rgb(pal().muted))
                    .child(f.title),
            );
            let k = key.clone();
            peaks = peaks.child(div().flex_1().flex().child(
                strip::peak_readout(part("peak"), &format!("{} {what}", p.name), meter).on_click(cx.listener(
                    move |m, _, _, cx| {
                        if let Some(meter) = m.friend_meters.get_mut(&k) {
                            meter.max_db = SILENT_DB;
                        }
                        cx.notify();
                    },
                )),
            ));
            let this = cx.weak_entity();
            let n = name.clone();
            zone = zone.child(
                div()
                    .flex_1()
                    .flex()
                    .justify_center()
                    .gap(px(look::FADER_GAP))
                    // silenced by Mute instr.: dimmed, as a lone input's fader is
                    .when(f.off, |d| d.opacity(0.4))
                    .child(fader(
                        part("fader"),
                        &f.label,
                        f64::from(f.db),
                        travel,
                        &f.value,
                        None,
                        color,
                        move |db, _, cx| {
                            let ears = with_db(ears, track, db as f32);
                            this.update(cx, |m, _| {
                                m.to_core(Command::SetEars { name: n.clone(), ears });
                            })
                            .ok();
                        },
                        window,
                        cx,
                    ))
                    .child(scale(travel))
                    .child(look::meter(
                        part("meter"),
                        format!("{} {what} level", p.name),
                        meter.now_db,
                        meter.held_db,
                        meter.clipping(now),
                        travel.top,
                        look::METER_W,
                        height,
                    )),
            );
            values = values.child(strip::fader_value(f.value.clone()));
            let ears = with_mute_toggled(p.ears, track);
            let mute = lamp(part("mute"), f.mute_label.clone(), "Mute", f.muted, look::LED_AMBER).on_click(
                cx.listener(move |m, _, _, _| {
                    m.to_core(Command::SetEars {
                        name: name.clone(),
                        ears,
                    });
                }),
            );
            mutes = mutes.child(div().flex_1().flex().px(gpui::rems(1. / 16.)).child(mute));
        }
        let head = div()
            .flex()
            .items_center()
            .gap_1()
            .child(crate::views::people::avatar(&p.name, p.pic.as_deref(), None, 18.))
            .child(strip::head_name(div()).child(p.name.clone()));
        let mut foot = strip::foot(full).child(values).child(mutes);
        if full {
            foot = foot
                .child(div().h(px(look::LAMP_H)).flex_none())
                .child(strip::plate(p.name.clone(), color));
        }
        let selector = format!("friend-{}", p.name);
        strip::frame(gpui::ElementId::Name(format!("friend-{}", p.id.0).into()), color)
            .role(Role::Group)
            .aria_label(format!("{}, only for you", p.name))
            .debug_selector(move || selector)
            .flex_basis(px(width * channels))
            .max_w(px(if full {
                zoom * strip::WIDEST * channels
            } else {
                width * channels
            }))
            .flex_grow(channels)
            .child(head)
            .child(div().flex_1())
            .child(titles)
            .child(peaks)
            .child(zone)
            .child(foot)
            .into_any_element()
    }

    /// "You hear", in the frame of "To call": which device and pair friends play on, Mute instruments and Deafen.
    fn you_hear(&self, compact: bool, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let call = &self.friends.call;
        let (muted, deafened, off) = (call.muted, call.deafened, call.instruments_off);
        let this = cx.weak_entity();
        let group = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .role(Role::RadioGroup)
                .aria_label(label)
                .flex()
                .flex_col()
                .gap(gpui::rems(1. / 16.))
        };
        let note = |text: &str, color: u32| {
            div()
                .text_size(gpui::rems(11. / 16.))
                .text_color(rgb(color))
                .child(text.to_owned())
        };
        let choice_text = |text: String| {
            div()
                .w_full()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(text)
        };
        let outputs = group("outputs", "Where you hear friends").children(self.vm.outputs.iter().map(|o| {
            let first = o.channel.unwrap_or(0);
            let pair = radio(
                ("output", usize::from(first)),
                format!("Hear friends on {}", o.text),
                o.picked,
            )
            .child(choice_text(o.text.clone()));
            // only another device's pair waits for the take (pf-core `changes_a_take`)
            let elsewhere = self.vm.output_devices.iter().any(|d| d.picked && !d.id.is_empty());
            take_locked(
                pair,
                self.vm.taking && elsewhere,
                sends(&this, MixerCommand::Output(first)),
            )
        }));
        // which device friends play on: the strips' own or another (an input-only device has none of its own)
        let choice = self.vm.output_devices.len() > 1 || self.vm.output_devices.iter().any(|d| !d.id.is_empty());
        let devices = group("output-devices", "Which device you hear friends on").children(
            self.vm.output_devices.iter().enumerate().map(|(i, d)| {
                let pick = Some(d.id.clone()).filter(|id| !id.is_empty());
                take_locked(
                    radio(("output-device", i), d.label.clone(), d.picked).child(choice_text(d.name.clone())),
                    self.vm.taking,
                    sends(&this, MixerCommand::OutputDevice(pick)),
                )
            }),
        );
        // today's Hear on row: with a mic heard back (a DAW strip's cable is its own sound), the song bleeds in from speakers
        let wear = self.vm.strips.iter().any(|s| s.listen && !s.cable);
        let picks = div()
            .id("you-hear-on")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1()
            .child(note("Output", pal().muted))
            .when(choice, |d| d.child(devices))
            .child(outputs)
            .children(self.vm.output_problem.as_deref().map(|p| note(p, look::ink(AMBER))))
            .when(wear, |d| {
                d.child(
                    note(
                        "Wear headphones while you record: from speakers the song bleeds into the mic.",
                        pal().muted,
                    )
                    .id("wear-headphones")
                    .role(Role::Status),
                )
            });
        let instruments = lamp(
            "instruments-off",
            "Mute friends' instruments".into(),
            "Mute instr.",
            off,
            look::LED_AMBER,
        )
        .flex_none()
        .on_click(cx.listener(move |m, _, _, _| m.to_core(Command::SetInstrumentsOff(!off))));
        let deafen = lamp("deafen", "Deafen".into(), "Deafen", deafened, look::LED_AMBER)
            .flex_none()
            .on_click(cx.listener(move |m, _, _, _| {
                m.to_core(Command::SetMic {
                    muted,
                    deafened: !deafened,
                });
            }));
        super::pinned("you-hear", "You hear", compact, (look::LED_LISTEN, look::LED_LISTEN))
            .child(crate::widgets::scroll("you-hear-bar", picks))
            .child(super::pinned_foot(compact).child(instruments).child(deafen))
    }

    /// Inputs and Friends, as tabs (← → move between them).
    pub(crate) fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tab = |id: &'static str, text: &'static str, on: bool| {
            picked_chip(id, text.into(), text.into(), on)
                .role(Role::Tab)
                .aria_selected(on)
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
    let radio = div()
        .id(id)
        .role(Role::RadioButton)
        .aria_label(label)
        .aria_toggled(if picked {
            accesskit::Toggled::True
        } else {
            accesskit::Toggled::False
        })
        .focusable()
        .tab_stop(true);
    // a column of picks: each one the column's width
    face(radio, picked).w_full()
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
            levels: watch::channel(FriendLevels::new()).1,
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
            levels: watch::channel(FriendLevels::new()).1,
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
