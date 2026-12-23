//! The mixer's own window as a friend uses it: opened and closed by its button, the keyboard, a dragged strip, a short
//! window.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, px, size};
use pf_core::testing::MemStorage;
use pf_core::{Mixer, MixerCommand as C, MixerVm, SlotAt, StripId};
use tokio::sync::{mpsc, watch};

use super::harness::{Harness, shell};

struct Open {
    h: Harness,
    sent: mpsc::UnboundedReceiver<C>,
    vm: watch::Sender<MixerVm>,
}

/// Two mic strips, the second with a plug-in in its first slot.
fn two_strips() -> MixerVm {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(
        C::AddInput {
            id: String::new(),
            label: String::new(),
            low_latency: false,
        },
        &st,
    );
    let at = SlotAt {
        strip: m.vm().strips[1].id,
        slot: 0,
    };
    m.apply(
        C::Place {
            at,
            uid: Some("VST3-x".into()),
        },
        &st,
    );
    m.vm()
}

/// The shell with its mixer wired to us, and the Mixer button pressed.
fn open(name: &str, cx: &mut TestAppContext) -> Open {
    let h = shell(name, false, cx);
    cx.update(super::bind_keys);
    let (commands, sent) = mpsc::unbounded_channel();
    let (vm, rx) = watch::channel(two_strips());
    h.window
        .update(cx, |s, _, cx| {
            s.mixer.commands = commands;
            s.mixer.vm = rx;
            s.toggle_mixer(cx);
        })
        .unwrap();
    cx.run_until_parked();
    Open { h, sent, vm }
}

impl Open {
    fn window(&self, cx: &mut TestAppContext) -> gpui::WindowHandle<crate::mixer::MixerWindow> {
        self.h.window.update(cx, |s, _, _| s.mixer_window.unwrap()).unwrap()
    }

    fn sent(&mut self) -> Vec<C> {
        std::iter::from_fn(|| self.sent.try_recv().ok()).collect()
    }
}

