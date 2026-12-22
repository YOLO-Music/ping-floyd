use super::*;
use crate::rules::str_of;
use std::collections::HashSet;

fn who(id: u32, name: &str) -> Who {
    Who {
        id,
        name: name.into(),
        ..Who::default()
    }
}

fn admin() -> Who {
    Who {
        id: 3,
        name: "ann".into(),
        admin: true,
        ..Who::default()
    }
}

/// The tests' `apply`: take the changed song (or drop a removed one) into the list.
fn apply(songs: &mut Vec<Value>, c: &Value) {
    assert!(c.get("error").is_none(), "{c}");
    if let Some(id) = c.get("removed") {
        songs.retain(|s| s.get("id") != Some(id));
    } else {
        let s = c["song"].clone();
        songs.retain(|x| x.get("id") != s.get("id"));
        songs.push(s);
    }
}

fn opts(now: u64) -> JamOpts {
    JamOpts::at(now)
}

fn change(songs: &[Value], msg: Value, me: &Who) -> Value {
    jam_change(songs, &msg, me, &opts(1000))
}

fn error_of(v: &Value) -> String {
    v["error"].as_str().unwrap_or("").to_string()
}

#[test]
fn the_timeline_doc_who_may_delete_and_limits() {
    let (alice, bob) = (who(1, "alice"), who(2, "bob"));
    let mut songs: Vec<Value> = vec![];
    let c = change(
        &songs,
        json!({"do":"new","name":" Riff\u{0} ","bpm":97.4,"beats":3}),
        &alice,
    );
    apply(&mut songs, &c);
    let s = songs[0].clone();
    assert_eq!(
        (
            s["name"].as_str(),
            s["bpm"].clone(),
            s["beats"].clone(),
            s["by"].as_str()
        ),
        (Some("Riff"), json!(97), json!(3), Some("alice"))
    );
    assert_eq!(s["tracks"], json!([]));
    let sid = s["id"].clone();
    assert!(error_of(&change(&songs, json!({"do":"edit","song":sid,"beats":13}), &bob)).contains("1 to 12"));
    assert!(error_of(&change(&songs, json!({"do":"edit","song":sid,"bpm":400}), &bob)).contains("30 to 300"));
    let c = change(&songs, json!({"do":"edit","song":sid,"bpm":120,"beats":4}), &bob);
    apply(&mut songs, &c);
    let c = change(&songs, json!({"do":"addtrack","song":sid}), &bob);
    apply(&mut songs, &c);
    let t = songs[0]["tracks"][0].clone();
    assert_eq!(
        (
            t["name"].clone(),
            t["by"].clone(),
            t["gain"].clone(),
            t["pan"].clone(),
            t["stereo"].clone(),
            t["mute"].clone(),
            t["clips"].clone()
        ),
        (
            json!("bob's track"),
            json!("bob"),
            json!(1),
            json!(0),
            json!(true),
            json!(false),
            json!([])
        )
    );
    let tid = t["id"].clone();
    let c = change(
        &songs,
        json!({"do":"track","song":sid,"track":tid,"gain":9,"pan":-0.25,"stereo":false,"mute":"yes","name":"Bass"}),
        &alice,
    );
    apply(&mut songs, &c);
    let t = songs[0]["tracks"][0].clone();
    assert_eq!(
        (
            t["name"].clone(),
            t["gain"].clone(),
            t["pan"].clone(),
            t["stereo"].clone(),
            t["mute"].clone()
        ),
        (json!("Bass"), json!(2), json!(-0.25), json!(false), json!(false))
    );
    let c = change(
        &songs,
        json!({"do":"track","song":sid,"track":tid,"eq":{"low":20,"mid":-3.3,"freq":3000,"hp":80,"x":1}}),
        &bob,
    );
    apply(&mut songs, &c);
    assert_eq!(
        songs[0]["tracks"][0]["eq"],
        json!({"low":12,"mid":-3.5,"freq":3000,"high":0,"hp":80})
    );
    assert!(
        error_of(&change(
            &songs,
            json!({"do":"track","song":sid,"track":tid,"eq":"loud"}),
            &bob
        ))
        .contains("EQ")
    );
    let c = change(
        &songs,
        json!({"do":"track","song":sid,"track":tid,"eq":{"freq":300}}),
        &bob,
    );
    apply(&mut songs, &c);
    assert!(songs[0]["tracks"][0].get("eq").is_none(), "flat: none");

    // uploads
    let take =
        json!({"do":"upload","song":sid,"track":tid,"ext":"flac","size":1000,"start":48000,"in":128,"length":96000});
    let with = |k: &str, v: Value| {
        let mut x = take.clone();
        x[k] = v;
        x
    };
    assert!(error_of(&change(&songs, with("ext", json!("exe")), &alice)).contains("FLAC"));
    assert!(error_of(&change(&songs, with("size", json!(JAM_FILE_MAX + 1.0)), &alice)).contains("50 MB"));
    assert!(error_of(&change(&songs, with("start", json!(-1)), &alice)).contains("no place"));
    assert!(
        error_of(&change(
            &songs,
            with("lanes", json!([{"start":0,"in":0,"length":0}])),
            &alice
        ))
        .contains("no place")
    );
    assert!(error_of(&change(&songs, with("track", json!(99)), &alice)).contains("gone"));
    let mut small = opts(1000);
    small.caps.room_max = 500.0;
    assert!(error_of(&jam_change(&songs, &take, &alice, &small)).contains("room is full"));
    // a loop take: three passes in one file, the last one plays
    let lanes: Vec<Value> = (0..3)
        .map(|k| json!({"start":96000,"in":128 + k * 96000,"length":96000}))
        .collect();
    let up = change(&songs, with("lanes", json!(lanes)), &alice)["upload"].clone();
    assert_eq!(
        (
            up["track"].clone(),
            up["ext"].clone(),
            up["start"].clone(),
            up["in"].clone(),
            up["lanes"].as_array().map(Vec::len)
        ),
        (tid.clone(), json!("flac"), json!(48000), json!(128), Some(3))
    );
    let c = jam_add(&songs, &up, &json!("blob-1"), &alice, 1000, &JamCaps::default());
    apply(&mut songs, &c);
    let mut c1 = songs[0]["tracks"][0]["clips"][0].clone();
    assert_eq!(
        (
            c1["blob"].clone(),
            c1["by"].clone(),
            c1["lane"].clone(),
            c1["start"].clone(),
            c1["in"].clone(),
            c1["length"].clone()
        ),
        (
            json!("blob-1"),
            json!("alice"),
            json!(2),
            json!(96000),
            json!(128 + 2 * 96000),
            json!(96000)
        )
    );
    let cid = c1["id"].clone();
    let c = change(
        &songs,
        json!({"do":"clip","song":sid,"track":tid,"clip":cid,"lane":0}),
        &bob,
    );
    apply(&mut songs, &c);
    c1 = songs[0]["tracks"][0]["clips"][0].clone();
    assert_eq!((c1["lane"].clone(), c1["in"].clone()), (json!(0), json!(128)));
    assert!(
        error_of(&change(
            &songs,
            json!({"do":"clip","song":sid,"track":tid,"clip":cid,"lane":3}),
            &bob
        ))
        .contains("pass")
    );
    let c = change(
        &songs,
        json!({"do":"clip","song":sid,"track":tid,"clip":cid,"start":100_000}),
        &bob,
    );
    apply(&mut songs, &c);
    c1 = songs[0]["tracks"][0]["clips"][0].clone();
    assert_eq!(c1["start"], json!(100_000));
    assert_eq!(
        c1["lanes"]
            .as_array()
            .map(|l| l.iter().map(|x| x["start"].clone()).collect::<Vec<_>>()),
        Some(vec![json!(100_000); 3])
    );
    assert!(
        error_of(&change(
            &songs,
            json!({"do":"clip","song":sid,"track":tid,"clip":cid,"start":-5}),
            &bob
        ))
        .contains("before the song")
    );
    // an imported file: a new track named after it
    let imp = change(
        &songs,
        json!({"do":"upload","song":sid,"name":"Drums","ext":"mp3","size":10,"start":0,"in":0,"length":4800}),
        &bob,
    )["upload"]
        .clone();
    let c = jam_add(&songs, &imp, &json!("blob-2"), &bob, 1000, &JamCaps::default());
    apply(&mut songs, &c);
    let names: Vec<(String, Vec<String>)> = tracks_of(&songs[0])
        .iter()
        .map(|x| {
            (
                str_of(x.get("name")).to_string(),
                clips_arr(x).iter().map(|y| str_of(y.get("blob")).to_string()).collect(),
            )
        })
        .collect();
    assert_eq!(
        names,
        vec![
            ("Bass".to_string(), vec!["blob-1".to_string()]),
            ("Drums".to_string(), vec!["blob-2".to_string()])
        ]
    );
    let ids: HashSet<String> = tracks_of(&songs[0])
        .iter()
        .flat_map(|x| std::iter::once(x["id"].to_string()).chain(clips_arr(x).iter().map(|y| y["id"].to_string())))
        .collect();
    assert_eq!(ids.len(), 4, "ids are never reused");
    assert_eq!(jam_list(&songs)[0]["trackCount"], json!(2));
    // the track order: exactly a permutation of the song's track ids
    let (ta, tb) = (songs[0]["tracks"][0]["id"].clone(), songs[0]["tracks"][1]["id"].clone());
    for bad in [
        json!([ta]),
        json!([ta, ta]),
        json!([ta, tb, 99]),
        json!([tb, ta.to_string()]),
        json!("x"),
        Value::Null,
        json!([{}, {}]),
    ] {
        assert!(
            error_of(&change(&songs, json!({"do":"order","song":sid,"tracks":bad}), &bob))
                .contains("changed meanwhile"),
            "{bad}"
        );
    }
    let c = change(&songs, json!({"do":"order","song":sid,"tracks":[tb, ta]}), &bob);
    apply(&mut songs, &c);
    assert_eq!(songs[0]["tracks"][0]["name"], json!("Drums"));
    // who may delete: the maker or an admin
    let c = change(&songs, json!({"do":"delclip","song":sid,"track":ta,"clip":cid}), &bob);
    assert!(error_of(&c).contains("Only whoever recorded it"));
    let c = change(
        &songs,
        json!({"do":"delclip","song":sid,"track":ta,"clip":cid}),
        &admin(),
    );
    assert_eq!(c["freed"], json!(["blob-1"]));
    assert!(error_of(&change(&songs, json!({"do":"delsong","song":sid}), &bob)).contains("Only whoever made the song"));
    let c = change(&songs, json!({"do":"delsong","song":sid}), &alice);
    assert_eq!(c["removed"], sid);
    assert_eq!(c["freed"].as_array().map(Vec::len), Some(2));
}

