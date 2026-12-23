//! #1622: with motion on, a joined room with nothing happening asks for no frames.

use std::time::Duration;

use gpui::{TestAppContext, VisualTestContext, Window};
use pf_core::{ChannelVm, ChatVm, Delivery, MessageVm, Phase};
use pf_proto::{Ms, MsgId};

/// One frame, whole.
fn draw(v: &mut VisualTestContext) {
    v.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    v.run_until_parked();
}

#[gpui::test]
fn a_settled_room_asks_for_no_frames(cx: &mut TestAppContext) {
    let h = super::harness::shell("idle", false, cx);
    cx.update(|cx| cx.set_reduce_motion(false)); // the harness turns motion off
    cx.run_until_parked();
    let message = MessageVm {
        key: "k1".into(),
        id: Some(MsgId(1)),
        from: None,
        name: "Robin".into(),
        text: "hello".into(),
        ts: Ms(0),
        mine: false,
        edited: false,
        delivery: Delivery::Sent,
        pinned: false,
        reply: None,
        image: None,
        poll: None,
        reactions: Vec::new(),
        fwd: None,
        mentions_me: false,
        file: None,
        riff: None,
        system: false,
    };
    let chat = ChatVm {
        channels: vec![ChannelVm {
            name: "general".into(),
            unread: 0,
            was: None,
            topic: String::new(),
            messages: vec![message],
            read: Ms(0),
            mentions: 0,
            typing: Vec::new(),
            pins: Vec::new(),
        }],
        ..ChatVm::default()
    };
    h.room.send_modify(|r| r.phase = Phase::Joined);
    cx.run_until_parked();
    h.window
        .update(cx, |s, _, cx| {
            s.entered = true;
            s.set_chat(&chat, cx);
            cx.notify();
        })
        .unwrap();
    let mut v = VisualTestContext::from_window(h.window.into(), cx);
    draw(&mut v);
    for _ in 0..3 {
        v.executor().advance_clock(Duration::from_secs(1));
        v.update(Window::simulate_next_frame);
        draw(&mut v);
    }
    v.update(Window::simulate_next_frame);
    draw(&mut v);
    assert_eq!(v.update(Window::simulate_next_frame), 0);
}