fn click(cx: &mut VisualTestContext, what: &'static str) {
    let at = cx.debug_bounds(what).unwrap_or_else(|| panic!("no {what}")).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn reset_strip_is_pressed_twice_on_a_mic_too_and_says_why_it_waits_for_a_take(cx: &mut TestAppContext) {
    let h = shell("mixer-reset", false, cx);
    let (commands, mut sent) = mpsc::unbounded_channel();
    let mut vm = Mixer::load(&MemStorage::default()).vm();
    let (tx, rx) = watch::channel(vm.clone());
    h.window
        .update(cx, |s, _, cx| {
            s.mixer.commands = commands;
            s.mixer.vm = rx;
            s.toggle_mixer(cx);
        })
        .unwrap();
    cx.run_until_parked();
    let mixer = h.window.update(cx, |s, _, _| s.mixer_window.unwrap()).unwrap();
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    let mut reset = move || {
        std::iter::from_fn(|| sent.try_recv().ok())
            .filter(|c| *c == C::ResetStrip(StripId(0)))
            .count()
    };

    click(&mut v, "name-0");
    assert!(v.debug_bounds("take-first").is_none());
    click(&mut v, "reset-0");
    assert_eq!(reset(), 0, "the first press only asks");
    vm.taking = true;
    tx.send(vm).unwrap();
    v.run_until_parked();
    assert!(v.debug_bounds("take-first").is_some());
}

#[gpui::test]
fn the_button_opens_and_closes_it_and_every_close_lets_go(cx: &mut TestAppContext) {
    let mut o = open("mixer-close", cx);
    let mixer = o.window(cx);
    assert!(o.sent().contains(&C::Shown));
    // nothing sounds, nothing moves: no redraws (a level that does change is the Friends test below)
    let frames = Rc::new(Cell::new(0));
    let counted = frames.clone();
    let entity = mixer.entity(cx).unwrap();
    let watching = cx.update(|cx| cx.observe(&entity, move |_, _| counted.set(counted.get() + 1)));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(frames.get() <= 1, "{} frames", frames.get());
    drop((watching, entity));

    o.h.window.update(cx, |s, _, cx| s.toggle_mixer(cx)).unwrap();
    cx.run_until_parked();
    assert!(mixer.update(cx, |_, _, _| ()).is_err(), "the button closes it");
    assert_eq!(o.sent(), [C::Closed]);

    // by its own title bar (its ×, Alt+F4), with a strip's settings open
    o.h.window.update(cx, |s, _, cx| s.toggle_mixer(cx)).unwrap();
    cx.run_until_parked();
    let mixer = o.window(cx);
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    click(&mut v, "name-0");
    mixer.update(cx, |_, window, _| window.remove_window()).unwrap();
    cx.run_until_parked();
    assert_eq!(o.sent(), [C::Shown, C::Closed]);
    // and the button opens a new one
    o.h.window.update(cx, |s, _, cx| s.toggle_mixer(cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(o.sent(), [C::Shown]);
}

#[gpui::test]
fn the_keyboard_stays_in_an_open_popover_and_goes_back_to_what_opened_it(cx: &mut TestAppContext) {
    let o = open("mixer-keys", cx);
    let mixer = o.window(cx);
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    let shown = |v: &mut VisualTestContext| {
        mixer
            .update(v, |m, window, cx| {
                (m.open.is_some(), m.focus.first.contains_focused(window, cx))
            })
            .unwrap()
    };
    click(&mut v, "name-0");
    assert_eq!(shown(&mut v), (true, true));
    for key in std::iter::repeat_n("tab", 40).chain(std::iter::repeat_n("shift-tab", 40)) {
        v.simulate_keystrokes(key);
        assert!(shown(&mut v).1, "{key} left the settings");
    }
    v.simulate_keystrokes("escape");
    v.run_until_parked();
    assert!(!shown(&mut v).0);
    v.simulate_keystrokes("enter"); // on what opened it
    v.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    v.run_until_parked();
    assert!(shown(&mut v).0);
    v.simulate_keystrokes("escape");

    // a slot's menu takes the arrows; Escape gives the focus back to its ⋯
    click(&mut v, "menu-1-0");
    for key in std::iter::repeat_n("down", 12).chain(std::iter::repeat_n("up", 12)) {
        v.simulate_keystrokes(key);
        assert!(v.debug_bounds("menu-row-Remove").is_some(), "{key} left the menu");
    }
    v.simulate_keystrokes("escape");
    v.run_until_parked();
    assert!(!shown(&mut v).0 && v.debug_bounds("menu-row-Remove").is_none());
    v.simulate_keystrokes("enter");
    v.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    v.run_until_parked();
    assert!(v.debug_bounds("menu-row-Remove").is_some(), "the focus was back on it");
}

#[gpui::test]
fn escape_closes_the_topmost_thing_first_and_gives_the_focus_back(cx: &mut TestAppContext) {
    let o = open("mixer-escape", cx);
    let mixer = o.window(cx);
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    let shown = |v: &mut VisualTestContext| mixer.update(v, |m, _, _| (m.shown.2, m.open.is_some())).unwrap();
    let enter = |v: &mut VisualTestContext| {
        v.simulate_keystrokes("enter");
        v.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        v.run_until_parked();
    };
    click(&mut v, "Scenes");
    click(&mut v, "name-0");
    assert_eq!(shown(&mut v), (true, true));
    v.simulate_keystrokes("escape");
    v.run_until_parked();
    assert_eq!(shown(&mut v), (true, false), "the popover first");
    click(&mut v, "Scenes");
    v.run_until_parked();
    click(&mut v, "Scenes");
    v.simulate_keystrokes("escape");
    v.run_until_parked();
    assert_eq!(shown(&mut v), (false, false));
    enter(&mut v); // on the button that opened it
    assert_eq!(shown(&mut v), (true, false), "the focus was back on Scenes");
}

#[gpui::test]
fn replace_opens_the_plug_in_list_grouped_by_maker_and_searched(cx: &mut TestAppContext) {
    let mut o = open("mixer-plugins", cx);
    let mut vm = two_strips();
    vm.plugins = (0..10)
        .map(|i| pf_core::Plugin {
            uid: format!("u{i}"),
            name: format!("Verb {i}"),
            vendor: if i < 5 { "Acme" } else { "Borg" }.into(),
            aliases: Vec::new(),
            instrument: i == 9,
        })
        .collect();
    o.vm.send(vm.clone()).unwrap();
    let mixer = o.window(cx);
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    v.run_until_parked();
    let at = SlotAt {
        strip: vm.strips[1].id,
        slot: 0,
    };
    click(&mut v, "menu-1-0");
    click(&mut v, "menu-row-Replace\u{2026}");
    assert!(v.debug_bounds("Verb 1 by Acme").is_some());
    // past eight rows there's a search, which has the focus: a maker's name leaves its own
    v.simulate_input("borg");
    v.run_until_parked();
    assert!(v.debug_bounds("Verb 1 by Acme").is_none());
    o.sent();
    click(&mut v, "Verb 7 by Borg");
    assert_eq!(
        o.sent(),
        [C::Place {
            at,
            uid: Some("u7".into())
        }]
    );
    assert!(v.debug_bounds("Verb 7 by Borg").is_none(), "a pick closes it");
    // and Escape
    click(&mut v, "menu-1-0");
    click(&mut v, "menu-row-Replace\u{2026}");
    v.simulate_keystrokes("escape");
    v.run_until_parked();
    assert!(v.debug_bounds("Verb 1 by Acme").is_none());
    assert_eq!(mixer.update(cx, |m, _, _| m.open).unwrap(), None);
}

#[gpui::test]
fn a_strip_moves_by_its_grip_and_escape_puts_a_dragged_one_back(cx: &mut TestAppContext) {
    let mut o = open("mixer-reorder", cx);
    let mixer = o.window(cx);
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    let moves = |o: &mut Open| -> Vec<C> { o.sent().into_iter().filter(|c| matches!(c, C::Move { .. })).collect() };
    let first = StripId(0);
    let drag = |v: &mut VisualTestContext, by: &'static str, escape: bool| {
        let from = v.debug_bounds(by).unwrap().center();
        let to = v.debug_bounds("name-1").unwrap().center();
        v.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        v.simulate_mouse_move(
            from + gpui::point(px(10.), px(0.)),
            MouseButton::Left,
            Modifiers::none(),
        );
        v.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        if escape {
            v.simulate_keystrokes("escape");
        }
        v.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        v.run_until_parked();
    };
    drag(&mut v, "grip-0", true);
    assert_eq!(moves(&mut o), [], "Escape put it back");
    drag(&mut v, "grip-0", false);
    assert_eq!(moves(&mut o), [C::Move { strip: first, to: 1 }]);
    drag(&mut v, "name-0", false);
    assert_eq!(
        moves(&mut o),
        [C::Move { strip: first, to: 1 }],
        "the name drags it too"
    );

    // left and right on the grip, which keeps the focus
    click(&mut v, "grip-0");
    v.simulate_keystrokes("right");
    v.simulate_keystrokes("right");
    let to = 1;
    assert_eq!(
        moves(&mut o),
        [C::Move { strip: first, to }, C::Move { strip: first, to }]
    );
}

#[gpui::test]
fn a_strips_settings_open_beside_it_and_move_nothing(cx: &mut TestAppContext) {
    let o = open("mixer-beside", cx);
    let mixer = o.window(cx);
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    for (w, h) in [(940., 750.), (680., 520.)] {
        v.simulate_resize(size(px(w), px(h)));
        v.run_until_parked();
        let at = |v: &mut VisualTestContext| ["name-0", "fader-0", "name-1"].map(|e| v.debug_bounds(e).unwrap());
        let before = at(&mut v);
        click(&mut v, "name-0");
        assert_eq!(at(&mut v), before, "{w}x{h}");
        let panel = v.debug_bounds("settings-0").unwrap();
        let fader = v.debug_bounds("fader-0").unwrap();
        assert!(panel.left() >= fader.right(), "{w}x{h}: the level stays in sight");
        assert!(panel.right() <= px(w) && panel.bottom() <= px(h) && panel.top() >= px(0.));
        click(&mut v, "name-0");
        assert!(v.debug_bounds("settings-0").is_none(), "its own name closes it");
    }
}

#[gpui::test]
fn every_strips_fader_and_foot_sit_at_the_same_height_whatever_it_says(cx: &mut TestAppContext) {
    let h = shell("mixer-level", false, cx);
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let add = C::AddInput {
        id: String::new(),
        label: String::new(),
        low_latency: true,
    };
    m.apply(add, &st);
    m.apply(C::AddDaw, &st);
    m.apply(C::AddApp("player".into()), &st);
    let vm = m.vm();
    assert_eq!(vm.strips.len(), 4, "voice, instrument, DAW, app");
    let mut vm = vm;
    vm.strips[0].note = Some("A long note that would take several lines of a narrow strip if it wrapped".into());
    let (commands, _sent) = mpsc::unbounded_channel();
    let (_vm, rx) = watch::channel(vm);
    h.window
        .update(cx, |s, _, cx| {
            s.mixer.commands = commands;
            s.mixer.vm = rx;
            s.toggle_mixer(cx);
        })
        .unwrap();
    cx.run_until_parked();
    let mixer = h.window.update(cx, |s, _, _| s.mixer_window.unwrap()).unwrap();
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    for height in [520., 600., 680., 750.] {
        v.simulate_resize(size(px(940.), px(height)));
        v.run_until_parked();
        let at = |v: &mut VisualTestContext, what: &'static str| {
            let b = v.debug_bounds(what).unwrap_or_else(|| panic!("no {what} at {height}"));
            (b.top(), b.bottom())
        };
        let fader = at(&mut v, "fader-0");
        for other in ["fader-1", "fader-2", "fader-3", "fader-master"] {
            assert_eq!(at(&mut v, other), fader, "{other} at {height}");
        }
        let foot = at(&mut v, "foot-0");
        for other in ["foot-1", "foot-2", "foot-3"] {
            assert_eq!(at(&mut v, other), foot, "{other} at {height}");
        }
        assert!(foot.1 <= px(height), "{height}: the foot is in the window");
        assert!(fader.1 - fader.0 >= px(100.), "{height}: a fader worth reading");
    }
}

#[gpui::test]
fn every_strip_has_one_width_and_its_fader_at_the_same_place_in_it(cx: &mut TestAppContext) {
    let h = shell("mixer-widths", false, cx);
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let add = C::AddInput {
        id: String::new(),
        label: String::new(),
        low_latency: true,
    };
    m.apply(add, &st);
    m.apply(C::AddDaw, &st); // it alone has the remove button and no track of its own to pick
    let mut vm = m.vm();
    vm.strips[1].name = "A very long name that would widen a strip which followed its content".into();
    vm.strips[1].source = "Microphone (2- A Very Long Made-up Interface Name, Analogue 1 + 2)".into();
    let (commands, _sent) = mpsc::unbounded_channel();
    let (_vm, rx) = watch::channel(vm);
    h.window
        .update(cx, |s, _, cx| {
            s.mixer.commands = commands;
            s.mixer.vm = rx;
            s.toggle_mixer(cx);
        })
        .unwrap();
    cx.run_until_parked();
    let mixer = h.window.update(cx, |s, _, _| s.mixer_window.unwrap()).unwrap();
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    for (w, height) in [(680., 520.), (940., 750.), (1400., 1000.)] {
        v.simulate_resize(size(px(w), px(height)));
        v.run_until_parked();
        let mut b = |what: &'static str| v.debug_bounds(what).unwrap_or_else(|| panic!("no {what} at {w}"));
        let first = (b("foot-0").size.width, b("fader-0").left() - b("foot-0").left());
        for (foot, fader) in [("foot-1", "fader-1"), ("foot-2", "fader-2")] {
            assert_eq!(
                (b(foot).size.width, b(fader).left() - b(foot).left()),
                first,
                "{foot} at {w}"
            );
        }
        let strip = px(crate::widgets::strip::WIDTH);
        for whole in ["strip-song", "To call"] {
            assert_eq!(b(whole).size.width, strip, "{whole} at {w}");
        }
    }
}

#[gpui::test]
fn a_small_window_shows_the_rows_that_fit(cx: &mut TestAppContext) {
    let o = open("mixer-rows-fit", cx);
    let mixer = o.window(cx);
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    v.simulate_resize(size(px(680.), px(520.)));
    v.run_until_parked();
    for row in ["source-0", "well-0", "rack-0", "pan-0"] {
        let b = v.debug_bounds(row).unwrap_or_else(|| panic!("no {row}"));
        assert!(b.bottom() <= v.debug_bounds("fader-0").unwrap().top(), "{row}");
    }
    assert!(v.debug_bounds("fader-0").unwrap().bottom() <= px(520.));
    // too short for the pan under two slots: it's in the strip's settings
    v.simulate_resize(size(px(680.), px(480.)));
    v.run_until_parked();
    assert!(v.debug_bounds("rack-0").is_some());
    assert!(v.debug_bounds("pan-0").is_none());
    click(&mut v, "name-0");
    assert!(v.debug_bounds("pan-0").is_some());
}

#[gpui::test]
fn the_button_by_your_name_and_the_one_in_a_call_open_it_and_leaving_keeps_it(cx: &mut TestAppContext) {
    let mut h = shell("mixer-button", false, cx);
    cx.run_until_parked();
    h.room.send_modify(|r| r.phase = pf_core::Phase::Joined);
    cx.run_until_parked();
    // in a call but looking at the chat: the sidebar's voice panel has the Mixer button
    h.window.update(cx, |s, _, _| s.voice_ui.show_chat = true).unwrap();
    let mut main = VisualTestContext::from_window(h.window.into(), cx);
    for voice in [None, Some("general".to_owned())] {
        h.room.send_modify(|r| r.call.voice.clone_from(&voice));
        main.run_until_parked();
        click(&mut main, "mixer-button");
        let mixer = h.window.update(&mut main, |s, _, _| s.mixer_window.unwrap()).unwrap();
        // joining or leaving a voice channel leaves the window as it is
        h.room
            .send_modify(|r| r.call.voice = voice.is_none().then(|| "general".into()));
        main.run_until_parked();
        assert!(mixer.update(&mut main, |_, _, _| ()).is_ok(), "{voice:?}");
        h.room.send_modify(|r| r.call.voice.clone_from(&voice));
        main.run_until_parked();
        click(&mut main, "mixer-button");
        assert!(mixer.update(&mut main, |_, _, _| ()).is_err(), "{voice:?}");
    }
    let _ = h.commands.try_recv();
}

#[gpui::test]
fn a_muted_instrument_says_so_and_unmutes_and_the_x_removes_a_strip(cx: &mut TestAppContext) {
    let h = shell("mixer-strip", false, cx);
    let (commands, mut sent) = mpsc::unbounded_channel();
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let add = C::AddInput {
        id: String::new(),
        label: String::new(),
        low_latency: true,
    };
    m.apply(add, &st);
    let strip = m.vm().strips[1].id;
    m.apply(C::Mute { strip, on: true }, &st);
    let (_vm, rx) = watch::channel(m.vm());
    h.window
        .update(cx, |s, _, cx| {
            s.mixer.commands = commands;
            s.mixer.vm = rx;
            s.toggle_mixer(cx);
        })
        .unwrap();
    cx.run_until_parked();
    let mixer = h.window.update(cx, |s, _, _| s.mixer_window.unwrap()).unwrap();
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    click(&mut v, "Input 2 mute");
    click(&mut v, "Remove input 2");
    let got: Vec<C> = std::iter::from_fn(|| sent.try_recv().ok()).collect();
    assert!(got.contains(&C::Mute { strip, on: false }), "{got:?}");
    assert!(got.contains(&C::Remove(strip)), "{got:?}");
}

#[gpui::test]
fn friends_is_the_same_console_with_an_instrument_channel_only_while_one_is_sent(cx: &mut TestAppContext) {
    use pf_core::{Command, PeopleVm, PersonVm};
    use pf_proto::{MemberId, Voice};

    let mut h = shell("mixer-friends", false, cx);
    cx.update(super::bind_keys);
    let bob = PersonVm {
        id: MemberId(2),
        name: "bob".into(),
        is_me: false,
        admin: false,
        voice: Voice::In("lounge".into()),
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
        ears: pf_core::Ears::default(),
        devices: Vec::new(),
        who: None,
        lite: false,
    };
    let people = watch::channel(PeopleVm {
        members: vec![bob],
        ..PeopleVm::default()
    });
    let (levels, levels_rx) = watch::channel(crate::call::FriendLevels::new());
    h.room.send_modify(|r| r.call.voice = Some("lounge".into()));
    h.window
        .update(cx, |s, _, cx| {
            s.mixer.friends.people = people.1.clone();
            s.mixer.friends.levels = levels_rx;
            s.toggle_mixer(cx);
        })
        .unwrap();
    cx.run_until_parked();
    let mixer = h.window.update(cx, |s, _, _| s.mixer_window.unwrap()).unwrap();
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    click(&mut v, "Friends");
    assert!(v.debug_bounds("friend-bob").is_some() && v.debug_bounds("You hear").is_some());
    assert!(v.debug_bounds("Mute bob's instrument").is_none());

    while h.commands.try_recv().is_ok() {}
    click(&mut v, "Mute bob's voice");
    let muted = pf_core::Ears {
        muted: true,
        ..pf_core::Ears::default()
    };
    assert_eq!(
        h.commands.try_recv().ok(),
        Some(Command::SetEars {
            name: "bob".into(),
            ears: muted
        })
    );

    levels.send_modify(|l| {
        l.insert((MemberId(2), crate::views::ears::Track::Instrument), -12.0);
    });
    v.executor().advance_clock(Duration::from_millis(100));
    v.run_until_parked();
    assert!(v.debug_bounds("Mute bob's instrument").is_some());
}

#[gpui::test]
fn a_lone_inputs_own_mute_shows_and_is_cleared_out_of_voice(cx: &mut TestAppContext) {
    let h = shell("mixer-lone-mute", false, cx);
    let (commands, mut sent) = mpsc::unbounded_channel();
    let mut vm = Mixer::load(&MemStorage::default()).vm();
    vm.strips[0].mute = true;
    let id = vm.strips[0].id;
    let (_tx, rx) = watch::channel(vm);
    h.window
        .update(cx, |s, _, cx| {
            s.mixer.commands = commands;
            s.mixer.vm = rx;
            s.toggle_mixer(cx);
        })
        .unwrap();
    cx.run_until_parked();
    let mixer = h.window.update(cx, |s, _, _| s.mixer_window.unwrap()).unwrap();
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    click(&mut v, "Input 1 mute");
    let sent: Vec<C> = std::iter::from_fn(|| sent.try_recv().ok()).collect();
    assert!(sent.contains(&C::Mute { strip: id, on: false }), "{sent:?}");
}

fn mic(id: &str, name: &str) -> pf_core::AudioDevice {
    pf_core::AudioDevice {
        id: id.into(),
        name: name.into(),
        inputs: 1,
        outputs: 0,
        loopback: None,
        default_output: false,
        default_input: false,
    }
}

#[gpui::test]
fn a_strips_device_is_picked_on_it_says_when_its_unplugged_and_is_locked_during_a_take(cx: &mut TestAppContext) {
    let h = shell("mixer-source", false, cx);
    let (commands, mut sent) = mpsc::unbounded_channel();
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let strip = m.vm().strips[0].id;
    m.apply(C::Devices(vec![mic("a", "Studio Mic"), mic("b", "Studio Mic")]), &st);
    m.apply(C::StripDevice { strip, id: "a".into() }, &st);
    let (tx, rx) = watch::channel(m.vm());
    h.window
        .update(cx, |s, _, cx| {
            s.mixer.commands = commands;
            s.mixer.vm = rx;
            s.toggle_mixer(cx);
        })
        .unwrap();
    cx.run_until_parked();
    let mixer = h.window.update(cx, |s, _, _| s.mixer_window.unwrap()).unwrap();
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    let mut picks = move || {
        std::iter::from_fn(|| sent.try_recv().ok())
            .filter(|c| matches!(c, C::StripDevice { .. }))
            .collect::<Vec<_>>()
    };

    // two alike are told apart; the one it's on sends nothing
    click(&mut v, "source-0");
    click(&mut v, "Input 1: use Studio Mic #1");
    assert_eq!(picks(), []);
    click(&mut v, "source-0");
    click(&mut v, "Input 1: use Studio Mic #2");
    assert_eq!(picks(), [C::StripDevice { strip, id: "b".into() }]);
    assert!(
        v.debug_bounds("Input 1: use Studio Mic #2").is_none(),
        "a pick closes it"
    );

    // its mic goes: the one alike is never taken for it, the user picks
    m.apply(C::Devices(vec![mic("b", "Studio Mic")]), &st);
    tx.send(m.vm()).unwrap();
    v.run_until_parked();
    assert!(v.debug_bounds("source-0-state: Pick your mic").is_some());
    click(&mut v, "source-0");
    assert!(v.debug_bounds("Studio Mic, unplugged").is_some());
    // its button closes it: the press isn't also taken as one outside, which would open it again
    click(&mut v, "source-0");
    assert!(v.debug_bounds("Studio Mic, unplugged").is_none());
    click(&mut v, "source-0");
    click(&mut v, "Input 1: use Studio Mic");
    assert_eq!(picks(), [C::StripDevice { strip, id: "b".into() }]);

    m.apply(C::Devices(vec![mic("w", "Webcam")]), &st);
    tx.send(m.vm()).unwrap();
    v.run_until_parked();
    assert!(v.debug_bounds("source-0-state: Unplugged").is_some());

    // only speakers are left: still said
    let mut speakers = mic("s", "Speakers");
    (speakers.inputs, speakers.outputs) = (0, 2);
    m.apply(C::Devices(vec![speakers]), &st);
    tx.send(m.vm()).unwrap();
    v.run_until_parked();
    assert!(v.debug_bounds("source-0-state: Unplugged").is_some());
    m.apply(C::Devices(vec![mic("w", "Webcam")]), &st);
    tx.send(m.vm()).unwrap();
    v.run_until_parked();

    // during a take: an open list closes, and it doesn't open
    click(&mut v, "source-0");
    m.apply(C::Taking(true), &st);
    tx.send(m.vm()).unwrap();
    v.run_until_parked();
    assert!(v.debug_bounds("source-0-locked").is_some());
    assert!(v.debug_bounds("Input 1: use Webcam").is_none());
    click(&mut v, "source-0");
    assert!(v.debug_bounds("Input 1: use Webcam").is_none());

    // too short for its row: it's reached through the strip's settings
    m.apply(C::Taking(false), &st);
    tx.send(m.vm()).unwrap();
    v.simulate_resize(size(px(640.), px(340.)));
    v.run_until_parked();
    assert!(v.debug_bounds("source-0").is_none());
    click(&mut v, "name-0");
    click(&mut v, "source-0");
    click(&mut v, "Input 1: use Webcam");
    assert_eq!(picks(), [C::StripDevice { strip, id: "w".into() }]);
}

#[gpui::test]
fn a_focused_row_of_the_device_list_never_turns_into_another_device(cx: &mut TestAppContext) {
    let h = shell("mixer-rows", false, cx);
    cx.update(super::bind_keys);
    let (commands, mut sent) = mpsc::unbounded_channel();
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let strip = m.vm().strips[0].id;
    m.apply(
        C::Devices(vec![mic("a", "One"), mic("b", "Two"), mic("c", "Three")]),
        &st,
    );
    m.apply(C::StripDevice { strip, id: "a".into() }, &st);
    let (tx, rx) = watch::channel(m.vm());
    h.window
        .update(cx, |s, _, cx| {
            s.mixer.commands = commands;
            s.mixer.vm = rx;
            s.toggle_mixer(cx);
        })
        .unwrap();
    cx.run_until_parked();
    let mixer = h.window.update(cx, |s, _, _| s.mixer_window.unwrap()).unwrap();
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    click(&mut v, "source-0");
    v.simulate_keystrokes("down"); // from the picked one, as today, then by name: on Three
    m.apply(C::Devices(vec![mic("a", "One"), mic("b", "Two")]), &st);
    tx.send(m.vm()).unwrap();
    v.run_until_parked();
    v.simulate_keystrokes("enter");
    v.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    v.run_until_parked();
    let picks: Vec<C> = std::iter::from_fn(|| sent.try_recv().ok())
        .filter(|c| matches!(c, C::StripDevice { .. }))
        .collect();
    assert_eq!(picks, []);
}

#[gpui::test]
fn during_a_take_the_mixers_inputs_are_off(cx: &mut TestAppContext) {
    let h = shell("mixer-locked", false, cx);
    let (commands, mut sent) = mpsc::unbounded_channel();
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Devices(vec![mic("a", "One")]), &st);
    m.apply(
        C::AddInput {
            id: String::new(),
            label: String::new(),
            low_latency: false,
        },
        &st,
    );
    m.apply(C::Taking(true), &st);
    let (_tx, rx) = watch::channel(m.vm());
    h.window
        .update(cx, |s, _, cx| {
            s.mixer.commands = commands;
            s.mixer.vm = rx;
            s.toggle_mixer(cx);
        })
        .unwrap();
    cx.run_until_parked();
    let mixer = h.window.update(cx, |s, _, _| s.mixer_window.unwrap()).unwrap();
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    assert!(v.debug_bounds("source-0-locked").is_some());
    assert!(
        v.debug_bounds("Remove input 2").is_none(),
        "no × while its track records"
    );
    click(&mut v, "Input 1 low latency");
    click(&mut v, "grip-0");
    v.simulate_keystrokes("right");
    click(&mut v, "Add input");
    assert!(v.debug_bounds("add-voice").is_none());
    let got: Vec<C> = std::iter::from_fn(|| sent.try_recv().ok())
        .filter(|c| matches!(c, C::LowLatency { .. } | C::Move { .. }))
        .collect();
    assert_eq!(got, []);
}

