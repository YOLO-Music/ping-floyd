//! The voice UI on a fake roster (#1011): the sidebar's voice list and the call view with its tiles and dock.
//! No room, no calls and no sound: the buttons change the fake roster only. `--alone` starts with nobody else here.
#![allow(missing_docs)]
use std::rc::Rc;

use gpui::{
    Bounds, Context, IntoElement, ParentElement, Render, Styled, Window, WindowBounds, WindowOptions, div, prelude::*,
    px, rgb, size,
};
use gpui_platform::application;
use pf_core::{PeopleVm, PersonVm};
use pf_desktop::views::call_model::{CallAction, CallFeed, Link, Path, call_screen, voice_list};
use pf_desktop::views::call_view::{self, Measured, OnAction};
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
}

impl Demo {
    fn act(&mut self, a: CallAction) {
        let me = &mut self.people.members[0];
        match a {
            CallAction::SetMic { muted, deafened } => (me.muted, me.deafened) = (muted, deafened),
            CallAction::JoinVoice(c) => me.voice = Voice::In(c),
            CallAction::LeaveVoice => me.voice = Voice::Out,
            CallAction::OpenEars(_) => {}
        }
    }
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let on: OnAction = Rc::new(move |a, _, cx| {
            this.update(cx, |d, cx| {
                d.act(a);
                cx.notify();
            })
            .ok();
        });
        let list = voice_list(&self.channels, &self.people, &self.feed);
        let main = match call_screen(&self.people, &self.feed) {
            Some(s) => call_view::call_area(&s, &self.measured, &on).into_any_element(),
            None => div()
                .p_4()
                .child("Out of voice: pick a voice channel.")
                .into_any_element(),
        };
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
    }
}

fn main() {
    let alone = std::env::args().any(|a| a == "--alone");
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
        muted_for_me: [MemberId(3)].into(),
        mic: None,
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
        cx.open_window(opts, |_, cx| {
            cx.new(|_| Demo {
                people: PeopleVm {
                    members,
                    ..PeopleVm::default()
                },
                feed,
                channels: vec!["Lounge".into(), "Studio".into(), "Late night".into()],
                measured: Measured::default(),
            })
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