#[test]
fn locks_hold_other_recorders_out() {
    let (alice, bob) = (who(1, "alice"), who(2, "bob"));
    let mut songs: Vec<Value> = vec![];
    let c = change(&songs, json!({"do":"new","name":"S"}), &alice);
    apply(&mut songs, &c);
    let sid = songs[0]["id"].clone();
    for _ in 0..2 {
        let c = change(&songs, json!({"do":"addtrack","song":sid}), &alice);
        apply(&mut songs, &c);
    }
    let (ta, tb) = (songs[0]["tracks"][0]["id"].clone(), songs[0]["tracks"][1]["id"].clone());
    let l = change(&songs, json!({"do":"lock","song":sid,"tracks":[ta],"takes":2}), &alice);
    let lock = l["lock"].clone();
    assert_eq!(
        (lock["tracks"].clone(), lock["takes"].clone(), lock["since"].clone()),
        (json!([ta]), json!(2), json!(1000))
    );
    assert!(error_of(&change(&songs, json!({"do":"lock","song":sid,"tracks":[999]}), &alice)).contains("gone"));
    assert!(error_of(&change(&songs, json!({"do":"lock","song":sid,"tracks":"x"}), &alice)).contains("Bad tracks"));
    assert!(
        error_of(&change(
            &songs,
            json!({"do":"lock","song":sid,"tracks":[ta],"takes":0}),
            &alice
        ))
        .contains("Bad tracks")
    );
    let held = JamOpts {
        locks: vec![Lock {
            id: 1,
            name: "alice".into(),
            song: sid.clone(),
            tracks: Some(vec![ta.clone()]),
            takes: 2,
        }],
        ..opts(1000)
    };
    let held_c = |m: Value, me: &Who| jam_change(&songs, &m, me, &held);
    assert!(error_of(&held_c(json!({"do":"lock","song":sid,"tracks":[ta]}), &bob)).contains("recording on that track"));
    assert!(
        held_c(json!({"do":"lock","song":sid,"tracks":[tb]}), &bob)
            .get("lock")
            .is_some()
    );
    assert!(error_of(&held_c(json!({"do":"deltrack","song":sid,"track":ta}), &bob)).contains("recording on “"));
    assert!(
        held_c(json!({"do":"track","song":sid,"track":ta,"gain":1.5}), &bob)
            .get("song")
            .is_some(),
        "mix stays open"
    );
    assert!(
        held_c(json!({"do":"deltrack","song":sid,"track":tb}), &bob)
            .get("song")
            .is_some(),
        "other tracks stay open"
    );
    assert!(error_of(&held_c(json!({"do":"edit","song":sid,"bpm":100}), &bob)).contains("the tempo and meter wait"));
    assert!(
        held_c(json!({"do":"edit","song":sid,"name":"Renamed"}), &bob)
            .get("song")
            .is_some()
    );
    assert!(
        error_of(&held_c(json!({"do":"delsong","song":sid}), &alice)).is_empty()
            || held_c(json!({"do":"delsong","song":sid}), &alice)
                .get("removed")
                .is_some(),
        "the holder's own lock never blocks"
    );
    assert!(error_of(&held_c(json!({"do":"delsong","song":sid}), &bob)).contains("is recording"));
    // an older app's lock (no tracks): the whole song
    let whole = JamOpts {
        locks: vec![Lock {
            id: 1,
            name: "alice".into(),
            song: sid.clone(),
            tracks: None,
            takes: 0,
        }],
        ..opts(1000)
    };
    assert!(
        error_of(&jam_change(
            &songs,
            &json!({"do":"track","song":sid,"track":ta,"gain":1}),
            &bob,
            &whole
        ))
        .contains("is recording")
    );
    // others' takes are kept free: 16 tracks cap counts the 2 takes being recorded
    let mut full = songs[0].clone();
    for _ in 0..13 {
        let c = change(&[full.clone()], json!({"do":"addtrack","song":sid}), &alice);
        full = c["song"].clone();
    }
    assert_eq!(tracks_of(&full).len(), 15);
    let one = JamOpts {
        locks: vec![Lock {
            id: 1,
            name: "alice".into(),
            song: sid.clone(),
            tracks: Some(vec![json!(1)]),
            takes: 3,
        }],
        ..opts(1000)
    };
    assert!(
        error_of(&jam_change(
            &[full.clone()],
            &json!({"do":"addtrack","song":sid}),
            &bob,
            &one
        ))
        .contains("counting the takes being recorded")
    );
}

