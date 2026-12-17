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
use pf_desktop::views::call_model::{CallAction, CallFeed, Link, Path, call_screen, voice_list};
use pf_desktop::views::call_view::{self, Measured, OnAction};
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
    }
}

struct Demo {
    people: PeopleVm,
    feed: CallFeed,
    channels: Vec<String>,
    measured: Measured,
    open: Option<(MemberId, Point<Pixels>)>,
    pop: Entity<EarsPop>,
}

impl Demo {
    fn act(&mut self, a: CallAction, at: Point<Pixels>) {
        let me = &mut self.people.members[0];
        match a {
            CallAction::SetMic { muted, deafened } => (me.muted, me.deafened) = (muted, deafened),
            CallAction::JoinVoice(c) => me.voice = Voice::In(c),
            CallAction::LeaveVoice => me.voice = Voice::Out,
            CallAction::OpenEars(id) => self.open = Some((id, at)),
            CallAction::CloseEars | CallAction::OpenProfile(_) => self.open = None,
            CallAction::SetEars { name, ears } => {
                self.feed.ears.insert(name, ears);
            }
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
            Some(s) => call_view::call_area(&s, None, &self.measured, &on).into_any_element(),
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
        let feed = &self.feed;
        let ears_of = |name: &str| feed.ears.get(name).copied().unwrap_or_default();
        let popover = EarsPop {
            ears: vm.as_ref().map_or_else(Default::default, |v| ears_of(&v.name)),
            levels: vm.as_ref().map_or([None; 2], |v| {
                [Track::Voice, Track::Instrument].map(|t| feed.levels.get(&(v.id.clone(), t)).copied())
            }),
            vm,
            at: open.map_or_else(Point::default, |(_, at)| at),
            on: Some(on.clone()),
        };
        self.pop.update(cx, |p, cx| {
            *p = popover;
            cx.notify();
        });
        let card = ears::card_voice(&self.people, &self.feed, &bob, NOW).map(|c| {
            div()
                .w(px(300.))
                .p_2()
                .flex()
                .flex_col()
                .gap_2()
                .bg(rgb(0x0031_3244))
                .child("bob's card: the voice part")
                .child(ears::draw_card_voice(&c, "bob", ears_of("bob"), &on, window, cx))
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
                    .child(call_view::voice_list(&list, &on)),
            )
            .child(div().flex_1().min_w(px(0.)).child(main))
            .children(card)
            .child(self.pop.clone())
    }
}

/// The fake clock: the delay samples end here.
const NOW: u64 = 1_000_000;

fn main() {
    let alone = std::env::args().any(|a| a == "--alone");
    let popover = std::env::args().any(|a| a == "--popover");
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
        members[3].deafened = true;
    }
    let feed = CallFeed {
        speaking: [MemberId(2)].into(),
        links: [
            (MemberId(2), link(30, 0.0, Path::DirectHost)),
            (MemberId(3), link(130, 0.02, Path::Relayed)),
        ]
        .into(),
        ears: [(
            "cat".to_string(),
            ears::Ears {
                muted: true,
                ..ears::Ears::default()
            },
        )]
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
            cx.new(|_| Demo {
                people: PeopleVm {
                    members,
                    ..PeopleVm::default()
                },
                feed,
                channels: vec!["Lounge".into(), "Studio".into(), "Late night".into()],
                measured: Measured::default(),
                open: popover.then(|| (MemberId(2), point(px(760.), px(140.)))),
                pop,
            })
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
