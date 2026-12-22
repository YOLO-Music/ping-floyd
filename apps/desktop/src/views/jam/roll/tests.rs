//! The piano roll in a real window: what each press and key sends.

use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};
use pf_core::jam::vm::LockVm;
use serde_json::{Value, json};

use crate::views::harness::Harness;
use crate::views::jam::window_tests::{draw, jam, jam_ops, jam_window, open, sent, set};

/// Two beats of notes (C4, E4) in a two-bar... one-bar region on a keys track, and an audio region on another.
fn tracks(notes: &Value, v: u32) -> Value {
    json!([
        { "id": 1, "name": "Keys", "sound": { "kind": "keys" }, "clips": [
            { "id": 1, "by": "ann", "start": 0, "length": 96_000, "v": v, "notes": notes },
        ] },
        { "id": 2, "name": "Guitar", "clips": [{ "id": 2, "blob": "b", "start": 0, "length": 48_000 }] },
    ])
}

fn two() -> Value {
    json!([0, 480, 60, 100, 480, 480, 64, 100])
}

/// The roll open on the MIDI region, both regions of the song selected behind it.
fn rolled(name: &str, cx: &mut TestAppContext) -> (Harness, VisualTestContext) {
    let (mut h, mut v) = jam_window(name, &tracks(&two(), 1), cx);
    jam(&h, &mut v, |j, w, cx| {
        j.sel = ["1".to_owned(), "2".to_owned()].into();
        j.toggle_roll(w, cx);
    });
    draw(&mut v);
    draw(&mut v);
    sent(&mut h);
    (h, v)
}

/// The window point of tick `t` on key `key`.
fn at(h: &Harness, v: &mut VisualTestContext, t: i64, key: u8) -> gpui::Point<gpui::Pixels> {
    jam(h, v, |j, _, _| {
        let (g, o) = (j.roll_geo().unwrap(), j.roll.bounds.get().origin);
        o + point(px(g.x(t)), px(g.y(key) + 7.))
    })
}

fn notes_sent(h: &mut Harness, v: &mut VisualTestContext) -> Vec<Value> {
    jam_ops(h, v)
        .into_iter()
        .map(|o| {
            assert_eq!(
                (o["do"].as_str(), &o["clip"], &o["ifv"]),
                (Some("clip"), &json!(1), &json!(1)),
                "{o}"
            );
            o["notes"].clone()
        })
        .collect()
}

#[gpui::test]
fn e_and_a_double_click_open_it_and_escape_or_mix_close_it(cx: &mut TestAppContext) {
    let (win, mut v) = jam_window("roll-open", &tracks(&two(), 1), cx);
    let h = &win;
    let open = |v: &mut VisualTestContext| jam(h, v, |j, _, _| j.roll.open.as_ref().map(|o| o.clip.clone()));
    jam(h, &mut v, |j, w, cx| w.focus(&j.focus, cx));
    draw(&mut v);
    // nothing picked: it says what to do
    v.simulate_keystrokes("e");
    assert_eq!(open(&mut v), None);
    jam(h, &mut v, |j, _, _| j.sel = ["1".to_owned()].into());
    v.simulate_keystrokes("e");
    draw(&mut v);
    assert_eq!(open(&mut v).as_deref(), Some("1"));
    v.simulate_keystrokes("escape");
    assert_eq!(open(&mut v), None);
    // a double click on the region
    let from = jam(h, &mut v, |j, _, _| j.bounds.get().origin) + point(px(10.), px(crate::views::jam::RULER_H + 30.));
    for count in [1, 2] {
        v.simulate_event(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: from,
            modifiers: Modifiers::none(),
            click_count: count,
            first_mouse: false,
        });
        v.simulate_mouse_up(from, MouseButton::Left, Modifiers::none());
    }
    draw(&mut v);
    assert_eq!(open(&mut v).as_deref(), Some("1"));
    assert!(
        jam(h, &mut v, |j, w, _| j.roll.focus.is_focused(w)),
        "the keys are the roll's"
    );
    v.simulate_keystrokes("e");
    assert_eq!(open(&mut v), None);
    v.simulate_keystrokes("e");
    jam(h, &mut v, |j, _, cx| j.set_mix(true, cx));
    draw(&mut v);
    assert_eq!(open(&mut v), None, "Mix doesn't show it");
}