#[test]
fn locks_and_rec_of_expire() {
    let m = JamMember {
        id: 1,
        name: "a".into(),
        jam_lock: Some(JamLock {
            song: json!("s"),
            tracks: Some(vec![json!(1)]),
            takes: None,
            since: 1000,
        }),
    };
    assert_eq!(jam_locks_of(std::slice::from_ref(&m), 1000 + JAM_LOCK_MS - 1).len(), 1);
    assert!(jam_locks_of(std::slice::from_ref(&m), 1000 + JAM_LOCK_MS).is_empty());
    assert_eq!(rec_of(&m, 2000), json!({"rec":"s","recTracks":[1]}));
    assert_eq!(rec_of(&m, 1000 + JAM_LOCK_MS), json!({}));
    assert_eq!(jam_locks_of(&[m], 0).first().map(|l| l.takes), Some(0));
}

#[test]
fn split_join_and_the_song_caps() {
    let alice = who(1, "alice");
    let mut songs: Vec<Value> = vec![];
    let c = change(&songs, json!({"do":"new","name":"S"}), &alice);
    apply(&mut songs, &c);
    let sid = songs[0]["id"].clone();
    let imp = change(
        &songs,
        json!({"do":"upload","song":sid,"name":"T","ext":"wav","size":10,"start":0,"in":0,"length":96000}),
        &alice,
    )["upload"]
        .clone();
    let c = jam_add(&songs, &imp, &json!("b1"), &alice, 1000, &JamCaps::default());
    apply(&mut songs, &c);
    let t = songs[0]["tracks"][0].clone();
    let (tid, cid) = (t["id"].clone(), t["clips"][0]["id"].clone());
    assert!(
        error_of(&change(
            &songs,
            json!({"do":"split","song":sid,"track":tid,"clip":cid,"at":0}),
            &alice
        ))
        .contains("Split inside")
    );
    let c = change(
        &songs,
        json!({"do":"split","song":sid,"track":tid,"clip":cid,"at":48000}),
        &alice,
    );
    apply(&mut songs, &c);
    let clips = songs[0]["tracks"][0]["clips"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        (
            clips.len(),
            clips[0]["length"].clone(),
            clips[1]["start"].clone(),
            clips[1]["in"].clone(),
            clips[0]["end"].clone()
        ),
        (2, json!(48000), json!(48000), json!(48000), json!(96000))
    );
    assert_ne!(clips[0]["id"], clips[1]["id"]);
    let c = change(
        &songs,
        json!({"do":"join","song":sid,"track":tid,"clip":clips[1]["id"],"with":clips[0]["id"]}),
        &alice,
    );
    apply(&mut songs, &c);
    let j = songs[0]["tracks"][0]["clips"][0].clone();
    assert_eq!(
        (
            songs[0]["tracks"][0]["clips"].as_array().map(Vec::len),
            j["length"].clone()
        ),
        (Some(1), json!(96000))
    );
    // a trim past the end of the recording is refused; fades longer than the take too
    assert!(
        error_of(&change(
            &songs,
            json!({"do":"clip","song":sid,"track":tid,"clip":cid,"length":96001}),
            &alice
        ))
        .contains("past the end")
    );
    assert!(
        error_of(&change(
            &songs,
            json!({"do":"clip","song":sid,"track":tid,"clip":cid,"fadeIn":60000,"fadeOut":60000}),
            &alice
        ))
        .contains("fades")
    );
    let c = change(
        &songs,
        json!({"do":"clip","song":sid,"track":tid,"clip":cid,"gain":9,"fadeIn":10.0}),
        &alice,
    );
    assert_eq!(c["song"]["tracks"][0]["clips"][0]["gain"], json!(4));
    assert_eq!(c["song"]["tracks"][0]["clips"][0]["fadeIn"], json!(10));
    // marker and comment
    let c = change(
        &songs,
        json!({"do":"marker","song":sid,"at":8,"name":" Chorus "}),
        &alice,
    );
    apply(&mut songs, &c);
    assert_eq!(songs[0]["markers"], json!([{"id":4,"at":8,"name":"Chorus"}]));
    let c = change(
        &songs,
        json!({"do":"comment","song":sid,"at":1000,"text":"nice\r\nbit","track":tid}),
        &alice,
    );
    apply(&mut songs, &c);
    assert_eq!(songs[0]["comments"][0]["text"], json!("nice\nbit"));
    let nid = songs[0]["comments"][0]["id"].clone();
    let c = change(
        &songs,
        json!({"do":"comment","song":sid,"comment":nid,"del":true}),
        &who(2, "bob"),
    );
    assert!(error_of(&c).contains("Only whoever wrote it"));
    let c = change(
        &songs,
        json!({"do":"comment","song":sid,"comment":nid,"reply":"yes"}),
        &who(2, "bob"),
    );
    apply(&mut songs, &c);
    assert_eq!(songs[0]["comments"][0]["replies"][0]["text"], json!("yes"));
    // the song's dup shares blobs: deleting one leaves the file
    let c = change(&songs, json!({"do":"dupsong","song":sid}), &alice);
    apply(&mut songs, &c);
    assert_eq!(songs.len(), 2);
    let c = change(&songs, json!({"do":"delsong","song":sid}), &alice);
    assert_eq!(c["freed"], json!([]));
}

