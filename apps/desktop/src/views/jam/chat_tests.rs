//! #1603: the song's chat has the channel chat's typing line, polls and Mark unread.

use gpui::{Modifiers, TestAppContext, VisualTestContext};
use pf_core::{ChannelVm, ChatVm, Command, Delivery, MessageVm, PollOptionVm, PollVm};
use pf_proto::{Ms, MsgId};
use serde_json::json;

use super::side::Side;
use super::window_tests::{draw, jam, jam_window, sent};
use crate::views::harness::Harness;

fn channel(name: &str, unread: u32, typing: &[&str]) -> ChannelVm {
    let poll = PollVm {
        question: "Which ending?".into(),
        options: ["Big", "Fade"]
            .map(|t| PollOptionVm {
                text: t.into(),
                who: Vec::new(),
            })
            .into(),
        ends: None,
        my_vote: None,
        closed: false,
    };
    ChannelVm {
        name: name.into(),
        unread,
        was: None,
        topic: String::new(),
        messages: vec![MessageVm {
            key: "k7".into(),
            id: Some(MsgId(7)),
            from: None,
            name: "Robin".into(),
            text: "poll".into(),
            ts: Ms(0),
            mine: false,
            edited: false,
            delivery: Delivery::Sent,
            pinned: false,
            reply: None,
            image: None,
            poll: Some(poll),
            reactions: Vec::new(),
            fwd: None,
            mentions_me: false,
            file: None,
            riff: None,
            system: false,
        }],
        read: Ms(0),
        mentions: 0,
        typing: typing.iter().map(|&n| n.into()).collect(),
        pins: Vec::new(),
    }
}

/// The song chat open on `c`.
fn show(h: &Harness, v: &mut VisualTestContext, c: ChannelVm) {
    jam(h, v, |j, _, cx| {
        j.side = Side::Chat;
        j.set_chat(
            ChatVm {
                songs: vec![c],
                ..ChatVm::default()
            },
            cx,
        );
    });
    draw(v);
}

fn click(v: &mut VisualTestContext, selector: &'static str) {
    let at = v.debug_bounds(selector).expect(selector).center();
    v.simulate_click(at, Modifiers::none());
    v.run_until_parked();
}

fn reads(c: &[Command]) -> usize {
    c.iter().filter(|c| matches!(c, Command::MarkRead { .. })).count()
}

#[gpui::test]
fn a_songs_chat_says_who_is_typing_and_tells_the_room_you_are(cx: &mut TestAppContext) {
    let (mut h, mut v) = jam_window("jam-chat-typing", &json!([]), cx);
    show(&h, &mut v, channel("jam:s1", 0, &[]));
    assert!(v.debug_bounds("typing-line").is_none());
    show(&h, &mut v, channel("jam:s1", 0, &["Robin"]));
    assert!(v.debug_bounds("typing-line").is_some(), "Robin is typing");
    jam(&h, &mut v, |j, w, cx| {
        let focus = gpui::Focusable::focus_handle(j.sc.input.read(cx), cx);
        w.focus(&focus, cx);
    });
    draw(&mut v);
    sent(&mut h);
    v.simulate_input("hi there");
    let typed: Vec<_> = sent(&mut h)
        .into_iter()
        .filter_map(|c| match c {
            Command::Typing { channel } => Some(channel),
            _ => None,
        })
        .collect();
    assert_eq!(typed, ["jam:s1"], "once, not at every letter");
}

#[gpui::test]
fn a_poll_in_a_songs_chat_takes_your_vote(cx: &mut TestAppContext) {
    let (mut h, mut v) = jam_window("jam-chat-poll", &json!([]), cx);
    show(&h, &mut v, channel("jam:s1", 0, &[]));
    sent(&mut h);
    click(&mut v, "poll-k7-1");
    let went = sent(&mut h);
    assert!(
        went.iter().any(|c| matches!(c,
            Command::Vote { channel, id: MsgId(7), option: Some(1) } if channel == "jam:s1")),
        "{went:?}"
    );
}

#[gpui::test]
fn mark_unread_in_a_songs_chat_stays_unread_while_you_look(cx: &mut TestAppContext) {
    let (mut h, mut v) = jam_window("jam-chat-unread", &json!([]), cx);
    show(&h, &mut v, channel("jam:s1", 0, &[]));
    jam(&h, &mut v, |j, _, cx| {
        j.sc.picked = Some(MsgId(7));
        cx.notify();
    });
    draw(&mut v);
    sent(&mut h);
    click(&mut v, "jam-unread");
    let went = sent(&mut h);
    assert!(
        went.iter()
            .any(|c| matches!(c, Command::MarkUnread { channel, id: MsgId(7) } if channel == "jam:s1")),
        "{went:?}"
    );
    show(&h, &mut v, channel("jam:s1", 1, &[]));
    assert_eq!(reads(&sent(&mut h)), 0, "it stays unread");
    // read somewhere else, then new messages: read on sight again
    show(&h, &mut v, channel("jam:s1", 0, &[]));
    show(&h, &mut v, channel("jam:s1", 1, &[]));
    assert_eq!(reads(&sent(&mut h)), 1);
}

#[gpui::test]
fn mark_unread_in_an_open_channel_stays_unread(cx: &mut TestAppContext) {
    let (mut h, mut v) = jam_window("channel-unread", &json!([]), cx);
    let set = |h: &Harness, v: &mut VisualTestContext, unread| {
        let chat = ChatVm {
            channels: vec![channel("general", unread, &[])],
            ..ChatVm::default()
        };
        h.window.update(v, |s, _, cx| s.set_chat(&chat, cx)).unwrap();
        draw(v);
    };
    h.window
        .update(&mut v, |s, _, _| s.pane = crate::views::Pane::Chat)
        .unwrap();
    // in front, or nothing is read on sight anyway
    v.update(|w, _| w.activate_window());
    set(&h, &mut v, 0);
    h.window
        .update(&mut v, |s, _, _| s.mark_unread("general".into(), MsgId(7)))
        .unwrap();
    sent(&mut h);
    set(&h, &mut v, 1);
    assert_eq!(reads(&sent(&mut h)), 0, "it stays unread");
    // opening it again reads it
    h.window.update(&mut v, |s, _, cx| s.open_channel(0, cx)).unwrap();
    assert_eq!(reads(&sent(&mut h)), 1);
}

#[gpui::test]
fn the_partys_message_has_its_rainbow_in_a_songs_chat_too(cx: &mut TestAppContext) {
    let (h, mut v) = jam_window("jam-chat-rainbow", &json!([]), cx);
    show(&h, &mut v, channel("jam:s1", 0, &[]));
    assert!(v.debug_bounds("party-rainbow").is_none());
    let party = pf_core::chat::beth::Effect::Beth {
        text: None,
        msg: Some(MsgId(7)),
    };
    h.window
        .update(&mut v, |s, _, cx| s.event(pf_core::Event::Effects(vec![party]), cx))
        .unwrap();
    draw(&mut v);
    assert!(v.debug_bounds("party-rainbow").is_some());
}