#[gpui::test]
fn a_press_draws_and_a_drag_sends_once_when_it_ends(cx: &mut TestAppContext) {
    let (mut h, mut v) = rolled("roll-mouse", cx);
    let none = Modifiers::none();
    // a click on empty space: a note of the grid's length, in the cell clicked
    let p = at(&h, &mut v, 1000, 67);
    v.simulate_click(p, none);
    assert_eq!(
        notes_sent(&mut h, &mut v),
        [json!([0, 480, 60, 100, 480, 480, 64, 100, 960, 120, 67, 100])]
    );
    // drag C4 a beat later and a tone up: nothing until the button comes up
    let (from, to) = (at(&h, &mut v, 200, 60), at(&h, &mut v, 680, 62));
    v.simulate_mouse_down(from, MouseButton::Left, none);
    v.simulate_mouse_move(to, MouseButton::Left, none);
    assert_eq!(notes_sent(&mut h, &mut v), Vec::<Value>::new());
    v.simulate_mouse_up(to, MouseButton::Left, none);
    assert_eq!(
        notes_sent(&mut h, &mut v),
        [json!([480, 480, 62, 100, 480, 480, 64, 100])]
    );
    // E4's end, a beat longer
    let (from, to) = (at(&h, &mut v, 955, 64), at(&h, &mut v, 1435, 64));
    v.simulate_mouse_down(from, MouseButton::Left, none);
    v.simulate_mouse_move(to, MouseButton::Left, none);
    v.simulate_mouse_up(to, MouseButton::Left, none);
    assert_eq!(
        notes_sent(&mut h, &mut v),
        [json!([0, 480, 60, 100, 480, 960, 64, 100])]
    );
    // a marquee over both, then Delete: the notes go, and no region is asked about
    let (from, to) = (at(&h, &mut v, 1200, 66), at(&h, &mut v, 100, 59));
    v.simulate_mouse_down(from, MouseButton::Left, none);
    v.simulate_mouse_move(to, MouseButton::Left, none);
    v.simulate_mouse_up(to, MouseButton::Left, none);
    v.simulate_keystrokes("delete");
    assert_eq!(notes_sent(&mut h, &mut v), [json!([])]);
    assert!(
        jam(&h, &mut v, |j, _, _| j.ask.is_none() && j.sel.len() == 2),
        "the regions are left alone"
    );
    // the velocity lane: one stalk set by height
    let lane = jam(&h, &mut v, |j, _, _| {
        let (g, o) = (j.roll_geo().unwrap(), j.roll.bounds.get().origin);
        o + point(px(g.x(480)), px(g.h - 28.))
    });
    v.simulate_click(lane, none);
    assert_eq!(notes_sent(&mut h, &mut v), [json!([0, 480, 60, 100, 480, 480, 64, 64])]);
}

fn key(h: &mut Harness, v: &mut VisualTestContext, k: &str) -> Vec<Value> {
    v.simulate_keystrokes(k);
    notes_sent(h, v)
}

#[gpui::test]
fn the_keys_act_on_notes_never_on_the_regions_behind(cx: &mut TestAppContext) {
    let (mut h, mut v) = rolled("roll-keys", cx);
    let all = if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" };
    let dup = if cfg!(target_os = "macos") { "cmd-d" } else { "ctrl-d" };
    assert_eq!(key(&mut h, &mut v, all), Vec::<Value>::new());
    assert_eq!(key(&mut h, &mut v, "up"), [json!([0, 480, 61, 100, 480, 480, 65, 100])]);
    // the song here never changes (no core): each key starts from the same two notes, still selected as moved
    jam(&h, &mut v, |j, _, cx| j.roll_select_all(cx));
    assert_eq!(
        key(&mut h, &mut v, "shift-down"),
        [json!([0, 480, 48, 100, 480, 480, 52, 100])]
    );
    jam(&h, &mut v, |j, _, cx| j.roll_select_all(cx));
    assert_eq!(
        key(&mut h, &mut v, "right"),
        [json!([120, 480, 60, 100, 600, 480, 64, 100])]
    );
    jam(&h, &mut v, |j, _, cx| j.roll_select_all(cx));
    assert_eq!(
        key(&mut h, &mut v, "shift-left"),
        [json!([0, 360, 60, 100, 480, 360, 64, 100])]
    );
    jam(&h, &mut v, |j, _, cx| j.roll_select_all(cx));
    assert_eq!(
        key(&mut h, &mut v, "alt-down"),
        [json!([0, 480, 60, 92, 480, 480, 64, 92])]
    );
    jam(&h, &mut v, |j, _, cx| j.roll_select_all(cx));
    assert_eq!(
        key(&mut h, &mut v, dup),
        [json!([
            0, 480, 60, 100, 480, 480, 64, 100, 960, 480, 60, 100, 1440, 480, 64, 100
        ])]
    );
    jam(&h, &mut v, |j, _, _| j.roll.open.as_mut().unwrap().sel.clear());
    assert_eq!(key(&mut h, &mut v, "["), Vec::<Value>::new());
    assert_eq!(
        key(&mut h, &mut v, "down"),
        [json!([0, 480, 60, 100, 480, 480, 63, 100])],
        "[ picked the last"
    );
    // p draws at the playhead (the start)
    jam(&h, &mut v, |j, _, _| j.roll.open.as_mut().unwrap().sel.clear());
    assert_eq!(key(&mut h, &mut v, "p"), Vec::<Value>::new(), "a note is there already");
    jam(&h, &mut v, |j, _, _| j.seek(48_000.0));
    assert_eq!(
        key(&mut h, &mut v, "p"),
        [json!([0, 480, 60, 100, 480, 480, 64, 100, 960, 120, 60, 100])]
    );
    // copy, paste, split, join: nothing at all from in here
    for k in ["cmd-c", "cmd-v", "s", "cmd-j"] {
        assert_eq!(key(&mut h, &mut v, k), Vec::<Value>::new(), "{k}");
    }
    assert!(jam(&h, &mut v, |j, _, _| j.copied.is_empty()));
}

