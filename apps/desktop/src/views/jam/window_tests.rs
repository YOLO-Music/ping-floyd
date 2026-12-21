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
