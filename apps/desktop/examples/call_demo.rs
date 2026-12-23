//! The voice UI on a fake roster (#1011): the sidebar's voice list and the call view with its tiles and dock.
//! Also bob's quick popover (click a tile; `--popover` opens it at start) and the voice part of his person card.
//! No room, no calls and no sound: the buttons change the fake roster only. `--alone` starts with nobody else here.
#![allow(missing_docs)]
use std::rc::Rc;

use gpui::{
    Bounds, Context, Entity, IntoElement, ParentElement, Pixels, Point, Render, Styled, Window, WindowBounds,
    WindowOptions, div, point, prelude::*, px, rgb, size,
};
use gpui_platform::application;
use pf_core::{PeopleVm, PersonVm};
use pf_desktop::views::call_model::{CallAction, CallFeed, Link, Path, Ringing, call_screen, ring_vm, voice_list};
use pf_desktop::views::call_view::{self, Measured, OnAction, RingPop};
use pf_desktop::views::ears::{self, EarsPop, Track};
use pf_proto::{MemberId, Voice};

fn person(id: u32, name: &str, voice: Option<&str>) -> PersonVm {
    PersonVm {
        id: MemberId(id),
        name: name.into(),
        is_me: id == 1,
        admin: false,
        voice: voice.map_or(Voice::Out, |c| Voice::In(c.into())),
        muted: false,
        deafened: false,
        status: None,
        emoji: None,
        presence: None,
        activity: None,
        ghost: false,
        pic: None,
        profile: None,
        guest: false,
        devices: Vec::new(),
        who: None,
        lite: false,
        ears: pf_core::Ears::default(),
    }
}

fn link(rtt_ms: u32, loss: f32, path: Path) -> Link {
    Link {
        rtt_ms,
        buffer_ms: 14,
        loss,
        jitter_ms: 3.0,
        path: Some(path),
        connected: true,
        losing: false,
    }
}

struct Demo {
    people: PeopleVm,
    feed: CallFeed,
    channels: Vec<String>,
    measured: Measured,
    left: call_view::Left,
    open: Option<(MemberId, Point<Pixels>)>,
    pop: Entity<EarsPop>,
    ringing: Option<Ringing>,
    ring_pop: Entity<RingPop>,
}

impl Demo {
    fn act(&mut self, a: CallAction, at: Point<Pixels>) {
        let me = &mut self.people.members[0];
        match a {
            CallAction::SetMic { muted, deafened } => (me.muted, me.deafened) = (muted, deafened),
            CallAction::JoinVoice(c) | CallAction::TapVoice(c) => me.voice = Voice::In(c),
            CallAction::LeaveVoice => me.voice = Voice::Out,
            CallAction::OpenEars(id) => self.open = Some((id, at)),
            CallAction::CloseEars | CallAction::OpenProfile(_) => self.open = None,
            CallAction::SetEars { name, ears } => {
                if let Some(p) = self.people.members.iter_mut().find(|p| p.name == name) {
                    p.ears = ears;
                }
            }
            CallAction::RingJoin(c) => {
                me.voice = Voice::In(c);
                self.ringing = None;
            }
            CallAction::RingDecline => self.ringing = None,
            CallAction::AddVoice(c) => self.channels.push(c),
            CallAction::DeleteVoice(c) => self.channels.retain(|x| *x != c),
            // the shell's menus, dialog, clipboard, the room's ring and screen share: not in this demo
            CallAction::ChannelMenu(_)
            | CallAction::PersonMenu(_)
            | CallAction::CopyLink(_)
            | CallAction::RenameVoice(_)
            | CallAction::AskVoiceName
            | CallAction::Ring(_)
            | CallAction::Share(_)
            | CallAction::Camera(_)
            | CallAction::Mixer
            | CallAction::OutputMenu(_)
            | CallAction::More(_)
            | CallAction::Click(_)
            | CallAction::Soundboard => {}
        }
    }
}