#[gpui::test]
fn quantize_and_transpose_take_every_note_when_none_is_picked(cx: &mut TestAppContext) {
    let (mut h, mut v) = rolled("roll-quantize", cx);
    set(&h, open(&tracks(&json!([50, 240, 60, 100, 470, 240, 64, 100]), 1)), cx);
    jam(&h, &mut v, |j, _, cx| {
        j.roll.grid = 480;
        j.roll.strength = 100;
        cx.notify();
    });
    v.simulate_keystrokes("q");
    assert_eq!(
        notes_sent(&mut h, &mut v),
        [json!([0, 240, 60, 100, 480, 240, 64, 100])]
    );
}

#[gpui::test]
fn someone_recording_on_the_track_makes_it_read_only(cx: &mut TestAppContext) {
    let (mut h, mut v) = rolled("roll-locked", cx);
    jam(&h, &mut v, |j, _, cx| {
        j.vm.open.as_mut().unwrap().locks = vec![LockVm {
            name: "Robin".into(),
            tracks: Some(vec![json!(1)]),
            mine: false,
        }];
        cx.notify();
    });
    draw(&mut v);
    let p = at(&h, &mut v, 1000, 67);
    v.simulate_click(p, Modifiers::none());
    jam(&h, &mut v, |j, _, cx| j.roll_select_all(cx));
    v.simulate_keystrokes("delete up q");
    assert_eq!(notes_sent(&mut h, &mut v), Vec::<Value>::new());
    let why = jam(&h, &mut v, |j, _, _| j.roll_locked(&json!(1)));
    assert_eq!(why.as_deref(), Some("Robin is recording on this track: read-only."));
}

#[gpui::test]
fn a_key_plays_the_note_and_an_edit_of_anothers_region_is_bounced_here(cx: &mut TestAppContext) {
    let (mut h, mut v) = rolled("roll-sound", cx);
    let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let got = heard.clone();
    let _watch = h
        .window
        .update(&mut v, |s, _, cx| {
            cx.subscribe(&s.jam, move |_, _, a: &super::Audition, _| {
                got.borrow_mut().push(a.0.clone());
            })
        })
        .unwrap();
    let key = jam(&h, &mut v, |j, _, _| {
        let (g, o) = (j.roll_geo().unwrap(), j.roll.bounds.get().origin);
        o + point(px(10.), px(g.y(60) + 7.))
    });
    v.simulate_click(key, Modifiers::none());
    v.run_until_parked();
    assert_eq!(heard.borrow().len(), 1);
    let peak = heard.borrow()[0].iter().fold(0.0_f32, |m, x| m.max(x.abs()));
    assert!(peak > 0.05 && peak < 1.0, "{peak}");
    assert_eq!(
        notes_sent(&mut h, &mut v),
        Vec::<Value>::new(),
        "the keyboard draws nothing"
    );
    // an edit, then the room's answer: the notes are bounced here after a pause
    jam(&h, &mut v, |j, _, cx| j.roll_select_all(cx));
    v.simulate_keystrokes("up");
    let mut next = tracks(&json!([0, 480, 61, 100, 480, 480, 65, 100]), 2);
    next[0]["clips"][0]["stale"] = json!(true);
    set(&h, open(&next), cx);
    let due = jam(&h, &mut v, |j, _, _| {
        j.bounces.due.iter().map(|b| (b.clip.clone(), b.v)).collect::<Vec<_>>()
    });
    assert_eq!(due, [(json!(1), 2.0)]);
    // the region deleted by a friend: the roll goes with it
    set(&h, open(&json!([{ "id": 1, "name": "Keys", "clips": [] }])), cx);
    assert!(jam(&h, &mut v, |j, _, _| j.roll.open.is_none()));
}

/// A line that comes up while drawing ("X is still loading.", "Uploading…") moved the next click to another pitch.
#[gpui::test]
fn a_status_line_moves_neither_the_roll_nor_the_tracks(cx: &mut TestAppContext) {
    let (h, mut v) = rolled("roll-status", cx);
    let was = jam(&h, &mut v, |j, _, _| (j.roll.bounds.get(), j.bounds.get()));
    jam(&h, &mut v, |j, _, cx| {
        j.status = Some("Drums is still loading.".into());
        cx.notify();
    });
    draw(&mut v);
    let now = jam(&h, &mut v, |j, _, _| (j.roll.bounds.get(), j.bounds.get()));
    assert_eq!(now.0, was.0);
    assert_eq!(now.1.origin, was.1.origin);
    assert!(now.1.size.height < was.1.size.height, "the tracks' end gave way");
}