#[test]
fn midi_regions_and_notes() {
    let alice = who(1, "alice");
    let mut songs: Vec<Value> = vec![];
    let c = change(&songs, json!({"do":"new"}), &alice);
    apply(&mut songs, &c);
    let sid = songs[0]["id"].clone();
    assert!(
        error_of(&change(
            &songs,
            json!({"do":"midi","song":sid,"start":0,"length":96000,"sound":{"kind":"gong"}}),
            &alice
        ))
        .contains("Unknown sound")
    );
    assert!(
        error_of(&change(
            &songs,
            json!({"do":"midi","song":sid,"start":0,"length":96000,"sound":{"kind":"keys"},"notes":[0,1,2]}),
            &alice
        ))
        .contains("up to 4096 notes")
    );
    let c = change(
        &songs,
        json!({"do":"midi","song":sid,"start":0,"length":96000,"sound":{"kind":"keys"},"name":"K","notes":[480,240,64,100, 0,240,60,90]}),
        &alice,
    );
    apply(&mut songs, &c);
    let r = songs[0]["tracks"][0]["clips"][0].clone();
    assert_eq!(
        (r["notes"].clone(), r["v"].clone(), r["stale"].clone()),
        (json!([0, 240, 60, 90, 480, 240, 64, 100]), json!(1), json!(true)),
        "sorted"
    );
    let (tid, rid) = (songs[0]["tracks"][0]["id"].clone(), r["id"].clone());
    // audio can't go on an instrument track
    assert!(
        error_of(&change(
            &songs,
            json!({"do":"upload","song":sid,"track":tid,"ext":"wav","size":1,"start":0,"in":0,"length":10}),
            &alice
        ))
        .contains("plays an instrument")
    );
    // a tempo change rescales the region and stales its bounce
    let c = change(&songs, json!({"do":"edit","song":sid,"bpm":60}), &alice);
    apply(&mut songs, &c);
    assert_eq!(songs[0]["tracks"][0]["clips"][0]["length"], json!(192_000));
    // a split cuts the notes at the seam
    let c = change(
        &songs,
        json!({"do":"split","song":sid,"track":tid,"clip":rid,"at":48000}),
        &alice,
    );
    let cl = c["song"]["tracks"][0]["clips"].clone();
    assert_eq!(cl[0]["notes"], json!([0, 240, 60, 90]));
    assert_eq!(cl[1]["notes"], json!([0, 240, 64, 100]), "rebased from tick 240");
    // a bounce lands and is stale only when its v moved on
    let up = change(&songs, json!({"do":"upload","song":sid,"track":tid,"bounce":rid,"ext":"flac","size":100,"pre":0,"tail":0,"end":50,"v":1}), &alice)["upload"].clone();
    assert_eq!(up["bounce"], rid);
}

#[test]
fn a_region_moves_to_another_track_and_a_copy_shares_its_file() {
    let alice = who(1, "alice");
    let song = |extra: Value| {
        json!({
            "id": "s1", "name": "T", "bpm": 120, "beats": 4, "by": "alice", "next": 10, "tracks": [
                { "id": 1, "name": "Gtr", "by": "alice", "clips": [
                    { "id": 2, "blob": "b1", "ext": "wav", "size": 100, "by": "alice", "start": 0, "in": 0, "length": 96000 }] },
                { "id": 4, "name": "Bass", "by": "alice", "clips": [] },
                { "id": 5, "name": "Keys", "by": "alice", "sound": {"kind": "synth"}, "clips": [] }
            ], "x": extra
        })
    };
    let songs = vec![song(Value::Null)];
    // a move: the region (same id) leaves its track for the other, at its new start
    let c = change(
        &songs,
        json!({"do":"clip","song":"s1","track":1,"clip":2,"start":48000,"to":4}),
        &alice,
    );
    let t = &c["song"]["tracks"];
    assert_eq!(
        (
            t[0]["clips"].as_array().unwrap().len(),
            t[1]["clips"][0]["id"].clone(),
            t[1]["clips"][0]["start"].clone()
        ),
        (0, json!(2), json!(48000))
    );
    // the kind stays: audio doesn't go on an instrument, a track that isn't there is said
    assert!(
        error_of(&change(
            &songs,
            json!({"do":"clip","song":"s1","track":1,"clip":2,"to":5}),
            &alice
        ))
        .contains("plays an instrument")
    );
    assert_eq!(
        error_of(&change(
            &songs,
            json!({"do":"clip","song":"s1","track":1,"clip":2,"to":9}),
            &alice
        )),
        "That track is gone."
    );
    // a copy: a new id, the same blob, the next id taken, the original where it was
    let c = change(
        &songs,
        json!({"do":"copy","song":"s1","track":1,"clip":2,"start":200_000,"to":4}),
        &alice,
    );
    assert_eq!(
        (
            c["song"]["next"].clone(),
            c["song"]["tracks"][0]["clips"].as_array().unwrap().len()
        ),
        (json!(11), 1)
    );
    let n = &c["song"]["tracks"][1]["clips"][0];
    assert_eq!(
        (n["id"].clone(), n["blob"].clone(), n["start"].clone()),
        (json!(10), json!("b1"), json!(200_000))
    );
    // not before the song, and not onto an instrument
    assert!(
        error_of(&change(
            &songs,
            json!({"do":"copy","song":"s1","track":1,"clip":2,"start":-5}),
            &alice
        ))
        .contains("before the song")
    );
    assert!(
        error_of(&change(
            &songs,
            json!({"do":"copy","song":"s1","track":1,"clip":2,"start":0,"to":5}),
            &alice
        ))
        .contains("plays an instrument")
    );
    // deleting the copy keeps the file the original plays; deleting both frees it
    let mut songs = songs;
    apply(&mut songs, &c);
    let d = change(&songs, json!({"do":"delclip","song":"s1","track":4,"clip":10}), &alice);
    assert_eq!(
        d["freed"].as_array().map_or(0, Vec::len),
        0,
        "the original still plays b1"
    );
}

