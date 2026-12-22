//! One account on two devices (#1545): the call is on the other one; this one shows that and can take it over.
#![allow(clippy::unwrap_used)] // test code
use gpui::{TestAppContext, point, px};
use pf_core::{Command, Event, PeopleVm, PersonVm, Phase, RoomVm};
use pf_proto::{MemberId, Voice};

use super::super::super::harness::shell;
use crate::views::call_model::{CallAction, call_screen, channel_menu, voice_list};

/// Our one row, in the lounge by whichever device is.
fn people(elsewhere: bool) -> PeopleVm {
    let me = PersonVm {
        id: MemberId(1),
        name: "ann".into(),
        is_me: true,
        admin: false,
        voice: Voice::In("lounge".into()),
        muted: false,
        deafened: false,
        status: None,
        emoji: None,
        presence: None,
        activity: None,
        lite: false,
        ghost: false,
        pic: None,
        profile: None,
        guest: false,
        ears: pf_core::Ears::default(),
        devices: Vec::new(),
        who: Some("a:ann".into()),
    };
    PeopleVm {
        members: vec![me],
        elsewhere: elsewhere.then(|| "lounge".into()),
        ..PeopleVm::default()
    }
}

fn room() -> RoomVm {
    RoomVm {
        phase: Phase::Joined,
        me: Some(MemberId(1)),
        voice_channels: vec!["lounge".into()],
        ..RoomVm::default()
    }
}

#[gpui::test]
fn a_call_on_another_device_is_not_this_ones_and_joining_moves_it_here(cx: &mut TestAppContext) {
    let mut h = shell("other-device", false, cx);
    h.window
        .update(cx, |s, window, cx| {
            s.set_room(room(), cx);
            s.set_people(people(true), cx);
            assert!(!crate::views::in_voice(&s.people));
            assert!(s.me_in_voice().is_none());
            let row = &voice_list(&s.room.voice_channels, &s.people, s.view_feed())[0];
            assert!(!row.here);
            assert_eq!(row.people[0].name, "ann (on another device)");
            let menu = channel_menu(row, false, 1);
            assert_eq!(menu[0].label, "Join here");
            assert_eq!(menu[0].action, CallAction::JoinVoice("lounge".into()));
            // no call here, so no call view or dock to Leave or Mute from, and the Mute shortcuts find no channel
            assert!(call_screen(&s.people, s.view_feed()).is_none());
            assert!(menu.iter().all(|r| r.action != CallAction::LeaveVoice));
            while h.commands.try_recv().is_ok() {}
            s.voice_action(
                &CallAction::JoinVoice("lounge".into()),
                point(px(0.), px(0.)),
                window,
                cx,
            );
        })
        .unwrap();
    let sent: Vec<Command> = std::iter::from_fn(|| h.commands.try_recv().ok()).collect();
    assert!(
        sent.iter()
            .any(|c| matches!(c, Command::SetVoice(Some(c)) if c == "lounge")),
        "{sent:?}"
    );
}

#[gpui::test]
fn the_device_the_call_left_says_so(cx: &mut TestAppContext) {
    let h = shell("other-device-moved", false, cx);
    h.window
        .update(cx, |s, _, cx| {
            s.event(Event::Moved, cx);
            let said = "You joined voice on another device, so you left voice here.";
            assert_eq!(s.notice.as_deref(), Some(said));
        })
        .unwrap();
}