impl Render for Demo {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let on: OnAction = Rc::new(move |a, w, cx| {
            let at = w.mouse_position();
            this.update(cx, |d, cx| {
                d.act(a, at);
                cx.notify();
            })
            .ok();
        });
        let list = voice_list(&self.channels, &self.people, &self.feed);
        let main = match call_screen(&self.people, &self.feed) {
            Some(s) => {
                let extras = call_view::Extras::default();
                call_view::call_area(&s, extras, &self.measured, &mut self.left, &on).into_any_element()
            }
            None => div()
                .p_4()
                .child("Out of voice: pick a voice channel.")
                .into_any_element(),
        };
        let bob = MemberId(2);
        let open = self.open.clone();
        let vm = open
            .as_ref()
            .and_then(|(id, _)| ears::ears_vm(&self.people, &self.feed, id, NOW));
        let on2 = on.clone();
        self.pop.update(cx, |p, cx| {
            p.vm = vm;
            p.at = open.map_or_else(Point::default, |(_, at)| at);
            p.on = Some(on2);
            cx.notify();
        });
        let ring = (self.ringing.as_ref()).and_then(|r| ring_vm(r, &self.people, &self.feed, NOW));
        let on3 = on.clone();
        self.ring_pop.update(cx, |p, cx| {
            p.vm = ring;
            p.on = Some(on3);
            cx.notify();
        });
        let card = ears::card_voice(&self.people, &self.feed, &bob, NOW).map(|c| {
            let d = div()
                .w(px(300.))
                .p_2()
                .flex()
                .flex_col()
                .gap_2()
                .bg(rgb(0x0031_3244))
                .child("bob's card: the voice part");
            let v = ears::draw_card_voice(&c, &bob, "bob", &on, window, cx);
            d.children(v.above).children(v.ring).children(v.volume)
        });
        div()
            .size_full()
            .flex()
            .bg(rgb(0x001e_1e2e))
            .text_color(rgb(0x00cd_d6f4))
            .text_size(px(14.))
            .child(
                div()
                    .w(px(240.))
                    .p_2()
                    .bg(rgb(0x0031_3244))
                    .child(call_view::voice_list(
                        &list,
                        true,
                        true,
                        &on,
                        None,
                        &std::collections::BTreeSet::default(),
                    )),
            )
            .child(div().flex_1().min_w(px(0.)).child(main))
            .children(card)
            .child(self.pop.clone())
            .child(self.ring_pop.clone())
    }
}

/// The fake clock: the delay samples end here.
const NOW: u64 = 1_000_000;

fn main() {
    let alone = std::env::args().any(|a| a == "--alone");
    let popover = std::env::args().any(|a| a == "--popover");
    // eve rings us into Studio
    let ringing = std::env::args().any(|a| a == "--ring").then(|| Ringing {
        from: MemberId(5),
        channel: "Studio".into(),
        since_ms: NOW,
    });
    let mut members = vec![person(1, "ann", Some("Lounge"))];
    if !alone {
        members.extend([
            person(2, "bob", Some("Lounge")),
            person(3, "cat", Some("Lounge")),
            person(4, "dan", Some("Lounge")),
            person(5, "eve", Some("Studio")),
            person(6, "fay", None),
        ]);
        members[2].muted = true;
        members[2].ears.muted = true;
        members[3].deafened = true;
    }
    let feed = CallFeed {
        speaking: [MemberId(2)].into(),
        links: [
            (MemberId(2), link(30, 0.0, Path::DirectHost)),
            (MemberId(3), link(130, 0.02, Path::Relayed)),
        ]
        .into(),
        instruments: [MemberId(2)].into(),
        // two minutes of bob, a sample every 2 s, wobbling around 45-75 ms
        delays: [(
            MemberId(2),
            (0..60u32)
                .map(|i| (NOW - u64::from(59 - i) * 2000, 45 + (i * 7) % 31))
                .collect(),
        )]
        .into(),
        levels: [
            ((MemberId(2), Track::Voice), -12.0),
            ((MemberId(2), Track::Instrument), -20.0),
        ]
        .into(),
        ..CallFeed::default()
    };
    application().run(move |cx| {
        let bounds = Bounds::centered(None, size(px(1100.), px(680.)), cx);
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(gpui::TitlebarOptions {
                title: Some("Call demo".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        cx.open_window(opts, move |_, cx| {
            let pop = cx.new(|_| EarsPop::default());
            let ring_pop = cx.new(|_| RingPop::default());
            cx.new(|_| Demo {
                people: PeopleVm {
                    members,
                    ..PeopleVm::default()
                },
                feed,
                channels: vec!["Lounge".into(), "Studio".into(), "Late night".into()],
                measured: Measured::default(),
                left: call_view::Left::default(),
                open: popover.then(|| (MemberId(2), point(px(760.), px(140.)))),
                pop,
                ringing,
                ring_pop,
            })
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