#[test]
fn numbers_keep_their_integer_form() {
    assert_eq!(numv(1.0).to_string(), "1");
    assert_eq!(numv(0.25).to_string(), "0.25");
    assert_eq!(numv(-0.0).to_string(), "0");
    assert_eq!(numv(f64::NAN), Value::Null);
    assert_eq!(jam_int(Some(&json!(2.0)), 0.0, 5.0), Some(2.0));
    assert_eq!(jam_int(Some(&json!(2.5)), 0.0, 5.0), None);
    assert_eq!(jam_int(Some(&json!("2")), 0.0, 5.0), None);
    assert_eq!(jam_int(Some(&json!(6)), 0.0, 5.0), None);
    assert_eq!(jam_int(None, 0.0, 5.0), None);
    assert_eq!(jam_num(Some(&json!(9)), 0.0, 2.0), Some(2.0));
    assert_eq!(jam_num(Some(&json!(null)), 0.0, 2.0), None);
    assert_eq!(ticks_of(120.0, -24000.0), -480.0);
}

#[test]
fn eq_owner_keys_and_riff_helpers() {
    assert_eq!(
        eq_of(Some(&json!({"low":-20,"hp":7,"freq":5}))),
        Some(json!({"low":-12,"mid":0,"freq":40,"high":0,"hp":0}))
    );
    assert_eq!(eq_of(Some(&json!("x"))), None);
    assert!(!eq_on(eq_of(Some(&json!({}))).as_ref()));
    assert_eq!(
        owner_key_of(Some(&json!("abcdefghijklmnopqrstuv"))),
        Some("abcdefghijklmnopqrstuv".to_string())
    );
    assert_eq!(owner_key_of(Some(&json!("short"))), None);
    assert_eq!(owner_key_of(Some(&json!("has space has space has space"))), None);
    let k = "abcdefghijklmnopqrstuv";
    assert_eq!(
        owner_keys_of(Some(&json!([
            k,
            k,
            "bad",
            "ABCDEFGHIJKLMNOPQRSTUV",
            "abcdefghijklmnopqrstuvw"
        ]))),
        vec![k.to_string(), "ABCDEFGHIJKLMNOPQRSTUV".to_string()]
    );
    assert_eq!(owner_keys_of(Some(&json!("x"))), Vec::<String>::new());
    assert_eq!(riff_text(75.4), "🎸 Riff (1:15)");
    assert_eq!(riff_text(5.0), "🎸 Riff (0:05)");
    assert_eq!(riff_of(&json!({"length":0,"peaks":[]})), None);
    assert_eq!(riff_of(&json!({"length":3,"peaks":"x"})), None);
    assert_eq!(
        riff_of(&json!({"length":99.04,"peaks":[2, -1, "x", 0.456]})),
        Some((60.0, vec![1.0, 0.0, 0.0, 0.46]))
    );
}

#[test]
fn riffs_files_and_the_room_caps() {
    let alice = who(1, "alice");
    let chans = vec!["general".to_string()];
    let caps = JamCaps::default();
    let m = json!({"channel":"general","size":1000,"length":3.16,"peaks":[0.5]});
    let up = riff_change(&[], &m, &alice, &chans, &caps)["upload"].clone();
    assert_eq!(
        (up["ext"].clone(), up["length"].clone(), up["peaks"].clone()),
        (json!("mp3"), json!(3.2), json!([0.5]))
    );
    assert!(
        error_of(&riff_change(
            &[],
            &json!({"channel":"nope","size":1}),
            &alice,
            &chans,
            &caps
        ))
        .contains("channel is gone")
    );
    assert!(
        error_of(&riff_change(
            &[],
            &json!({"channel":"general","size":1,"length":0,"peaks":[]}),
            &alice,
            &chans,
            &caps
        ))
        .contains("up to 60 seconds")
    );
    assert!(
        error_of(&riff_change(
            &[],
            &json!({"channel":"general","size":3_000_000,"length":3,"peaks":[]}),
            &alice,
            &chans,
            &caps
        ))
        .contains("2 MB")
    );
    let e = riff_add(&[], &up, &json!("rb"), &alice, &chans, 77, &caps)["entry"].clone();
    assert_eq!(
        (
            e["text"].clone(),
            e["riff"]["blob"].clone(),
            e["from"].clone(),
            e["ts"].clone()
        ),
        (json!("🎸 Riff (0:03)"), json!("rb"), json!(1), json!(77))
    );
    // a riff counts in the room's cap, by the sender's name; a forward counts once
    let msgs = [
        json!({"name":"alice","ts":5,"riff":{"blob":"r1","size":400}}),
        json!({"name":"bob","ts":9,"riff":{"blob":"r1","size":400}}),
    ];
    let rs = riffs_in(&msgs);
    assert_eq!(rs, vec![json!({"blob":"r1","size":400,"by":"alice"})]);
    let tight = JamCaps {
        room_max: 1000.0,
        riffs: rs,
        ..JamCaps::default()
    };
    assert!(jam_room(&[], 700.0, &alice, &tight).is_some_and(|m| m.contains("room is full")));
    assert!(jam_room(&[], 500.0, &alice, &tight).is_none());
    // chat files: the message's text must be files.js's, member cap doesn't apply
    let ok = json!({"channel":"general","size":100,"text":"📎 a.png (1 KB)\n[file:abcd1234]","image":"data:image/jpeg;base64,/9j/AA==","w":0,"h":9999});
    let u = file_change(&[], &ok, &alice, &chans, &caps)["upload"].clone();
    assert_eq!(
        (u["w"].clone(), u["h"].clone(), u["file"].clone()),
        (json!(1), json!(800), json!(true))
    );
    for bad in [
        "📎 a.png (1 KB)\n[file:abc]",
        "a.png\n[file:abcd1234]",
        "📎 a (1)\r\n[file:abcd1234]",
    ] {
        let mut m = ok.clone();
        m["text"] = json!(bad);
        assert!(
            error_of(&file_change(&[], &m, &alice, &chans, &caps)).contains("isn't a file"),
            "{bad}"
        );
    }
    let mut m = ok.clone();
    m["image"] = json!("data:image/png;base64,AAAA");
    assert!(
        file_change(&[], &m, &alice, &chans, &caps)["upload"]
            .get("image")
            .is_none()
    );
    m["size"] = json!(CHAT_FILE_MAX + 1.0);
    assert!(error_of(&file_change(&[], &m, &alice, &chans, &caps)).contains("25 MB"));
    let big = JamCaps {
        member_max: 10.0,
        ..JamCaps::default()
    };
    assert!(
        file_change(&[], &ok, &alice, &chans, &big).get("upload").is_some(),
        "a chat file never counts in MEMBER_MAX"
    );
    let e = file_add(&[], &u, &json!("fb"), &alice, &chans, 5, &big)["entry"].clone();
    assert_eq!(
        (e["file"].clone(), e["name"].clone(), e["image"].is_string()),
        (json!({"blob":"fb","size":100}), json!("alice"), true)
    );
    // a song's file counts by name and drive; riffs by name too
    let song = json!({"id":"s","tracks":[{"id":1,"clips":[{"id":2,"blob":"x","size":300,"by":"alice"},{"id":3,"blob":"y","size":50,"by":"bob","drive":true}]}]});
    assert_eq!(
        (
            jam_used(std::slice::from_ref(&song), None, &[], false),
            jam_used(std::slice::from_ref(&song), Some("bob"), &[], false),
            jam_used(std::slice::from_ref(&song), Some("bob"), &[], true)
        ),
        (300.0, 0.0, 50.0)
    );
    let dr = JamCaps {
        drive: true,
        drive_max: 60.0,
        ..JamCaps::default()
    };
    assert!(
        jam_room(std::slice::from_ref(&song), 20.0, &alice, &dr).is_some_and(|m| m.contains("Google Drive is full"))
    );
}

