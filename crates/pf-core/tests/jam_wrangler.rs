//! The jam room against the real room server, run locally with `wrangler dev` (never a deployed worker, never R2):
//! a headless Next client makes a song, imports, edits, records a take with two passes, comps and undoes; a raw
//! socket speaking today's app's messages sees the same song JSON, and its own edit reaches Next.
//! `#[ignore]`d like `wrangler.rs`: `cd server && npm ci`, then `cargo test -p pf-core --test jam_wrangler -- --ignored`.
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines, missing_docs)]

use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command as Proc, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pf_core::jam::files::{peak_file, take_file};
use pf_core::jam::net::answer;
use pf_core::jam::pass::FileRef;
use pf_core::jam::pass::Pass;
use pf_core::jam::state::{JamCmd, JamEvent};
use pf_core::jam::take::Sidecar;
use pf_core::jam::together::TogetherEvent;
use pf_core::jam::vm::{JamVm, Layout};
use pf_core::{Command, Conn, Core, Event, JoinRequest, Phase, RoomUrl, Socket, TokioClock, WsSocket, spawn};
use serde_json::{Value, json};

struct Wrangler(Child, u16);

impl Wrangler {
    fn start() -> Self {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let server = concat!(env!("CARGO_MANIFEST_DIR"), "/../../server");
        let state = std::env::temp_dir().join(format!("pf-jam-wrangler-{port}"));
        // wrangler.toml serves the built web app from out/renderer; this test needs none of it, only the folder
        std::fs::create_dir_all(concat!(env!("CARGO_MANIFEST_DIR"), "/../../out/renderer")).unwrap();
        let npx = if cfg!(windows) { "npx.cmd" } else { "npx" };
        let child = Proc::new(npx)
            .current_dir(server)
            .args([
                "wrangler",
                "dev",
                "--local",
                "--ip",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--persist-to",
            ])
            .arg(state)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let w = Self(child, port);
        for _ in 0..240 {
            if TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return w;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        panic!("wrangler dev did not start");
    }
}

impl Drop for Wrangler {
    fn drop(&mut self) {
        if cfg!(windows) {
            let _ = Proc::new("taskkill")
                .args(["/T", "/F", "/PID", &self.0.id().to_string()])
                .output();
        } else {
            let _ = Proc::new("kill").arg(self.0.id().to_string()).status();
            let _ = self.0.wait();
        }
    }
}

/// A 16-bit stereo 48 kHz WAV of `frames` frames, a quiet ramp.
fn wav(p: &Path, frames: u32) {
    let mut b = b"RIFF".to_vec();
    b.extend_from_slice(&(36 + frames * 4).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&[1, 0, 2, 0]);
    b.extend_from_slice(&48_000u32.to_le_bytes());
    b.extend_from_slice(&192_000u32.to_le_bytes());
    b.extend_from_slice(&[4, 0, 16, 0]);
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(frames * 4).to_le_bytes());
    for i in 0..frames {
        #[allow(clippy::cast_possible_truncation)]
        let s = ((i % 200) as i16 - 100) * 50;
        b.extend_from_slice(&s.to_le_bytes());
        b.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, b).unwrap();
}

/// Runs the app's side (its transfers, `jam::net`) until the jam VM passes `f`.
async fn until(core: &mut Core, dir: &Path, f: impl Fn(&JamVm) -> bool) -> JamVm {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        if f(&core.jam.borrow()) {
            return core.jam.borrow().clone();
        }
        tokio::select! {
            e = core.events.recv() => if let Some(Event::Jam(e @ (JamEvent::Upload { .. } | JamEvent::Fetch { .. }))) = e
                && let Some(c) = answer(e, dir, &std::sync::Arc::default())
            {
                core.commands.send(Command::Jam(c)).unwrap();
            },
            _ = core.jam.changed() => {}
            () = tokio::time::sleep_until(deadline) => panic!("jam VM never got there: {:?}", core.jam.borrow()),
        }
    }
}

