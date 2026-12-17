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
        Self::start_with(|_| Vec::new())
    }

    /// With more arguments, which may need the port.
    fn start_with(more: impl FnOnce(u16) -> Vec<String>) -> Self {
        let port = free_port();
        let more = more(port);
        // its own inspector port too: two at once (or another wrangler here) would both want 9229
        let inspector = free_port();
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
            .args(["--inspector-port".to_owned(), inspector.to_string()])
            .args(more)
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

/// scripts/fake-discord.js on its own port (Discord's OAuth needs real credentials; this is today's e2e fake).
struct FakeDiscord(Child, String);

impl FakeDiscord {
    fn start() -> Self {
        use std::io::{BufRead, BufReader};
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/fake-discord.js");
        let mut child = Proc::new("node")
            .args(["-e", &format!("require({script:?})().then((d) => console.log(d.url))")])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut url = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut url)
            .unwrap();
        Self(child, url.trim().to_owned())
    }
}

impl Drop for FakeDiscord {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

mod accounts {
    use pf_core::testing::MemStorage;
    use pf_core::{
        AccountCommand, AccountCore, AccountEvent, AccountIdentity, AccountVm, Storage, UreqHttp, spawn_account,
        spawn_with,
    };
    use serde_json::{Value, json};

    use super::*;

    type Id = AccountIdentity<UreqHttp, MemStorage, TokioClock>;

    fn device(port: u16, label: &str, st: &MemStorage) -> (AccountCore, Id) {
        let (core, id, task) = spawn_account(
            &format!("ws://127.0.0.1:{port}"),
            label,
            UreqHttp::default(),
            st.clone(),
            TokioClock,
        );
        tokio::spawn(task);
        (core, id)
    }

    async fn vm_until(rx: &mut watch::Receiver<AccountVm>, f: impl FnMut(&AccountVm) -> bool) -> AccountVm {
        until(rx, f).await
    }

    async fn event(core: &mut AccountCore) -> AccountEvent {
        tokio::time::timeout(Duration::from_secs(60), core.events.recv())
            .await
            .unwrap()
            .unwrap()
    }

    /// The next event that isn't a toast or a settings reload.
    async fn ask_or_end(core: &mut AccountCore) -> AccountEvent {
        loop {
            match event(core).await {
                AccountEvent::Toast(_) | AccountEvent::SettingsChanged => {}
                e => return e,
            }
        }
    }

    fn agent() -> ureq::Agent {
        ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .into()
    }

    fn post(port: u16, what: &str, body: &Value) -> Value {
        let mut r = agent()
            .post(format!("http://127.0.0.1:{port}/account/{what}"))
            .content_type("text/plain")
            .send(body.to_string())
            .unwrap();
        serde_json::from_str(&r.body_mut().read_to_string().unwrap()).unwrap()
    }

