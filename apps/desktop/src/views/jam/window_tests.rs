//! The jam room in a real window (views/harness.rs): what a friend would notice.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    Context, ExternalPaths, FileDropEvent, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext, Window,
    point, px,
};
use pf_core::jam::news::Change;
use pf_core::jam::state::JamCmd;
use pf_core::jam::storage::Meter;
use pf_core::jam::together::{PlayVm, TogetherEvent};
use pf_core::jam::vm::{DragVm, JamVm, SongRowVm, SongVm, TransferVm};
use pf_core::{Command, JamStripVm, Phase, StripId};
use serde_json::{Value, json};

use super::rec::ArmNext;
use super::side::{Compose, Side};
use super::track::Naming;
use super::{Ask, JamView, RULER_H, rows};
use crate::views::Pane;
use crate::views::harness::{Harness, shell};

pub(super) fn open(tracks: &Value) -> JamVm {
    JamVm {
        open: Some(SongVm {
            coming: std::collections::BTreeSet::new(),
            id: "s1".into(),
            song: Some(Arc::new(json!({ "name": "Blue", "bpm": 120, "tracks": tracks }))),
            offline: false,
            pending: 0,
            can_undo: false,
            can_redo: false,
            locks: Vec::new(),
            news: Vec::new(),
            meter: Meter {
                mine: 0.0,
                member_max: 1.0,
                room: 0.0,
                room_max: 1.0,
            },
            unused: Vec::new(),
            movable: 0,
            moves: Vec::new(),
            since: 0,
            next: 0,
        }),
        ..JamVm::default()
    }
}

pub(super) fn set(h: &Harness, vm: JamVm, cx: &mut TestAppContext) {
    h.window
        .update(cx, |s, _, cx| s.jam.update(cx, |j, cx| j.set_vm(vm, cx)))
        .unwrap();
    cx.run_until_parked();
}

fn asked(h: &Harness, cx: &mut TestAppContext) {
    h.window
        .update(cx, |s, _, cx| {
            s.jam.update(cx, |j, _| {
                let until = Instant::now() + Duration::from_secs(15);
                j.rec.arm_next = Some(ArmNext {
                    key: "mic".into(),
                    had: vec![json!(1)],
                    until,
                });
            });
        })
        .unwrap();
}

fn arms(h: &Harness, cx: &mut TestAppContext) -> Vec<(String, Option<Value>)> {
    h.window.update(cx, |s, _, cx| s.jam.read(cx).rec.arms.clone()).unwrap()
}

fn track(id: u32, by: &str) -> Value {
    json!({ "id": id, "name": "Track", "by": by, "clips": [] })
}

#[gpui::test]
fn a_track_added_with_an_input_comes_armed_once_the_room_has_it(cx: &mut TestAppContext) {
    let h = shell("jam-arm-new", false, cx);
    set(&h, open(&json!([track(1, "")])), cx);
    asked(&h, cx);
    // shown at once with a guessed id: not armed yet
    let mut guessed = open(&json!([track(1, ""), track(2, "")]));
    guessed.open.as_mut().unwrap().pending = 1;
    set(&h, guessed, cx);
    assert_eq!(arms(&h, cx), Vec::new());
    // a friend's add reached the room first and has that id: ours is the next
    set(&h, open(&json!([track(1, ""), track(2, "Bob"), track(3, "")])), cx);
    assert_eq!(arms(&h, cx), vec![("mic".to_owned(), Some(json!(3)))]);
}

#[gpui::test]
fn what_is_picked_follows_when_a_friend_took_its_number(cx: &mut TestAppContext) {
    let mut h = shell("jam-ids-follow", false, cx);
    let region = |id: u32, by: &str| json!({ "id": id, "blob": "b", "ext": "flac", "by": by, "start": 0, "in": 0, "length": 48_000 });
    let on = |clips: Value| open(&json!([{ "id": 1, "name": "Gtr", "by": "", "clips": clips }]));
    let mut guessed = on(json!([region(10, ""), region(11, "")]));
    guessed.open.as_mut().unwrap().pending = 2;
    set(&h, guessed, cx);
    h.window
        .update(cx, |s, _, cx| {
            s.jam.update(cx, |j, _| j.sel = ["10".into(), "11".into()].into());
        })
        .unwrap();
    let mut real = on(json!([region(10, "Bob"), region(11, ""), region(12, "")]));
    real.open.as_mut().unwrap().moves = vec![(1, [(10, 11), (11, 12)].into())];
    // the same moves come with every song after: followed once
    for _ in 0..2 {
        set(&h, real.clone(), cx);
        let sel = h.window.update(cx, |s, _, cx| s.jam.read(cx).sel.clone()).unwrap();
        assert_eq!(sel.into_iter().collect::<Vec<_>>(), ["11", "12"], "never Bob's");
    }
    sent(&mut h);
    h.window
        .update(cx, |s, _, cx| {
            s.jam.update(cx, |j, _| {
                j.send(JamCmd::Op(json!({ "do": "clip", "track": 1, "clip": 11 })));
            });
        })
        .unwrap();
    let seen = sent(&mut h).into_iter().find_map(|c| match c {
        Command::Jam(JamCmd::Op(op)) => op.get("seen").cloned(),
        _ => None,
    });
    assert_eq!(seen, Some(json!(1)), "the core knows which ids the view meant");
}

#[gpui::test]
fn a_refused_track_with_an_input_arms_nothing_in_another_song(cx: &mut TestAppContext) {
    let h = shell("jam-arm-refused", false, cx);
    set(&h, open(&json!([track(1, "")])), cx);
    asked(&h, cx);
    let mut other = open(&json!([track(7, "")]));
    other.open.as_mut().unwrap().id = "s2".into();
    set(&h, other, cx);
    assert_eq!(arms(&h, cx), Vec::new());
}

#[gpui::test]
fn every_loop_and_punch_bar_typed_counts(cx: &mut TestAppContext) {
    let h = shell("jam-bars", false, cx);
    set(&h, open(&json!([track(1, "")])), cx);
    h.window
        .update(cx, |s, w, cx| s.jam.update(cx, |j, cx| j.toggle_bars(w, cx)))
        .unwrap();
    cx.run_until_parked();
    h.window
        .update(cx, |s, _, cx| {
            s.jam.update(cx, |j, cx| {
                let inputs = j.bars.as_ref().unwrap().inputs.clone();
                for (field, text) in inputs.iter().zip(["nan", "8", "5", "9"]) {
                    field.update(cx, |t, cx| t.set_text(text, cx));
                }
                j.bars_apply(cx);
                let bar = j.song.as_ref().unwrap().bar();
                assert_eq!(j.cycle, Some((0.0, 8.0 * bar)), "nan is refused, the rest taken");
                assert_eq!(j.rec.range, Some((4.0 * bar, 8.0 * bar)));
            });
        })
        .unwrap();
}

#[gpui::test]
fn a_click_on_exports_popover_does_not_seek_the_song_under_it(cx: &mut TestAppContext) {
    let h = shell("jam-export-click", false, cx);
    h.room.send_modify(|r| r.phase = Phase::Joined);
    cx.run_until_parked();
    set(&h, open(&json!([track(1, "ann")])), cx);
    h.window
        .update(cx, |s, _, cx| {
            s.pane = Pane::Jam;
            s.jam.update(cx, |j, cx| {
                j.dir = Some(std::env::temp_dir());
                j.toggle_export(cx);
                assert!(j.export.is_some());
            });
        })
        .unwrap();
    cx.run_until_parked();
    let at = h
        .window
        .update(cx, |s, _, cx| s.jam.read(cx).bounds.get().origin)
        .unwrap();
    let mut v = VisualTestContext::from_window(h.window.into(), cx);
    v.update(|w, _| w.refresh()); // drawn, so the popover can be hit
    v.run_until_parked();
    v.simulate_click(at + point(px(200.), px(RULER_H + 20.)), Modifiers::default());
    v.run_until_parked();
    let pos = h.window.update(cx, |s, _, cx| s.jam.read(cx).transport.pos).unwrap();
    assert!(pos.abs() < 1.0, "the playhead moved to {pos}");
}