#[gpui::test]
fn enter_in_the_scene_name_saves_the_mix(cx: &mut TestAppContext) {
    let h = shell("mixer-scene-enter", false, cx);
    cx.update(crate::widgets::bind_text_field_keys);
    let (commands, mut sent) = mpsc::unbounded_channel();
    h.window
        .update(cx, |s, _, cx| {
            s.mixer.commands = commands;
            s.toggle_mixer(cx);
        })
        .unwrap();
    cx.run_until_parked();
    let mixer = h.window.update(cx, |s, _, _| s.mixer_window.unwrap()).unwrap();
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    click(&mut v, "Scenes");
    v.simulate_input("Gig");
    v.simulate_keystrokes("enter");
    let saved = std::iter::from_fn(|| sent.try_recv().ok())
        .any(|c| matches!(c, C::Scene(pf_core::SceneCommand::Save { name, .. }) if name == "Gig"));
    assert!(saved);
}

#[gpui::test]
fn a_strip_with_plug_ins_asks_before_it_goes_a_name_is_kept_as_typed_and_a_long_error_stays_in_the_window(
    cx: &mut TestAppContext,
) {
    let h = shell("mixer-asks", false, cx);
    cx.update(super::bind_keys);
    let (commands, mut sent) = mpsc::unbounded_channel();
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let add = C::AddInput {
        id: String::new(),
        label: String::new(),
        low_latency: false,
    };
    m.apply(add, &st);
    let mut vm = m.vm();
    let strip = vm.strips[1].id;
    vm.strips[1].slots[0].name = Some("Fuzz".into());
    vm.output_problem = Some("the driver said no. ".repeat(10));
    let (_tx, rx) = watch::channel(vm);
    h.window
        .update(cx, |s, _, cx| {
            s.mixer.commands = commands;
            s.mixer.vm = rx;
            s.toggle_mixer(cx);
        })
        .unwrap();
    cx.run_until_parked();
    let mixer = h.window.update(cx, |s, _, _| s.mixer_window.unwrap()).unwrap();
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    v.simulate_resize(gpui::size(gpui::px(940.), gpui::px(600.)));
    v.run_until_parked();
    let said = v.debug_bounds("problem-line").expect("the error has a line of its own");
    assert!(said.right() <= gpui::px(940.), "{said:?}");
    let mut got = move || -> Vec<C> {
        std::iter::from_fn(|| sent.try_recv().ok())
            .filter(|c| matches!(c, C::Remove(_) | C::Name { .. }))
            .collect()
    };
    // with a plug-in it's asked first, and Cancel keeps it
    click(&mut v, "Remove input 2");
    assert_eq!(got(), []);
    click(&mut v, "confirm-no");
    assert_eq!(got(), []);
    click(&mut v, "Remove input 2");
    click(&mut v, "confirm-yes");
    assert_eq!(got(), [C::Remove(strip)]);
    v.update(|_, cx| crate::widgets::bind_text_field_keys(cx));
    // a new name is kept by Enter or a click elsewhere, not by Escape
    for (end, kept) in [("enter", true), ("name-0", true), ("escape", false)] {
        click(&mut v, "name-0");
        click(&mut v, "Rename input 1");
        v.simulate_input("x");
        assert_eq!(got(), [], "nothing until it ends");
        if end == "name-0" {
            click(&mut v, end);
        } else {
            v.simulate_keystrokes(end);
        }
        v.run_until_parked();
        let sent = got();
        let named = matches!(sent.as_slice(), [C::Name { name, .. }] if name.ends_with('x'));
        assert!(if kept { named } else { sent.is_empty() }, "{end}: {sent:?}");
        v.simulate_keystrokes("escape"); // the settings
        v.run_until_parked();
        let closed = mixer.update(&mut v, |m, _, _| m.open.is_none()).unwrap();
        assert!(closed, "{end}: Escape after the name is done closes the settings");
    }
}