    /// What the account server stored (the `peek` that `ACCOUNTS_TEST` turns on), as text.
    fn stored(port: u16, user: &str) -> String {
        post(port, "peek", &json!({ "user": user }))["settings"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// The browser's part of a desktop Discord sign-in: approve at the fake, the callback, then the code its page shows.
    fn browser_code(url: &str) -> String {
        let a = agent();
        let to =
            |r: &ureq::http::Response<ureq::Body>| r.headers().get("location").unwrap().to_str().unwrap().to_owned();
        let callback = to(&a.get(url).call().unwrap());
        let cb = a.get(&callback).call().unwrap();
        let done = to(&cb);
        let cookie = cb.headers().get("set-cookie").unwrap().to_str().unwrap();
        let cookie = cookie.split(';').next().unwrap().to_owned();
        let origin = callback.split("/auth/").next().unwrap();
        let mut page = a
            .get(format!("{origin}{done}"))
            .header("Cookie", cookie)
            .call()
            .unwrap();
        let text = page.body_mut().read_to_string().unwrap();
        let at = text.find("pingfloyd://discord?proof=").unwrap() + "pingfloyd://discord?proof=".len();
        text[at..at + 6].to_owned()
    }

    async fn discord(core: &mut AccountCore, link: bool) {
        core.commands
            .send(AccountCommand::DiscordStart { link, web: false })
            .unwrap();
        let AccountEvent::OpenDiscord { url, .. } = event(core).await else {
            panic!("no Discord page")
        };
        let proof = tokio::task::spawn_blocking(move || browser_code(&url)).await.unwrap();
        core.commands.send(AccountCommand::DiscordCode(proof)).unwrap();
    }

    fn room_client(id: Id) -> Core {
        let (core, task) = spawn_with(WsSocket, TokioClock, id);
        tokio::spawn(task);
        core
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs wrangler dev (cd server && npm ci) and node"]
    #[allow(clippy::too_many_lines)] // one story, as the web e2e tells it
    async fn accounts_sync_sealed_secrets_discord_and_one_person() {
        let dc = FakeDiscord::start();
        let w = Wrangler::start_with(|port| {
            // identities name the origin the app dialled, not wrangler.toml's route (as the web e2e's private group)
            let mut args = vec!["--infer-origin-from-routes=false".to_owned()];
            let vars = [
                "ACCOUNTS_TEST:1".into(),
                "ACCOUNT_CALLS:1000".into(),
                "DISCORD_CLIENT_ID:dcid".into(),
                "DISCORD_CLIENT_SECRET:dsecret".into(),
                format!("DISCORD_AUTH:{}/oauth2/authorize", dc.1),
                format!("DISCORD_API:{}/api", dc.1),
                format!("DISCORD_REDIRECT:http://127.0.0.1:{port}/auth/discord"),
            ];
            for v in vars {
                args.extend(["--var".to_owned(), v]);
            }
            args
        });
        let port = w.1;
        let user = format!(
            "pf{}",
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() % 1_000_000_000
        );
        let pw = "correct horse battery";

        // A signs up: its settings go up, the secrets only as ciphertext
        let a_st = MemStorage::default();
        a_st.set("name", "ann");
        a_st.set("theme", "dark");
        a_st.set(
            "rooms",
            r#"[{"address":"ws://x/room/a","password":"secret-pw-a","t":5}]"#,
        );
        a_st.set("adminKey:ws://x/room/a", "admin-secret-a");
        a_st.set("ownerKey", "jam-key-a");
        let (mut a, a_id) = device(port, "Test A", &a_st);
        vm_until(&mut a.vm, |v| v.ready && v.discord_on).await;
        a.commands
            .send(AccountCommand::SignUp {
                user: user.clone(),
                password: pw.into(),
            })
            .unwrap();
        let AccountEvent::Recovery { code: recovery, .. } = ask_or_end(&mut a).await else {
            panic!("no recovery code")
        };
        let doc = stored(port, &user);
        for secret in ["secret-pw-a", "admin-secret-a", "jam-key-a"] {
            assert!(!doc.contains(secret), "{secret} in plain text: {doc}");
        }
        let doc: Value = serde_json::from_str(&doc).unwrap();
        assert_eq!(doc["name"]["v"], "ann");
        assert!(doc["rooms"]["v"].as_str().unwrap().starts_with(r#"{"enc":"v1""#));

        // B signs in: asked about its rooms, then the account's settings, its rooms united, the jam key replaced
        let b_st = MemStorage::default();
        b_st.set(
            "rooms",
            r#"[{"address":"ws://x/room/b","password":"secret-pw-b","t":6}]"#,
        );
        b_st.set("ownerKey", "jam-key-b");
        let (mut b, b_id) = device(port, "Test B", &b_st);
        vm_until(&mut b.vm, |v| v.ready).await;
        b.commands
            .send(AccountCommand::SignIn {
                user: user.clone(),
                password: pw.into(),
            })
            .unwrap();
        assert_eq!(ask_or_end(&mut b).await, AccountEvent::AskAddRooms);
        b.commands.send(AccountCommand::AddRooms(true)).unwrap();
        vm_until(&mut b.vm, |v| {
            v.signed_in.as_ref().is_some_and(|s| s.pass == Some(true))
        })
        .await;
        assert_eq!(b_st.get("name").as_deref(), Some("ann"));
        assert_eq!(b_st.get("adminKey:ws://x/room/a").as_deref(), Some("admin-secret-a"));
        assert_eq!(b_st.get("ownerKey").as_deref(), Some("jam-key-a"));
        assert_eq!(b_st.get("ownerKeysOld").as_deref(), Some(r#"["jam-key-b"]"#));
        let rooms = b_st.get("rooms").unwrap();
        assert!(
            rooms.contains("secret-pw-a") && rooms.contains("secret-pw-b"),
            "{rooms}"
        );

        // an older app (no enc) can't wipe or downgrade the sealed rooms
        let token = b_st.get("account").unwrap();
        let old = post(
            port,
            "settings",
            &json!({"token": token, "set": {"rooms": {"v": "[]", "t": 9_999_999_999_999_u64}}}),
        );
        assert!(old["skipped"].as_array().unwrap().contains(&json!("rooms")), "{old}");
        assert!(old["settings"].get("rooms").is_none(), "no ciphertext to an older app");
        let doc: Value = serde_json::from_str(&stored(port, &user)).unwrap();
        assert!(doc["rooms"]["v"].as_str().unwrap().starts_with(r#"{"enc":"v1""#));

        // one account is one person: both devices in a room are one row; voice on B moves A out
        let room = format!(
            "acct{}",
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
        );
        let mut ra = room_client(a_id);
        let mut rb = room_client(b_id);
        join(&ra, port, &room, "ann", "pw", false);
        until(&mut ra.room, |r| r.phase == Phase::Joined).await;
        join(&rb, port, &room, "ann", "pw", false);
        until(&mut rb.room, |r| r.phase == Phase::Joined).await;
        let p = until(&mut ra.people, |p| p.members.iter().any(|m| m.devices.len() == 2)).await;
        assert_eq!(p.members.len(), 1, "{p:?}");
        assert_eq!(p.members[0].devices, ["Test A", "Test B"]);
        let voice = until(&mut ra.room, |r| !r.voice_channels.is_empty())
            .await
            .voice_channels[0]
            .clone();
        ra.commands.send(Command::SetVoice(Some(voice.clone()))).unwrap();
        until(&mut ra.people, |p| p.members[0].voice != pf_proto::Voice::Out).await;
        rb.commands.send(Command::SetVoice(Some(voice))).unwrap();
        loop {
            let e = tokio::time::timeout(Duration::from_secs(20), ra.events.recv())
                .await
                .unwrap()
                .unwrap();
            if e == Event::Moved {
                break;
            }
        }

        // A links Discord; C signs in with it: keyless, its own rooms stay here, then the password opens the account's
        discord(&mut a, true).await;
        assert_eq!(
            event(&mut a).await,
            AccountEvent::Toast("Discord linked: Nelly.Nel".into())
        );
        let c_st = MemStorage::default();
        c_st.set(
            "rooms",
            r#"[{"address":"ws://x/room/c","password":"secret-pw-c","t":7}]"#,
        );
        let (mut c, _) = device(port, "Test C", &c_st);
        vm_until(&mut c.vm, |v| v.ready && v.discord_on).await;
        discord(&mut c, false).await;
        let me = vm_until(&mut c.vm, |v| v.signed_in.as_ref().is_some_and(|s| s.pass.is_some())).await;
        assert!(me.signed_in.unwrap().keyless);
        tokio::time::sleep(Duration::from_secs(5)).await; // a few sync ticks
        assert!(!stored(port, &user).contains("secret-pw-c"));
        assert!(
            !c_st.get("rooms").unwrap().contains("secret-pw-a"),
            "nothing opened without the key"
        );
        c.commands.send(AccountCommand::Unlock(pw.into())).unwrap();
        vm_until(&mut c.vm, |v| v.signed_in.as_ref().is_some_and(|s| !s.keyless)).await;
        until_stored(&c_st, "rooms", "secret-pw-a").await;

        // a password change signs the others out at once
        a.commands
            .send(AccountCommand::ChangePassword {
                current: pw.into(),
                next: "a whole new password".into(),
            })
            .unwrap();
        assert_eq!(
            event(&mut a).await,
            AccountEvent::Toast("Password saved. Your other devices are signed out.".into())
        );
        b.commands.send(AccountCommand::Devices).unwrap();
        vm_until(&mut b.vm, |v| v.signed_in.is_none()).await;
        assert_eq!(b_st.get("account"), None);

        // A signs out and removes what the account holds
        a.commands.send(AccountCommand::SignOut { everywhere: false }).unwrap();
        assert!(matches!(
            ask_or_end(&mut a).await,
            AccountEvent::AskRemoveSecrets { .. }
        ));
        a.commands.send(AccountCommand::RemoveSecrets(true)).unwrap();
        assert_eq!(ask_or_end(&mut a).await, AccountEvent::SignedOut);
        assert_eq!(a_st.get("ownerKey"), None);
        assert_eq!(a_st.get("name").as_deref(), Some("ann"));

        // Forgot your password?: the recovery code signs in with a new password and shows a fresh code
        a.commands
            .send(AccountCommand::Recover {
                user: user.clone(),
                code: recovery.clone(),
                password: "recovered password".into(),
            })
            .unwrap();
        let AccountEvent::Recovery { code: fresh, .. } = ask_or_end(&mut a).await else {
            panic!("no fresh code")
        };
        assert_ne!(fresh, recovery);
        vm_until(&mut a.vm, |v| v.signed_in.as_ref().is_some_and(|s| s.user == user)).await;
    }

    async fn until_stored(st: &MemStorage, k: &str, has: &str) {
        for _ in 0..100 {
            if st.get(k).is_some_and(|v| v.contains(has)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("{k} never had {has}: {:?}", st.get(k));
    }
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

/// A cuttable socket whose rejoin asks with a wrong resume secret: the room can't resume us (row 352's fallback).
#[derive(Clone, Default)]
struct Spoiled(Arc<Notify>);

impl Socket for Spoiled {
    fn connect(&self, url: String) -> impl Future<Output = Result<Conn, Error>> + Send + use<> {
        let inner = Cuttable(self.0.clone()).connect(url);
        async move {
            let c = inner.await?;
            let (tx, mut out) = mpsc::unbounded_channel::<String>();
            let to = c.tx;
            tokio::spawn(async move {
                while let Some(t) = out.recv().await {
                    let mut v: serde_json::Value = serde_json::from_str(&t).unwrap_or_default();
                    let t = if v["t"] == "join" && v["resume"].is_object() {
                        v["resume"]["secret"] = "spoiled".into();
                        v.to_string()
                    } else {
                        t
                    };
                    let _ = to.send(t);
                }
            });
            Ok(Conn { tx, rx: c.rx })
        }
    }
}

/// Row 352: a reconnect the room can't resume (a secret it doesn't know, a restarted host) rejoins cleanly in place,
/// as today's reload does: a new id and a `SessionReset`, back in voice with Mute and Deafen as they were, the room's
/// chat there again. `reconnect` breaks the link so the next join can't resume.
async fn a_refused_resume_rejoins(port: u16, room: &str, mut a: Core, reconnect: impl AsyncFnOnce()) {
    let mut b = client(WsSocket);
    join(&b, port, room, "bob", "pw", false);
    until(&mut b.room, |r| r.phase == Phase::Joined).await;
    until(&mut a.room, |r| r.phase == Phase::Joined).await;
    let voice = until(&mut a.room, |r| !r.voice_channels.is_empty())
        .await
        .voice_channels[0]
        .clone();
    a.commands.send(Command::SetVoice(Some(voice.clone()))).unwrap();
    a.commands
        .send(Command::SetMic {
            muted: true,
            deafened: true,
        })
        .unwrap();
    say(&a, "before");
    let old = until(&mut b.people, |p| {
        p.members.iter().any(|m| m.name == "alice" && m.deafened)
    })
    .await
    .members
    .iter()
    .find(|m| m.name == "alice")
    .unwrap()
    .id
    .clone();
    until(&mut b.chat, |c| {
        c.channels[0].messages.iter().any(|m| m.text == "before")
    })
    .await; // in the room before the link breaks

    reconnect().await;
    let r = until(&mut a.room, |r| r.phase == Phase::Joined && r.me.as_ref() != Some(&old)).await;
    tokio::time::timeout(Duration::from_secs(20), async {
        while a.events.recv().await != Some(Event::SessionReset) {}
    })
    .await
    .unwrap(); // a new session, said so
    let p = until(&mut b.people, |p| {
        p.members
            .iter()
            .any(|m| Some(&m.id) == r.me.as_ref() && m.muted && m.deafened)
    })
    .await;
    let me = p.members.iter().find(|m| Some(&m.id) == r.me.as_ref()).unwrap();
    assert_eq!(
        (me.name.as_str(), me.voice.clone()),
        ("alice", pf_proto::Voice::In(voice))
    );
    until(&mut a.chat, |c| {
        c.channels[0].messages.iter().any(|m| m.text == "before")
    })
    .await;
}

#[tokio::test]
#[ignore = "needs wrangler dev (cd server && npm ci)"]
async fn a_resume_the_room_server_refuses_rejoins_in_place() {
    let w = Wrangler::start();
    let room = format!(
        "pfback{}",
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
    );
    let cut = Spoiled::default();
    let a = client(cut.clone());
    join(&a, w.1, &room, "alice", "pw", false);
    a_refused_resume_rejoins(w.1, &room, a, async || cut.0.notify_one()).await;
}

/// pf-relay (its binary: `cargo build -p pf-relay`, or `PF_RELAY_BIN`) on 127.0.0.1, restarted on its port: a host
/// that quit knows no resume secrets.
#[tokio::test(flavor = "multi_thread")] // the relay's start and quit block a thread
#[ignore = "needs the pf-relay binary (cargo build -p pf-relay)"]
async fn a_restarted_host_cant_resume_and_we_rejoin_in_place() {
    // each relay quits (flushing) when dropped, a failed test's too
    struct Quit(Child);
    impl Drop for Quit {
        fn drop(&mut self) {
            drop(self.0.stdin.take());
            let _ = self.0.wait();
        }
    }
    let bin = std::env::var("PF_RELAY_BIN")
        .unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/debug/pf-relay").to_owned());
    let port = free_port();
    let data = std::env::temp_dir().join(format!("pf-core-relay-{port}/chat.json"));
    let relay = || {
        use std::io::{BufRead, BufReader};
        let mut c = Proc::new(&bin)
            .args([
                "--port",
                &port.to_string(),
                "--host",
                "127.0.0.1",
                "--password",
                "pw",
                "--data",
            ])
            .arg(&data)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(c.stdout.as_mut().unwrap()).read_line(&mut line).unwrap();
        assert!(line.starts_with("listening"), "{line}");
        c
    };
    let first = std::sync::Mutex::new(Some(Quit(relay())));
    let second = std::sync::Mutex::new(None);
    let a = client(WsSocket);
    join(&a, port, "h", "alice", "pw", false);
    a_refused_resume_rejoins(port, "h", a, async || {
        drop(first.lock().unwrap().take()); // quits, flushing the chat
        *second.lock().unwrap() = Some(Quit(relay()));
    })
    .await;
    drop(second.lock().unwrap().take());
    let _ = std::fs::remove_dir_all(data.parent().unwrap());
}