fn jam(core: &Core, c: JamCmd) {
    core.commands.send(Command::Jam(c)).unwrap();
}

fn shown(vm: &JamVm) -> Value {
    (**vm.open.as_ref().unwrap().song.as_ref().unwrap()).clone()
}

fn settled(vm: &JamVm) -> bool {
    vm.open.as_ref().is_some_and(|o| o.pending == 0 && o.song.is_some())
}

fn clips(vm: &JamVm) -> Vec<Value> {
    shown(vm)["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|t| t["clips"].as_array().unwrap().clone())
        .collect()
}

fn without_mine(mut v: Value) -> Value {
    v.as_object_mut().unwrap().remove("mine");
    v
}

/// Today's app: a socket and its JSON.
struct Raw(Conn);

impl Raw {
    async fn next(&mut self, t: &str, f: impl Fn(&Value) -> bool) -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let text = tokio::time::timeout_at(deadline, self.0.rx.recv())
                .await
                .expect(t)
                .expect("socket closed");
            if let Ok(v) = serde_json::from_str::<Value>(&text)
                && v["t"] == t
                && f(&v)
            {
                return v;
            }
        }
    }
    fn send(&self, v: &Value) {
        self.0.tx.send(v.to_string()).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs wrangler dev (cd server && npm ci)"]
async fn next_and_todays_app_edit_one_song() {
    let w = Wrangler::start();
    let room = format!(
        "pfjam{}",
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
    );
    let dir = std::env::temp_dir().join(format!("pf-jam-next-{room}"));
    let url = format!("ws://127.0.0.1:{}/room/{room}", w.1);

    let (mut a, task) = spawn(WsSocket, TokioClock);
    tokio::spawn(task);
    jam(
        &a,
        JamCmd::Init {
            dir: Some(dir.clone()),
            layout: Layout::default(),
        },
    );
    let req = JoinRequest {
        url: RoomUrl(url.clone()),
        name: "alice".into(),
        password: "pw".into(),
        ..JoinRequest::default()
    };
    a.commands.send(Command::Join(Box::new(req))).unwrap();
    tokio::time::timeout(Duration::from_secs(20), a.room.wait_for(|r| r.phase == Phase::Joined))
        .await
        .unwrap()
        .unwrap();

    // a song: made and opened
    eprintln!("jam wrangler: a song: made and opened");
    jam(
        &a,
        JamCmd::New {
            name: Some("Tune".into()),
            bpm: None,
            beats: None,
        },
    );
    let vm = until(&mut a, &dir, settled).await;
    let song = vm.open.as_ref().unwrap().id.clone();
    assert_eq!(shown(&vm)["name"], "Tune");

    // an import: a new track with its clip
    eprintln!("jam wrangler: an import: a new track with its clip");
    let file = dir.join("import.wav");
    wav(&file, 48_000);
    jam(
        &a,
        JamCmd::Import {
            song: song.clone(),
            path: file,
            ext: "wav".into(),
            name: "Gtr".into(),
            start: 0.0,
            length: 48_000.0,
            track: None,
        },
    );
    let vm = until(&mut a, &dir, |v| settled(v) && clips(v).len() == 1).await;
    let s = shown(&vm);
    let (track, clip) = (s["tracks"][0]["id"].clone(), s["tracks"][0]["clips"][0]["id"].clone());

    // edits: a nudge (three, coalesced), a split, undo (a join)
    eprintln!("jam wrangler: edits: a nudge (three, coalesced), a split, undo (a join)");
    for start in [1_200, 2_400, 4_800] {
        jam(
            &a,
            JamCmd::Op(json!({ "do": "clip", "track": track, "clip": clip, "start": start })),
        );
    }
    let vm = until(&mut a, &dir, |v| settled(v) && clips(v)[0]["start"] == 4_800).await;
    assert_eq!(clips(&vm).len(), 1);
    jam(
        &a,
        JamCmd::Op(json!({ "do": "split", "track": track, "clip": clip, "at": 28_800 })),
    );
    until(&mut a, &dir, |v| settled(v) && clips(v).len() == 2).await;
    jam(&a, JamCmd::Undo);
    let vm = until(&mut a, &dir, |v| settled(v) && clips(v).len() == 1).await;
    assert_eq!(
        (clips(&vm)[0]["start"].clone(), clips(&vm)[0]["length"].clone()),
        (json!(4_800), json!(48_000))
    );

    // a take of two passes: a take folder on the same track
    eprintln!("jam wrangler: a take of two passes: a take folder on the same track");
    let take = "take1";
    jam(
        &a,
        JamCmd::TakeArmed(Sidecar {
            id: take.into(),
            room: String::new(),
            song: song.clone(),
            track: track.clone(),
            start: 96_000,
            punch: None,
            strip: "s1".into(),
            ext: "wav".into(),
            dry: None,
            passes: Vec::new(),
            done: false,
            offline: false,
            join: None,
            ask: None,
        }),
    );
    wav(&take_file(&dir, take, "wav").unwrap(), 96_000);
    let passes = vec![
        Pass {
            start: 96_000.0,
            at: 0.0,
            length: 48_000.0,
        },
        Pass {
            start: 96_000.0,
            at: 48_000.0,
            length: 48_000.0,
        },
    ];
    jam(
        &a,
        JamCmd::TakeDone {
            id: take.into(),
            passes,
        },
    );
    let vm = until(&mut a, &dir, |v| {
        settled(v) && clips(v).len() == 2 && v.transfers.is_empty()
    })
    .await;
    let folder = clips(&vm)
        .into_iter()
        .find(|c| c["lanes"].is_array())
        .expect("a take folder");
    assert_eq!(folder["lanes"].as_array().unwrap().len(), 2);
    assert!(!take_file(&dir, take, "wav").unwrap().exists(), "moved into the cache");

    // comp across both passes, then undo it
    eprintln!("jam wrangler: comp across both passes, then undo it");
    let comp = json!([{ "lane": 0, "from": 0 }, { "lane": 1, "from": 24_000 }]);
    jam(
        &a,
        JamCmd::Op(json!({ "do": "clip", "track": track, "clip": folder["id"], "comp": comp })),
    );
    until(&mut a, &dir, |v| {
        settled(v) && clips(v).iter().any(|c| c["comp"] == comp)
    })
    .await;
    jam(&a, JamCmd::Undo);
    let vm = until(&mut a, &dir, |v| {
        settled(v) && clips(v).iter().all(|c| c.get("comp").is_none())
    })
    .await;

    // today's app sees the same song
    eprintln!("jam wrangler: today's app sees the same song");
    let mut b = Raw(WsSocket.connect(url).await.unwrap());
    b.send(&json!({ "t": "join", "name": "bob", "password": "pw" }));
    let welcome = b.next("welcome", |_| true).await;
    // the import went up through `jam::net` (its peaks written from the file), and comes down with a member's key
    eprintln!("jam wrangler: a download with bob's key");
    let blob = s["tracks"][0]["clips"][0]["blob"].as_str().unwrap().to_owned();
    assert!(peak_file(&dir, &blob).unwrap().exists(), "the upload's peaks");
    let theirs = dir.join("bob");
    let (part, to) = (theirs.join("cache/x.wav.part"), theirs.join("cache/x.wav"));
    let file = FileRef {
        blob: blob.clone(),
        ext: Some("wav".into()),
        by: None,
        start: 0.0,
        drive: false,
    };
    let key = welcome["jamKey"].as_str().unwrap();
    let get = |url: String| JamEvent::Fetch {
        file: file.clone(),
        part: part.clone(),
        to: to.clone(),
        url,
    };
    let blob_url = format!("http://127.0.0.1:{}/room/{room}/jam/blob/{blob}", w.1);
    assert_eq!(
        answer(
            get(format!("{blob_url}?key={key}")),
            &theirs,
            &std::sync::Arc::default()
        ),
        Some(JamCmd::Fetched {
            blob: blob.clone(),
            ok: true
        })
    );
    assert_eq!(
        std::fs::read(&to).unwrap(),
        std::fs::read(dir.join("import.wav")).unwrap()
    );
    assert!(peak_file(&theirs, &blob).unwrap().exists(), "the download's peaks");
    let refused = answer(get(format!("{blob_url}?key=nope")), &theirs, &std::sync::Arc::default());
    assert!(
        matches!(&refused, Some(JamCmd::FetchFailed { blob: b, .. }) if *b == blob),
        "{refused:?}"
    );
    b.send(&json!({ "t": "jam", "do": "open", "song": song }));
    let theirs = b.next("jamSong", |m| m["song"]["id"] == song.as_str()).await;
    assert_eq!(without_mine(theirs["song"].clone()), without_mine(shown(&vm)));

    // and the other way: today's edit reaches Next
    eprintln!("jam wrangler: and the other way: today's edit reaches Next");
    b.send(&json!({ "t": "jam", "do": "track", "song": song, "track": track, "gain": 0.5 }));
    let vm = until(&mut a, &dir, |v| {
        v.open
            .as_ref()
            .is_some_and(|o| shown(v)["tracks"][0]["gain"] == 0.5 && o.pending == 0)
    })
    .await;
    let theirs = b.next("jamSong", |m| m["song"]["tracks"][0]["gain"] == 0.5).await;
    assert_eq!(without_mine(theirs["song"].clone()), without_mine(shown(&vm)));

    drop(a);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Joins `url` as `name` with the jam room's files in `dir`.
async fn joined(url: &str, name: &str, dir: &Path) -> Core {
    let (mut c, task) = spawn(WsSocket, TokioClock);
    tokio::spawn(task);
    jam(
        &c,
        JamCmd::Init {
            dir: Some(dir.to_owned()),
            layout: Layout::default(),
        },
    );
    let req = JoinRequest {
        url: RoomUrl(url.into()),
        name: name.into(),
        password: "pw".into(),
        ..JoinRequest::default()
    };
    c.commands.send(Command::Join(Box::new(req))).unwrap();
    tokio::time::timeout(Duration::from_secs(20), c.room.wait_for(|r| r.phase == Phase::Joined))
        .await
        .unwrap()
        .unwrap();
    c
}

/// The next playing-together event that passes `f`.
async fn heard(core: &mut Core, what: &str, f: impl Fn(&TogetherEvent) -> bool) -> TogetherEvent {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let next = tokio::time::timeout_at(deadline, core.events.recv())
            .await
            .unwrap_or_else(|_| panic!("{what}: never came"));
        match next {
            Some(Event::Jam(JamEvent::Together(t))) if f(&t) => return t,
            Some(_) => {}
            None => panic!("{what}: the core ended"),
        }
    }
}

/// The web e2e's playing-together checks (`togetherChecks`, #1171), two Next cores on one computer: their room clocks
/// agree, a click either starts reaches both on the same beat (within 5 ms here: one clock), anyone stops it, Deafen
/// silences it alone, and a song played for everyone starts both at the same moment and stops both.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs wrangler dev (cd server && npm ci)"]
async fn two_apps_click_and_play_together() {
    let w = Wrangler::start();
    let room = format!(
        "pftogether{}",
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
    );
    let dir = std::env::temp_dir().join(format!("pf-together-{room}"));
    let url = format!("ws://127.0.0.1:{}/room/{room}", w.1);
    let mut a = joined(&url, "alice", &dir.join("a")).await;
    let mut b = joined(&url, "bob", &dir.join("b")).await;
    for c in [&a, &b] {
        c.commands.send(Command::SetVoice(Some("lounge".into()))).unwrap();
    }
    for c in [&mut a, &mut b] {
        tokio::time::timeout(
            Duration::from_secs(20),
            c.jam.wait_for(|j| j.together.in_voice && j.together.sync_ms.is_some()),
        )
        .await
        .expect("the room clock syncs in voice")
        .unwrap();
    }

    // the click: alice starts it, both get the same grid, ahead of time
    jam(
        &a,
        JamCmd::Click {
            bpm: Some(150.0),
            beats: Some(3),
        },
    );
    let grid = |t: TogetherEvent| match t {
        TogetherEvent::Click(Some(g)) => g,
        t => panic!("{t:?}"),
    };
    let on = |t: &TogetherEvent| matches!(t, TogetherEvent::Click(Some(_)));
    let ga = grid(heard(&mut a, "alice's click", on).await);
    let gb = grid(heard(&mut b, "bob's click", on).await);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as f64;
    assert!(
        (ga.at - gb.at).abs() < 5.0 && (ga.bpm, ga.beats) == (150.0, 3) && (gb.bpm, gb.beats) == (150.0, 3),
        "beat 0 at the same moment: {ga:?} {gb:?}"
    );
    assert!(gb.at > now - 100.0, "scheduled ahead, not long gone: {gb:?} at {now}");

    // Deafen silences bob's alone; undeafened it's back on the same grid
    jam(&b, JamCmd::Deafened(true));
    assert_eq!(
        heard(&mut b, "deafened", |t| matches!(t, TogetherEvent::Click(_))).await,
        TogetherEvent::Click(None)
    );
    jam(&b, JamCmd::Deafened(false));
    assert_eq!(grid(heard(&mut b, "undeafened", on).await), gb);

    // anyone stops it for all
    jam(&b, JamCmd::StopClick);
    let off = |t: &TogetherEvent| matches!(t, TogetherEvent::Click(None));
    heard(&mut a, "alice's click stops", off).await;
    heard(&mut b, "bob's click stops", off).await;

    // a song for everyone: alice makes and opens it, plays it for everyone; both join and start at one moment
    jam(
        &a,
        JamCmd::New {
            name: Some("Together".into()),
            bpm: None,
            beats: None,
        },
    );
    let vm = until(&mut a, &dir.join("a"), settled).await;
    let song = vm.open.as_ref().unwrap().id.clone();
    jam(&b, JamCmd::Open(song.clone()));
    until(&mut b, &dir.join("b"), settled).await;
    jam(&a, JamCmd::PlayEveryone { from: 0.0, loop_: None });
    let played = |t: &TogetherEvent| matches!(t, TogetherEvent::Played { .. });
    let pa = heard(&mut a, "alice hears her play", played).await;
    let pb = heard(&mut b, "bob hears alice's play", played).await;
    assert!(
        matches!(&pa, TogetherEvent::Played { song: s, mine: true, .. } if *s == song),
        "{pa:?}"
    );
    assert!(
        matches!(&pb, TogetherEvent::Played { song: s, by, mine: false } if *s == song && by == "alice"),
        "{pb:?}"
    );
    let start = |t: TogetherEvent| match t {
        TogetherEvent::Start { at, from, .. } => (at, from),
        t => panic!("{t:?}"),
    };
    let starts = |t: &TogetherEvent| matches!(t, TogetherEvent::Start { .. });
    jam(&a, JamCmd::JoinPlay);
    jam(&b, JamCmd::JoinPlay);
    let (sa, sb) = (
        start(heard(&mut a, "alice starts", starts).await),
        start(heard(&mut b, "bob starts", starts).await),
    );
    assert!(
        (sa.0 - sb.0).abs() < 5.0 && (sa.1 - sb.1).abs() < 1.0,
        "one moment: {sa:?} {sb:?}"
    );

    // the starter stops it (Stop, or the song's end): it stops for both
    jam(&a, JamCmd::StopPlay);
    let stopped = |t: &TogetherEvent| *t == TogetherEvent::Stopped;
    heard(&mut a, "alice stops", stopped).await;
    heard(&mut b, "bob stops", stopped).await;

    drop((a, b));
    let _ = std::fs::remove_dir_all(&dir);
}