#[gpui::test]
fn a_wav_dropped_below_the_tracks_is_imported_and_other_files_only_say_so(cx: &mut TestAppContext) {
    let mut h = shell("jam-drop", false, cx);
    h.room.send_modify(|r| r.phase = Phase::Joined);
    cx.run_until_parked();
    set(&h, open(&json!([track(1, "ann")])), cx);
    h.window.update(cx, |s, _, _| s.pane = Pane::Jam).unwrap();
    let dir = std::env::temp_dir().join(format!("pf-drop-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let wav = pf_files::wav_bytes(&[vec![0.1_f32; 4800]], pf_files::Depth::Int16, 48_000, &mut || 0.0).unwrap();
    std::fs::write(dir.join("riff.wav"), wav).unwrap();
    std::fs::write(dir.join("cat.png"), b"x").unwrap();
    let mut v = VisualTestContext::from_window(h.window.into(), cx);
    v.update(|w, _| w.refresh());
    v.run_until_parked();
    let b = h.window.update(cx, |s, _, cx| s.jam.read(cx).bounds.get()).unwrap();
    let position = b.origin + point(px(120.), b.size.height - px(20.));
    let paths = ExternalPaths([dir.join("riff.wav"), dir.join("cat.png")].into_iter().collect());
    while h.commands.try_recv().is_ok() {}
    v.simulate_event(FileDropEvent::Entered { position, paths });
    v.simulate_event(FileDropEvent::Submit { position });
    let until = Instant::now() + Duration::from_secs(10);
    let import = loop {
        v.run_until_parked();
        match h.commands.try_recv() {
            Ok(Command::Jam(JamCmd::Import { name, track, .. })) => break (name, track),
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
        assert!(Instant::now() < until, "nothing was imported");
    };
    assert_eq!(import, ("riff".to_owned(), None), "below the tracks: a new one");
    let said = h.window.update(cx, |s, _, cx| s.jam.read(cx).status.clone()).unwrap();
    assert!(said.unwrap_or_default().contains("only audio files"));
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn leaving_the_room_asks_while_a_take_is_still_going_up(cx: &mut TestAppContext) {
    let mut h = shell("jam-leave-uploading", false, cx);
    let mut vm = open(&json!([]));
    vm.transfers = vec![TransferVm {
        id: "7".into(),
        name: "Ann's take".into(),
        up: true,
        song: "s1".into(),
        track: None,
        span: None,
        error: None,
        path: None,
    }];
    set(&h, vm, cx);
    while h.commands.try_recv().is_ok() {}
    h.window.update(cx, |s, _, cx| s.leave_room(cx)).unwrap();
    cx.run_until_parked();
    assert!(h.commands.try_recv().is_err(), "it asks before it leaves");
}

/// parity "drag to reorder by its grip": the drag moves the track for everyone, Escape puts it back, the arrow keys on
/// the grip move it too.
#[gpui::test]
fn a_track_moves_by_its_grip_and_escape_puts_a_dragged_one_back(cx: &mut TestAppContext) {
    let mut h = shell("jam-reorder", false, cx);
    h.room.send_modify(|r| r.phase = Phase::Joined);
    cx.run_until_parked();
    cx.update(crate::views::bind_keys);
    set(&h, open(&json!([track(1, ""), track(2, ""), track(3, "")])), cx);
    h.window.update(cx, |s, _, _| s.pane = Pane::Jam).unwrap();
    let mut v = VisualTestContext::from_window(h.window.into(), cx);
    // twice: the heads are laid out from the size the frame before painted
    v.update(|w, _| w.refresh());
    v.run_until_parked();
    v.update(|w, _| w.refresh());
    v.run_until_parked();
    let mut orders = |v: &mut VisualTestContext| {
        v.run_until_parked();
        let mut got = Vec::new();
        while let Ok(c) = h.commands.try_recv() {
            if let Command::Jam(JamCmd::Op(op)) = c
                && op["do"] == "order"
            {
                got.push(op["tracks"].clone());
            }
        }
        got
    };
    let drag = |v: &mut VisualTestContext, escape: bool| {
        let from = v.debug_bounds("jam-grip-1").unwrap().center();
        let to = v.debug_bounds("jam-grip-3").unwrap().center() + point(px(0.), px(20.));
        v.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        v.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        if escape {
            v.simulate_keystrokes("escape");
        }
        v.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    };
    orders(&mut v);
    drag(&mut v, true);
    assert_eq!(orders(&mut v), Vec::<Value>::new(), "Escape put it back");
    drag(&mut v, false);
    assert_eq!(orders(&mut v), [json!([2, 3, 1])]);
    let grip = v.debug_bounds("jam-grip-2").unwrap().center();
    v.simulate_click(grip, Modifiers::none());
    v.update(|w, _| w.refresh()); // the menu is drawn before it takes keys
    v.run_until_parked();
    v.simulate_keystrokes("escape"); // the click's menu
    v.simulate_keystrokes("down");
    assert_eq!(orders(&mut v).len(), 1, "arrows on the grip");
}

/// #1388's review: a gain being typed is for the region it was opened on, and the keys work again after it.
#[gpui::test]
fn a_typed_gain_never_lands_on_another_region_and_escape_hands_the_keys_back(cx: &mut TestAppContext) {
    let mut h = shell("jam-typed-gain", false, cx);
    h.room.send_modify(|r| r.phase = Phase::Joined);
    cx.run_until_parked();
    cx.update(crate::views::bind_keys);
    let clip = |id: u32, start: u32| json!({ "id": id, "blob": "b", "start": start, "length": 48_000, "offset": 0 });
    let t = json!([{ "id": 1, "name": "T", "clips": [clip(1, 0), clip(2, 96_000)] }]);
    set(&h, open(&t), cx);
    h.window
        .update(cx, |s, _, cx| {
            s.pane = Pane::Jam;
            s.jam.update(cx, |j, cx| {
                let first = j.song.as_ref().unwrap().tracks[0].clips[0].key.clone();
                j.sel = [first].into();
                cx.notify();
            });
        })
        .unwrap();
    let mut v = VisualTestContext::from_window(h.window.into(), cx);
    let draw = |v: &mut VisualTestContext| {
        v.update(|w, _| w.refresh());
        v.run_until_parked();
    };
    draw(&mut v);
    draw(&mut v);
    let click_gain = |v: &mut VisualTestContext| {
        let at = v.debug_bounds("jam-lcd-gain").unwrap().center();
        v.simulate_click(at, Modifiers::none());
        draw(v);
    };
    click_gain(&mut v);
    h.window
        .update(&mut v, |s, _, cx| {
            s.jam.update(cx, |j, cx| {
                let second = j.song.as_ref().unwrap().tracks[0].clips[1].key.clone();
                j.sel = [second].into();
                cx.notify();
            });
        })
        .unwrap();
    draw(&mut v);
    while h.commands.try_recv().is_ok() {}
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    while let Ok(c) = h.commands.try_recv() {
        assert!(!matches!(c, Command::Jam(JamCmd::Op(_) | JamCmd::Ops(_))), "{c:?}");
    }
    click_gain(&mut v);
    v.simulate_keystrokes("escape");
    draw(&mut v);
    let click = |v: &mut VisualTestContext| h.window.update(v, |s, _, cx| s.jam.read(cx).rec.click).unwrap();
    let was = click(&mut v);
    v.simulate_keystrokes("k");
    assert_ne!(click(&mut v), was, "K reaches the jam room again");
    let sel = h.window.update(&mut v, |s, _, cx| s.jam.read(cx).sel.len()).unwrap();
    assert_eq!(sel, 1, "Escape took the box, not the selection");
}

/// #1388's review: an upload is named after a track only in its own song.
#[gpui::test]
fn an_upload_of_another_song_is_not_named_after_this_songs_track(cx: &mut TestAppContext) {
    let h = shell("jam-upload-name", false, cx);
    set(&h, open(&json!([{ "id": 1, "name": "Bass", "clips": [] }])), cx);
    let mut t = TransferVm {
        id: "7".into(),
        name: "riff".into(),
        up: true,
        song: "s2".into(),
        track: Some(json!(1)),
        span: None,
        error: None,
        path: None,
    };
    let name = |t: &TransferVm, cx: &mut TestAppContext| {
        h.window.update(cx, |s, _, cx| s.jam.read(cx).transfer_name(t)).unwrap()
    };
    assert_eq!(name(&t, cx), "riff");
    t.song = "s1".into();
    assert_eq!(name(&t, cx), "Bass");
}

/// #1377's review: a bounce comes in as an import onto its own song, and says so only then.
#[gpui::test]
fn a_bounce_is_imported_into_its_own_song_or_says_it_wasnt(cx: &mut TestAppContext) {
    use pf_core::jam::state::JamCmd;
    let mut h = shell("jam-bounced", false, cx);
    let dir = std::env::temp_dir().join(format!("pf-bounced-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Mixdown.flac");
    std::fs::write(&path, pf_files::flac_bytes(&[vec![0.1f32; 4_800]], 48_000).unwrap()).unwrap();
    let song = || open(&json!([{ "id": 1, "name": "Vocal", "clips": [] }]));
    let mut offline = song();
    offline.open.as_mut().unwrap().offline = true;
    let mut other = song();
    other.open.as_mut().unwrap().id = "s2".into();
    let mut full = open(&(1..=16).map(|i| json!({ "id": i, "name": "T", "clips": [] })).collect());
    full.open.as_mut().unwrap().id = "s1".into();
    for (then, said) in [
        (None, "Bounced to a new track, Mixdown."),
        (Some(offline), "The mixdown wasn't added: You're offline"),
        (Some(other), "The mixdown wasn't added: its song was closed first."),
        (Some(full), "The mixdown wasn't added: The song has 16 tracks"),
    ] {
        set(&h, song(), cx);
        while h.commands.try_recv().is_ok() {}
        let taken = then.is_none();
        h.window
            .update(cx, |s, _, cx| {
                s.jam.update(cx, |j, cx| {
                    j.status = None;
                    j.dir = Some(dir.clone());
                    j.export = None;
                    j.toggle_export(cx);
                    let b = crate::jam_export::Bounced {
                        late: String::new(),
                        path: path.clone(),
                        start: 9_600,
                        clipped: false,
                    };
                    j.export.clone().unwrap().update(cx, |_, cx| cx.emit(b));
                });
            })
            .unwrap();
        if let Some(vm) = then {
            // before its file is read: the event is handled first
            h.window
                .update(cx, |s, _, cx| s.jam.update(cx, |j, cx| j.set_vm(vm, cx)))
                .unwrap();
        }
        let mut status = None;
        for _ in 0..200 {
            cx.run_until_parked();
            status = h.window.update(cx, |s, _, cx| s.jam.read(cx).status.clone()).unwrap();
            if status.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            status.as_ref().is_some_and(|s| s.contains(said)),
            "{status:?}, not {said}"
        );
        let mut got = Vec::new();
        while let Ok(c) = h.commands.try_recv() {
            if let pf_core::Command::Jam(JamCmd::Import {
                song, start, length, ..
            }) = c
            {
                got.push((song, start, length));
            }
        }
        let want = if taken {
            vec![("s1".to_owned(), 9_600.0, 4_800.0)]
        } else {
            vec![]
        };
        assert_eq!(got, want, "{said}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// #1372 review 7 and 8, #1380 review 3: an R for a strip that's gone isn't lit, + Track waits out a take, and the
/// press after a lost input never disarms the one pressed.
#[gpui::test]
fn arms_hold_still_when_a_strip_is_gone_or_a_take_runs(cx: &mut TestAppContext) {
    let h = shell("jam-arm-rules", false, cx);
    set(&h, open(&json!([track(1, "")])), cx);
    h.window
        .update(cx, |s, _, cx| {
            s.jam.update(cx, |j, cx| {
                // a mixer with one input, "mic"
                let mut vm = pf_core::Mixer::load(&pf_core::testing::MemStorage::default()).vm();
                vm.strips.truncate(1);
                vm.strips[0].arm = "mic".into();
                j.player = super::play::Player::new(None, None, Some(tokio::sync::watch::channel(vm).1));
                j.rec.arms = vec![("gone".into(), Some(json!(1))), ("mic".into(), None)];
                assert_eq!(j.armed_here(&json!(1)), None);
                j.press_arm("mic", cx);
                assert_eq!(j.rec.arms, vec![("mic".to_owned(), None)]);
                j.press_arm("mic", cx);
                assert_eq!(j.rec.arms, vec![]);
                j.wait_for_lock();
                j.add_armed_track("mic", cx);
                assert!(j.rec.arm_next.is_none());
            });
        })
        .unwrap();
}

pub(super) fn draw(v: &mut VisualTestContext) {
    v.update(|w, _| w.refresh());
    v.run_until_parked();
    v.update(|w, _| w.refresh());
    v.run_until_parked();
}

/// A joined jam pane on `tracks`, drawn, with the keys bound.
pub(super) fn jam_window(name: &str, tracks: &Value, cx: &mut TestAppContext) -> (Harness, VisualTestContext) {
    let h = shell(name, false, cx);
    h.room.send_modify(|r| r.phase = Phase::Joined);
    cx.run_until_parked();
    cx.update(crate::views::bind_keys);
    cx.update(crate::widgets::bind_text_field_keys);
    cx.update(crate::widgets::bind_editor_keys);
    set(&h, open(tracks), cx);
    h.window.update(cx, |s, _, _| s.pane = Pane::Jam).unwrap();
    let mut v = VisualTestContext::from_window(h.window.into(), cx);
    draw(&mut v);
    (h, v)
}

pub(super) fn jam<R>(
    h: &Harness,
    v: &mut VisualTestContext,
    f: impl FnOnce(&mut JamView, &mut Window, &mut Context<JamView>) -> R,
) -> R {
    h.window
        .update(v, |s, w, cx| s.jam.clone().update(cx, |j, cx| f(j, w, cx)))
        .unwrap()
}

fn region(id: u32, start: u32) -> Value {
    json!({ "id": id, "blob": "b", "start": start, "length": 48_000, "offset": 0 })
}

/// #1400: the jam room's plain-letter keys are typed into the lyrics box.
#[gpui::test]
fn typing_lyrics_runs_no_shortcut(cx: &mut TestAppContext) {
    let (h, mut v) = jam_window("jam-lyrics-keys", &json!([track(1, "")]), cx);
    let click = jam(&h, &mut v, |j, w, cx| {
        j.toggle_notes(w, cx);
        j.nt.editing = j.song.as_ref().map(|s| s.id.clone());
        let focus = gpui::Focusable::focus_handle(j.nt.lyrics.read(cx), cx);
        w.focus(&focus, cx);
        cx.notify();
        j.rec.click
    });
    draw(&mut v);
    v.simulate_input("ik r");
    v.run_until_parked();
    let (text, now) = jam(&h, &mut v, |j, _, cx| {
        (j.nt.lyrics.read(cx).text().to_owned(), j.rec.click)
    });
    assert_eq!((text.as_str(), now), ("ik r", click));
}

/// #1400: Name in the inspector brings the track's head, where the box is, into view.
#[gpui::test]
fn renaming_a_track_scrolled_away_brings_it_into_view(cx: &mut TestAppContext) {
    let tracks: Vec<Value> = (1..=30).map(|i| track(i, "")).collect();
    let (h, mut v) = jam_window("jam-rename-away", &json!(tracks), cx);
    jam(&h, &mut v, |j, _, cx| {
        j.y0 = 1500.;
        cx.notify();
    });
    draw(&mut v);
    jam(&h, &mut v, |j, w, cx| j.rename(Naming::Track(json!(1)), "Track", w, cx));
    draw(&mut v);
    assert_eq!(jam(&h, &mut v, |j, _, _| j.y0), 0.);
}

/// #1400: another song starts from its own first track, and keeps no tempo box of the last one's.
#[gpui::test]
fn another_song_keeps_no_picked_track_or_open_tempo_box(cx: &mut TestAppContext) {
    let (mut h, mut v) = jam_window("jam-carry", &json!([track(1, ""), track(2, "")]), cx);
    jam(&h, &mut v, |j, _, cx| {
        j.track = Some("2".into());
        cx.notify();
    });
    draw(&mut v);
    let at = v.debug_bounds("jam-lcd-bpm").unwrap().center();
    v.simulate_click(at, Modifiers::none());
    draw(&mut v);
    assert!(v.debug_bounds("jam-lcd-bpm").is_none(), "the box is open");
    v.simulate_input("5"); // a tempo other than the song's
    let mut other = open(&json!([track(1, ""), track(2, "")]));
    other.open.as_mut().unwrap().id = "s2".into();
    h.window
        .update(&mut v, |s, _, cx| s.jam.update(cx, |j, cx| j.set_vm(other, cx)))
        .unwrap();
    draw(&mut v);
    while h.commands.try_recv().is_ok() {}
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    while let Ok(c) = h.commands.try_recv() {
        assert!(!matches!(c, Command::Jam(JamCmd::Op(_) | JamCmd::Ops(_))), "{c:?}");
    }
    assert_eq!(jam(&h, &mut v, |j, _, _| j.track.clone()), None);
}

/// #1400: a region picked by a right click or by "next change" picks its track for the inspector too.
#[gpui::test]
fn picking_a_region_picks_its_track(cx: &mut TestAppContext) {
    let tracks = json!([
        { "id": 1, "name": "Guitar", "clips": [region(1, 0)] },
        { "id": 2, "name": "Bass", "clips": [region(2, 0)] },
    ]);
    let (h, mut v) = jam_window("jam-pick-region", &tracks, cx);
    let mut vm = open(&tracks);
    vm.open.as_mut().unwrap().news = vec![Change {
        track: json!(2),
        clip: json!(2),
        at: 0.,
        by: None,
        new: true,
        lane: None,
    }];
    h.window
        .update(&mut v, |s, _, cx| s.jam.update(cx, |j, cx| j.set_vm(vm, cx)))
        .unwrap();
    draw(&mut v);
    jam(&h, &mut v, |j, _, cx| {
        j.track = Some("1".into());
        j.next_change(cx);
    });
    assert_eq!(
        jam(&h, &mut v, |j, _, _| j.track.clone()).as_deref(),
        Some("2"),
        "next change"
    );
    draw(&mut v);
    let at = jam(&h, &mut v, |j, _, cx| {
        j.track = Some("1".into());
        j.sel.clear();
        cx.notify();
        let s = j.song.clone().unwrap();
        let row = &rows(&s, j.size(), j.own_heights(), &j.folders)[1];
        let o = j.bounds.get().origin;
        point(o.x + px(4.), o.y + px(RULER_H + row.y + row.h / 2. - j.y0))
    });
    v.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    v.run_until_parked();
    assert_eq!(
        jam(&h, &mut v, |j, _, _| j.track.clone()).as_deref(),
        Some("2"),
        "right click"
    );
}

/// #1400: a friend's song played for everyone never cuts a take short unasked.
#[gpui::test]
fn a_play_for_everyone_of_another_song_waits_while_you_record(cx: &mut TestAppContext) {
    let (mut h, mut v) = jam_window("jam-take-busy", &json!([track(1, "")]), cx);
    let mut vm = open(&json!([track(1, "")]));
    vm.songs = vec![SongRowVm {
        id: "s2".into(),
        bpm: 120,
        name: "Red".into(),
        by: "Bob".into(),
        changed: 0.,
        tracks: 1,
        news: false,
        recording: Vec::new(),
        kept: false,
    }];
    h.window
        .update(&mut v, |s, _, cx| s.jam.update(cx, |j, cx| j.set_vm(vm, cx)))
        .unwrap();
    while h.commands.try_recv().is_ok() {}
    jam(&h, &mut v, |j, _, _| {
        j.wait_for_lock();
        j.played("s2", "Bob", false);
    });
    while let Ok(c) = h.commands.try_recv() {
        assert!(!matches!(c, Command::Jam(JamCmd::Open(_))), "{c:?}");
    }
    assert!(jam(&h, &mut v, |j, _, _| j.join_offer.is_some()));
    // the song already open, and the offer's Join pressed mid-take: neither moves your playhead
    let mut vm = open(&json!([track(1, "")]));
    vm.songs = vec![SongRowVm {
        bpm: 120,
        id: "s1".into(),
        name: "Blue".into(),
        by: "Bob".into(),
        changed: 0.,
        tracks: 1,
        news: false,
        recording: Vec::new(),
        kept: false,
    }];
    h.window
        .update(&mut v, |s, _, cx| s.jam.update(cx, |j, cx| j.set_vm(vm, cx)))
        .unwrap();
    while h.commands.try_recv().is_ok() {}
    jam(&h, &mut v, |j, _, cx| {
        j.wait_for_lock();
        j.played("s1", "Bob", false);
        j.join("s2".into(), cx);
    });
    while let Ok(c) = h.commands.try_recv() {
        assert!(!matches!(c, Command::Jam(JamCmd::Open(_) | JamCmd::JoinPlay)), "{c:?}");
    }
}

/// #1400: a track with no rack shows no meter rather than a dead one.
#[gpui::test]
fn the_inspector_draws_no_meter_without_a_rack(cx: &mut TestAppContext) {
    let tracks = json!([{ "id": 1, "name": "Guitar", "clips": [region(1, 0)] }]);
    let (h, mut v) = jam_window("jam-no-meter", &tracks, cx);
    jam(&h, &mut v, |j, _, cx| {
        j.inspector = true;
        cx.notify();
    });
    draw(&mut v);
    assert!(v.debug_bounds("jam-strip-meter").is_none());
}

/// Playing along in a play for everyone, `mine` or a friend's, past the last region, a take starting.
fn taking_in_a_play(j: &mut JamView, mine: bool) {
    j.vm.together.play = Some(PlayVm {
        song: "s1".into(),
        mine,
        by: "Ada".into(),
        joined: true,
    });
    j.transport.play_cycled(Instant::now(), 0., None);
    j.transport.pos = 960_000.;
    j.wait_for_lock();
}

pub(super) fn sent(h: &mut Harness) -> Vec<Command> {
    std::iter::from_fn(|| h.commands.try_recv().ok()).collect()
}

/// #1404's review: another Plays for during a take ends the take, as every stop does.
#[gpui::test]
fn picking_another_plays_for_ends_a_take(cx: &mut TestAppContext) {
    let (mut h, mut v) = jam_window("jam-pick-plays", &json!([track(1, "")]), cx);
    sent(&mut h);
    jam(&h, &mut v, |j, _, cx| {
        taking_in_a_play(j, false);
        j.pick_plays_for(pf_core::PlaysFor::Me, cx);
        assert!(!j.taking());
    });
    assert!(sent(&mut h).iter().any(|c| matches!(c, Command::Jam(JamCmd::Unlock))));
}

/// #1404's review: the starter records past the last region without the play ending under the take.
#[gpui::test]
fn a_take_in_your_play_runs_past_the_songs_end(cx: &mut TestAppContext) {
    let t = json!([{ "id": 1, "name": "T", "clips": [region(1, 0)] }]);
    let (mut h, mut v) = jam_window("jam-past-end", &t, cx);
    sent(&mut h);
    jam(&h, &mut v, |j, _, _| {
        taking_in_a_play(j, true);
        j.end_for_everyone();
    });
    assert!(!sent(&mut h).iter().any(|c| matches!(c, Command::Jam(JamCmd::StopPlay))));
}

fn picked(h: &Harness, v: &mut VisualTestContext) -> (Option<String>, Vec<String>) {
    jam(h, v, |j, _, _| (j.track.clone(), j.sel.iter().cloned().collect()))
}

/// #1404's review: Region and Track never name different tracks.
#[gpui::test]
fn region_and_track_stay_on_one_track(cx: &mut TestAppContext) {
    let two = json!([
        { "id": 1, "name": "Guitar", "clips": [region(1, 0)] },
        { "id": 2, "name": "Bass", "clips": [] },
    ]);
    let (h, mut v) = jam_window("jam-one-track", &two, cx);
    let key = jam(&h, &mut v, |j, _, cx| {
        let key = j.song.as_ref().unwrap().tracks[0].clips[0].key.clone();
        // as its ⋯ button and the "still loading" menu do: the selection only
        j.track = Some("2".into());
        j.sel = [key.clone()].into();
        cx.notify();
        key
    });
    draw(&mut v);
    assert_eq!(picked(&h, &mut v), (Some("1".into()), vec![key.clone()]));
    // a press on the region's own track head keeps it
    let at = v.debug_bounds("jam-grip-1").unwrap().center();
    v.simulate_click(at, Modifiers::none());
    draw(&mut v);
    assert_eq!(picked(&h, &mut v), (Some("1".into()), vec![key.clone()]));
    // dragged to the other track (or moved there by a friend)
    let moved = json!([
        { "id": 1, "name": "Guitar", "clips": [] },
        { "id": 2, "name": "Bass", "clips": [region(1, 0)] },
    ]);
    h.window
        .update(&mut v, |s, _, cx| s.jam.update(cx, |j, cx| j.set_vm(open(&moved), cx)))
        .unwrap();
    draw(&mut v);
    assert_eq!(picked(&h, &mut v), (Some("2".into()), vec![key]));
    // a press on the other track's head
    let at = v.debug_bounds("jam-grip-1").unwrap().center();
    v.simulate_click(at, Modifiers::none());
    draw(&mut v);
    assert_eq!(picked(&h, &mut v), (Some("1".into()), Vec::new()));
}

/// #1404's review: with Mix on, the inspector's fader and pan answer to their own place, not the Console's.
#[gpui::test]
fn the_inspectors_fader_and_the_consoles_are_two(cx: &mut TestAppContext) {
    let t = json!([{ "id": 1, "name": "Guitar", "clips": [region(1, 0)] }]);
    let (mut h, mut v) = jam_window("jam-two-faders", &t, cx);
    jam(&h, &mut v, |j, _, cx| {
        j.inspector = true;
        j.mix.on = true;
        j.mix.racks = vec![JamStripVm {
            id: StripId(1),
            track: "1".into(),
            name: "Guitar".into(),
            slots: Vec::new(),
            slots_shown: 0,
            key: "jam-s1-1".into(),
            dry: Vec::new(),
            instrument: false,
            turns: 0,
        }];
        cx.notify();
    });
    draw(&mut v);
    let mine = v.debug_bounds("jam-level-insp").unwrap();
    let console = v.debug_bounds("jam-level").unwrap();
    assert_ne!(mine.origin.y, console.origin.y, "or a shared fader would not show");
    let mut volume = |at| {
        sent(&mut h);
        v.simulate_click(at, Modifiers::none());
        v.run_until_parked();
        sent(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::Jam(JamCmd::Op(o)) => o["gain"].as_f64(),
                _ => None,
            })
            .unwrap()
    };
    let (a, b) = (volume(mine.center()), volume(console.center()));
    assert!((a - b).abs() < 1e-9, "half way down each is one value: {a} {b}");
}

/// The inspector's two faders sit level, in a short window and a tall one.
#[gpui::test]
fn the_inspectors_faders_line_up(cx: &mut TestAppContext) {
    let t = json!([{ "id": 1, "name": "Guitar", "clips": [region(1, 0)] }]);
    let (h, mut v) = jam_window("jam-level-faders", &t, cx);
    for height in [720., 1100.] {
        v.simulate_resize(gpui::size(px(1440.), px(height)));
        jam(&h, &mut v, |j, _, cx| {
            j.inspector = true;
            cx.notify();
        });
        draw(&mut v);
        let track = v.debug_bounds("jam-level-insp").unwrap();
        let song = v.debug_bounds("jam-level-song").unwrap();
        assert_eq!(
            (track.top(), track.size.height),
            (song.top(), song.size.height),
            "{height}"
        );
    }
}

/// #1409's review: a play replaced during a take leaves the take running; without one it stops.
#[gpui::test]
fn a_replaced_play_stops_playback_but_never_a_take(cx: &mut TestAppContext) {
    let (mut h, mut v) = jam_window("jam-replaced", &json!([track(1, "")]), cx);
    jam(&h, &mut v, |j, _, cx| {
        taking_in_a_play(j, false);
        j.together(TogetherEvent::Replaced, cx);
        assert!(j.taking() && j.transport.playing());
        j.rec_stopped();
    });
    sent(&mut h);
    jam(&h, &mut v, |j, _, cx| {
        j.rec = super::rec::Rec::default();
        j.together(TogetherEvent::Replaced, cx);
        assert!(!j.transport.playing());
    });
}

/// #1409's review: the Join offer, and a song opened to join, go with their play.
#[gpui::test]
fn a_join_offer_goes_with_its_play(cx: &mut TestAppContext) {
    let (h, mut v) = jam_window("jam-offer-gone", &json!([track(1, "")]), cx);
    jam(&h, &mut v, |j, _, cx| {
        j.join_offer = Some(("s2".into(), "Bob is playing Red. ".into()));
        j.join_wait = Some("s2".into());
        j.together(TogetherEvent::Gone, cx);
        assert!(j.join_offer.is_none() && j.join_wait.is_none());
        j.join_wait = Some("s2".into());
    });
    // another song opened meanwhile: we no longer wait to join s2
    let mut other = open(&json!([track(1, "")]));
    other.open.as_mut().unwrap().id = "s3".into();
    h.window
        .update(&mut v, |s, _, cx| s.jam.update(cx, |j, cx| j.set_vm(other, cx)))
        .unwrap();
    assert!(jam(&h, &mut v, |j, _, _| j.join_wait.is_none()));
}

/// #629: Song settings edits the song for everyone, keeps yours on this device, and asks before a delete.
#[gpui::test]
fn song_settings_holds_the_songs_and_your_own(cx: &mut TestAppContext) {
    let (mut h, mut v) = jam_window("jam-settings", &json!([track(1, "")]), cx);
    let dir = jam(&h, &mut v, |j, w, cx| {
        j.toggle_bars(w, cx);
        j.dir.clone().unwrap()
    });
    draw(&mut v);
    sent(&mut h);
    jam(&h, &mut v, |j, _, cx| {
        let field = j.bars.as_ref().unwrap().name.clone();
        for name in [" Red ", "  "] {
            field.update(cx, |t, cx| t.set_text(name, cx));
            j.name_apply(cx);
        }
        j.toggle_follow(cx);
    });
    let ops: Vec<Value> = sent(&mut h)
        .into_iter()
        .filter_map(|c| match c {
            Command::Jam(JamCmd::Op(o)) => Some(o),
            _ => None,
        })
        .collect();
    assert_eq!(ops, [json!({ "do": "edit", "name": "Red" })]);
    // another launch: still off
    jam(&h, &mut v, |j, _, _| {
        j.follow = true;
        j.dir = Some(dir);
        j.rec_load(Some("s1"));
        assert!(!j.follow);
        j.vm.admin = true; // Delete is off for who may not
    });
    draw(&mut v);
    let at = v.debug_bounds("jam-set-delete").unwrap().center();
    v.simulate_click(at, Modifiers::none());
    draw(&mut v);
    assert!(jam(&h, &mut v, |j, _, _| j.bars.is_none() && j.ask.is_some()));
}

/// The room lets only a song's maker or an admin delete it; a list offers it to nobody else.
#[gpui::test]
fn delete_song_is_offered_to_its_maker_or_an_admin(cx: &mut TestAppContext) {
    let (h, mut v) = jam_window("jam-may-delete", &json!([]), cx);
    let row = |id: &str, by: &str| SongRowVm {
        id: id.into(),
        name: "Blue".into(),
        by: by.into(),
        changed: 0.,
        tracks: 0,
        bpm: 120,
        news: false,
        recording: Vec::new(),
        kept: false,
    };
    let mut vm = open(&json!([]));
    vm.me = "Alex".into();
    vm.songs = vec![row("s1", "Alex"), row("s2", "Alex"), row("s3", "Robin")];
    let may =
        |h: &Harness, v: &mut VisualTestContext| jam(h, v, |j, _, _| ["s1", "s2", "s3"].map(|id| j.may_delete(id)));
    // the open song (s1) says who made it, whatever name it is listed under
    set(&h, vm.clone(), &mut v);
    assert_eq!(may(&h, &mut v), [false, true, false]);
    if let Some(open) = &mut vm.open {
        open.song = Some(Arc::new(json!({ "id": 7, "mine": [7], "tracks": [] })));
    }
    set(&h, vm.clone(), &mut v);
    assert_eq!(may(&h, &mut v), [true, true, false]);
    vm.admin = true;
    set(&h, vm, &mut v);
    assert_eq!(may(&h, &mut v), [true, true, true]);
}

/// The name in Song settings saves when you leave it, only if you changed it; a friend's rename doesn't wipe typing.
#[gpui::test]
fn the_menus_song_name_saves_on_leaving_and_keeps_what_you_type(cx: &mut TestAppContext) {
    use gpui::Focusable as _;
    let (mut h, mut v) = jam_window("jam-name", &json!([track(1, "")]), cx);
    v.update(|w, _| w.activate_window()); // focus events need the window in use
    jam(&h, &mut v, super::JamView::toggle_bars);
    draw(&mut v);
    let typed = |h: &mut Harness, v: &mut VisualTestContext, name: Option<&str>| {
        jam(h, v, |j, w, cx| {
            let field = j.bars.as_ref().unwrap().name.clone();
            w.focus(&field.focus_handle(cx), cx);
            if let Some(n) = name {
                field.update(cx, |t, cx| t.set_text(n, cx));
            }
        });
        draw(v);
    };
    let leave = |h: &mut Harness, v: &mut VisualTestContext| {
        jam(h, v, |j, w, cx| w.focus(&j.focus_handle(cx), cx));
        draw(v);
        sent(h)
            .into_iter()
            .filter_map(|c| match c {
                Command::Jam(JamCmd::Op(o)) => Some(o),
                _ => None,
            })
            .collect::<Vec<Value>>()
    };
    sent(&mut h);
    typed(&mut h, &mut v, None);
    assert_eq!(leave(&mut h, &mut v), Vec::<Value>::new(), "nothing changed");
    typed(&mut h, &mut v, Some("Red"));
    let mut renamed = open(&json!([track(1, "")]));
    renamed.open.as_mut().unwrap().song = Some(std::sync::Arc::new(
        json!({ "name": "Green", "bpm": 120, "tracks": [track(1, "")] }),
    ));
    jam(&h, &mut v, |j, _, cx| j.set_vm(renamed, cx));
    draw(&mut v);
    assert_eq!(
        jam(&h, &mut v, |j, _, cx| j
            .bars
            .as_ref()
            .unwrap()
            .name
            .read(cx)
            .text()
            .to_owned()),
        "Red"
    );
    assert_eq!(leave(&mut h, &mut v), [json!({ "do": "edit", "name": "Red" })]);
    // and closing the menu with a name typed saves it too
    typed(&mut h, &mut v, Some("Gold"));
    jam(&h, &mut v, super::JamView::toggle_bars);
    assert!(
        sent(&mut h)
            .iter()
            .any(|c| matches!(c, Command::Jam(JamCmd::Op(o)) if o["name"] == "Gold"))
    );
}

/// #697: two audio tracks and an instrument one, a take on the first; where a point of the lanes is on screen.
fn drag_room(
    name: &str,
    cx: &mut TestAppContext,
) -> (
    Harness,
    VisualTestContext,
    gpui::Point<Pixels>,
    impl Fn(f32, usize) -> gpui::Point<Pixels>,
) {
    let t = json!([
        { "id": 1, "name": "Guitar", "clips": [region(1, 96_000)] },
        { "id": 2, "name": "Bass", "clips": [] },
        { "id": 3, "name": "Keys", "sound": { "kind": "drums" }, "clips": [] },
    ]);
    let (h, mut v) = jam_window(name, &t, cx);
    let (origin, rows) = jam(&h, &mut v, |j, _, _| {
        let s = j.song.clone().unwrap();
        (j.bounds.get().origin, rows(&s, j.size(), j.own_heights(), &j.folders))
    });
    // 40 px a second: the take runs from 80 to 120; its middle, under the name strip
    let at = move |x: f32, row: usize| origin + point(px(x), px(RULER_H + rows[row].y + 30.));
    let from = at(100., 0);
    (h, v, from, at)
}

pub(super) fn jam_ops(h: &mut Harness, v: &mut VisualTestContext) -> Vec<Value> {
    v.run_until_parked();
    sent(h)
        .into_iter()
        .flat_map(|c| match c {
            Command::Jam(JamCmd::Op(o)) => vec![o],
            Command::Jam(JamCmd::Ops(o)) => o,
            _ => Vec::new(),
        })
        .collect()
}

fn tag(h: &Harness, v: &mut VisualTestContext) -> Option<(String, bool)> {
    jam(h, v, |j, _, _| {
        let s = j.song.clone().unwrap();
        j.drag_mark(&s).map(|m| (m.0, m.3))
    })
}

/// #697: a region dragged onto another lane says where it lands, snaps (⌘/Ctrl: free), copies with Alt, and says why
/// it can't go somewhere.
#[gpui::test]
fn a_dragged_region_says_where_it_lands_and_moves_or_copies_across_lanes(cx: &mut TestAppContext) {
    let (mut h, mut v, from, at) = drag_room("jam-drag-lanes", cx);
    sent(&mut h);
    let none = Modifiers::none();
    v.simulate_mouse_down(from, MouseButton::Left, none);
    // a beat right (20 px at 120 bpm), one lane down
    v.simulate_mouse_move(at(122., 1), MouseButton::Left, none);
    draw(&mut v);
    assert_eq!(tag(&h, &mut v), Some(("2.2 · 0:02.500 → Bass".into(), true)));
    assert!(v.debug_bounds("jam-drag-tag").is_some() && v.debug_bounds("jam-snap-line").is_some());
    v.simulate_mouse_up(at(122., 1), MouseButton::Left, none);
    assert_eq!(
        jam_ops(&mut h, &mut v),
        [json!({ "do": "clip", "track": 1, "clip": 1, "start": 120_000.0, "to": 2 })]
    );
    draw(&mut v);
    assert!(v.debug_bounds("jam-drag-tag").is_none() && v.debug_bounds("jam-snap-line").is_none());

    // ⌘/Ctrl: free, no line
    let free = v.update(|_, cx| Modifiers::secondary_key(cx));
    v.simulate_mouse_down(from, MouseButton::Left, none);
    v.simulate_mouse_move(at(102., 0), MouseButton::Left, free);
    draw(&mut v);
    assert_eq!(tag(&h, &mut v).map(|t| t.1), Some(false));
    assert!(v.debug_bounds("jam-snap-line").is_none());
    v.simulate_mouse_up(at(102., 0), MouseButton::Left, free);
    assert_eq!(jam_ops(&mut h, &mut v)[0]["start"], json!(98_400.0));

    // Alt: a copy of the same file (the room's `copy`: nothing uploaded)
    v.simulate_mouse_down(from, MouseButton::Left, Modifiers::alt());
    v.simulate_mouse_move(at(140., 1), MouseButton::Left, Modifiers::alt());
    assert_eq!(tag(&h, &mut v).unwrap().0, "2.3 · 0:03.000 → Bass · copy");
    v.simulate_mouse_up(at(140., 1), MouseButton::Left, Modifiers::alt());
    assert_eq!(
        jam_ops(&mut h, &mut v),
        [json!({ "do": "copy", "track": 1, "clip": 1, "start": 144_000.0, "to": 2 })]
    );

    // audio onto the instrument track: the tag says why, then the status line
    v.simulate_mouse_down(from, MouseButton::Left, none);
    v.simulate_mouse_move(at(100., 2), MouseButton::Left, none);
    let why = "Audio goes on an audio track: this one plays an instrument.";
    assert_eq!(tag(&h, &mut v), Some((why.into(), false)));
    v.simulate_mouse_up(at(100., 2), MouseButton::Left, none);
    assert_eq!(jam_ops(&mut h, &mut v), Vec::<Value>::new());
    assert_eq!(jam(&h, &mut v, |j, _, _| j.status.clone()).as_deref(), Some(why));

    // Escape, mid-drag
    v.simulate_mouse_down(from, MouseButton::Left, none);
    v.simulate_mouse_move(at(140., 1), MouseButton::Left, none);
    v.simulate_keystrokes("escape");
    v.simulate_mouse_up(at(140., 1), MouseButton::Left, none);
    assert_eq!(jam_ops(&mut h, &mut v), Vec::<Value>::new());
    assert_eq!(tag(&h, &mut v), None);
}

/// #697: onto a track someone else records on, the drag says so and sends nothing.
#[gpui::test]
fn a_drag_onto_a_track_being_recorded_says_who(cx: &mut TestAppContext) {
    let (mut h, mut v, from, at) = drag_room("jam-drag-locked", cx);
    jam(&h, &mut v, |j, _, _| {
        j.vm.open.as_mut().unwrap().locks = vec![pf_core::jam::vm::LockVm {
            name: "Robin".into(),
            tracks: Some(vec![json!(2)]),
            mine: false,
        }];
    });
    sent(&mut h);
    let none = Modifiers::none();
    v.simulate_mouse_down(from, MouseButton::Left, none);
    v.simulate_mouse_move(at(100., 1), MouseButton::Left, none);
    let why = "Robin is recording on “Bass”: wait for the take.";
    assert_eq!(tag(&h, &mut v), Some((why.into(), false)));
    v.simulate_mouse_up(at(100., 1), MouseButton::Left, none);
    assert_eq!(jam_ops(&mut h, &mut v), Vec::<Value>::new());
    assert_eq!(jam(&h, &mut v, |j, _, _| j.status.clone()).as_deref(), Some(why));
}

/// #697: with Snap, pointer moves within one beat leave the view alone (20 tracks, 200 regions).
#[gpui::test]
fn a_drag_within_a_beat_rebuilds_nothing(cx: &mut TestAppContext) {
    let tracks: Vec<Value> = (0..20)
        .map(|t| {
            let clips: Vec<Value> = (0..10).map(|c| region(t * 10 + c + 1, c * 96_000)).collect();
            json!({ "id": t + 1, "name": format!("Track {}", t + 1), "clips": clips })
        })
        .collect();
    let (h, mut v) = jam_window("jam-drag-many", &json!(tracks), cx);
    let origin = jam(&h, &mut v, |j, _, _| j.bounds.get().origin);
    let at = |x: f32| origin + point(px(x), px(RULER_H + 30.));
    let count = std::rc::Rc::new(std::cell::Cell::new(0));
    let c = count.clone();
    let _watch = h
        .window
        .update(&mut v, |s, _, cx| cx.observe(&s.jam, move |_, _, _| c.set(c.get() + 1)))
        .unwrap();
    v.simulate_mouse_down(at(20.), MouseButton::Left, Modifiers::none());
    v.simulate_mouse_move(at(40.), MouseButton::Left, Modifiers::none());
    v.run_until_parked();
    let before = count.get();
    for x in 0..8_u8 {
        v.simulate_mouse_move(at(41. + f32::from(x)), MouseButton::Left, Modifiers::none());
    }
    v.run_until_parked();
    assert_eq!(count.get(), before, "the same beat: the same picture");
    v.simulate_mouse_move(at(60.), MouseButton::Left, Modifiers::none());
    v.run_until_parked();
    assert_eq!(count.get(), before + 1);
}

/// Draws, then clicks what has this debug selector.
pub(super) fn press(v: &mut VisualTestContext, selector: &'static str) {
    draw(v);
    let at = v
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("no {selector}"))
        .center();
    v.simulate_click(at, Modifiers::none());
    draw(v);
}

fn shows(v: &mut VisualTestContext, selector: &'static str) -> bool {
    draw(v);
    v.debug_bounds(selector).is_some()
}

/// The song of `drag_room` with these notes.
fn noted(h: &Harness, v: &mut VisualTestContext, tracks: &Value, comments: &Value) {
    let mut vm = open(tracks);
    vm.me = "Ann".into();
    vm.open.as_mut().unwrap().song = Some(Arc::new(
        json!({ "id": "s1", "name": "Blue", "bpm": 120, "tracks": tracks, "comments": comments }),
    ));
    h.window
        .update(v, |s, _, cx| s.jam.update(cx, |j, cx| j.set_vm(vm, cx)))
        .unwrap();
    draw(v);
}

fn lanes() -> Value {
    json!([
        { "id": 1, "name": "Guitar", "clips": [region(1, 96_000)] },
        { "id": 2, "name": "Bass", "clips": [] },
    ])
}

fn note(id: u32, at: u32, track: Option<u32>, text: &str) -> Value {
    let mut n = json!({ "id": id, "by": "Bo", "ts": 1, "at": at, "text": text });
    if let Some(t) = track {
        n["track"] = json!(t);
    }
    n
}

/// #836: a note with a track is a pin in its lane; without one (an old note, a server that dropped the field, a
/// deleted track) it is a flag on the ruler. A region's note follows its region.
#[gpui::test]
fn a_note_is_a_pin_on_its_track_and_else_a_flag(cx: &mut TestAppContext) {
    let (h, mut v) = jam_window("jam-pin-or-flag", &lanes(), cx);
    let mut on_region = note(3, 100, Some(2), "on the take");
    on_region["clip"] = json!(1);
    let notes = json!([
        note(1, 48_000, Some(2), "on bass"),
        note(2, 48_000, None, "old"),
        on_region,
        note(4, 0, Some(9), "gone")
    ]);
    noted(&h, &mut v, &lanes(), &notes);
    let has = |v: &mut VisualTestContext, a: &'static str| shows(v, a);
    assert!(has(&mut v, "jam-pin-n0") && !has(&mut v, "jam-flag-n0"));
    assert!(has(&mut v, "jam-flag-n1") && !has(&mut v, "jam-pin-n1"));
    assert!(has(&mut v, "jam-flag-n3") && !has(&mut v, "jam-pin-n3"));
    jam(&h, &mut v, |j, _, _| {
        let s = j.song.clone().unwrap();
        // the region's track (Guitar), not the one the note still names, from the region's start
        assert_eq!(s.pin_of(&s.notes[2]), Some((0, 96_100.0)));
        assert_eq!(s.pin_of(&s.notes[0]), Some((1, 48_000.0)));
    });
}

/// #836: Show notes is this device's; a note naming you and a followed chat link still show.
#[gpui::test]
fn hidden_notes_show_no_pin_or_flag_until_named_or_linked(cx: &mut TestAppContext) {
    let (mut h, mut v) = jam_window("jam-notes-hidden", &lanes(), cx);
    let notes = json!([
        note(1, 0, Some(2), "plain"),
        note(2, 96_000 * 3, None, "later"),
        note(3, 96_000, Some(2), "@Ann look")
    ]);
    noted(&h, &mut v, &lanes(), &notes);
    sent(&mut h);
    jam(&h, &mut v, |j, _, cx| j.toggle_show_notes(cx));
    let layouts = sent(&mut h);
    assert!(
        layouts
            .iter()
            .any(|c| matches!(c, Command::Jam(JamCmd::Layout(l)) if l.hide_notes))
    );
    assert_eq!(
        layouts
            .iter()
            .filter(|c| matches!(c, Command::Jam(JamCmd::Op(_))))
            .count(),
        0,
        "never synced"
    );
    assert!(!shows(&mut v, "jam-pin-n0") && !shows(&mut v, "jam-flag-n1") && shows(&mut v, "jam-pin-n2"));
    // the note at bar 4
    jam(&h, &mut v, |j, _, cx| {
        j.vm.songs = vec![SongRowVm {
            bpm: 120,
            id: "s1".into(),
            name: "Blue".into(),
            by: "Bo".into(),
            changed: 0.0,
            tracks: 2,
            news: false,
            recording: Vec::new(),
            kept: false,
        }];
        j.open_at("s1", 4, cx);
    });
    assert!(shows(&mut v, "jam-flag-n1") && !shows(&mut v, "jam-pin-n0"));
}

/// #836: N notes the picked track; a right-click on a lane or a region notes the point there.
#[gpui::test]
fn a_note_lands_on_the_picked_or_clicked_track(cx: &mut TestAppContext) {
    let (mut h, mut v, _, at) = drag_room("jam-pin-place", cx);
    let write = |h: &mut Harness, v: &mut VisualTestContext| {
        sent(h);
        jam(h, v, |j, _, cx| j.note_submit("hi", cx));
        jam_ops(h, v)
    };
    jam(&h, &mut v, |j, w, cx| {
        j.track = Some("2".into());
        j.compose_note(super::notes::Mode::New, w, cx);
    });
    assert_eq!(
        write(&mut h, &mut v),
        [json!({ "do": "comment", "at": 0.0, "text": "hi", "track": 2 })]
    );
    // an empty stretch of the Keys lane, then the take on Guitar
    for (x, row, menu, want) in [
        (
            40.,
            2,
            "menu-row-Add note here",
            json!({ "do": "comment", "at": 48_000.0, "text": "hi", "track": 3 }),
        ),
        (
            100.,
            0,
            "menu-row-Add note here",
            json!({ "do": "comment", "at": 120_000.0, "text": "hi", "track": 1, "clip": 1 }),
        ),
    ] {
        v.simulate_mouse_down(at(x, row), MouseButton::Right, Modifiers::none());
        press(&mut v, menu);
        assert_eq!(write(&mut h, &mut v), [want]);
    }
}

/// #836: pins that would overlap are one, and it lists them.
#[gpui::test]
fn close_pins_stack_into_one(cx: &mut TestAppContext) {
    let (h, mut v) = jam_window("jam-pin-stack", &lanes(), cx);
    let notes = json!([
        note(1, 48_000, Some(2), "a"),
        note(2, 49_000, Some(2), "b"),
        note(3, 96_000 * 2, Some(2), "c")
    ]);
    noted(&h, &mut v, &lanes(), &notes);
    assert!(shows(&mut v, "jam-pin-n0") && !shows(&mut v, "jam-pin-n1") && shows(&mut v, "jam-pin-n2"));
    press(&mut v, "jam-pin-n0");
    press(&mut v, "menu-row-Bo: b");
    let open = jam(&h, &mut v, |j, _, _| j.nt.open.as_ref().map(|o| o.0.clone()));
    assert_eq!(open, Some(json!(2)));
}

/// A key down and up, as a button needs it: it clicks on the release.
fn hit(v: &mut VisualTestContext, key: &'static str) {
    v.simulate_keystrokes(key);
    v.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse(key).unwrap(),
    });
    draw(v);
}

/// #836: the pin opens its popover by click and by keyboard, Escape closes it, and a region let go over a pin is
/// still a drop.
#[gpui::test]
fn a_pin_opens_by_click_and_key_and_never_eats_a_region_drop(cx: &mut TestAppContext) {
    let (mut h, mut v, from, _) = drag_room("jam-pin-open", cx);
    let tracks = json!([
        { "id": 1, "name": "Guitar", "clips": [region(1, 96_000)] },
        { "id": 2, "name": "Bass", "clips": [] },
    ]);
    noted(&h, &mut v, &tracks, &json!([note(1, 240_000, Some(2), "here")]));
    press(&mut v, "jam-pin-n0");
    assert!(shows(&mut v, "jam-pin-popover"));
    v.simulate_keystrokes("escape");
    assert!(!shows(&mut v, "jam-pin-popover"));
    // by keyboard alone: Tab to the pin; Enter and Space open it, and Tab goes on to its actions. Every button on
    // the way answers Enter too, so how far the pin is comes from a fresh room each try.
    let steps = (1..60).find(|n| {
        let (h, mut v) = jam_window("jam-pin-tab", &tracks, cx);
        noted(&h, &mut v, &tracks, &json!([note(1, 240_000, Some(2), "here")]));
        jam(&h, &mut v, |j, w, cx| w.focus(&j.focus, cx));
        for _ in 0..*n {
            v.simulate_keystrokes("shift-tab");
            draw(&mut v);
        }
        hit(&mut v, "enter");
        shows(&mut v, "jam-pin-popover")
    });
    let steps = steps.expect("Tab reaches the pin and Enter opens it");
    jam(&h, &mut v, |j, w, cx| w.focus(&j.focus, cx));
    for _ in 0..steps {
        v.simulate_keystrokes("shift-tab");
        draw(&mut v);
    }
    hit(&mut v, "enter");
    assert!(shows(&mut v, "jam-pin-popover"), "in the first room too");
    v.simulate_keystrokes("escape");
    for key in ["enter", "space"] {
        hit(&mut v, key);
        assert!(shows(&mut v, "jam-pin-popover"), "{key} on the pin");
        v.simulate_keystrokes("escape");
    }
    sent(&mut h);
    hit(&mut v, "enter");
    draw(&mut v);
    // Jump, Reply, Resolve; a button clicks on the key's release
    for _ in 0..3 {
        v.simulate_keystrokes("tab");
        draw(&mut v);
    }
    hit(&mut v, "enter");
    assert_eq!(
        jam_ops(&mut h, &mut v),
        [json!({ "do": "comment", "comment": 1, "done": true })]
    );
    v.simulate_keystrokes("escape");

    sent(&mut h);
    let over = v.debug_bounds("jam-pin-n0").unwrap().center();
    v.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    v.simulate_mouse_move(over, MouseButton::Left, Modifiers::none());
    v.simulate_mouse_up(over, MouseButton::Left, Modifiers::none());
    assert_eq!(jam_ops(&mut h, &mut v).len(), 1, "the region moved");
    assert!(!shows(&mut v, "jam-pin-popover"));
}

/// #697's leftover: a region held still at the edge keeps the view scrolling; a press that never moved doesn't.
#[gpui::test]
fn a_region_held_at_an_edge_keeps_scrolling(cx: &mut TestAppContext) {
    let (h, mut v, from, _) = drag_room("jam-drag-held", cx);
    let x0 = |h: &Harness, v: &mut VisualTestContext| jam(h, v, |j, _, _| j.geo.x0);
    let wait = |v: &mut VisualTestContext| {
        for _ in 0..5 {
            v.executor().advance_clock(Duration::from_millis(16));
            v.run_until_parked();
        }
    };
    let (origin, width) = jam(&h, &mut v, |j, _, _| (j.bounds.get().origin, j.geo.width));
    #[allow(clippy::cast_possible_truncation)] // a window's width
    let edge = point(origin.x + px(width as f32 - 2.), from.y);
    v.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    v.simulate_mouse_move(edge, MouseButton::Left, Modifiers::none());
    let once = x0(&h, &mut v);
    wait(&mut v);
    assert!(x0(&h, &mut v) > once, "it went on scrolling");
    v.simulate_mouse_up(edge, MouseButton::Left, Modifiers::none());
    let done = x0(&h, &mut v);
    wait(&mut v);
    assert!((x0(&h, &mut v) - done).abs() < f64::EPSILON, "let go: it stops");
}

/// #697's leftover: "To track…" and the take menu's two submenus by click; with nowhere to go it says why.
#[gpui::test]
fn to_track_and_the_menus_submenus_move_and_copy(cx: &mut TestAppContext) {
    let (mut h, mut v, from, _) = drag_room("jam-to-track", cx);
    jam(&h, &mut v, |j, _, cx| {
        j.sel = [j.song.as_ref().unwrap().tracks[0].clips[0].key.clone()].into();
        cx.notify();
    });
    let moved = json!({ "do": "clip", "track": 1, "clip": 1, "start": 96_000.0, "to": 2 });
    let copied = json!({ "do": "copy", "track": 1, "clip": 1, "start": 96_000.0, "to": 2 });
    sent(&mut h);
    press(&mut v, "jam-to-track");
    press(&mut v, "menu-row-Move to track");
    press(&mut v, "menu-row-Bass");
    assert_eq!(jam_ops(&mut h, &mut v), std::slice::from_ref(&moved));
    for (sub, want) in [("menu-row-Move to track", moved), ("menu-row-Copy to track", copied)] {
        v.simulate_mouse_down(from, MouseButton::Right, Modifiers::none());
        press(&mut v, sub);
        press(&mut v, "menu-row-Bass");
        assert_eq!(jam_ops(&mut h, &mut v), [want]);
    }
    noted(
        &h,
        &mut v,
        &json!([{ "id": 1, "name": "Guitar", "clips": [region(1, 96_000)] }]),
        &json!([]),
    );
    press(&mut v, "jam-to-track");
    assert_eq!(
        jam(&h, &mut v, |j, _, _| j.status.clone()).as_deref(),
        Some("No other audio track to take this: add one first.")
    );
}

/// #836: its writer drags a pin along its lane, as they could the flag.
#[gpui::test]
fn your_own_pin_drags_in_time(cx: &mut TestAppContext) {
    let (mut h, mut v) = jam_window("jam-pin-drag", &lanes(), cx);
    let mut vm = open(&lanes());
    let song = json!({ "id": "s1", "bpm": 120, "tracks": lanes(), "comments": [note(1, 48_000, Some(2), "mine")], "mine": [1] });
    vm.open.as_mut().unwrap().song = Some(Arc::new(song));
    set(&h, vm, cx);
    draw(&mut v);
    sent(&mut h);
    let from = v.debug_bounds("jam-pin-n0").unwrap().center();
    let to = from + point(px(40.), px(0.)); // a second at 40 px a second
    v.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    v.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    draw(&mut v);
    v.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    assert_eq!(
        jam_ops(&mut h, &mut v),
        [json!({ "do": "comment", "comment": 1, "at": 96_000 })]
    );
    assert!(!shows(&mut v, "jam-pin-popover"), "a drag is not a click");
}

/// #1445: a key map of your own.
mod key_map {
    use super::*;
    use crate::views::jam::keymap::{self, DEFS, Do};

    /// A room with a note on it, the text boxes' keys bound and the room focused.
    fn room(name: &str, cx: &mut TestAppContext) -> (Harness, VisualTestContext) {
        let (h, mut v) = jam_window(name, &lanes(), cx);
        v.update(|_, cx| keymap::reset_all(cx));
        jam(&h, &mut v, |j, w, cx| w.focus(&j.focus, cx));
        draw(&mut v);
        (h, v)
    }

    fn mixing(h: &Harness, v: &mut VisualTestContext) -> bool {
        draw(v);
        jam(h, v, |j, _, _| j.mix.on)
    }

    #[gpui::test]
    fn every_action_of_the_room_is_in_the_table(cx: &mut TestAppContext) {
        let (_h, mut v) = room("jam-keys-table", cx);
        v.update(|_, cx| {
            // each row binds an action of its own, and the room has no other but Escape
            let bound: std::collections::BTreeSet<&str> = cx
                .key_bindings()
                .borrow()
                .bindings()
                .map(|b| b.action().name())
                .filter(|n| n.starts_with("jam::"))
                .collect();
            let all = cx.all_action_names().iter().filter(|n| n.starts_with("jam::")).count();
            assert_eq!(all, DEFS.len() + 1);
            assert_eq!(bound.len(), DEFS.len() + 1);
        });
    }

    #[gpui::test]
    fn a_new_key_works_at_once_and_the_old_one_is_gone_but_never_while_typing(cx: &mut TestAppContext) {
        let (h, mut v) = room("jam-keys-rebind", cx);
        v.update(|_, cx| keymap::assign(cx, Do::Mix, "Q"));
        v.simulate_keystrokes("x");
        assert!(!mixing(&h, &mut v), "the old key");
        v.simulate_keystrokes("q");
        assert!(mixing(&h, &mut v), "the new one");
        v.simulate_keystrokes("q");
        assert!(!mixing(&h, &mut v));
        // in a note's box, whatever the action is on: a letter, or a key with ⌘ the box has no use for
        v.simulate_keystrokes("n");
        draw(&mut v);
        v.simulate_keystrokes("q");
        v.update(|_, cx| keymap::assign(cx, Do::Mix, "CommandOrControl+J"));
        draw(&mut v);
        v.simulate_keystrokes("secondary-j");
        assert!(!mixing(&h, &mut v), "typing");
    }

    #[gpui::test]
    fn the_hints_and_the_buttons_say_your_key(cx: &mut TestAppContext) {
        let (_h, mut v) = room("jam-keys-hint", cx);
        v.update(|_, cx| {
            assert_eq!(keymap::tip(cx, "Zoom to fit", Do::Fit), "Zoom to fit (Z)");
            keymap::assign(cx, Do::Fit, "F5");
            assert_eq!(keymap::tip(cx, "Zoom to fit", Do::Fit), "Zoom to fit (F5)");
            keymap::assign(cx, Do::Mix, "F5");
            assert_eq!(
                keymap::tip(cx, "Zoom to fit", Do::Fit),
                "Zoom to fit",
                "no key left: none said"
            );
        });
    }

    /// After a restart: the file is read again, and a damaged one is set aside, not lost.
    #[gpui::test]
    fn your_keys_survive_a_restart_and_a_damaged_file_is_kept(cx: &mut TestAppContext) {
        let (_h, mut v) = room("jam-keys-restart", cx);
        let dir = std::env::temp_dir().join(format!("pf-jamkeys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        v.update(|_, cx| {
            keymap::load(&dir, &crate::keys::Keys::default(), cx);
            keymap::assign(cx, Do::Play, "P");
            keymap::load(&dir, &crate::keys::Keys::default(), cx);
            assert_eq!(keymap::hint(cx, Do::Play), "P");
            std::fs::write(dir.join("jamkeys.json"), "{nope").unwrap();
            keymap::load(&dir, &crate::keys::Keys::default(), cx);
            assert_eq!(keymap::hint(cx, Do::Play), "Space");
        });
        let kept = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .find(|f| f.file_name().to_string_lossy().contains(".bad-"))
            .expect("the damaged file is still there");
        assert_eq!(std::fs::read_to_string(kept.path()).unwrap(), "{nope");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The panel: `?` opens and closes it; the next press is recorded, not acted on; a taken key asks first.
    #[gpui::test]
    fn the_panel_records_a_key_and_asks_before_taking_one(cx: &mut TestAppContext) {
        let (h, mut v) = room("jam-keys-panel", cx);
        let open = |h: &Harness, v: &mut VisualTestContext| {
            draw(v);
            jam(h, v, |j, _, _| j.keys_ui.is_some())
        };
        v.simulate_keystrokes("?");
        assert!(open(&h, &mut v));
        v.simulate_keystrokes("x");
        assert!(!mixing(&h, &mut v), "the room's keys wait under the map");
        v.simulate_keystrokes("?");
        assert!(!open(&h, &mut v));
        v.simulate_keystrokes("?");
        draw(&mut v);
        // Record waits for a key: X (Mix's) is taken down, and neither mixes nor records
        jam(&h, &mut v, |j, w, cx| j.keys_wait(Do::Record, w, cx));
        v.simulate_keystrokes("x");
        draw(&mut v);
        assert!(!mixing(&h, &mut v));
        v.update(|_, cx| assert_eq!(keymap::hint(cx, Do::Record), "R", "it asks first"));
        press(&mut v, "key-ask-yes");
        v.update(|_, cx| {
            assert_eq!(keymap::hint(cx, Do::Record), "X");
            assert_eq!(keymap::hint(cx, Do::Mix), "");
        });
        // Escape while waiting changes nothing; a reserved key is refused
        jam(&h, &mut v, |j, w, cx| j.keys_wait(Do::Play, w, cx));
        v.simulate_keystrokes("escape");
        assert!(open(&h, &mut v), "it cancelled the wait, not the map");
        jam(&h, &mut v, |j, w, cx| j.keys_wait(Do::Play, w, cx));
        v.simulate_keystrokes("secondary-k");
        v.update(|_, cx| assert_eq!(keymap::hint(cx, Do::Play), "Space"));
        v.simulate_keystrokes("escape");
        assert!(!open(&h, &mut v));
    }

    /// Enter and Space press the button Tab is on; after a click they are the room's again.
    #[gpui::test]
    fn space_presses_the_control_tab_is_on_and_plays_after_a_click(cx: &mut TestAppContext) {
        let (h, mut v) = room("jam-keys-tab", cx);
        let state = |v: &mut VisualTestContext| {
            draw(v);
            jam(&h, v, |j, _, _| (j.follow, j.transport.playing()))
        };
        let was = state(&mut v);
        press(&mut v, "jam-follow");
        let clicked = state(&mut v).0;
        assert_ne!(clicked, was.0);
        hit(&mut v, "space");
        assert_eq!(state(&mut v), (clicked, true), "clicked: Space is play");
        hit(&mut v, "space");
        // the keyboard goes away and comes back to it
        v.simulate_keystrokes("tab");
        draw(&mut v);
        v.simulate_keystrokes("shift-tab");
        draw(&mut v);
        hit(&mut v, "space");
        assert_eq!(state(&mut v), (!clicked, false), "Tab is on it: Space presses it");
        hit(&mut v, "enter");
        assert_eq!(state(&mut v), (clicked, false), "Enter too");
    }

    /// The ruler's note flags are a Tab stop, and Enter opens the notes.
    #[gpui::test]
    fn a_note_flag_opens_the_notes_by_keyboard(cx: &mut TestAppContext) {
        // every button on the way answers Enter, so how far the flag is comes from a fresh room each try
        let found = (1..60).any(|n| {
            let (h, mut v) = room("jam-keys-flag", cx);
            noted(&h, &mut v, &lanes(), &json!([note(1, 48_000, None, "here")]));
            for _ in 0..n {
                v.simulate_keystrokes("shift-tab");
                draw(&mut v);
            }
            let on_flag = jam(&h, &mut v, |j, _, _| j.side) != super::super::side::Side::Notes;
            hit(&mut v, "enter");
            on_flag && jam(&h, &mut v, |j, _, _| j.side) == super::super::side::Side::Notes
        });
        assert!(found);
    }

    /// A choice that can't be written is said, and the file is left as it is.
    #[gpui::test]
    fn a_key_that_cant_be_saved_is_said(cx: &mut TestAppContext) {
        let (_h, mut v) = room("jam-keys-unsaved", cx);
        let dir = std::env::temp_dir().join(format!("pf-jamkeys-ro-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("jamkeys.json")).unwrap(); // a folder where the file goes
        v.update(|_, cx| {
            keymap::load(&dir, &crate::keys::Keys::default(), cx);
            let said = keymap::assign(cx, Do::Play, "P");
            assert!(said.starts_with("Couldn't save"), "{said}");
            assert_eq!(keymap::hint(cx, Do::Play), "P", "used until the app closes");
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A slider has nothing to press, so Space plays with Tab on it too.
    #[gpui::test]
    fn space_plays_with_tab_on_a_slider(cx: &mut TestAppContext) {
        let (h, mut v) = room("jam-keys-slider", cx);
        let on_slider = (1..60).any(|_| {
            v.simulate_keystrokes("shift-tab");
            draw(&mut v);
            v.update(|w, _| w.context_stack().iter().any(|c| c.contains("Slider")))
        });
        assert!(on_slider);
        hit(&mut v, "space");
        assert!(jam(&h, &mut v, |j, _, _| j.transport.playing()));
    }

    /// The ruler's marker flags are a Tab stop, and Enter goes to the marker.
    #[gpui::test]
    fn a_marker_flag_jumps_by_keyboard(cx: &mut TestAppContext) {
        let found = (1..60).any(|n| {
            let (h, mut v) = room("jam-keys-marker", cx);
            let mut vm = open(&lanes());
            vm.open.as_mut().unwrap().song = Some(Arc::new(json!({ "id": "s1", "name": "Blue", "bpm": 120,
                "tracks": lanes(), "markers": [{ "id": 7, "at": 8, "name": "Chorus" }] })));
            h.window
                .update(&mut v, |s, _, cx| s.jam.update(cx, |j, cx| j.set_vm(vm, cx)))
                .unwrap();
            draw(&mut v);
            for _ in 0..n {
                v.simulate_keystrokes("shift-tab");
                draw(&mut v);
            }
            hit(&mut v, "enter");
            (jam(&h, &mut v, |j, _, _| j.now()) - 192_000.).abs() < 1.
        });
        assert!(found);
    }
}

/// #1452: a song's Mix view has the mixer's plug-in list and slot menu.
#[gpui::test]
fn the_songs_plug_in_list_and_slot_menu_are_the_mixers(cx: &mut TestAppContext) {
    let (h, mut v) = jam_window("jam-plugins", &json!([track(1, "")]), cx);
    jam(&h, &mut v, |j, w, cx| {
        j.pick_plugin("1", None, gpui::point(gpui::px(200.), gpui::px(200.)), w, cx);
    });
    draw(&mut v);
    assert!(v.debug_bounds("Rescan plug-ins").is_some());
    v.simulate_keystrokes("escape");
    draw(&mut v);
    assert!(v.debug_bounds("Rescan plug-ins").is_none(), "Escape closes it");
    let at = pf_core::SlotAt {
        strip: pf_core::StripId(0),
        slot: 0,
    };
    jam(&h, &mut v, |j, w, cx| {
        let items = j.slot_items(at, cx);
        j.open_menu("Insert", gpui::point(gpui::px(200.), gpui::px(200.)), items, w, cx);
    });
    draw(&mut v);
    press(&mut v, "menu-row-Replace\u{2026}");
    draw(&mut v);
    assert!(v.debug_bounds("Rescan plug-ins").is_some(), "Replace opens the list");
}

/// #1452: the song's name is renamed in place, so a click elsewhere keeps what was typed.
#[gpui::test]
fn a_click_elsewhere_keeps_the_songs_new_name(cx: &mut TestAppContext) {
    let (mut h, mut v) = jam_window("jam-rename-song", &json!([track(1, "")]), cx);
    v.simulate_resize(gpui::size(px(1900.), px(900.))); // the control bar names the song only when it's wide
    draw(&mut v);
    jam(&h, &mut v, |j, w, cx| j.rename(Naming::Song, "Blue", w, cx));
    draw(&mut v);
    v.simulate_input("s"); // after the old name
    sent(&mut h);
    v.simulate_click(point(px(5.), px(400.)), Modifiers::none());
    assert_eq!(jam_ops(&mut h, &mut v), [json!({ "do": "edit", "name": "Blues" })]);
    jam(&h, &mut v, |j, w, cx| j.rename(Naming::Song, "Blue", w, cx));
    draw(&mut v);
    v.simulate_input("y");
    v.simulate_keystrokes("escape");
    assert_eq!(jam_ops(&mut h, &mut v), Vec::<Value>::new());
    assert!(jam(&h, &mut v, |j, w, _| j.naming.is_none() && j.focus.is_focused(w)));
}

/// #1452: a message of yours and a marker go only after the shared question, and Escape drops a reply.
#[gpui::test]
fn deleting_a_chat_message_or_a_marker_asks_and_escape_drops_a_reply(cx: &mut TestAppContext) {
    let (mut h, mut v) = jam_window("jam-asks", &json!([track(1, "")]), cx);
    for what in [
        Ask::Msg("jam:s1".into(), pf_proto::MsgId(7)),
        Ask::Marker(json!({ "del": true })),
    ] {
        sent(&mut h);
        jam(&h, &mut v, |j, _, cx| j.ask(what.clone(), cx));
        draw(&mut v);
        assert!(sent(&mut h).is_empty(), "not before you say so");
        let yes = v.debug_bounds("confirm-yes").expect("the question").center();
        v.simulate_click(yes, Modifiers::none());
        v.run_until_parked();
        let went = sent(&mut h);
        assert!(
            went.iter()
                .any(|c| matches!(c, Command::Delete { .. } | Command::Jam(JamCmd::Op(_)))),
            "{went:?}"
        );
    }
    jam(&h, &mut v, |j, w, cx| {
        j.side = Side::Chat;
        j.sc.compose = Compose::Reply(pf_proto::Reply {
            id: pf_proto::MsgId(7),
            name: "Robin".into(),
            text: "hi".into(),
        });
        let input = gpui::Focusable::focus_handle(j.sc.input.read(cx), cx);
        w.focus(&input, cx);
        cx.notify();
    });
    draw(&mut v);
    v.simulate_keystrokes("escape");
    assert!(jam(&h, &mut v, |j, _, _| matches!(j.sc.compose, Compose::New)));
}

/// #697: our moved region's outline goes to the others and ends with the drag; theirs is drawn with their name.
#[gpui::test]
fn a_drag_is_shared_with_the_others_and_theirs_is_drawn(cx: &mut TestAppContext) {
    let (mut h, mut v, from, at) = drag_room("jam-drag-shared", cx);
    sent(&mut h);
    let none = Modifiers::none();
    let shared = |h: &mut Harness, v: &mut VisualTestContext| {
        // a frame of the drag's ticker, and past the send gap
        v.executor().advance_clock(Duration::from_millis(200));
        v.run_until_parked();
        sent(h)
            .into_iter()
            .filter_map(|c| match c {
                Command::Jam(JamCmd::Drag(at)) => Some(at.iter().map(|r| (r.track, r.start, r.length)).collect()),
                _ => None,
            })
            .collect::<Vec<Vec<_>>>()
    };
    v.simulate_mouse_down(from, MouseButton::Left, none);
    v.simulate_mouse_move(at(122., 1), MouseButton::Left, none);
    assert_eq!(shared(&mut h, &mut v), [vec![(2, 120_000, 48_000)]]);
    assert_eq!(
        shared(&mut h, &mut v),
        Vec::<Vec<(u32, u32, u32)>>::new(),
        "held still: not again yet"
    );
    v.simulate_keystrokes("escape");
    assert_eq!(shared(&mut h, &mut v), [Vec::new()], "over");
    v.simulate_mouse_up(at(122., 1), MouseButton::Left, none);
    assert_eq!(shared(&mut h, &mut v), Vec::<Vec<(u32, u32, u32)>>::new());

    let mut vm = h.window.update(&mut v, |s, _, cx| s.jam.read(cx).vm.clone()).unwrap();
    vm.drags = vec![DragVm {
        name: "Robin".into(),
        at: vec![pf_proto::JamDragAt {
            track: 2,
            start: 48_000,
            length: 48_000,
        }],
    }];
    h.window
        .update(&mut v, |s, _, cx| s.jam.update(cx, |j, cx| j.set_vm(vm, cx)))
        .unwrap();
    draw(&mut v);
    let drawn = jam(&h, &mut v, |j, _, _| {
        let s = j.song.clone().unwrap();
        j.others(&s).iter().map(|o| (o.row, o.name.clone())).collect::<Vec<_>>()
    });
    assert_eq!(drawn, [(1, "Robin".to_owned())]);
}

/// #1452: a track someone records on offers no Delete, and a question about another song goes with it.
#[gpui::test]
fn the_shared_question_keeps_the_jams_words_up_to_date(cx: &mut TestAppContext) {
    let (h, mut v) = jam_window("jam-asks-live", &json!([track(1, "")]), cx);
    let set_vm = |v: &mut VisualTestContext, vm: JamVm| {
        h.window
            .update(v, |s, _, cx| s.jam.update(cx, |j, cx| j.set_vm(vm, cx)))
            .unwrap();
        draw(v);
    };
    jam(&h, &mut v, |j, _, cx| {
        j.ask(Ask::Track(json!({ "track": 1 }), std::collections::BTreeSet::new()), cx);
    });
    draw(&mut v);
    assert!(v.debug_bounds("confirm-yes").is_some());
    let mut locked = open(&json!([track(1, "")]));
    locked.open.as_mut().unwrap().locks = vec![pf_core::jam::vm::LockVm {
        name: "Robin".into(),
        tracks: None,
        mine: false,
    }];
    set_vm(&mut v, locked);
    assert!(v.debug_bounds("confirm-no").is_some() && v.debug_bounds("confirm-yes").is_none());
    let mut other = open(&json!([track(1, "")]));
    other.open.as_mut().unwrap().id = "s2".into();
    set_vm(&mut v, other);
    assert!(v.debug_bounds("confirm-no").is_none(), "gone with its song");
}

fn a_region(id: u32, by: &str) -> Value {
    json!({ "id": id, "blob": "b", "ext": "flac", "by": by, "start": 0, "in": 0, "length": 48_000 })
}

fn on_one_track(clips: &Value) -> JamVm {
    open(&json!([{ "id": 1, "name": "Gtr", "by": "", "clips": clips }]))
}

#[gpui::test]
fn picks_follow_in_a_second_room_too(cx: &mut TestAppContext) {
    let h = shell("jam-second-room", false, cx);
    let mut first = on_one_track(&json!([a_region(10, "")]));
    first.open.as_mut().unwrap().moves = vec![(5, [(8, 10)].into())];
    set(&h, first, cx);
    set(&h, JamVm::default(), cx); // left; another room's core counts from 1 again
    let mut guessed = on_one_track(&json!([a_region(10, "")]));
    guessed.open.as_mut().unwrap().id = "s9".into();
    guessed.open.as_mut().unwrap().pending = 1;
    set(&h, guessed, cx);
    h.window
        .update(cx, |s, _, cx| s.jam.update(cx, |j, _| j.sel = ["10".into()].into()))
        .unwrap();
    let mut real = on_one_track(&json!([a_region(10, "Bob"), a_region(11, "")]));
    real.open.as_mut().unwrap().id = "s9".into();
    real.open.as_mut().unwrap().moves = vec![(1, [(10, 11)].into())];
    set(&h, real, cx);
    let sel = h.window.update(cx, |s, _, cx| s.jam.read(cx).sel.clone()).unwrap();
    assert_eq!(sel.into_iter().collect::<Vec<_>>(), ["11"], "never Bob's");
}

#[gpui::test]
fn an_arm_follows_its_track(cx: &mut TestAppContext) {
    let h = shell("jam-arm-follows", false, cx);
    let mut guessed = open(&json!([track(1, ""), track(2, "")]));
    guessed.open.as_mut().unwrap().pending = 1;
    set(&h, guessed, cx);
    h.window
        .update(cx, |s, _, cx| {
            s.jam
                .update(cx, |j, _| j.rec.arms = vec![("mic".into(), Some(json!(2)))]);
        })
        .unwrap();
    let mut real = open(&json!([track(1, ""), track(2, "Bob"), track(3, "")]));
    real.open.as_mut().unwrap().moves = vec![(1, [(2, 3)].into())];
    set(&h, real, cx);
    assert_eq!(arms(&h, cx), vec![("mic".to_owned(), Some(json!(3)))]);
}

#[gpui::test]
fn a_drag_under_way_never_moves_bobs(cx: &mut TestAppContext) {
    let mut h = shell("jam-drag-follows", false, cx);
    let mut guessed = on_one_track(&json!([a_region(10, "")]));
    guessed.open.as_mut().unwrap().pending = 1;
    set(&h, guessed, cx);
    let d = super::model::Drag::Move {
        picks: vec![(0, 0, 0.0)],
        from: 0.0,
        by: 96_000.0,
        t0: 0,
        dt: 0,
        grab: 0,
        copy: false,
    };
    h.window
        .update(cx, |s, _, cx| s.jam.update(cx, |j, _| j.drag = Some(d)))
        .unwrap();
    let mut real = on_one_track(&json!([a_region(10, "Bob"), a_region(11, "")]));
    real.open.as_mut().unwrap().moves = vec![(1, [(10, 11)].into())];
    set(&h, real, cx);
    sent(&mut h);
    h.window
        .update(cx, |s, _, cx| {
            s.jam.update(cx, |j, _| {
                if let Some(d) = j.drag.take() {
                    j.finish(&d);
                }
            });
        })
        .unwrap();
    for c in sent(&mut h) {
        if let Command::Jam(JamCmd::Op(op)) = c {
            assert_ne!(op["clip"], json!(10), "bob's: {op}");
        }
    }
}

#[gpui::test]
fn a_marker_being_renamed_follows(cx: &mut TestAppContext) {
    let mut h = shell("jam-rename-follows", false, cx);
    let marks = |m: Value| {
        let mut v = on_one_track(&json!([]));
        let o = v.open.as_mut().unwrap();
        o.song = Some(Arc::new(
            json!({ "name": "Blue", "bpm": 120, "tracks": [], "markers": m }),
        ));
        v
    };
    let mut guessed = marks(json!([{ "id": 10, "at": 4, "name": "Marker 1" }]));
    guessed.open.as_mut().unwrap().pending = 1;
    set(&h, guessed, cx);
    h.window
        .update(cx, |s, _, cx| {
            s.jam.update(cx, |j, _| {
                j.nt.song = Some("s1".into());
                j.nt.mode = super::notes::Mode::Rename(json!(10));
            });
        })
        .unwrap();
    let mut real = marks(json!([{ "id": 10, "at": 8, "name": "Bob's" }, { "id": 11, "at": 4, "name": "Marker 1" }]));
    real.open.as_mut().unwrap().moves = vec![(1, [(10, 11)].into())];
    set(&h, real, cx);
    sent(&mut h);
    h.window
        .update(cx, |s, _, cx| s.jam.update(cx, |j, cx| j.note_submit("Chorus", cx)))
        .unwrap();
    cx.run_until_parked();
    let ops: Vec<Value> = sent(&mut h)
        .into_iter()
        .filter_map(|c| match c {
            Command::Jam(JamCmd::Op(op)) => Some(op),
            _ => None,
        })
        .collect();
    assert_eq!(ops[0]["marker"], json!(11), "{ops:?}");
}

/// The same song opened again starts anew, also when the view never saw it closed.
#[gpui::test]
fn the_same_song_opened_again_keeps_no_guess(cx: &mut TestAppContext) {
    let h = shell("jam-reopened", false, cx);
    let mut guessed = on_one_track(&json!([a_region(10, "")]));
    guessed.open.as_mut().unwrap().since = 1;
    guessed.open.as_mut().unwrap().pending = 1;
    set(&h, guessed, cx);
    h.window
        .update(cx, |s, _, cx| s.jam.update(cx, |j, _| j.sel = ["10".into()].into()))
        .unwrap();
    let mut again = on_one_track(&json!([a_region(10, "Bob")]));
    again.open.as_mut().unwrap().since = 2;
    set(&h, again, cx);
    let sel = h.window.update(cx, |s, _, cx| s.jam.read(cx).sel.clone()).unwrap();
    assert!(sel.is_empty(), "10 is Bob's now");
}

/// A reply to a note the room refused: its words stay in the box, as a new note.
#[gpui::test]
fn words_typed_about_something_refused_are_kept(cx: &mut TestAppContext) {
    let h = shell("jam-words-kept", false, cx);
    set(&h, on_one_track(&json!([])), cx);
    h.window
        .update(cx, |s, _, cx| {
            s.jam.update(cx, |j, cx| {
                j.nt.mode = super::notes::Mode::Reply(json!(10));
                j.nt.input.update(cx, |t, cx| t.set_text("louder here", cx));
            });
        })
        .unwrap();
    let mut refused = on_one_track(&json!([]));
    refused.open.as_mut().unwrap().moves = vec![(1, [(10, pf_core::jam::state::GONE + 3)].into())];
    set(&h, refused, cx);
    let kept = |s: &mut crate::views::Shell, _: &mut Window, cx: &mut Context<crate::views::Shell>| {
        let j = s.jam.read(cx);
        (
            matches!(j.nt.mode, super::notes::Mode::New),
            j.nt.input.read(cx).text().to_owned(),
        )
    };
    assert_eq!(h.window.update(cx, kept).unwrap(), (true, "louder here".to_owned()));
}

/// What takes a while, or goes to the room at once, waits until every id here is the room's.
#[gpui::test]
fn a_track_the_room_hasnt_answered_for_is_not_duplicated_or_kept_armed(cx: &mut TestAppContext) {
    let mut h = shell("jam-id-waits", false, cx);
    let mut guessed = open(&json!([track(1, ""), track(2, "")]));
    guessed.open.as_mut().unwrap().pending = 1;
    set(&h, guessed.clone(), cx);
    sent(&mut h);
    let waits = |h: &Harness, cx: &mut TestAppContext| {
        h.window
            .update(cx, |s, _, cx| {
                s.jam.update(cx, |j, _| {
                    j.rec.arms = vec![("mic".into(), Some(json!(2)))];
                    j.rec_save();
                    (j.id_waits([&json!(2)]), j.rec.save_due)
                })
            })
            .unwrap()
    };
    assert_eq!(waits(&h, cx), (true, true));
    guessed.open.as_mut().unwrap().pending = 0;
    set(&h, guessed, cx);
    let due = h.window.update(cx, |s, _, cx| s.jam.read(cx).rec.save_due).unwrap();
    assert!(!due, "kept now");
    assert_eq!(waits(&h, cx), (false, false));
}

#[gpui::test]
fn a_fader_drag_stays_on_its_track(cx: &mut TestAppContext) {
    let two = json!([track(1, ""), track(2, "")]);
    let (mut h, mut v) = jam_window("jam-fader-moves", &two, cx);
    let put = |h: &Harness, v: &mut VisualTestContext, vm: JamVm| {
        h.window
            .update(v, |s, _, cx| s.jam.update(cx, |j, cx| j.set_vm(vm, cx)))
            .unwrap();
        draw(v);
    };
    let mut guessed = open(&two);
    guessed.open.as_mut().unwrap().pending = 1;
    put(&h, &mut v, guessed);
    let at = v.debug_bounds("jam-volume-1").unwrap().center();
    sent(&mut h);
    v.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    draw(&mut v);
    sent(&mut h);
    let mut real = open(&json!([track(1, ""), track(2, "Bob"), track(3, "")]));
    real.open.as_mut().unwrap().moves = vec![(1, [(2, 3)].into())];
    put(&h, &mut v, real);
    v.simulate_mouse_move(at + point(px(6.), px(0.)), MouseButton::Left, Modifiers::none());
    let ops = jam_ops(&mut h, &mut v);
    assert!(ops.iter().all(|o| o["track"] != json!(2)), "{ops:?}");
}

#[gpui::test]
fn a_fader_drag_survives_a_friends_delete(cx: &mut TestAppContext) {
    let (mut h, mut v) = jam_window(
        "jam-fader-deleted",
        &json!([track(1, ""), track(2, ""), track(3, "Bob")]),
        cx,
    );
    draw(&mut v);
    let at = v.debug_bounds("jam-volume-1").unwrap().center();
    v.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    draw(&mut v);
    sent(&mut h);
    let vm = open(&json!([track(2, ""), track(3, "Bob")]));
    h.window
        .update(&mut v, |s, _, cx| s.jam.update(cx, |j, cx| j.set_vm(vm, cx)))
        .unwrap();
    draw(&mut v);
    v.simulate_mouse_move(at + point(px(6.), px(0.)), MouseButton::Left, Modifiers::none());
    let ops = jam_ops(&mut h, &mut v);
    assert!(!ops.is_empty() && ops.iter().all(|o| o["track"] == json!(2)), "{ops:?}");
}

/// An unanswered edit holds up a take on a guessed track only: R works right after a fader is touched.
#[gpui::test]
fn only_a_guessed_track_waits(cx: &mut TestAppContext) {
    let h = shell("jam-guess-waits", false, cx);
    let mut vm = open(&json!([track(1, ""), track(2, "")]));
    let o = vm.open.as_mut().unwrap();
    (o.pending, o.next) = (1, 2);
    set(&h, vm, cx);
    let waits = h.window.update(cx, |s, _, cx| {
        s.jam.update(cx, |j, _| {
            j.rec.arms = vec![("mic".into(), Some(json!(1))), ("line".into(), Some(json!(2)))];
            j.rec_save();
            (j.id_waits([&json!(1)]), j.id_waits([&json!(2)]), j.rec.save_due)
        })
    });
    assert_eq!(waits.unwrap(), (false, true, true));
}

/// 1100 x 720 at 150 % is 733 x 480 design px: the Console gives way, two tracks stay.
#[gpui::test]
fn the_console_leaves_room_for_two_tracks_in_a_small_window(cx: &mut TestAppContext) {
    let h = shell("jam-mix-small", false, cx);
    h.room.send_modify(|r| r.phase = Phase::Joined);
    cx.run_until_parked();
    set(&h, open(&json!([track(1, "ann"), track(2, "bo"), track(3, "cy")])), cx);
    h.window
        .update(cx, |s, _, cx| {
            s.pane = Pane::Jam;
            s.jam.update(cx, |j, cx| j.set_mix(true, cx));
        })
        .unwrap();
    let mut v = VisualTestContext::from_window(h.window.into(), cx);
    v.simulate_resize(gpui::size(px(733.), px(480.)));
    v.run_until_parked();
    v.update(|w, _| w.refresh());
    v.run_until_parked();
    let (tracks, row) = h
        .window
        .update(&mut v, |s, _, cx| {
            let j = s.jam.read(cx);
            (j.bounds.get().size.height, super::model::row_h(j.size()))
        })
        .unwrap();
    assert!(tracks >= px(RULER_H + 2. * row), "{tracks:?} for rows of {row}");
}

/// #1622: the song chat's words, the room's own lines included, are selected and copied as a channel's.
#[gpui::test]
fn the_song_chats_text_is_selected_and_copied(cx: &mut TestAppContext) {
    let (h, mut v) = jam_window("jam-select", &json!([track(1, "")]), cx);
    let line = |i: u32, system: bool, text: &str| pf_core::MessageVm {
        key: format!("s{i}"),
        id: Some(pf_proto::MsgId(i)),
        from: None,
        name: "Robin".into(),
        text: text.into(),
        ts: pf_proto::Ms(u64::from(i)),
        mine: false,
        edited: false,
        delivery: pf_core::Delivery::Sent,
        pinned: false,
        reply: None,
        image: None,
        poll: None,
        riff: None,
        file: None,
        reactions: Vec::new(),
        fwd: None,
        mentions_me: false,
        system,
    };
    let chat = pf_core::ChatVm {
        songs: vec![pf_core::ChannelVm {
            name: "jam:s1".into(),
            messages: vec![line(1, true, "Jo added a track"), line(2, false, "sounds good")],
            unread: 0,
            was: None,
            topic: String::new(),
            read: pf_proto::Ms(0),
            mentions: 0,
            typing: Vec::new(),
            pins: Vec::new(),
        }],
        ..pf_core::ChatVm::default()
    };
    jam(&h, &mut v, |j, _, cx| {
        j.side = Side::Chat;
        j.set_chat(chat.clone(), cx);
        cx.notify();
    });
    draw(&mut v);
    let list = jam(&h, &mut v, |j, _, _| j.sc.scroll.bounds());
    let none = Modifiers::none();
    let from = list.origin + gpui::point(gpui::px(2.), gpui::px(2.));
    let to = list.bottom_right() - gpui::point(gpui::px(20.), gpui::px(4.));
    v.simulate_mouse_down(from, MouseButton::Left, none);
    v.simulate_mouse_move(to, MouseButton::Left, none);
    v.simulate_mouse_up(to, MouseButton::Left, none);
    v.simulate_keystrokes("secondary-c");
    let got = v.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
    assert!(
        got.starts_with("Jo added a track  ") && got.contains("\nRobin") && got.ends_with("\nsounds good"),
        "{got:?}"
    );
}
