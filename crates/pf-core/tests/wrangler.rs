//! The session against the real room server, run locally with `wrangler dev` (never a deployed worker).
//! `#[ignore]`d: it needs `cd server && npm ci` and takes a minute to start workerd. Run it with
//! `cargo test -p pf-core --test wrangler -- --ignored`.
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::many_single_char_names)] // test helpers

use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command as Proc, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pf_core::{
    Command, Conn, Core, Delivery, Error, Event, JoinRequest, Phase, RoomUrl, Socket, TokioClock, WsSocket, spawn,
};
use tokio::sync::{Notify, mpsc, watch};

struct Wrangler(Child, u16);

/// A free port below every OS's ephemeral range (Linux's starts at 32768). A port the OS hands out (`:0`) can be handed
/// again to the parallel test's wrangler or workerd for its own sockets, which then keeps ours from starting or answers
/// our probe instead of it.
fn free_port() -> u16 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    loop {
        let n = std::process::id()
            .wrapping_mul(7919)
            .wrapping_add(NEXT.fetch_add(1, Ordering::Relaxed));
        let port = 20_000 + u16::try_from(n % 12_000).unwrap();
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

impl Wrangler {
    fn start() -> Self {
        let port = free_port();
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
                // its own: by default every wrangler dev takes 9229 if it looks free, and of two starting at once one fails
                "--inspector-port",
                &free_port().to_string(),
                "--persist-to",
            ])
            .arg(state)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut w = Self(child, port);
        for _ in 0..240 {
            if let Ok(Some(status)) = w.0.try_wait() {
                panic!("wrangler dev exited: {status}");
            }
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

/// The chat extras against the real room server (local `wrangler dev` only): what the fake-socket tests assume the
/// server answers.
#[tokio::test]
#[ignore = "needs wrangler dev (cd server && npm ci)"]
#[allow(clippy::too_many_lines)] // one story against one server
async fn chat_extras_against_the_real_room() {
    let w = Wrangler::start();
    let room = format!(
        "pfextras{}",
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
    );
    let mut a = client(WsSocket);
    let mut b = client(WsSocket);
    join(&a, w.1, &room, "alice", "pw", false);
    until(&mut a.room, |r| r.phase == Phase::Joined).await;
    join(&b, w.1, &room, "bob", "pw", false);
    until(&mut b.room, |r| r.phase == Phase::Joined).await;
    until(&mut a.people, |p| p.members.len() == 2).await;
    let bob = until(&mut b.room, |r| r.me.is_some()).await.me.unwrap();

    // a reaction, an edit and a pin by alice on her own message show for bob
    say(&a, "hello");
    let c = until(&mut a.chat, |c| {
        c.channels[0]
            .messages
            .iter()
            .any(|m| m.text == "hello" && m.id.is_some())
    })
    .await;
    let id = c.channels[0]
        .messages
        .iter()
        .find(|m| m.text == "hello")
        .unwrap()
        .id
        .clone()
        .unwrap();
    let ch = "general".to_owned();
    a.commands
        .send(Command::Edit {
            channel: ch.clone(),
            id: id.clone(),
            text: "hello!".into(),
        })
        .unwrap();
    a.commands
        .send(Command::Pin {
            channel: ch.clone(),
            id: id.clone(),
            pinned: true,
        })
        .unwrap();
    until(&mut b.chat, |c| {
        c.channels[0]
            .messages
            .iter()
            .any(|m| m.text == "hello!" && m.edited && m.pinned)
    })
    .await;
    b.commands
        .send(Command::React {
            channel: ch.clone(),
            id: id.clone(),
            emoji: "🎸".into(),
        })
        .unwrap();
    let c = until(&mut a.chat, |c| {
        c.channels[0].messages.iter().any(|m| !m.reactions.is_empty())
    })
    .await;
    let chip = &c.channels[0]
        .messages
        .iter()
        .find(|m| m.id.as_ref() == Some(&id))
        .unwrap()
        .reactions[0];
    assert_eq!(
        (chip.emoji.as_str(), chip.who.clone(), chip.mine),
        ("🎸", vec!["bob".to_owned()], false)
    );
    b.commands.send(Command::Pins { channel: ch.clone() }).unwrap();
    until(&mut b.chat, |c| c.channels[0].pins.len() == 1).await;

    // a poll and a vote
    a.commands
        .send(Command::SendPoll {
            channel: ch.clone(),
            question: "Pizza?".into(),
            options: vec!["yes".into(), "no".into()],
            hours: None,
        })
        .unwrap();
    let c = until(&mut b.chat, |c| c.channels[0].messages.iter().any(|m| m.poll.is_some())).await;
    let poll_id = c.channels[0]
        .messages
        .iter()
        .find(|m| m.poll.is_some())
        .unwrap()
        .id
        .clone()
        .unwrap();
    b.commands
        .send(Command::Vote {
            channel: ch.clone(),
            id: poll_id,
            option: Some(1),
        })
        .unwrap();
    let c = until(&mut a.chat, |c| {
        c.channels[0]
            .messages
            .iter()
            .any(|m| m.poll.as_ref().is_some_and(|p| !p.options[1].who.is_empty()))
    })
    .await;
    let p = c.channels[0].messages.iter().find_map(|m| m.poll.clone()).unwrap();
    assert_eq!(p.options[1].who, ["bob"]);

    // typing and a direct message
    b.commands.send(Command::Typing { channel: ch.clone() }).unwrap();
    until(&mut a.chat, |c| c.channels[0].typing == ["bob"]).await;
    a.commands
        .send(Command::SendDm {
            to: bob,
            text: "psst".into(),
            image: None,
            w: None,
            h: None,
        })
        .unwrap();
    let c = until(&mut b.chat, |c| {
        c.dms.iter().any(|d| d.messages.iter().any(|m| m.text == "psst"))
    })
    .await;
    assert_eq!((c.dms[0].name.as_str(), c.dms[0].unread), ("alice", 1));
    let c = until(&mut a.chat, |c| {
        c.dms
            .iter()
            .any(|d| d.messages.iter().any(|m| m.delivery == Delivery::Sent))
    })
    .await;
    assert_eq!(c.dms[0].messages.len(), 1, "the echo replaced the pending copy");
}