#[test]
fn audio_ok_sniffs_the_first_bytes() {
    let mut wav = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
    assert!(audio_ok("wav", &wav, false, false));
    assert!(!audio_ok("flac", &wav, false, false));
    wav.truncate(11);
    assert!(!audio_ok("wav", &wav, false, false), "too short");
    assert!(audio_ok("flac", b"fLaC\0\0\0\0\0\0\0\0", false, false));
    assert!(audio_ok("flac", b"ID3\x03\0\0\0\0\0\0\0\0", false, false));
    assert!(audio_ok("aiff", b"FORM\0\0\0\0AIFC", false, false));
    assert!(audio_ok("ogg", b"OggS\0\0\0\0\0\0\0\0", false, false));
    assert!(!audio_ok("exe", b"MZ\0\0\0\0\0\0\0\0\0\0", false, false));
    // mp3: a frame header (FF FB 90) within the first 4 KB; junk past it only when `wide`
    let mut mp3 = vec![0u8; 20];
    mp3[5..8].copy_from_slice(&[0xff, 0xfb, 0x90]);
    assert!(audio_ok("mp3", &mp3, false, false));
    assert!(!audio_ok("mp3", &[0u8; 5000], false, false));
    let mut late = vec![0u8; 6000];
    late[5000..5003].copy_from_slice(&[0xff, 0xfb, 0x90]);
    assert!(!audio_ok("mp3", &late, false, false));
    assert!(audio_ok("mp3", &late, false, true));
    // an ID3 tag skipped by its size; a bad tag header refused; a tag running past a partial start passes
    let mut tagged = b"ID3\x03\0\0\0\0\0\x04".to_vec();
    tagged.extend_from_slice(&[0, 0, 0, 0, 0xff, 0xfb, 0x90, 0, 0, 0]);
    assert!(audio_ok("mp3", &tagged, false, false));
    let mut bad = tagged.clone();
    bad[3] = 9;
    assert!(!audio_ok("mp3", &bad, false, false));
    let mut huge = b"ID3\x04\0\0\x7f\x7f\x7f\x7f".to_vec();
    huge.extend_from_slice(&[0; 8]);
    assert!(!audio_ok("mp3", &huge, false, false));
    assert!(audio_ok("mp3", &huge, true, false));
    for len in 0..40 {
        for b in [0u8, 0xff, b'I'] {
            for e in ["mp3", "wav", "flac", "x"] {
                audio_ok(e, &vec![b; len], len % 2 == 0, len % 3 == 0);
            }
        }
    }
}

#[test]
fn junk_input_is_an_error_never_a_panic() {
    let alice = who(1, "alice");
    let mut songs: Vec<Value> = vec![];
    let c = change(&songs, json!({"do":"new"}), &alice);
    apply(&mut songs, &c);
    let sid = songs[0]["id"].clone();
    let c = change(&songs, json!({"do":"addtrack","song":sid}), &alice);
    apply(&mut songs, &c);
    let tid = songs[0]["tracks"][0]["id"].clone();
    let junk = [
        Value::Null,
        json!(true),
        json!(-1),
        json!(1e300),
        json!("x"),
        json!([]),
        json!({}),
        json!([[], {}, null]),
        json!(0.5),
        json!(f64::MAX),
    ];
    let dos = [
        "new", "lock", "edit", "dupsong", "addtrack", "track", "deltrack", "midi", "order", "clip", "copy", "split",
        "join", "delclip", "dellane", "marker", "comment", "delsong", "upload", "nope", "unlock",
    ];
    let keys = [
        "song", "track", "clip", "name", "tracks", "takes", "bpm", "beats", "text", "gain", "pan", "eq", "color",
        "sound", "lane", "in", "start", "length", "at", "to", "with", "comp", "fadeIn", "fadeOut", "notes", "marker",
        "comment", "reply", "done", "del", "size", "ext", "lanes", "into", "dry", "bounce", "blob", "pre", "tail",
        "end", "v", "clipx", "len",
    ];
    for d in dos {
        for k in keys {
            for j in &junk {
                let mut m = json!({"do":d,"song":sid,"track":tid});
                m[k] = j.clone();
                let _ = jam_change(&songs, &m, &alice, &opts(1000));
                let _ = jam_change(&songs, &m, &admin(), &opts(1000));
                let _ = jam_change(&[json!(j), json!({"id":sid})], &m, &alice, &opts(1000));
                let _ = jam_add(&songs, &m, &json!("b"), &alice, 1, &JamCaps::default());
                let _ = jam_move(&songs, &m, &json!("f"), &[]);
                let _ = riff_change(&songs, &m, &alice, &[], &JamCaps::default());
                let _ = file_change(&songs, &m, &alice, &["x".to_string()], &JamCaps::default());
            }
        }
    }
    for j in &junk {
        let _ = (
            jam_list(std::slice::from_ref(j)),
            jam_shown(j),
            riffs_in(std::slice::from_ref(j)),
            jam_files(std::slice::from_ref(j)),
            eq_of(Some(j)),
            riff_of(j),
            owner_key_of(Some(j)),
            owner_keys_of(Some(j)),
            jam_song_for(j, &alice, j),
            comment_at(j, j),
        );
    }
}