#[gpui::test]
fn a_strips_settings_fade_out_before_they_go(cx: &mut TestAppContext) {
    let o = open("mixer-leaving", cx);
    cx.update(|cx| cx.set_reduce_motion(false));
    let mixer = o.window(cx);
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    v.run_until_parked();
    click(&mut v, "name-0");
    assert!(v.debug_bounds("settings-0").is_some());
    click(&mut v, "name-0");
    assert!(v.debug_bounds("settings-0").is_some(), "still drawn on its way out");
    v.executor().advance_clock(crate::widgets::motion::T_OUT);
    mixer.update(&mut v, |_, _, cx| cx.notify()).unwrap();
    v.run_until_parked();
    assert!(v.debug_bounds("settings-0").is_none());
}

/// Today's alert when the microphone can't be used: said in a call, mixer open or not, once for each problem.
#[gpui::test]
fn a_call_is_told_once_that_the_microphone_cant_open(cx: &mut TestAppContext) {
    use pf_core::{PeopleVm, PersonVm};
    use pf_proto::{MemberId, Voice};

    let h = shell("mic-said", false, cx);
    cx.run_until_parked();
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let (tx, rx) = watch::channel(m.vm());
    h.window.update(cx, |s, _, _| s.mixer.vm = rx).unwrap();
    let roster = |in_call: bool| PeopleVm {
        members: vec![PersonVm {
            id: MemberId(1),
            name: "Alex".into(),
            is_me: true,
            admin: false,
            voice: if in_call {
                Voice::In("lounge".into())
            } else {
                Voice::Out
            },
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
            ears: pf_core::Ears::default(),
            devices: Vec::new(),
            who: None,
            lite: false,
        }],
        ..PeopleVm::default()
    };
    let mut told = |cx: &mut TestAppContext, c: Option<C>, in_call: bool| {
        if let Some(c) = c {
            m.apply(c, &st);
            tx.send_replace(m.vm());
        }
        h.window
            .update(cx, |s, _, cx| {
                s.people = std::rc::Rc::new(roster(in_call));
                s.notice = None;
                s.tell_mic_problem(cx);
                s.notice.clone()
            })
            .unwrap()
    };
    let busy = || Some(C::DeviceProblem("It was unplugged".into()));
    assert_eq!(told(cx, busy(), false), None, "not in a call");
    let said = Some("Could not use your microphone: It was unplugged".to_owned());
    assert_eq!(told(cx, None, true), said, "joining with it already broken");
    assert_eq!(told(cx, busy(), true), None, "a retry of the same");
    assert_eq!(told(cx, None, false), None);
    assert_eq!(told(cx, None, true), said, "another call is told again");
}
