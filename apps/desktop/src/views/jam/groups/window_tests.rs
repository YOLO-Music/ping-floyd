//! A group in a real window: its R, and folding staying your own.
use gpui::TestAppContext;
use serde_json::json;

use super::super::window_tests::open;
use crate::views::harness::shell;

#[gpui::test]
fn a_groups_r_arms_the_members_that_had_an_input_and_folding_is_yours(cx: &mut TestAppContext) {
    let h = shell("jam-group-arm", false, cx);
    let tracks = json!([{ "id": 1, "name": "A", "clips": [] }, { "id": 2, "name": "B", "clips": [] }]);
    let mut vm = open(&tracks);
    let song = std::sync::Arc::make_mut(vm.open.as_mut().unwrap().song.as_mut().unwrap());
    song["groups"] = json!([{ "id": 9, "name": "Rhythm", "color": 0, "tracks": [1, 2] }]);
    h.window
        .update(cx, |s, _, cx| {
            s.jam.update(cx, |j, cx| {
                j.set_vm(vm, cx);
                let mut mix = pf_core::Mixer::load(&pf_core::testing::MemStorage::default()).vm();
                mix.strips.truncate(1);
                mix.strips[0].arm = "mic".into();
                j.player = super::super::play::Player::new(None, None, Some(tokio::sync::watch::channel(mix).1));
                let (g, one) = (json!(9), json!(1));
                // nothing has had an input yet: it says so and arms nothing
                j.group_arm(&g, cx);
                assert!(j.rec.arms.is_empty() && j.status.is_some());
                j.rec.inputs.insert(one.to_string(), "mic".into());
                j.group_arm(&g, cx);
                assert_eq!(j.rec.arms, vec![("mic".to_owned(), Some(one))]);
                j.group_arm(&g, cx);
                assert_eq!(j.rec.arms, vec![]);

                j.toggle_fold(&g, cx);
                let s = j.song.clone().unwrap();
                assert!(s.groups[0].folded);
                let rows = super::super::rows(&s, j.size(), j.own_heights(), &j.folders);
                assert!(rows.iter().all(|r| r.h <= 0.0));
            });
        })
        .unwrap();
}

#[gpui::test]
fn a_linked_edit_is_refused_whole_while_one_of_its_tracks_records(cx: &mut TestAppContext) {
    let h = shell("jam-group-lock", false, cx);
    let clip = |id: u32| json!({ "id": id, "start": 0, "len": 96000, "offset": 0, "blob": "x", "length": 96000 });
    let mut vm = open(&json!([
        { "id": 1, "name": "A", "clips": [clip(11)] },
        { "id": 2, "name": "B", "clips": [clip(12)] },
    ]));
    let o = vm.open.as_mut().unwrap();
    std::sync::Arc::make_mut(o.song.as_mut().unwrap())["groups"] =
        json!([{ "id": 9, "name": "Drums", "color": 0, "tracks": [1, 2] }]);
    o.locks = vec![pf_core::jam::vm::LockVm {
        name: "Ben".into(),
        tracks: Some(vec![json!(2)]),
        mine: false,
    }];
    h.window
        .update(cx, |s, _, cx| {
            s.jam.update(cx, |j, cx| {
                j.set_vm(vm, cx);
                let song = j.song.clone().unwrap();
                j.sel = std::collections::BTreeSet::from([song.tracks[0].clips[0].key.clone()]);
                j.link_sel();
                assert_eq!(j.sel.len(), 2);
                // with the chip off it is one region again, and that one may still go
                let all = super::super::model::delete_ops(&song, &j.sel);
                j.ops(all);
                assert_eq!(j.status.as_deref(), Some("Ben is recording on “B”: wait for the take."));
                j.toggle_linked(&json!(9), cx);
                assert!(!j.song.as_ref().unwrap().groups[0].linked);
            });
        })
        .unwrap();
}