#[test]
fn a_retake_into_a_folder_and_the_move_to_drive() {
    let alice = who(1, "alice");
    let mut songs: Vec<Value> = vec![];
    let c = change(&songs, json!({"do":"new"}), &alice);
    apply(&mut songs, &c);
    let sid = songs[0]["id"].clone();
    let imp = change(
        &songs,
        json!({"do":"upload","song":sid,"name":"T","ext":"flac","size":10,"start":0,"in":0,"length":96000}),
        &alice,
    )["upload"]
        .clone();
    let c = jam_add(&songs, &imp, &json!("b1"), &alice, 1, &JamCaps::default());
    apply(&mut songs, &c);
    let (tid, cid) = (
        songs[0]["tracks"][0]["id"].clone(),
        songs[0]["tracks"][0]["clips"][0]["id"].clone(),
    );
    // record over it: two passes into the folder
    let m = json!({"do":"upload","song":sid,"track":tid,"into":cid,"ext":"flac","size":20,"start":0,"in":0,"length":96000,"lanes":[{"start":0,"in":0,"length":48000},{"start":0,"in":48000,"length":96000}]});
    let up = change(&songs, m, &alice)["upload"].clone();
    assert_eq!(up["into"], cid);
    let c = jam_add(&songs, &up, &json!("b2"), &alice, 2, &JamCaps::default());
    apply(&mut songs, &c);
    let f = songs[0]["tracks"][0]["clips"][0].clone();
    assert_eq!(
        songs[0]["tracks"][0]["clips"].as_array().map(Vec::len),
        Some(1),
        "no new clip"
    );
    assert_eq!(
        (
            f["lanes"].as_array().map(Vec::len),
            f["lane"].clone(),
            f["blob"].clone()
        ),
        (Some(3), json!(2), json!("b2"))
    );
    assert_eq!(f["lanes"][0]["blob"], json!("b1"), "the clip's own lane got its file");
    // a lane's delete frees its file once nothing plays it
    let c = change(
        &songs,
        json!({"do":"dellane","song":sid,"track":tid,"clip":cid,"lane":0}),
        &alice,
    );
    assert_eq!(c["freed"], json!(["b1"]));
    assert_eq!(
        c["song"]["tracks"][0]["clips"][0]["lanes"].as_array().map(Vec::len),
        Some(2)
    );
    // a move to the Drive swaps every use and frees the room-stored blob
    let dr = JamOpts {
        caps: JamCaps {
            drive: true,
            ..JamCaps::default()
        },
        ..opts(1000)
    };
    let mv = jam_change(
        &songs,
        &json!({"do":"upload","song":sid,"track":tid,"clip":cid,"blob":"b2"}),
        &alice,
        &dr,
    )["upload"]
        .clone();
    assert_eq!(
        (mv["move"].clone(), mv["blob"].clone(), mv["drive"].clone()),
        (json!(true), json!("b2"), json!(true))
    );
    let moved = jam_move(&songs, &mv, &json!("driveid"), &[]);
    assert_eq!(moved["freed"], json!(["b2"]));
    assert_eq!(moved["song"]["tracks"][0]["clips"][0]["blob"], json!("driveid"));
    assert_eq!(moved["song"]["tracks"][0]["clips"][0]["drive"], json!(true));
    let busy = [Lock {
        id: 9,
        name: "zed".into(),
        song: sid.clone(),
        tracks: Some(vec![tid.clone()]),
        takes: 1,
    }];
    assert!(error_of(&jam_move(&songs, &mv, &json!("driveid"), &busy)).contains("zed is recording"));
    assert!(
        error_of(&change(
            &songs,
            json!({"do":"upload","song":sid,"track":tid,"clip":cid}),
            &alice
        ))
        .contains("Link a Google Drive")
    );
}

#[test]
fn jam_song_for_hides_keys_and_lists_mine() {
    let mut me = who(1, "alice");
    me.by_key = Some("k1".into());
    let song = json!({"id":"s","by":"zed","byKey":"k9","tracks":[{"id":1,"by":"alice","byKey":"k1","clips":[{"id":2,"blob":"b","by":"x","byKey":"k1"},{"id":3,"blob":"c","by":"alice","lanes":[{"blob":"l1","by":"alice"},{"blob":"l2","by":"bob","byKey":"k5"}]}]}]});
    let shown = jam_shown(&song);
    assert!(!shown.to_string().contains("byKey"));
    let out = jam_song_for(&song, &me, &shown);
    assert_eq!(out["mine"], json!([1, 2, 3, "l1"]));
}

