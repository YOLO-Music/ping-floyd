//! The jam room in a real window (views/harness.rs): what a friend would notice.

use std::sync::Arc;

use gpui::TestAppContext;
use pf_core::jam::storage::Meter;
use pf_core::jam::vm::{JamVm, SongVm, TransferVm};
use serde_json::{Value, json};

use crate::views::harness::{Harness, shell};

fn open(tracks: &Value) -> JamVm {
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
        }),
        ..JamVm::default()
    }
}

fn set(h: &Harness, vm: JamVm, cx: &mut TestAppContext) {
    h.window
        .update(cx, |s, _, cx| s.jam.update(cx, |j, cx| j.set_vm(vm, cx)))
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
fn a_track_added_with_an_input_comes_armed(cx: &mut TestAppContext) {
    let h = shell("jam-arm-new", false, cx);
    set(&h, open(&json!([{ "id": 1, "name": "Vocal", "clips": [] }])), cx);
    h.window
        .update(cx, |s, _, cx| {
            s.jam
                .update(cx, |j, _| j.rec.arm_next = Some(("mic".into(), vec![json!(1)])));
        })
        .unwrap();
    let two = json!([{ "id": 1, "name": "Vocal", "clips": [] }, { "id": 2, "name": "Track 2", "clips": [] }]);
    set(&h, open(&two), cx);
    let arms = h.window.update(cx, |s, _, cx| s.jam.read(cx).rec.arms.clone()).unwrap();
    assert_eq!(arms, vec![("mic".to_owned(), Some(json!(2)))]);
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
