//! The session against the real room server, run locally with `wrangler dev` (never a deployed worker).
//! `#[ignore]`d: it needs `cd server && npm ci` and takes a minute to start workerd. Run it with
//! `cargo test -p pf-core --test wrangler -- --ignored`.
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::many_single_char_names)] // test helpers

use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command as Proc, Stdio};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pf_core::{
    Command, Conn, Core, Delivery, Error, Event, JoinRequest, Phase, RoomUrl, Socket, TokioClock, WsSocket, spawn,
};
use tokio::sync::{Notify, mpsc, watch};

struct Wrangler(Child, u16);

impl Wrangler {
    fn start() -> Self {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let server = concat!(env!("CARGO_MANIFEST_DIR"), "/../../server");
        let state = std::env::temp_dir().join(format!("pf-core-wrangler-{port}"));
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
            // SIGTERM, not kill()'s SIGKILL: npx passes it on, so wrangler stops workerd instead of leaving it running
            let _ = Proc::new("kill").arg(self.0.id().to_string()).status();
            for _ in 0..40 {
                if !matches!(self.0.try_wait(), Ok(None)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            let _ = self.0.kill(); // still up after 10 s: don't hang the test
            let _ = self.0.wait();
        }
    }
}

/// A real socket the test can cut, to look like a network blip.
#[derive(Clone, Default)]
struct Cuttable(Arc<Notify>);

impl Socket for Cuttable {
    fn connect(&self, url: String) -> impl Future<Output = Result<Conn, Error>> + Send + use<> {
        let cut = self.0.clone();
        async move {
            let mut inner = WsSocket.connect(url).await?;
            let (tx, mut out) = mpsc::unbounded_channel::<String>();
            let (inbox, rx) = mpsc::unbounded_channel();
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        Some(t) = out.recv() => { let _ = inner.tx.send(t); }
                        t = inner.rx.recv() => match t { Some(t) => { let _ = inbox.send(t); } None => return },
                        () = cut.notified() => return,
                    }
                }
            });
            Ok(Conn { tx, rx })
        }
    }
}

async fn until<T: Clone>(rx: &mut watch::Receiver<T>, f: impl FnMut(&T) -> bool) -> T {
    tokio::time::timeout(Duration::from_secs(20), rx.wait_for(f))
        .await
        .unwrap()
        .unwrap()
        .clone()
}

fn client<S: Socket>(socket: S) -> Core {
    let (core, task) = spawn(socket, TokioClock);
    tokio::spawn(task);
    core
}

fn join(core: &Core, port: u16, room: &str, name: &str, password: &str, lite: bool) {
    let req = JoinRequest {
        url: RoomUrl(format!("ws://127.0.0.1:{port}/room/{room}")),
        name: name.into(),
        password: password.into(),
        lite: lite.then(Default::default),
        ..JoinRequest::default()
    };
    core.commands.send(Command::Join(Box::new(req))).unwrap();
}

fn say(core: &Core, text: &str) {
    core.commands
        .send(Command::SendChat {
            channel: "general".into(),
            text: text.into(),
            reply: None,
        })
        .unwrap();
}

#[tokio::test]
#[ignore = "needs wrangler dev (cd server && npm ci)"]
async fn two_headless_clients_chat_see_each_other_and_resume() {
    let w = Wrangler::start();
    let room = format!(
        "pfcore{}",
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
    );
    let cut = Cuttable::default();
    let mut a = client(cut.clone());
    let mut b = client(WsSocket);
    join(&a, w.1, &room, "alice", "pw", false);
    until(&mut a.room, |r| r.phase == Phase::Joined).await;
    join(&b, w.1, &room, "bob", "pw", false);
    until(&mut b.room, |r| r.phase == Phase::Joined).await;
    let me = until(&mut a.room, |r| r.me.is_some()).await.me;
    until(&mut a.people, |p| p.members.len() == 2).await;

    say(&a, "from alice");
    let c = until(&mut b.chat, |c| {
        c.channels
            .iter()
            .any(|c| c.messages.iter().any(|m| m.text == "from alice"))
    })
    .await;
    assert!(!c.channels[0].messages.last().unwrap().mine);
    let c = until(&mut a.chat, |c| {
        c.channels[0]
            .messages
            .iter()
            .any(|m| m.text == "from alice" && m.delivery == Delivery::Sent)
    })
    .await;
    assert_eq!(
        c.channels[0].messages.iter().filter(|m| m.text == "from alice").count(),
        1
    );
    say(&b, "from bob");
    until(&mut a.chat, |c| {
        c.channels[0].messages.iter().any(|m| m.text == "from bob")
    })
    .await;

    // presence and voice state reach the other client
    let voice = until(&mut b.room, |r| !r.voice_channels.is_empty())
        .await
        .voice_channels[0]
        .clone();
    b.commands.send(Command::SetVoice(Some(voice.clone()))).unwrap();
    b.commands
        .send(Command::SetMic {
            muted: true,
            deafened: false,
        })
        .unwrap();
    b.commands
        .send(Command::SetStatus {
            status: Some("here".into()),
            emoji: None,
            presence: Some(pf_proto::Presence::Dnd),
            activity: None,
        })
        .unwrap();
    let p = until(&mut a.people, |p| {
        p.members
            .iter()
            .any(|m| m.name == "bob" && m.muted && m.presence.is_some())
    })
    .await;
    let bob = p.members.iter().find(|m| m.name == "bob").unwrap();
    assert_eq!(
        (bob.voice.clone(), bob.status.as_deref()),
        (pf_proto::Voice::In(voice), Some("here"))
    );

    // a blip: alice comes back as the same member with her chat intact
    cut.0.notify_one();
    until(&mut a.room, |r| matches!(r.phase, Phase::Reconnecting { .. })).await;
    let r = until(&mut a.room, |r| r.phase == Phase::Joined).await;
    assert_eq!(r.me, me, "resumed: the same id");
    while let Ok(e) = a.events.try_recv() {
        assert!(!matches!(e, Event::SessionReset), "resumed: no session reset");
    }
    say(&b, "after the blip");
    let c = until(&mut a.chat, |c| {
        c.channels[0].messages.iter().any(|m| m.text == "after the blip")
    })
    .await;
    assert_eq!(
        c.channels[0].messages.iter().filter(|m| m.text == "from alice").count(),
        1
    );

    // a wrong password is refused and not retried
    let mut c = client(WsSocket);
    join(&c, w.1, &room, "carol", "nope", false);
    let r = until(&mut c.room, |r| matches!(r.phase, Phase::Failed(_))).await;
    assert!(matches!(r.phase, Phase::Failed(ref p) if !p.message.is_empty()));

    // a lite join gets the history and the roster
    let mut d = client(WsSocket);
    join(&d, w.1, &room, "dave", "pw", true);
    until(&mut d.room, |r| r.phase == Phase::Joined && r.lite).await;
    until(&mut d.chat, |c| {
        c.channels
            .iter()
            .any(|c| c.messages.iter().any(|m| m.text == "from bob"))
    })
    .await;
    assert!(!matches!(d.events.try_recv(), Ok(Event::SessionReset)));
}