/// #476: the same as test/host.test.js's "jam dry upload": counted once, on every song that names the take, freed once.
#[test]
fn an_uploaded_dry_take_is_its_makers_counted_once_and_freed_with_the_last_clip() {
    let (alice, bob) = (who(1, "alice"), who(2, "bob"));
    let mut songs: Vec<Value> = vec![];
    let c = change(&songs, json!({"do":"new","name":"Dry"}), &alice);
    apply(&mut songs, &c);
    let sid = songs[0]["id"].clone();
    let c = change(&songs, json!({"do":"addtrack","song":sid}), &alice);
    apply(&mut songs, &c);
    let t = songs[0]["tracks"][0]["id"].clone();
    let take = json!({"do":"upload","song":sid,"track":t,"ext":"flac","size":1000,"start":0,"in":0,"length":96000,"dry":{"key":"k"}});
    let add = |songs: &mut Vec<Value>, up: &Value, blob: &str, me: &Who| {
        let r = jam_add(songs, &up["upload"], &json!(blob), me, 1, &JamCaps::default());
        assert!(r.get("error").is_none(), "{r}");
        match r.get("songs").and_then(Value::as_array) {
            Some(all) => {
                for s in all {
                    apply(songs, &json!({ "song": s }));
                }
            }
            None => apply(songs, &r),
        }
    };
    let up = change(&songs, take.clone(), &alice);
    add(&mut songs, &up, "wet", &alice);
    let c = change(&songs, json!({"do":"dupsong","song":sid}), &bob);
    apply(&mut songs, &c);
    let ask = json!({"do":"dry","song":sid,"key":"k","size":500,"ext":"flac"});
    assert_eq!(
        error_of(&change(&songs, ask.clone(), &bob)),
        "Only its maker can upload a dry take."
    );
    let small = JamOpts {
        caps: JamCaps {
            member_max: 1499.0,
            ..JamCaps::default()
        },
        ..opts(1000)
    };
    assert!(error_of(&jam_change(&songs, &ask, &alice, &small)).contains("You have"));
    let dry = change(&songs, ask.clone(), &alice);
    add(&mut songs, &dry, "drb", &alice);
    let stored = json!({"key":"k","blob":"drb","ext":"flac","size":500,"by":"alice"});
    for s in &songs {
        assert_eq!(s["tracks"][0]["clips"][0]["dry"], stored);
    }
    assert!((jam_used(&songs, None, &[], false) - 1500.0).abs() < f64::EPSILON);
    assert_eq!(
        error_of(&change(&songs, ask, &alice)),
        "That dry take is uploaded already."
    );
    // moved to the Drive: swapped like any file
    let moving = json!({"do":"upload","song":sid,"track":t,"clip":songs.iter().find(|s| s["id"] == sid).unwrap()["tracks"][0]["clips"][0]["id"],"blob":"drb"});
    let drive = JamOpts {
        caps: JamCaps {
            drive: true,
            ..JamCaps::default()
        },
        ..opts(1000)
    };
    let up = jam_change(&songs, &moving, &alice, &drive);
    let moved = jam_move(&songs, &up["upload"], &json!("on-drive"), &[]);
    assert_eq!(moved["freed"], json!([]), "the other song still has it");
    assert_eq!(moved["song"]["tracks"][0]["clips"][0]["dry"]["blob"], "on-drive");
    // freed with the last song, once
    let other = songs.iter().find(|s| s["id"] != sid).unwrap()["id"].clone();
    let c = change(&songs, json!({"do":"delsong","song":other}), &bob);
    assert_eq!(c["freed"], json!([]));
    apply(&mut songs, &c);
    let c = change(&songs, json!({"do":"delsong","song":sid}), &alice);
    let mut freed = c["freed"].as_array().unwrap().clone();
    freed.sort_by_key(ToString::to_string);
    assert_eq!(freed, [json!("drb"), json!("wet")]);
}

#[test]
fn a_dry_take_still_lands_in_a_song_only_its_maker_may_edit() {
    let alice = who(1, "alice");
    let song = json!({ "id": "s", "by": "alice", "editors": "creator", "next": 3, "tracks": [{ "id": 1, "clips": [
        { "id": 2, "blob": "w", "by": "alice", "size": 9, "start": 0, "in": 0, "length": 960, "dry": { "key": "k" } }] }] });
    let songs = vec![song];
    let up = change(
        &songs,
        json!({"do":"dry","song":"s","key":"k","size":5,"ext":"flac"}),
        &alice,
    );
    let r = jam_add(&songs, &up["upload"], &json!("drb"), &alice, 1, &JamCaps::default());
    assert_eq!(r["songs"][0]["tracks"][0]["clips"][0]["dry"]["blob"], "drb", "{r}");
}

/// #672: as test/host.test.js's "jam groups".
#[test]
fn groups_are_gathered_cleaned_up_and_come_back_under_their_number() {
    let alice = who(1, "alice");
    let mut songs: Vec<Value> = vec![];
    let c = change(&songs, json!({"do":"new"}), &alice);
    apply(&mut songs, &c);
    let sid = songs[0]["id"].clone();
    let go = |songs: &mut Vec<Value>, mut m: Value| {
        m["song"] = sid.clone();
        let c = change(songs, m, &alice);
        if c.get("song").is_some() {
            apply(songs, &c);
        }
        c
    };
    for _ in 0..3 {
        go(&mut songs, json!({"do":"addtrack"}));
    }
    let ids: Vec<Value> = songs[0]["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].clone())
        .collect();
    let (a, b, c) = (&ids[0], &ids[1], &ids[2]);
    let id = songs[0]["next"].clone();
    let order = |s: &[Value]| {
        s[0]["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].clone())
            .collect::<Vec<_>>()
    };
    go(&mut songs, json!({"do":"group","tracks":[c, a]}));
    assert_eq!(
        songs[0]["groups"],
        json!([{"id":id,"name":"Group","color":0,"tracks":[a,c]}])
    );
    assert_eq!(order(&songs), [a.clone(), c.clone(), b.clone()]);
    go(&mut songs, json!({"do":"group","group":id,"tracks":[]}));
    assert!(songs[0].get("groups").is_none());
    go(
        &mut songs,
        json!({"do":"group","group":id,"name":"Kit","color":3,"tracks":[b]}),
    );
    assert_eq!(
        songs[0]["groups"],
        json!([{"id":id,"name":"Kit","color":3,"tracks":[b]}])
    );
    for (m, e) in [
        (json!({"do":"group","tracks":[]}), "Which tracks?"),
        (json!({"do":"group","tracks":[999]}), "That track is gone."),
        (json!({"do":"group","group":999,"name":"x"}), "That group is gone."),
        (
            json!({"do":"group","tracks":[a],"order":[a]}),
            "The tracks changed meanwhile: try again.",
        ),
    ] {
        assert_eq!(error_of(&go(&mut songs, m)), e);
    }
    go(&mut songs, json!({"do":"deltrack","track":b}));
    assert!(songs[0].get("groups").is_none());
}
