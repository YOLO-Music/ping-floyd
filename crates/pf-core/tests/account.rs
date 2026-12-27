//! The account task against a fake account server: launch sync, first sign-in, sign-out, password change, Discord's
//! typed code, identities; and one account is one person in the roster.
#![allow(
    clippy::unwrap_used,
    clippy::needless_pass_by_value,
    clippy::unnecessary_wraps,
    clippy::similar_names
)] // test helpers

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pf_core::testing::{self, FakeHttp, FakeSocket, MemStorage, TestClock};
use pf_core::{
    AccountCommand, AccountCore, AccountEvent, AccountVm, Command, HttpAnswer, Identity, JoinRequest, RoomUrl, Storage,
    spawn_account, spawn_with,
};
use serde_json::{Value, json};
use tokio::sync::watch;

const SALT: &str = "c2FsdHNhbHRzYWx0c2E";
const TOKEN: &str = "tttttttttttttttttttttttttttttttttttttttttttt";

fn ok(v: Value) -> Option<HttpAnswer> {
    Some(HttpAnswer {
        status: 200,
        body: v.to_string(),
    })
}

fn status(code: u16, v: Value) -> Option<HttpAnswer> {
    Some(HttpAnswer {
        status: code,
        body: v.to_string(),
    })
}

/// The action a request is for (`/account/<what>`) and its body.
fn what(url: &str, body: Option<&str>) -> (String, Value) {
    let what = url.split("/account/").nth(1).unwrap_or("").to_owned();
    (what, body.map_or(Value::Null, |b| serde_json::from_str(b).unwrap()))
}

fn start(http: FakeHttp, st: impl Storage + Sync) -> AccountCore {
    let (core, _identity, task) = spawn_account("wss://example.test", "Test app", http, st, TestClock::default());
    tokio::spawn(task);
    core
}

async fn until(rx: &mut watch::Receiver<AccountVm>, f: impl FnMut(&AccountVm) -> bool) -> AccountVm {
    tokio::time::timeout(Duration::from_secs(60), rx.wait_for(f))
        .await
        .unwrap()
        .unwrap()
        .clone()
}

async fn next_event(core: &mut AccountCore) -> AccountEvent {
    tokio::time::timeout(Duration::from_secs(60), core.events.recv())
        .await
        .unwrap()
        .unwrap()
}

/// A device already signed in with this password's key.
fn signed_in(password: &str) -> MemStorage {
    let st = MemStorage::default();
    st.set("account", TOKEN);
    st.set("accountKsalt", SALT);
    st.set("accountKey", &key(password));
    st
}

fn key(password: &str) -> String {
    testing::sync_key(password, SALT)
}

#[tokio::test(start_paused = true)]
async fn a_launch_takes_newer_settings_before_the_app_joins() {
    let st = signed_in("pw pw pw pw");
    st.set("theme", "dark");
    let http = FakeHttp::new(|url, body| match what(url, body).0.as_str() {
        "refresh" => ok(json!({"user": "sam", "device": "d", "discord": false})),
        "settings" => ok(json!({"settings": {"name": {"v": "there", "t": 20}}, "ksalt": SALT})),
        _ => None,
    });
    let mut core = start(http, st.clone());
    assert_eq!(next_event(&mut core).await, AccountEvent::SettingsChanged);
    let vm = until(&mut core.vm, |v| v.ready).await;
    assert_eq!(st.get("name").as_deref(), Some("there"));
    assert_eq!(vm.signed_in.unwrap().user, "sam");
}

/// Invites that waited (#548): asked for at launch, by room name only; an answer is told, and told again until it's heard.
#[tokio::test(start_paused = true)]
async fn invites_that_waited_come_at_launch_and_an_answer_is_told_until_heard() {
    let up = Arc::new(AtomicBool::new(true));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (server, log) = (up.clone(), asked.clone());
    let http = FakeHttp::new(move |url, body| {
        let (what, body) = what(url, body);
        match what.as_str() {
            "refresh" => ok(json!({"user": "sam", "device": "d"})),
            "settings" => ok(json!({"settings": {}, "ksalt": SALT})),
            "invites" => {
                log.lock().unwrap().push(body["answered"].clone());
                if !server.load(Ordering::Relaxed) {
                    return None;
                }
                let gone = body["answered"].as_array().is_some_and(|a| !a.is_empty());
                let one = |room: &str| json!({"room": room, "by": "a:ann", "name": "Ann"});
                ok(json!({"invites": if gone { vec![] } else { vec![one("den"), one("wss://evil.example/room/x")] }}))
            }
            _ => None,
        }
    });
    let mut core = start(http, signed_in("pw pw pw pw"));
    let AccountEvent::Invites(got) = next_event(&mut core).await else {
        panic!("not the invites")
    };
    assert_eq!(got.iter().map(|i| i.room.as_str()).collect::<Vec<_>>(), ["den"]);
    up.store(false, Ordering::Relaxed);
    let send = |c| core.commands.send(c).unwrap();
    let den = || json!({"room": "den", "by": null});
    let times = |n: usize| {
        let asked = asked.clone();
        async move {
            while asked.lock().unwrap().len() < n {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            asked.lock().unwrap().last().unwrap().clone()
        }
    };
    send(AccountCommand::AnswerInvite {
        room: "den".into(),
        by: None,
    });
    assert_eq!(times(2).await, json!([den()]));
    up.store(true, Ordering::Relaxed);
    let band = json!({"room": "band", "by": "a:ann"});
    send(AccountCommand::AnswerInvite {
        room: "band".into(),
        by: Some("a:ann".into()),
    });
    assert_eq!(times(3).await, json!([den(), band]));
    tokio::time::sleep(Duration::from_secs(1)).await;
    send(AccountCommand::LookForInvites); // just looked
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(asked.lock().unwrap().len(), 3);
}

#[tokio::test(start_paused = true)]
async fn effect_racks_are_taken_up_only_from_a_server_that_says_it_keeps_them() {
    for (answer, taken) in [
        (json!({"settings": {}, "ksalt": SALT}), None),
        (json!({"settings": {}, "ksalt": SALT, "racks": true}), Some("1")),
    ] {
        let st = signed_in("pw pw pw pw");
        st.set("racksTaken", "1");
        let http = FakeHttp::new(move |url, body| match what(url, body).0.as_str() {
            "refresh" => ok(json!({"user": "sam", "device": "d", "discord": false})),
            "settings" => ok(answer.clone()),
            _ => None,
        });
        let mut core = start(http, st.clone());
        until(&mut core.vm, |v| v.ready).await;
        assert_eq!(st.get("racksTaken").as_deref(), taken);
    }
}

#[tokio::test(start_paused = true)]
async fn an_old_account_with_no_ksalt_still_syncs_keyless() {
    let st = MemStorage::default();
    st.set("account", TOKEN);
    st.set("accountUser", "sam");
    st.set("accountSync", "{}");
    let http = FakeHttp::new(|url, body| match what(url, body).0.as_str() {
        "refresh" => ok(json!({"user": "sam", "device": "d", "discord": true})),
        "settings" => ok(json!({"settings": {"name": {"v": "there", "t": 20}}, "ksalt": null})),
        _ => None,
    });
    let mut core = start(http, st.clone());
    assert_eq!(next_event(&mut core).await, AccountEvent::SettingsChanged);
    let vm = until(&mut core.vm, |v| v.ready).await;
    assert_eq!(st.get("name").as_deref(), Some("there"));
    assert!(vm.signed_in.unwrap().keyless);
}

#[tokio::test(start_paused = true)]
async fn a_first_sign_in_whose_settings_never_come_down_signs_out_again() {
    let st = MemStorage::default();
    let http = FakeHttp::new(|url, body| match what(url, body).0.as_str() {
        "login" => ok(json!({"token": TOKEN, "user": "sam", "ksalt": SALT})),
        _ => None, // offline
    });
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    core.commands
        .send(AccountCommand::SignIn {
            user: "sam".into(),
            password: "pw pw pw pw".into(),
        })
        .unwrap();
    let AccountEvent::Error(e) = next_event(&mut core).await else {
        panic!()
    };
    assert!(e.ends_with("You're not signed in: sign in again."), "{e}");
    assert_eq!(st.get("account"), None);
    assert!(core.vm.borrow().signed_in.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_wrong_password_is_the_servers_words_and_signs_nothing_in() {
    let st = MemStorage::default();
    let http = FakeHttp::new(|_, _| status(403, json!({"error": "Wrong username or password."})));
    let mut core = start(http, st.clone());
    core.commands
        .send(AccountCommand::SignIn {
            user: "sam".into(),
            password: "nope nope nope".into(),
        })
        .unwrap();
    assert_eq!(
        next_event(&mut core).await,
        AccountEvent::Error("Wrong username or password.".into())
    );
    assert_eq!(st.get("account"), None);
}

#[tokio::test(start_paused = true)]
async fn a_first_sign_in_asks_before_this_devices_rooms_go_up_and_no_keeps_them_here() {
    let st = MemStorage::default();
    st.set("rooms", r#"[{"address":"mine","password":"secret-pw"}]"#);
    st.set("adminKey:wss://x/room/mine", "admin-secret");
    st.set("name", "sam");
    let sent = Arc::new(Mutex::new(Vec::<Value>::new()));
    let log = sent.clone();
    let http = FakeHttp::new(move |url, body| {
        let (w, b) = what(url, body);
        match w.as_str() {
            "login" => ok(json!({"token": TOKEN, "user": "sam", "ksalt": SALT})),
            "settings" => {
                log.lock().unwrap().push(b);
                ok(json!({"settings": {}, "ksalt": SALT}))
            }
            "devices" => ok(json!({"devices": [], "pass": true, "discord": false})),
            _ => None,
        }
    });
    let mut core = start(http, st.clone());
    core.commands
        .send(AccountCommand::SignIn {
            user: "sam".into(),
            password: "pw pw pw pw".into(),
        })
        .unwrap();
    assert_eq!(next_event(&mut core).await, AccountEvent::AskAddRooms);
    core.commands.send(AccountCommand::AddRooms(false)).unwrap();
    until(&mut core.vm, |v| {
        v.signed_in.as_ref().is_some_and(|s| s.pass == Some(true))
    })
    .await;
    let skip: Vec<String> = serde_json::from_str(&st.get("syncSkip").unwrap()).unwrap();
    assert_eq!(skip, ["rooms", "adminKey:wss://x/room/mine"]);
    let all = sent.lock().unwrap().iter().map(Value::to_string).collect::<String>();
    // compare values, not text: key order differs where serde_json's preserve_order is on (the Windows build)
    let name_up = sent.lock().unwrap().iter().any(|b| b["set"]["name"]["v"] == "sam");
    assert!(name_up, "this device's own settings go up: {all}");
    assert!(
        !all.contains("mine") && !all.contains("secret"),
        "kept on this device: {all}"
    );
    assert!(
        sent.lock()
            .unwrap()
            .iter()
            .all(|b| b["enc"] == "v1" && b["token"] == TOKEN)
    );
}

#[tokio::test(start_paused = true)]
async fn sign_out_asks_and_removes_only_what_the_account_holds() {
    let pw = "pw pw pw pw";
    let st = signed_in(pw);
    let k = key(pw);
    let rooms = r#"[{"address":"a","password":"p"}]"#;
    st.set("rooms", rooms);
    st.set("adminKey:a", "held");
    st.set("adminKey:b", "only here");
    st.set("name", "sam");
    let doc = json!({
        "rooms": {"v": seal(&k, "rooms", rooms), "t": 1},
        "adminKey:a": {"v": seal(&k, "adminKey:a", "held"), "t": 1},
    });
    let logout = Arc::new(Mutex::new(None));
    let saw = logout.clone();
    let http = FakeHttp::new(move |url, body| {
        let (w, b) = what(url, body);
        match w.as_str() {
            "refresh" => ok(json!({"user": "sam", "device": "d", "discord": false})),
            "settings" => ok(json!({"settings": doc, "ksalt": SALT})),
            "logout" => {
                *saw.lock().unwrap() = Some(b);
                ok(json!({"ok": true}))
            }
            _ => None,
        }
    });
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    while core.events.try_recv().is_ok() {}
    core.commands
        .send(AccountCommand::SignOut { everywhere: true })
        .unwrap();
    assert_eq!(
        next_event(&mut core).await,
        AccountEvent::AskRemoveSecrets {
            some_stay: true,
            dms: false,
            dms_lost: 0
        }
    );
    core.commands.send(AccountCommand::RemoveSecrets(true)).unwrap();
    assert_eq!(next_event(&mut core).await, AccountEvent::SignedOut);
    assert_eq!(logout.lock().unwrap().as_ref().unwrap()["all"], true);
    assert_eq!(st.get("rooms"), None);
    assert_eq!(st.get("adminKey:a"), None);
    assert_eq!(
        st.get("adminKey:b").as_deref(),
        Some("only here"),
        "admin is never lost"
    );
    assert_eq!(st.get("name").as_deref(), Some("sam"), "the profile stays");
    assert_eq!(st.get("account"), None);
}

fn seal(key: &str, name: &str, plain: &str) -> String {
    testing::seal(key, name, plain)
}

#[tokio::test(start_paused = true)]
async fn a_password_change_seals_the_secrets_again_and_a_lost_answer_signs_out() {
    let pw = "old password";
    let st = signed_in(pw);
    let k = key(pw);
    let doc = json!({"ownerKey": {"v": seal(&k, "ownerKey", "jam-key"), "t": 1}});
    let changes = Arc::new(Mutex::new(Vec::<Value>::new()));
    let log = changes.clone();
    let lose = Arc::new(Mutex::new(false));
    let lost = lose.clone();
    let http = FakeHttp::new(move |url, body| {
        let (w, b) = what(url, body);
        match w.as_str() {
            "refresh" => ok(json!({"user": "sam", "device": "d", "discord": false})),
            "settings" => ok(json!({"settings": doc, "ksalt": SALT})),
            "password" => {
                log.lock().unwrap().push(b);
                if *lost.lock().unwrap() {
                    None
                } else {
                    ok(json!({"ok": true, "ksalt": SALT}))
                }
            }
            "devices" => ok(json!({"devices": [], "pass": true, "discord": false})),
            _ => None,
        }
    });
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    while core.events.try_recv().is_ok() {}
    let next = "new password!";
    core.commands
        .send(AccountCommand::ChangePassword {
            current: pw.into(),
            next: next.into(),
        })
        .unwrap();
    assert_eq!(
        next_event(&mut core).await,
        AccountEvent::Toast("Password saved. Your other devices are signed out.".into())
    );
    let sent = changes.lock().unwrap()[0]["set"]["ownerKey"]["v"]
        .as_str()
        .unwrap()
        .to_owned();
    let new_key = st.get("accountKey").unwrap();
    assert_eq!(new_key, key(next));
    assert!(!sent.contains("jam-key"), "only ciphertext goes up");
    assert_eq!(testing::open(&new_key, "ownerKey", &sent).as_deref(), Some("jam-key"));

    *lose.lock().unwrap() = true;
    core.commands
        .send(AccountCommand::ChangePassword {
            current: next.into(),
            next: "third password".into(),
        })
        .unwrap();
    assert_eq!(
        next_event(&mut core).await,
        AccountEvent::Error("Couldn't confirm the password change. Sign in again.".into())
    );
    assert_eq!(st.get("account"), None);
}

#[tokio::test(start_paused = true)]
async fn a_401_or_another_salt_signs_the_device_out() {
    for answer in [
        status(401, json!({"error": "Signed out. Sign in again."})),
        ok(json!({"user": "sam", "device": "d", "discord": false, "ksalt": "another"})),
    ] {
        let st = signed_in("pw pw pw pw");
        st.set("name", "stays");
        let http = FakeHttp::new(move |_, _| answer.clone());
        let mut core = start(http, st.clone());
        until(&mut core.vm, |v| v.ready).await;
        assert_eq!(st.get("account"), None);
        assert_eq!(st.get("accountKey"), None);
        assert_eq!(st.get("name").as_deref(), Some("stays"));
    }
}

#[tokio::test(start_paused = true)]
async fn discord_on_desktop_a_typed_code_signs_in_without_a_sync_key() {
    let st = MemStorage::default();
    st.set("rooms", r#"[{"address":"mine","password":"secret-pw"}]"#);
    let pushed = Arc::new(Mutex::new(String::new()));
    let log = pushed.clone();
    let http = FakeHttp::new(move |url, body| {
        let (w, b) = what(url, body);
        match w.as_str() {
            "discord" => ok(json!({"on": true, "private": false})),
            "discord/start" => ok(json!({"url": "https://discord.com/oauth2/authorize?x", "flow": "f".repeat(22)})),
            "discord/finish" if b["code"] == "123456" => {
                ok(json!({"token": TOKEN, "user": "nelly.nel", "ksalt": SALT, "pass": false, "made": true}))
            }
            "discord/finish" => ok(json!({"waiting": true, "wrong": true})),
            "settings" => {
                log.lock().unwrap().push_str(&b.to_string());
                ok(json!({"settings": {}, "ksalt": SALT}))
            }
            "devices" => ok(json!({"devices": [], "pass": false, "discord": true})),
            _ => None,
        }
    });
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready && v.discord_on).await;
    core.commands
        .send(AccountCommand::DiscordStart {
            link: false,
            web: false,
        })
        .unwrap();
    let AccountEvent::OpenDiscord { url, .. } = next_event(&mut core).await else {
        panic!()
    };
    assert!(url.starts_with("https://discord.com/oauth2/authorize?"));
    assert!(core.vm.borrow().discord_waiting);
    core.commands
        .send(AccountCommand::DiscordCode("000000".into()))
        .unwrap();
    assert_eq!(next_event(&mut core).await, AccountEvent::DiscordWrongCode);
    core.commands
        .send(AccountCommand::DiscordCode("123456".into()))
        .unwrap();
    assert_eq!(
        next_event(&mut core).await,
        AccountEvent::Toast("Signed in with Discord as nelly.nel".into())
    );
    let vm = until(&mut core.vm, |v| v.signed_in.as_ref().is_some_and(|s| s.pass.is_some())).await;
    let me = vm.signed_in.unwrap();
    assert!(me.keyless && me.discord && !vm.discord_waiting);
    assert_eq!(st.get("accountKey"), None);
    assert!(
        !pushed.lock().unwrap().contains("secret"),
        "keyless: the rooms stay on this device"
    );
    // a passphrase too short for a Discord-only account
    core.commands.send(AccountCommand::Unlock("short".into())).unwrap();
    assert_eq!(
        next_event(&mut core).await,
        AccountEvent::Error("A passphrase is 10 characters or more.".into())
    );
}

#[tokio::test(start_paused = true)]
async fn a_private_servers_refusal_names_the_discord_user() {
    let http = FakeHttp::new(|url, body| match what(url, body).0.as_str() {
        "discord/start" => ok(json!({"url": "https://discord.com/oauth2/authorize?x", "flow": "f".repeat(22)})),
        "discord/finish" => status(
            403,
            json!({"error": "Sign-up is by invitation here.", "code": "privateServer", "name": "Outsider"}),
        ),
        _ => None,
    });
    let mut core = start(http, MemStorage::default());
    core.commands
        .send(AccountCommand::DiscordStart {
            link: false,
            web: false,
        })
        .unwrap();
    assert!(matches!(next_event(&mut core).await, AccountEvent::OpenDiscord { .. }));
    core.commands
        .send(AccountCommand::DiscordCode("123456".into()))
        .unwrap();
    assert_eq!(next_event(&mut core).await, AccountEvent::NotListed("Outsider".into()));
}

#[tokio::test(start_paused = true)]
async fn an_identity_for_the_rooms_origin_and_none_for_a_guest_or_a_slow_server() {
    let asked = Arc::new(Mutex::new(Vec::<Value>::new()));
    let log = asked.clone();
    // 0: answers, 1: never, 2: the session is gone
    let mode = Arc::new(Mutex::new(0));
    let now = mode.clone();
    let http = FakeHttp::new(move |url, body| {
        let (w, b) = what(url, body);
        if w == "identity" {
            log.lock().unwrap().push(b);
            return match *now.lock().unwrap() {
                0 => ok(json!({"identity": "e30.c2ln", "exp": 1, "relink": true})),
                1 => None,
                _ => status(401, json!({"error": "Signed out. Sign in again."})),
            };
        }
        None
    });
    let st = MemStorage::default();
    let (mut core, identity, task) =
        spawn_account("wss://example.test", "Test app", http, st.clone(), TestClock::default());
    tokio::spawn(task);
    let url = RoomUrl("wss://Example.test/room/jam".into());
    assert_eq!(identity.fresh(url.clone()).await, None, "a guest");
    st.set("account", TOKEN);
    assert_eq!(identity.fresh(url.clone()).await.as_deref(), Some("e30.c2ln"));
    let b = asked.lock().unwrap()[0].clone();
    assert_eq!(
        (b["aud"].as_str(), b["token"].as_str()),
        (Some("wss://example.test"), Some(TOKEN))
    );
    // relink reaches the view model
    until(&mut core.vm, |v| v.signed_in.as_ref().is_some_and(|s| s.relink)).await;
    *mode.lock().unwrap() = 1;
    assert_eq!(identity.fresh(url.clone()).await, None, "no answer: a guest join");
    // a 401: a guest join, and the session is forgotten
    *mode.lock().unwrap() = 2;
    assert_eq!(identity.fresh(url).await, None);
    until(&mut core.vm, |v| v.signed_in.is_none()).await;
    assert_eq!(st.get("account"), None);
}

/// Each join carries this install's ownerKey as that room may know it: the same after a rejoin and in a lite join, and
/// after a sign-in the account's, with the install's own beside it.
#[tokio::test(start_paused = true)]
async fn every_join_says_who_made_what() {
    let st = MemStorage::default();
    let (_account, identity, _task) = spawn_account(
        "wss://example.test",
        "Test app",
        FakeHttp::new(|_, _| None),
        st.clone(),
        TestClock::default(),
    );
    let (socket, mut net) = FakeSocket::new();
    let mut joined = async |url: &str, lite: bool| -> Value {
        let (core, task) = spawn_with(socket.clone(), TestClock::default(), identity.clone());
        tokio::spawn(task);
        let req = JoinRequest {
            url: RoomUrl(url.into()),
            lite: lite.then(Default::default),
            ..JoinRequest::default()
        };
        core.commands.send(Command::Join(Box::new(req))).unwrap();
        let mut s = net.accept().await.unwrap();
        let t = tokio::time::timeout(Duration::from_secs(5), s.from_client.recv());
        serde_json::from_str(&t.await.unwrap().unwrap()).unwrap()
    };
    let ours = "wss://example.test/room/jam";
    let first = joined(ours, false).await;
    let mine = st.get("ownerKey").unwrap();
    assert_eq!(first["ownerKey"], *mine);
    assert_eq!(first.get("ownerKeysOld"), None);
    assert_eq!(joined(ours, false).await["ownerKey"], *mine);
    assert_eq!(joined(ours, true).await["ownerKey"], *mine, "a lite join too");
    let host = joined("ws://192.168.1.5:7777", false).await;
    assert!(
        host["ownerKey"].is_string() && host["ownerKey"] != *mine,
        "a host gets its own"
    );

    st.set("ownerKey", "the-accounts-own-key-0123");
    st.set("ownerKeysOld", &json!([mine]).to_string());
    let signed_in = joined(ours, false).await;
    assert_eq!(signed_in["ownerKey"], "the-accounts-own-key-0123");
    assert_eq!(signed_in["ownerKeysOld"], json!([mine]));
}

#[tokio::test(start_paused = true)]
async fn one_account_is_one_person_and_voice_on_another_device_moves_us_out() {
    let (socket, mut net) = FakeSocket::new();
    let (mut core, task) = spawn_with(socket, TestClock::default(), pf_core::NoIdentity);
    tokio::spawn(task);
    let req = JoinRequest {
        url: RoomUrl("ws://x/room/jam".into()),
        name: "ann".into(),
        password: "pw".into(),
        ..JoinRequest::default()
    };
    core.commands.send(Command::Join(Box::new(req))).unwrap();
    let mut s = net.accept().await.unwrap();
    let welcome = json!({"t":"welcome","v":2,"id":1,"resume":"s","channels":["general"],"topics":{},"voiceChannels":["lounge"],"history":{},
        "mine":[],"pics":{},"profiles":{},"board":[],"emoji":[],"jams":[]});
    s.to_client.send(welcome.to_string()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), core.room.wait_for(|r| r.me.is_some()))
        .await
        .unwrap()
        .unwrap();
    let members = json!({"t":"members","members":[
        {"id":1,"name":"ann","who":"a:ann","device":"Mac app","voice":false,"admin":false},
        {"id":2,"name":"ann","who":"a:ann","device":"Windows browser","voice":"lounge","admin":true,"presence":"idle"},
        {"id":3,"name":"guest","who":"g:x","voice":false,"admin":false,"lite":true},
        {"id":4,"name":"guest2","who":"g:y","voice":false,"admin":false}]});
    s.to_client.send(members.to_string()).unwrap();
    let p = tokio::time::timeout(Duration::from_secs(5), core.people.wait_for(|p| !p.members.is_empty()))
        .await
        .unwrap()
        .unwrap()
        .clone();
    assert_eq!(p.members.len(), 3, "one row for ann, one per guest");
    let ann = &p.members[0];
    assert!(
        ann.is_me && ann.admin,
        "our own device's row, admin as any device is: {p:?}"
    );
    assert_eq!(ann.voice, pf_proto::Voice::In("lounge".into()));
    // ...but this device isn't in that call (#1545)
    assert_eq!((p.elsewhere.as_deref(), p.my_voice()), (Some("lounge"), None));
    assert_eq!(ann.devices, ["Mac app", "Windows browser"]);
    assert_eq!(ann.presence, None, "active as any device is");
    assert_eq!(p.members[1].devices, Vec::<String>::new());
    // only the app is there (#542), said per row; an account is there while any device is
    assert_eq!((ann.lite, p.members[1].lite, p.members[2].lite), (false, true, false));
    // the call is this device's: nothing is elsewhere
    let mut here = members.clone();
    here["members"][0]["voice"] = json!("lounge");
    here["members"][1]["voice"] = json!(false);
    s.to_client.send(here.to_string()).unwrap();
    tokio::time::timeout(
        Duration::from_secs(5),
        core.people
            .wait_for(|p| p.elsewhere.is_none() && p.my_voice() == Some("lounge")),
    )
    .await
    .unwrap()
    .unwrap();

    core.commands.send(Command::SetVoice(Some("lounge".into()))).unwrap();
    // in voice before the move: the command and the server's frame otherwise race into the Store in either order
    let mut voice = Vec::new();
    while voice.is_empty() {
        let t = tokio::time::timeout(Duration::from_secs(5), s.from_client.recv())
            .await
            .unwrap()
            .unwrap();
        let v: Value = serde_json::from_str(&t).unwrap_or_default();
        if v["t"] == "voice" {
            voice.push(v["joined"].clone());
        }
    }
    s.to_client.send(json!({"t":"moved"}).to_string()).unwrap();
    let ev = tokio::time::timeout(Duration::from_secs(5), core.events.recv())
        .await
        .unwrap();
    assert_eq!(ev, Some(pf_core::Event::Moved));
    while let Ok(t) = s.from_client.try_recv() {
        let v: Value = serde_json::from_str(&t).unwrap_or_default();
        if v["t"] == "voice" {
            voice.push(v["joined"].clone());
        }
    }
    assert_eq!(voice, [json!(true), json!(false)], "joined, then out of voice here");
}

#[tokio::test(start_paused = true)]
async fn sync_is_busy_the_change_waits_and_goes_up_later() {
    let st = signed_in("pw pw pw pw");
    let tries = Arc::new(Mutex::new(Vec::<Value>::new()));
    let log = tries.clone();
    let http = FakeHttp::new(move |url, body| {
        let (w, b) = what(url, body);
        match w.as_str() {
            "refresh" => ok(json!({"user": "sam", "device": "d", "discord": false})),
            "settings" if b.get("set").is_some() => {
                let mut l = log.lock().unwrap();
                l.push(b);
                if l.len() == 1 {
                    status(429, json!({"error": "Sync is busy today. Try again tomorrow."}))
                } else {
                    ok(json!({"settings": {}, "ksalt": SALT}))
                }
            }
            "settings" => ok(json!({"settings": {}, "ksalt": SALT})),
            _ => None,
        }
    });
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    st.set("theme", "light");
    for _ in 0..40 {
        if tries.lock().unwrap().len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let tries = tries.lock().unwrap();
    assert_eq!(tries.len(), 2, "refused once, then sent again");
    assert_eq!(tries[0]["set"]["theme"], tries[1]["set"]["theme"]);
    assert_eq!(tries[1]["set"]["theme"]["v"], "light");
}

#[tokio::test(start_paused = true)]
async fn server_access_lists_adds_and_removes_names() {
    let st = signed_in("pw pw pw pw");
    let http = FakeHttp::new(|url, body| {
        let (w, b) = what(url, body);
        match w.as_str() {
            "refresh" => ok(json!({"user": "dev.one", "device": "d", "discord": true})),
            "settings" => ok(json!({"settings": {}, "ksalt": SALT})),
            "devices" => ok(
                json!({"devices": [{"id": "d", "label": "Mac app", "created": 1, "last": 2, "current": true}],
                "pass": true, "discord": true, "access": {"builtIn": ["dev.one"], "added": []}}),
            ),
            "access" if b["add"] == "devthree" => {
                ok(json!({"builtIn": ["dev.one"], "added": [{"name": "devthree", "by": "dev.one", "at": 3}]}))
            }
            "access" => status(400, json!({"error": "Built-in names can't be removed in the app."})),
            _ => None,
        }
    });
    let mut core = start(http, st);
    until(&mut core.vm, |v| v.ready).await;
    core.commands.send(AccountCommand::Devices).unwrap();
    let vm = until(&mut core.vm, |v| {
        v.signed_in.as_ref().is_some_and(|s| s.access.is_some())
    })
    .await;
    let me = vm.signed_in.unwrap();
    assert_eq!(me.devices[0].label, "Mac app");
    assert!(me.devices[0].current);
    core.commands
        .send(AccountCommand::AccessAdd("devthree".into()))
        .unwrap();
    let vm = until(&mut core.vm, |v| {
        v.signed_in
            .as_ref()
            .and_then(|s| s.access.as_ref())
            .is_some_and(|a| !a.added.is_empty())
    })
    .await;
    let access = vm.signed_in.unwrap().access.unwrap();
    assert_eq!(access.added, [("devthree".to_owned(), Some("dev.one".to_owned()))]);
    while core.events.try_recv().is_ok() {}
    core.commands
        .send(AccountCommand::AccessRemove("dev.one".into()))
        .unwrap();
    assert_eq!(
        next_event(&mut core).await,
        AccountEvent::Error("Built-in names can't be removed in the app.".into())
    );
}

#[tokio::test(start_paused = true)]
async fn a_first_password_after_a_relaunch_checks_first_and_drops_nothing_sealed() {
    // a keyless Discord device, relaunched: the account's sealed rooms are under a passphrase it never had
    let st = MemStorage::default();
    st.set("account", TOKEN);
    st.set("accountUser", "sam");
    st.set("accountSync", "{}");
    let sealed = seal(&key("a passphrase here"), "rooms", "[]");
    let calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = calls.clone();
    let http = FakeHttp::new(move |url, body| {
        let (w, _) = what(url, body);
        log.lock().unwrap().push(w.clone());
        match w.as_str() {
            "refresh" => ok(json!({"user": "sam", "device": "d", "discord": true})),
            "settings" => ok(json!({"settings": {"rooms": {"v": sealed, "t": 1}}, "ksalt": SALT})),
            "devices" => ok(json!({"devices": [], "pass": false, "discord": true})),
            _ => None,
        }
    });
    let mut core = start(http, st);
    until(&mut core.vm, |v| v.ready).await;
    while core.events.try_recv().is_ok() {}
    assert_eq!(
        core.vm.borrow().signed_in.as_ref().unwrap().pass,
        None,
        "not loaded yet"
    );
    core.commands
        .send(AccountCommand::ChangePassword {
            current: String::new(),
            next: "my first password".into(),
        })
        .unwrap();
    let AccountEvent::Error(e) = next_event(&mut core).await else {
        panic!()
    };
    assert!(e.starts_with("Type your passphrase"), "{e}");
    assert!(!calls.lock().unwrap().iter().any(|w| w == "password"), "nothing sent");
}

type Shared<T> = Arc<Mutex<T>>;

/// A fake account server that keeps a doc: a write replaces what it names, and every write's `set` is logged.
fn keeping(doc: Value) -> (FakeHttp, Shared<Value>, Shared<Vec<Value>>) {
    let doc = Arc::new(Mutex::new(doc));
    let sets = Arc::new(Mutex::new(Vec::<Value>::new()));
    let (held, log) = (doc.clone(), sets.clone());
    let http = FakeHttp::new(move |url, body| {
        let (w, b) = what(url, body);
        match w.as_str() {
            "refresh" => ok(json!({"user": "sam", "device": "d", "discord": false})),
            "login" => ok(json!({"token": TOKEN, "user": "sam", "ksalt": SALT})),
            "settings" => {
                let mut doc = held.lock().unwrap();
                if let Some(set) = b.get("set").and_then(Value::as_object) {
                    log.lock().unwrap().push(b["set"].clone());
                    for (k, e) in set {
                        doc[k] = e.clone();
                    }
                }
                ok(json!({"settings": *doc, "ksalt": SALT, "racks": true}))
            }
            "password" => {
                log.lock().unwrap().push(b["set"].clone());
                ok(json!({"ok": true, "ksalt": SALT}))
            }
            "devices" => ok(json!({"devices": [], "pass": true, "discord": false})),
            _ => None,
        }
    });
    (http, doc, sets)
}

/// Racks as big as the app saves.
fn big_racks() -> String {
    format!(r#"{{"from":"PC","inputs":[],"pad":"{}"}}"#, "x".repeat(96 * 1024 - 60))
}

#[tokio::test(start_paused = true)]
async fn racks_as_big_as_they_get_arrive_open_and_stay_openable_through_a_password_change() {
    let pw = "old password";
    let k = key(pw);
    let racks = big_racks();
    let (http, doc, sets) = keeping(json!({"racks": {"v": seal(&k, "racks", &racks), "t": 5}}));
    let st = signed_in(pw);
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    assert_eq!(st.get("racks"), Some(racks.clone()));
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert!(sets.lock().unwrap().is_empty(), "nothing goes back up");
    assert_eq!(
        testing::open(&k, "racks", doc.lock().unwrap()["racks"]["v"].as_str().unwrap()),
        Some(racks.clone())
    );
    let next = "new password!";
    core.commands
        .send(AccountCommand::ChangePassword {
            current: pw.into(),
            next: next.into(),
        })
        .unwrap();
    tokio::time::sleep(Duration::from_secs(10)).await;
    let sent = sets.lock().unwrap()[0]["racks"]["v"].as_str().unwrap().to_owned();
    assert_eq!(testing::open(&key(next), "racks", &sent), Some(racks));
}

#[tokio::test(start_paused = true)]
async fn an_envelope_this_device_cannot_open_is_never_taken_for_plain_text() {
    let pw = "pw pw pw pw";
    let long = format!(
        r#"{{"enc":"v1","iv":"AE7j8ere4A22mmK5","ct":"{}"}}"#,
        "A".repeat(200_000)
    );
    for bad in [
        long,
        r#"{"enc":"v1","iv":"sho"#.to_owned(),
        r#"{"enc":"v2"}"#.to_owned(),
    ] {
        let held = json!({"v": bad, "t": 5});
        let (http, doc, sets) = keeping(
            json!({"rooms": held, "roomsGone": held, "ownerKey": held, "racks": held,
            "adminKey:a": held}),
        );
        // a sign-in: everything this computer holds that the account doesn't would go up
        let st = MemStorage::default();
        st.set("ownerKey", "here");
        st.set("rooms", r#"[{"address":"a","password":"p"}]"#);
        let mut core = start(http, st.clone());
        until(&mut core.vm, |v| v.ready).await;
        core.commands
            .send(AccountCommand::SignIn {
                user: "sam".into(),
                password: pw.into(),
            })
            .unwrap();
        // this computer's room isn't among those it can read, so it asks first
        while next_event(&mut core).await != AccountEvent::AskAddRooms {}
        core.commands.send(AccountCommand::AddRooms(true)).unwrap();
        tokio::time::sleep(Duration::from_secs(10)).await;
        assert_eq!(st.get("ownerKey").as_deref(), Some("here"));
        assert_eq!(st.get("rooms").as_deref(), Some(r#"[{"address":"a","password":"p"}]"#));
        assert_eq!((st.get("racks"), st.get("adminKey:a")), (None, None));
        for set in sets.lock().unwrap().iter() {
            for k in ["rooms", "ownerKey", "racks", "adminKey:a"] {
                assert_eq!(set.get(k), None, "{k} sent over {}", bad_head(&doc));
            }
        }
    }
}

fn bad_head(doc: &Mutex<Value>) -> String {
    doc.lock().unwrap().to_string().chars().take(80).collect()
}

#[tokio::test(start_paused = true)]
async fn racks_nobody_sealed_are_refused() {
    let (http, _, sets) = keeping(json!({"racks": {"v": "plain racks", "t": 5}}));
    let st = signed_in("pw pw pw pw");
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(st.get("racks"), None);
    assert!(sets.lock().unwrap().is_empty());
}

/// Racks and nearly 64 KB of other settings in one body would pass the server's limit, and block all sync.
#[tokio::test(start_paused = true)]
async fn racks_go_up_in_a_write_of_their_own() {
    let (http, _, sets) = keeping(json!({}));
    let st = signed_in("pw pw pw pw");
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    st.set("racks", &big_racks());
    st.set("people", &"p".repeat(24_000));
    tokio::time::sleep(Duration::from_secs(20)).await;
    let sets = sets.lock().unwrap();
    let with: Vec<usize> = (sets.iter())
        .filter(|s| s.get("racks").is_some())
        .map(|s| s.as_object().unwrap().len())
        .collect();
    assert_eq!(with, [1], "once, alone");
    assert!(sets.iter().any(|s| s.get("people").is_some()));
}

// Scenes, strip presets and deleted ids follow the account, and only a real delete removes one (#1426).

fn id(n: u8) -> String {
    format!("{n}{n}{n}{n}{n}{n}{n}{n}-1111-4111-8111-111111111111")
}

fn scene(n: u8, name: &str) -> Value {
    json!({"id": id(n), "name": name, "at": 1, "inputs": [{"id": "mic"}]})
}

fn preset(n: u8) -> Value {
    json!({"id": id(n), "name": format!("Preset {n}"), "at": 1, "strip": {"gain": 1}})
}

fn entry(v: &Value) -> Value {
    json!({"v": v.to_string(), "t": 5})
}

/// The ids in a stored list, sorted.
fn ids(text: Option<&str>) -> Vec<String> {
    let list: Vec<Value> = text.map_or_else(Vec::new, |t| serde_json::from_str(t).unwrap());
    let mut out: Vec<String> = (list.iter())
        .map(|x| x.as_str().or_else(|| x["id"].as_str()).unwrap()[..1].to_owned())
        .collect();
    out.sort();
    out
}

fn held(doc: &Mutex<Value>, k: &str) -> Vec<String> {
    ids(doc.lock().unwrap()[k]["v"].as_str())
}

fn here(st: &MemStorage, k: &str) -> Vec<String> {
    ids(st.get(k).as_deref())
}

/// A launch's sync, then long enough for every tick's push.
async fn synced(st: &MemStorage, http: FakeHttp) -> AccountCore {
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    tokio::time::sleep(Duration::from_secs(20)).await;
    core
}

#[tokio::test(start_paused = true)]
async fn a_computer_with_none_takes_the_accounts_scenes_and_removes_nothing() {
    // with no stamps, and with an older copy's stamps (waiting to go up) for values this store doesn't have
    let older = r#"{"scenes":[5,"zz",true],"stripPresets":[5,"zz",true],"presetsGone":[5,"zz",true]}"#;
    for stamps in [None, Some(older)] {
        let (http, doc, sets) = keeping(json!({
            "scenes": entry(&json!([scene(1, "A")])),
            "stripPresets": entry(&json!([preset(2)])),
            "presetsGone": entry(&json!([id(9)])),
        }));
        let st = signed_in("pw pw pw pw");
        if let Some(s) = stamps {
            st.set("accountSync", s);
        }
        synced(&st, http).await;
        assert_eq!(here(&st, "scenes"), ["1"]);
        assert_eq!(here(&st, "stripPresets"), ["2"]);
        assert_eq!(held(&doc, "scenes"), ["1"]);
        assert_eq!(held(&doc, "stripPresets"), ["2"]);
        assert_eq!(held(&doc, "presetsGone"), ["9"]);
        for set in sets.lock().unwrap().iter() {
            for k in ["scenes", "stripPresets", "presetsGone"] {
                assert!(set[k]["v"] != Value::Null || set.get(k).is_none(), "{k} removed");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn scenes_from_before_are_united_with_the_accounts() {
    let (http, doc, _) = keeping(json!({
        "scenes": entry(&json!([scene(1, "A")])),
        "stripPresets": entry(&json!([preset(2)])),
    }));
    let st = signed_in("pw pw pw pw");
    st.set("scenes", &json!([scene(3, "B")]).to_string());
    st.set("stripPresets", &json!([preset(4)]).to_string());
    synced(&st, http).await;
    assert_eq!(held(&doc, "scenes"), ["1", "3"]);
    assert_eq!(here(&st, "scenes"), ["1", "3"]);
    assert_eq!(held(&doc, "stripPresets"), ["2", "4"]);
    assert_eq!(here(&st, "stripPresets"), ["2", "4"]);
}

#[tokio::test(start_paused = true)]
async fn a_delete_here_or_elsewhere_removes_and_stays_removed() {
    let (http, doc, _) = keeping(json!({"scenes": entry(&json!([scene(1, "A"), scene(2, "B"), scene(3, "C")]))}));
    let st = signed_in("pw pw pw pw");
    let core = synced(&st, http).await;
    // here, as the mixer deletes
    st.set("scenes", &json!([scene(2, "B"), scene(3, "C")]).to_string());
    st.set("presetsGone", &json!([id(1)]).to_string());
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(held(&doc, "scenes"), ["2", "3"]);
    assert_eq!(held(&doc, "presetsGone"), ["1"]);
    drop(core);
    // elsewhere
    let (http, doc, _) = keeping(json!({
        "scenes": entry(&json!([scene(3, "C")])),
        "presetsGone": entry(&json!([id(2), id(1)])),
    }));
    synced(&st, http).await;
    assert_eq!(here(&st, "scenes"), ["3"]);
    assert_eq!(held(&doc, "scenes"), ["3"]);
}

/// A lost or damaged `mixer.json` mid-session, then a new save: the account keeps what it had.
#[tokio::test(start_paused = true)]
async fn a_lost_store_never_overwrites_the_account() {
    let (http, doc, _) = keeping(json!({"scenes": entry(&json!([scene(1, "A"), scene(2, "B")]))}));
    let st = signed_in("pw pw pw pw");
    let _core = synced(&st, http).await;
    st.remove("scenes");
    st.remove("scenes:base");
    st.set("scenes", &json!([scene(3, "C")]).to_string());
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(held(&doc, "scenes"), ["1", "2", "3"]);
    assert_eq!(here(&st, "scenes"), ["1", "2", "3"]);
}

/// Another computer saved while this one was open: this one's next save adds to it.
#[tokio::test(start_paused = true)]
async fn a_save_here_keeps_what_another_computer_saved_meanwhile() {
    let (http, doc, _) = keeping(json!({"scenes": entry(&json!([scene(1, "A")]))}));
    let st = signed_in("pw pw pw pw");
    let mut core = synced(&st, http).await;
    while core.events.try_recv().is_ok() {}
    doc.lock().unwrap()["scenes"] = entry(&json!([scene(1, "A"), scene(2, "Theirs")]));
    st.set("scenes", &json!([scene(1, "A"), scene(3, "Mine")]).to_string());
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(held(&doc, "scenes"), ["1", "2", "3"]);
    assert_eq!(here(&st, "scenes"), ["1", "2", "3"]);
    assert_eq!(
        next_event(&mut core).await,
        AccountEvent::ListsChanged,
        "the mixer reads again"
    );
}

#[tokio::test(start_paused = true)]
async fn a_rename_wins_from_whichever_side_made_it_and_next_only_fields_stay() {
    // the server drops `arm` and `cable`
    let mine = json!([{"id": id(1), "name": "A", "at": 1, "inputs": [{"id": "mic", "arm": "s1", "cable": "c"}]}]);
    let (http, doc, sets) = keeping(json!({"scenes": entry(&json!([scene(1, "A")]))}));
    let st = signed_in("pw pw pw pw");
    st.set("scenes", &mine.to_string());
    let core = synced(&st, http).await;
    assert!(sets.lock().unwrap().is_empty(), "the same scene: nothing to write");
    assert!(st.get("scenes").unwrap().contains("cable"));
    st.set(
        "scenes",
        &st.get("scenes").unwrap().replace("\"A\"", "\"Renamed here\""),
    );
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert!(
        doc.lock().unwrap()["scenes"]["v"]
            .as_str()
            .unwrap()
            .contains("Renamed here")
    );
    drop(core);
    let (http, doc, _) = keeping(json!({"scenes": entry(&json!([scene(1, "Renamed there")]))}));
    synced(&st, http).await;
    let now = st.get("scenes").unwrap();
    assert!(now.contains("Renamed there") && now.contains("cable"), "{now}");
    assert!(
        doc.lock().unwrap()["scenes"]["v"]
            .as_str()
            .unwrap()
            .contains("Renamed there")
    );
}

/// More than the 12 an account holds: the account keeps its own, the rest stay here and go up once there's room.
#[tokio::test(start_paused = true)]
async fn scenes_past_the_cap_are_kept_here_until_there_is_room() {
    let theirs: Vec<Value> = (0..10).map(|n| scene(n, "T")).collect();
    let (http, doc, _) = keeping(json!({"scenes": entry(&json!(theirs))}));
    let st = signed_in("pw pw pw pw");
    let mine: Vec<Value> = (0..5)
        .map(|n| json!({"id": id(n).replace("-1111-", "-2222-"), "name": "M", "at": 1, "inputs": [{"id": "mic"}]}))
        .collect();
    st.set("scenes", &json!(mine).to_string());
    let _core = synced(&st, http).await;
    assert_eq!(held(&doc, "scenes").len(), 12);
    assert_eq!(here(&st, "scenes").len(), 12);
    assert_eq!(here(&st, "scenes:more").len(), 3);
    // delete two of the account's
    st.set(
        "scenes",
        &json!(serde_json::from_str::<Vec<Value>>(&st.get("scenes").unwrap()).unwrap()[2..]).to_string(),
    );
    st.set("presetsGone", &json!([id(0), id(1)]).to_string());
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(held(&doc, "scenes").len(), 12);
    assert_eq!(here(&st, "scenes:more").len(), 1);
}

// Saved racks (and admin keys) still waiting to go up are never dropped by what happens next.

/// `keeping`, but writes fail while `down`.
fn keeping_while(doc: Value) -> (FakeHttp, Shared<Value>, Shared<Vec<Value>>, Arc<AtomicBool>) {
    let down = Arc::new(AtomicBool::new(false));
    let doc = Arc::new(Mutex::new(doc));
    let sets = Arc::new(Mutex::new(Vec::<Value>::new()));
    let (held, log, off) = (doc.clone(), sets.clone(), down.clone());
    let http = FakeHttp::new(move |url, body| {
        let (w, b) = what(url, body);
        match w.as_str() {
            "refresh" => ok(json!({"user": "sam", "device": "d", "discord": false})),
            "settings" => {
                let mut doc = held.lock().unwrap();
                if let Some(set) = b.get("set").and_then(Value::as_object) {
                    if off.load(Ordering::SeqCst) {
                        return None;
                    }
                    log.lock().unwrap().push(b["set"].clone());
                    for (k, e) in set {
                        if doc[k]["t"].as_u64().is_none_or(|t| t < e["t"].as_u64().unwrap()) {
                            doc[k] = e.clone();
                        }
                    }
                }
                ok(json!({"settings": *doc, "ksalt": SALT, "racks": true}))
            }
            "password" => {
                log.lock().unwrap().push(b["set"].clone());
                ok(json!({"ok": true, "ksalt": SALT}))
            }
            "logout" => ok(json!({"ok": true})),
            "devices" => ok(json!({"devices": [], "pass": true, "discord": false})),
            _ => None,
        }
    });
    (http, doc, sets, down)
}

fn opened(doc: &Mutex<Value>, key: &str, k: &str) -> Option<String> {
    testing::open(key, k, doc.lock().unwrap()[k]["v"].as_str()?)
}

/// Signed in and synced, then racks and an admin key saved a moment ago: not yet sent.
async fn just_saved(
    pw: &str,
    doc: Value,
) -> (
    AccountCore,
    MemStorage,
    Shared<Value>,
    Shared<Vec<Value>>,
    Arc<AtomicBool>,
) {
    let (http, doc, sets, down) = keeping_while(doc);
    let st = signed_in(pw);
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    while core.events.try_recv().is_ok() {}
    st.set("racks", r#"{"from":"Mac","n":"new"}"#);
    st.set("adminKey:jam", "made-up-admin");
    (core, st, doc, sets, down)
}

#[tokio::test(start_paused = true)]
async fn signing_out_sends_what_waits_first() {
    let pw = "pw pw pw pw";
    let (mut core, st, doc, _, _) = just_saved(pw, json!({})).await;
    core.commands
        .send(AccountCommand::SignOut { everywhere: false })
        .unwrap();
    loop {
        match next_event(&mut core).await {
            AccountEvent::AskRemoveSecrets { .. } => core.commands.send(AccountCommand::RemoveSecrets(false)).unwrap(),
            AccountEvent::SignedOut => break,
            e => assert!(!matches!(e, AccountEvent::AskSignOutUnsaved), "nothing is unsaved"),
        }
    }
    assert_eq!(
        opened(&doc, &key(pw), "racks"),
        Some(r#"{"from":"Mac","n":"new"}"#.into())
    );
    assert_eq!(opened(&doc, &key(pw), "adminKey:jam"), Some("made-up-admin".into()));
    assert_eq!(st.get("adminKey:jam"), Some("made-up-admin".into()));
}

#[tokio::test(start_paused = true)]
async fn signing_out_offline_asks_before_the_racks_are_lost() {
    let (mut core, st, _, _, down) = just_saved("pw pw pw pw", json!({})).await;
    down.store(true, Ordering::SeqCst);
    core.commands
        .send(AccountCommand::SignOut { everywhere: false })
        .unwrap();
    assert_eq!(next_event(&mut core).await, AccountEvent::AskSignOutUnsaved);
    core.commands.send(AccountCommand::SignOutUnsaved(false)).unwrap();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(st.get("account").is_some() && st.get("racks").is_some(), "stayed");
    // asked for again: it goes through
    core.commands
        .send(AccountCommand::SignOut { everywhere: false })
        .unwrap();
    assert_eq!(next_event(&mut core).await, AccountEvent::AskSignOutUnsaved);
    core.commands.send(AccountCommand::SignOutUnsaved(true)).unwrap();
    until(&mut core.vm, |v| v.signed_in.is_none()).await;
    assert_eq!(st.get("account"), None);
    assert_eq!(
        st.get("adminKey:jam"),
        Some("made-up-admin".into()),
        "admin is never lost"
    );
}

#[tokio::test(start_paused = true)]
async fn a_password_change_seals_what_still_waits_not_the_accounts_old_value() {
    let pw = "old password";
    let next = "new password!";
    let k = key(pw);
    let old = json!({
        "racks": {"v": seal(&k, "racks", r#"{"from":"Mac","n":"old"}"#), "t": 5},
        "adminKey:jam": {"v": seal(&k, "adminKey:jam", "old-admin"), "t": 5},
    });
    let (mut core, st, _, sets, down) = just_saved(pw, old).await;
    st.set("racks", r#"{"from":"Mac","n":"new"}"#);
    down.store(true, Ordering::SeqCst);
    core.commands
        .send(AccountCommand::ChangePassword {
            current: pw.into(),
            next: next.into(),
        })
        .unwrap();
    assert!(matches!(next_event(&mut core).await, AccountEvent::Toast(_)));
    let set = sets.lock().unwrap().last().unwrap().clone();
    let sent = |name: &str| testing::open(&key(next), name, set[name]["v"].as_str().unwrap());
    assert_eq!(sent("racks"), Some(r#"{"from":"Mac","n":"new"}"#.into()));
    assert_eq!(sent("adminKey:jam"), Some("made-up-admin".into()));
}

#[tokio::test(start_paused = true)]
async fn another_computers_racks_saved_this_session_arrive_and_are_not_lost_to_ours() {
    let pw = "pw pw pw pw";
    let k = key(pw);
    let (http, doc, _, _) = keeping_while(json!({}));
    let st = signed_in(pw);
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    let theirs = |n: &str, t: u64| json!({"v": seal(&k, "racks", n), "t": t});
    // with the answer to anything this computer sends
    doc.lock().unwrap()["racks"] = theirs(r#"{"from":"PC","n":1}"#, 50);
    st.set("name", "Sam");
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(st.get("racks"), Some(r#"{"from":"PC","n":1}"#.into()));
    assert_eq!(next_event(&mut core).await, AccountEvent::ListsChanged);
    // and when the panel is opened
    doc.lock().unwrap()["racks"] = theirs(r#"{"from":"PC","n":2}"#, 60);
    st.set("racksPull", "1");
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(st.get("racks"), Some(r#"{"from":"PC","n":2}"#.into()));
    // ours, saved since, is not overwritten, even on a clock behind theirs
    doc.lock().unwrap()["racks"] = theirs(r#"{"from":"PC","n":3}"#, 70);
    st.set("racks", r#"{"from":"Mac","n":4}"#);
    st.set("racksPull", "1");
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(st.get("racks"), Some(r#"{"from":"Mac","n":4}"#.into()));
    assert_eq!(opened(&doc, &k, "racks"), Some(r#"{"from":"Mac","n":4}"#.into()));
}

#[tokio::test(start_paused = true)]
async fn racks_count_as_saved_only_once_the_server_has_them() {
    let (mut core, st, _, _, down) = just_saved("pw pw pw pw", json!({})).await;
    down.store(true, Ordering::SeqCst);
    st.set("racksSaving", "1");
    tokio::time::sleep(Duration::from_secs(10)).await;
    let why = st.get("racksSaving").unwrap();
    assert!(why != "1" && why != "saved", "the reason: {why}");
    down.store(false, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(st.get("racksSaving"), Some("saved".into()));
    while let Ok(e) = core.events.try_recv() {
        assert_eq!(e, AccountEvent::ListsChanged);
    }
}

/// A damaged, deleted or unreadable `rooms.json` or `admin-keys.json` is a loss, never a delete: nothing on this
/// computer removes these on purpose (a forgotten room goes by `roomsGone`).
#[tokio::test(start_paused = true)]
async fn lost_rooms_and_keys_are_never_removed_from_the_account() {
    let pw = "pw pw pw pw";
    let k = key(pw);
    let entry = |name: &str, v: &str| json!({"v": seal(&k, name, v), "t": 5});
    let (http, doc, sets) = keeping(json!({
        "rooms": entry("rooms", r#"[{"address":"jam","password":"","t":1}]"#),
        "adminKey:jam": entry("adminKey:jam", "made-up-admin"),
        "ownerKey": entry("ownerKey", "made-up-owner"),
    }));
    let st = signed_in(pw);
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    for k in ["rooms", "adminKey:jam", "ownerKey"] {
        assert!(st.get(k).is_some(), "{k} came down");
        st.remove(k);
    }
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert!(sets.lock().unwrap().is_empty(), "{:?}", sets.lock().unwrap());
    assert!(doc.lock().unwrap()["adminKey:jam"]["v"].is_string());
    // and the next launch takes them back
    let mut core = start(keeping(doc.lock().unwrap().clone()).0, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    assert_eq!(st.get("adminKey:jam"), Some("made-up-admin".into()));
    assert!(st.get("rooms").unwrap().contains("jam"));
}

// Ways saved data could still be lost, or the account's daily writes burned (#1093).

/// `keeping`, like the real server: it skips the keys in `full`, and never stamps past its own `now`. `dead`: the
/// session ended.
fn server(
    doc: Value,
    full: &'static [&'static str],
    now: u64,
) -> (FakeHttp, Shared<Value>, Shared<Vec<Value>>, Arc<AtomicBool>) {
    let dead = Arc::new(AtomicBool::new(false));
    let doc = Arc::new(Mutex::new(doc));
    let sets = Arc::new(Mutex::new(Vec::<Value>::new()));
    let (held, log, gone) = (doc.clone(), sets.clone(), dead.clone());
    let http = FakeHttp::new(move |url, body| {
        let (w, b) = what(url, body);
        match w.as_str() {
            _ if gone.load(Ordering::SeqCst) => status(401, json!({"error": "Signed out."})),
            "refresh" => ok(json!({"user": "sam", "device": "d", "discord": false})),
            "settings" => {
                let mut doc = held.lock().unwrap();
                let mut skipped = vec![];
                if let Some(set) = b.get("set").and_then(Value::as_object) {
                    log.lock().unwrap().push(b["set"].clone());
                    for (k, e) in set {
                        let t = e["t"].as_u64().unwrap().min(now);
                        if full.contains(&k.as_str()) {
                            skipped.push(k.clone());
                        } else if doc[k]["t"].as_u64().is_none_or(|had| had < t) {
                            doc[k] = json!({"v": e["v"], "t": t});
                        }
                    }
                }
                ok(json!({"settings": *doc, "ksalt": SALT, "racks": true, "skipped": skipped}))
            }
            "devices" => ok(json!({"devices": [], "pass": true, "discord": false})),
            _ => None,
        }
    });
    (http, doc, sets, dead)
}

const LATER: u64 = u64::MAX;

#[tokio::test(start_paused = true)]
async fn waiting_racks_replaced_by_another_computers_are_said_to_be_lost() {
    let pw = "pw pw pw pw";
    let k = key(pw);
    let (http, doc, _, _) = server(json!({}), &[], LATER);
    let st = signed_in(pw);
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    // saved here, not yet sent, when the panel's pull finds another computer's newer ones
    st.set("racks", r#"{"from":"Mac"}"#);
    st.set("racksSaving", "1");
    doc.lock().unwrap()["racks"] = json!({"v": seal(&k, "racks", r#"{"from":"PC"}"#), "t": LATER / 2});
    st.set("racksPull", "1");
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(st.get("racks"), Some(r#"{"from":"PC"}"#.into()));
    assert_eq!(st.get("racksSaving"), Some("lost".into()));
}

#[tokio::test(start_paused = true)]
async fn a_key_the_account_has_no_room_for_is_not_sent_again_and_again() {
    let (http, _, sets, _) = server(json!({}), &["scenes"], LATER);
    let st = signed_in("pw pw pw pw");
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    st.set("scenes", &json!([scene(1, "A")]).to_string());
    tokio::time::sleep(Duration::from_secs(120)).await;
    let sent = sets.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "{sent:?}");
    // a change is tried again
    st.set("scenes", &json!([scene(1, "A"), scene(2, "B")]).to_string());
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert_eq!(sets.lock().unwrap().len(), 2);
    assert_eq!(here(&st, "scenes"), ["1", "2"], "kept here");
}

/// The app quit while the password was changing: the key here may be the old one.
#[tokio::test(start_paused = true)]
async fn a_password_change_cut_off_signs_out_and_keeps_rooms_and_keys() {
    let (http, _, sets, _) = server(json!({}), &[], LATER);
    let st = signed_in("old password");
    st.set("accountChanging", "1");
    st.set("rooms", r#"[{"address":"jam","password":"","t":1}]"#);
    st.set("adminKey:jam", "made-up-admin");
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    assert_eq!(st.get("account"), None);
    assert_eq!(st.get("accountKey"), None);
    assert_eq!(st.get("accountChanging"), None);
    assert!(st.get("rooms").is_some() && st.get("adminKey:jam").is_some());
    assert!(matches!(next_event(&mut core).await, AccountEvent::Error(m) if m.contains("Sign in again")));
    assert!(sets.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_room_added_elsewhere_survives_a_room_added_here() {
    let pw = "pw pw pw pw";
    let k = key(pw);
    let rooms = |names: &[&str]| {
        let list: Vec<Value> = (names.iter().enumerate())
            .map(|(t, a)| json!({"address": a, "password": "", "t": t + 1}))
            .collect();
        json!(list).to_string()
    };
    let (http, doc, _, _) = server(
        json!({"rooms": {"v": seal(&k, "rooms", &rooms(&["jam"])), "t": 5}}),
        &[],
        LATER,
    );
    let st = signed_in(pw);
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    doc.lock().unwrap()["rooms"] = json!({"v": seal(&k, "rooms", &rooms(&["jam", "theirs"])), "t": 6});
    st.set("rooms", &rooms(&["jam", "mine", "mine2"]));
    tokio::time::sleep(Duration::from_secs(20)).await;
    let held = opened(&doc, &k, "rooms").unwrap();
    for a in ["jam", "theirs", "mine", "mine2"] {
        assert!(held.contains(a) && st.get("rooms").unwrap().contains(a), "{a}: {held}");
    }
}

#[tokio::test(start_paused = true)]
async fn what_the_server_drops_does_not_count_against_its_size_cap() {
    let (http, doc, _, _) = server(json!({}), &[], LATER);
    let st = signed_in("pw pw pw pw");
    let cable = "c".repeat(2000);
    let list: Vec<Value> = (0..10)
        .map(|n| json!({"id": id(n), "name": "S", "at": 1, "inputs": [{"id": "mic", "cable": cable, "arm": "a"}]}))
        .collect();
    st.set("scenes", &json!(list).to_string());
    let _core = synced(&st, http).await;
    assert_eq!(held(&doc, "scenes").len(), 10);
    assert_eq!(st.get("scenes:more"), None);
    assert!(!doc.lock().unwrap()["scenes"]["v"].as_str().unwrap().contains("cable"));
    assert!(st.get("scenes").unwrap().contains("cable"), "kept here");
}

#[tokio::test(start_paused = true)]
async fn a_scene_deleted_elsewhere_stays_deleted_past_a_hundred_deletes() {
    let ids: Vec<String> = (0..100)
        .map(|n| format!("{n:08}-2222-4222-8222-222222222222"))
        .collect();
    let (http, doc, _, _) = server(
        json!({"presetsGone": entry(&json!([id(1)])), "scenes": entry(&json!([]))}),
        &[],
        LATER,
    );
    let st = signed_in("pw pw pw pw");
    st.set("presetsGone", &json!(ids).to_string());
    st.set("scenes", &json!([scene(1, "Deleted there")]).to_string());
    let _core = synced(&st, http).await;
    assert_eq!(here(&st, "scenes"), Vec::<String>::new());
    assert_eq!(held(&doc, "scenes"), Vec::<String>::new());
    assert!(
        doc.lock().unwrap()["presetsGone"]["v"]
            .as_str()
            .unwrap()
            .contains(&id(1))
    );
}

#[tokio::test(start_paused = true)]
async fn a_fast_clock_here_does_not_hide_newer_racks() {
    let pw = "pw pw pw pw";
    let k = key(pw);
    // the server's time is far behind this computer's
    let (http, doc, _, _) = server(json!({}), &[], 1000);
    let st = signed_in(pw);
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    st.set("racks", r#"{"from":"Mac"}"#);
    tokio::time::sleep(Duration::from_secs(10)).await;
    doc.lock().unwrap()["racks"] = json!({"v": seal(&k, "racks", r#"{"from":"PC"}"#), "t": 2000});
    st.set("racksPull", "1");
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(st.get("racks"), Some(r#"{"from":"PC"}"#.into()));
}

#[tokio::test(start_paused = true)]
async fn a_session_that_ends_with_racks_waiting_says_so() {
    let (http, _, _, dead) = server(json!({}), &[], LATER);
    let st = signed_in("pw pw pw pw");
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    while core.events.try_recv().is_ok() {}
    st.set("racks", "{}");
    st.set("racksOffered", "1"); // as the desktop's store says while the panel offers them
    dead.store(true, Ordering::SeqCst);
    let mut said = vec![];
    while said.len() < 2 {
        said.push(next_event(&mut core).await);
    }
    assert!(said.contains(&AccountEvent::ListsChanged), "{said:?}");
    assert!(
        said.iter()
            .any(|e| matches!(e, AccountEvent::Toast(m) if m.contains("racks"))),
        "{said:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_rename_made_signed_out_is_kept() {
    let (http, doc, _, _) = server(json!({"scenes": entry(&json!([scene(1, "Old name")]))}), &[], LATER);
    let st = signed_in("pw pw pw pw");
    let mut core = synced(&st, http.clone()).await;
    core.commands
        .send(AccountCommand::SignOut { everywhere: false })
        .unwrap();
    until(&mut core.vm, |v| v.signed_in.is_none()).await;
    st.set("scenes", &st.get("scenes").unwrap().replace("Old name", "New name"));
    st.set("account", TOKEN);
    st.set("accountKsalt", SALT);
    st.set("accountKey", &key("pw pw pw pw"));
    let _again = synced(&st, http).await;
    assert!(st.get("scenes").unwrap().contains("New name"));
    assert!(
        doc.lock().unwrap()["scenes"]["v"]
            .as_str()
            .unwrap()
            .contains("New name")
    );
}

// The last ways a real account could lose something (#1093, the third review).

/// Settings on a disk that can fail: `stuck` keys keep their old value, `blind` ones can't be read.
#[derive(Clone, Default)]
struct Failing {
    st: MemStorage,
    stuck: Shared<Vec<&'static str>>,
    blind: Shared<Vec<&'static str>>,
}

impl Failing {
    fn new(st: MemStorage) -> Self {
        Self { st, ..Self::default() }
    }
    fn is(list: &Mutex<Vec<&'static str>>, k: &str) -> bool {
        list.lock().unwrap().contains(&k)
    }
}

impl Storage for Failing {
    fn get(&self, k: &str) -> Option<String> {
        self.st.get(k).filter(|_| !Self::is(&self.blind, k))
    }
    fn set(&self, k: &str, v: &str) {
        if !Self::is(&self.stuck, k) && !Self::is(&self.blind, k) {
            self.st.set(k, v);
        }
    }
    fn remove(&self, k: &str) {
        self.st.remove(k);
    }
    fn keys(&self) -> Vec<String> {
        (self.st.keys().into_iter())
            .filter(|k| !Self::is(&self.blind, k))
            .collect()
    }
    fn unsure(&self) -> bool {
        !self.blind.lock().unwrap().is_empty()
    }
}

fn sealed(k: &str, name: &str, plain: &str, t: u64) -> Value {
    json!({"v": seal(k, name, plain), "t": t})
}

const PW: &str = "pw pw pw pw";

#[tokio::test(start_paused = true)]
async fn an_old_password_that_only_got_in_again_never_replaces_the_new_one() {
    let k = key(PW);
    // changed on the other computer at 5; joined here at 9 with the old one, saved at 1
    let new = r#"[{"address":"jam","password":"new","t":5}]"#;
    let (http, doc, _, _) = server(json!({"rooms": sealed(&k, "rooms", new, 5)}), &[], LATER);
    let st = signed_in(PW);
    st.set("rooms", r#"[{"address":"jam","password":"old","t":9,"p":1}]"#);
    let _core = synced(&st, http).await;
    let want = json!([{"address": "jam", "password": "new", "t": 9, "p": 5}]);
    for text in [st.get("rooms"), opened(&doc, &k, "rooms")] {
        assert_eq!(serde_json::from_str::<Value>(&text.unwrap()).unwrap(), want);
    }
}

#[tokio::test(start_paused = true)]
async fn a_room_forgotten_elsewhere_and_joined_again_here_stays() {
    let k = key(PW);
    let gone = r#"[{"address":"jam","t":7}]"#;
    let (http, doc, _, _) = server(
        json!({"rooms": sealed(&k, "rooms", "[]", 7), "roomsGone": sealed(&k, "roomsGone", gone, 7)}),
        &[],
        LATER,
    );
    let st = signed_in(PW);
    st.set("rooms", r#"[{"address":"jam","password":"pw","t":9,"p":1}]"#);
    let _core = synced(&st, http).await;
    assert!(st.get("rooms").unwrap().contains("jam"));
    assert!(opened(&doc, &k, "rooms").unwrap().contains("jam"));
}

#[tokio::test(start_paused = true)]
async fn rooms_that_cannot_be_written_here_never_replace_the_accounts() {
    let k = key(PW);
    let theirs = r#"[{"address":"theirs","password":"pw","t":5}]"#;
    let (http, doc, _, _) = server(json!({"rooms": sealed(&k, "rooms", theirs, 5)}), &[], LATER);
    let st = Failing::new(signed_in(PW));
    st.st.set("rooms", r#"[{"address":"mine","password":"pw","t":6}]"#);
    st.stuck.lock().unwrap().push("rooms");
    let mut core = start(http.clone(), st.clone());
    until(&mut core.vm, |v| v.ready).await;
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert!(opened(&doc, &k, "rooms").unwrap().contains("theirs"));
    let asked = http.requests().len();
    assert!(asked < 12, "it backs off: {asked} requests in two minutes");
    // a password change seals the account's, not what's left here
    core.commands
        .send(AccountCommand::ChangePassword {
            current: PW.into(),
            next: "new password!".into(),
        })
        .unwrap();
    tokio::time::sleep(Duration::from_secs(5)).await;
    let (_, body) = (http.requests().into_iter())
        .find(|(url, _)| url.ends_with("/password"))
        .unwrap();
    let sent: Value = serde_json::from_str(&body.unwrap()).unwrap();
    let rooms = sent["set"]["rooms"]["v"].as_str().unwrap();
    let rooms = testing::open(&key("new password!"), "rooms", rooms).unwrap();
    assert!(rooms.contains("theirs"), "{rooms}");
    // written again: both sides have both
    let (http, doc, _, _) = server(json!({"rooms": sealed(&k, "rooms", theirs, 5)}), &[], LATER);
    drop(core); // signed out: this server never answers a password change
    st.stuck.lock().unwrap().clear();
    st.st.set("account", TOKEN);
    st.st.set("accountKsalt", SALT);
    st.st.set("accountKey", &k);
    let _core = synced(&st.st, http).await;
    let held = opened(&doc, &k, "rooms").unwrap();
    assert!(held.contains("theirs") && held.contains("mine"), "{held}");
}

#[tokio::test(start_paused = true)]
async fn what_cannot_be_read_is_not_sent_removed_or_signed_in_with() {
    let k = key(PW);
    let doc = json!({
        "name": {"v": "sam", "t": 5}, "pic": {"v": "data:image/x", "t": 5}, "saved": {"v": "[1]", "t": 5},
        "adminKey:jam": sealed(&k, "adminKey:jam", "made-up-admin", 5),
    });
    let (http, held, sets, _) = server(doc.clone(), &[], LATER);
    let st = Failing::new(signed_in(PW));
    let mut core = start(http.clone(), st.clone());
    until(&mut core.vm, |v| v.ready).await;
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(st.get("name").as_deref(), Some("sam"));
    // mid-session, then again
    *st.blind.lock().unwrap() = vec!["name", "pic", "saved", "adminKey:jam"];
    st.st.set("racksSaving", "1");
    st.st.set("racks", "{}");
    st.st.set("theme", "midnight"); // a change that waits with them
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert!(sets.lock().unwrap().is_empty());
    assert!(
        !matches!(st.get("racksSaving").as_deref(), Some("saved" | "1")),
        "says why"
    );
    st.blind.lock().unwrap().clear();
    tokio::time::sleep(Duration::from_secs(60)).await;
    for k in ["name", "pic", "saved", "adminKey:jam"] {
        assert_eq!(held.lock().unwrap()[k], doc[k], "{k} untouched");
    }
    assert_eq!(held.lock().unwrap()["theme"]["v"], "midnight");
    assert_eq!(st.get("racksSaving").as_deref(), Some("saved"));
    // one that fails while a sign-in's question is open: signed out, nothing sent
    let (http, _, sets) = keeping(doc);
    let st = Failing::default();
    st.st.set("theme", "day");
    st.st.set("rooms", r#"[{"address":"jam","password":"pw","t":1}]"#);
    let mut core = start(http.clone(), st.clone());
    core.commands
        .send(AccountCommand::SignIn {
            user: "sam".into(),
            password: PW.into(),
        })
        .unwrap();
    assert_eq!(next_event(&mut core).await, AccountEvent::AskAddRooms);
    st.blind.lock().unwrap().push("theme");
    core.commands.send(AccountCommand::AddRooms(true)).unwrap();
    assert!(matches!(next_event(&mut core).await, AccountEvent::Error(m) if m.contains("signed out")));
    st.blind.lock().unwrap().clear();
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!((st.get("account"), sets.lock().unwrap().len()), (None, 0));
    // signed out: no sign-in on top of it
    let st = Failing::default();
    st.blind.lock().unwrap().push("rooms");
    let mut core = start(http, st.clone());
    core.commands
        .send(AccountCommand::SignIn {
            user: "sam".into(),
            password: PW.into(),
        })
        .unwrap();
    assert!(matches!(next_event(&mut core).await, AccountEvent::Error(_)));
    assert_eq!(st.get("account"), None);
}

#[tokio::test(start_paused = true)]
async fn an_older_file_never_replaces_newer_racks() {
    let k = key(PW);
    let (http, doc, _, _) = server(
        json!({"racks": sealed(&k, "racks", r#"{"from":"PC","n":2}"#, 50)}),
        &[],
        LATER,
    );
    let st = signed_in(PW);
    let core = synced(&st, http.clone()).await;
    drop(core);
    tokio::time::sleep(Duration::from_secs(5)).await;
    // the write of mixer.json failed, or came after the app was gone: it still has the older save
    st.set("racks", r#"{"from":"Mac","n":1}"#);
    st.set("racksSaving", "saved");
    let core = synced(&st, http.clone()).await;
    assert_eq!(opened(&doc, &k, "racks"), Some(r#"{"from":"PC","n":2}"#.into()));
    assert_eq!(st.get("racks"), Some(r#"{"from":"PC","n":2}"#.into()));
    drop(core);
    tokio::time::sleep(Duration::from_secs(5)).await;
    // but a save that hadn't gone up yet still does
    st.set("racks", r#"{"from":"Mac","n":3}"#);
    st.set("racksSaving", "1");
    let _core = synced(&st, http).await;
    assert_eq!(opened(&doc, &k, "racks"), Some(r#"{"from":"Mac","n":3}"#.into()));
}

#[tokio::test(start_paused = true)]
async fn a_sign_in_cut_off_at_its_question_starts_over() {
    let k = key(PW);
    let doc = json!({"name": {"v": "theirs", "t": 5}, "rooms": sealed(&k, "rooms", "[]", 5)});
    // quit with the question open: a crash (what was stored then), and a window that closes under it
    for crash in [true, false] {
        let (http, _, sets) = keeping(doc.clone());
        let st = MemStorage::default();
        st.set("name", "mine");
        st.set("rooms", r#"[{"address":"jam","password":"pw","t":1}]"#);
        let mut core = start(http.clone(), st.clone());
        core.commands
            .send(AccountCommand::SignIn {
                user: "sam".into(),
                password: PW.into(),
            })
            .unwrap();
        assert_eq!(next_event(&mut core).await, AccountEvent::AskAddRooms);
        let then = MemStorage::default();
        for key in st.keys() {
            then.set(&key, &st.get(&key).unwrap());
        }
        drop(core);
        tokio::time::sleep(Duration::from_secs(5)).await;
        let st = if crash { then } else { st };
        let mut core = start(http, st.clone());
        until(&mut core.vm, |v| v.ready).await;
        assert!(matches!(next_event(&mut core).await, AccountEvent::Error(m) if m.contains("Sign in again")));
        tokio::time::sleep(Duration::from_secs(20)).await;
        assert_eq!(st.get("account"), None);
        assert!(st.get("rooms").unwrap().contains("jam"));
        let sets = sets.lock().unwrap();
        assert!(sets.is_empty(), "{sets:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_lost_name_or_saved_list_is_not_a_removal_and_a_cleared_one_still_goes_up() {
    let doc = json!({"name": {"v": "sam", "t": 5}, "saved": {"v": "[1]", "t": 5}});
    let (http, held, sets, _) = server(doc, &[], LATER);
    let st = signed_in(PW);
    let _core = synced(&st, http).await;
    st.remove("name");
    st.remove("saved");
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert!(sets.lock().unwrap().is_empty());
    st.set("saved", "[]");
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(held.lock().unwrap()["saved"]["v"], "[]");
}

#[tokio::test(start_paused = true)]
async fn a_password_change_the_server_failed_on_may_have_gone_through() {
    let http = FakeHttp::new(|url, body| match what(url, body).0.as_str() {
        "refresh" => ok(json!({"user": "sam", "device": "d", "discord": false})),
        "settings" => ok(json!({"settings": {}, "ksalt": SALT})),
        "devices" => ok(json!({"devices": [], "pass": true, "discord": false})),
        "password" => status(500, json!({"error": "The account server failed. Try again."})),
        _ => None,
    });
    let st = signed_in(PW);
    let mut core = start(http, st.clone());
    until(&mut core.vm, |v| v.ready).await;
    core.commands
        .send(AccountCommand::ChangePassword {
            current: PW.into(),
            next: "new password!".into(),
        })
        .unwrap();
    assert!(matches!(next_event(&mut core).await, AccountEvent::Error(m) if m.contains("Sign in again")));
    assert_eq!((st.get("account"), st.get("accountKey")), (None, None));
}

#[tokio::test(start_paused = true)]
async fn what_one_account_forgot_or_deleted_stays_on_the_next_one_here() {
    let k = key(PW);
    let st = signed_in(PW);
    st.set("roomsGone", r#"[{"address":"jam","t":9}]"#);
    st.set("presetsGone", &json!([id(1)]).to_string());
    let (http, _, _, _) = keeping_while(json!({}));
    let mut core = synced(&st, http).await;
    core.commands
        .send(AccountCommand::SignOut { everywhere: false })
        .unwrap();
    until(&mut core.vm, |v| v.signed_in.is_none()).await;
    drop(core);
    // the other account
    st.set("account", TOKEN);
    st.set("accountKsalt", SALT);
    st.set("accountKey", &k);
    let rooms = r#"[{"address":"jam","password":"pw","t":5}]"#;
    let (http, doc, _, _) = server(
        json!({"rooms": sealed(&k, "rooms", rooms, 5), "scenes": entry(&json!([scene(1, "Theirs")]))}),
        &[],
        LATER,
    );
    let _core = synced(&st, http).await;
    assert!(opened(&doc, &k, "rooms").unwrap().contains("jam"));
    assert_eq!(held(&doc, "scenes"), ["1"]);
}

#[tokio::test(start_paused = true)]
async fn a_list_the_account_had_no_room_for_is_tried_again_at_the_next_launch() {
    let st = signed_in(PW);
    st.set("scenes", &json!([scene(1, "A")]).to_string());
    let (http, _, sets, _) = server(json!({}), &["scenes"], LATER);
    let core = synced(&st, http).await;
    assert_eq!(sets.lock().unwrap().len(), 1);
    drop(core);
    let (http, doc, _, _) = server(json!({}), &[], LATER);
    let _core = synced(&st, http).await;
    assert_eq!(held(&doc, "scenes"), ["1"]);
}

#[tokio::test(start_paused = true)]
async fn an_admin_key_here_never_replaces_the_accounts_at_a_first_sign_in() {
    let k = key(PW);
    let theirs = sealed(&k, "adminKey:jam", "made-up-newer", 5);
    let (http, doc, _) = keeping(json!({"adminKey:jam": theirs}));
    let st = MemStorage::default();
    st.set("adminKey:jam", "made-up-older");
    let mut core = start(http.clone(), st.clone());
    core.commands
        .send(AccountCommand::SignIn {
            user: "sam".into(),
            password: PW.into(),
        })
        .unwrap();
    until(&mut core.vm, |v| v.signed_in.as_ref().is_some_and(|s| s.pass.is_some())).await;
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(opened(&doc, &k, "adminKey:jam"), Some("made-up-newer".into()));
    assert_eq!(
        st.get("adminKey:jam"),
        Some("made-up-older".into()),
        "it may be the one that works"
    );
    // one the room gives us from now on goes up
    st.set("adminKey:jam", "made-up-newest");
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(opened(&doc, &k, "adminKey:jam"), Some("made-up-newest".into()));
}

/// Your rooms as JSON, newest first: `r<t>` joined at `t`.
fn rooms_at(ts: impl Iterator<Item = u64>) -> String {
    let list: Vec<Value> = ts
        .map(|t| json!({"address": format!("r{t}"), "password": "pw", "t": t}))
        .collect();
    json!(list).to_string()
}

fn joined_at(rooms: Option<String>) -> Vec<u64> {
    let list: Vec<Value> = serde_json::from_str(&rooms.unwrap()).unwrap();
    list.iter().map(|r| r["t"].as_u64().unwrap()).collect()
}

/// Today's app on the same account: it reads the list at its launch, keeps the 10 newest and sends those
/// (`renderer/sync.ts` `roomsUnion`).
#[tokio::test(start_paused = true)]
async fn rooms_todays_app_cut_from_the_account_are_kept_and_put_back_once() {
    let k = key(PW);
    let all: Vec<u64> = (1..=30).rev().collect();
    let (http, doc, sets, _) = server(json!({"rooms": sealed(&k, "rooms", &rooms_at(21..=30), 5)}), &[], LATER);
    let st = signed_in(PW);
    st.set("rooms", &rooms_at((1..=30).rev()));
    let core = synced(&st, http.clone()).await;
    assert_eq!(joined_at(st.get("rooms")), all);
    assert_eq!(joined_at(opened(&doc, &k, "rooms")), all, "put back");
    assert_eq!(sets.lock().unwrap().len(), 1);
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(sets.lock().unwrap().len(), 1, "once");
    drop(core);
    // each launch of today's app cuts it again: one write from here for each, and none for our own launches
    for n in 0..3 {
        let t = doc.lock().unwrap()["rooms"]["t"].as_u64().unwrap() + 1;
        doc.lock().unwrap()["rooms"] = sealed(&k, "rooms", &rooms_at((21..=30).rev()), t);
        for _ in 0..2 {
            let _core = synced(&st, http.clone()).await;
        }
        assert_eq!(joined_at(opened(&doc, &k, "rooms")), all);
        assert_eq!(sets.lock().unwrap().len(), 2 + n);
    }
    // one forgotten there goes, though it is missing from the list like the cut ones
    let t = doc.lock().unwrap()["rooms"]["t"].as_u64().unwrap() + 1;
    doc.lock().unwrap()["rooms"] = sealed(&k, "rooms", &rooms_at((20..=29).rev()), t);
    doc.lock().unwrap()["roomsGone"] = sealed(&k, "roomsGone", r#"[{"address":"r30","t":31}]"#, t);
    let _core = synced(&st, http).await;
    assert_eq!(joined_at(st.get("rooms")), all[1..]);
    assert_eq!(joined_at(opened(&doc, &k, "rooms")), all[1..]);
}

#[tokio::test(start_paused = true)]
async fn a_room_dropped_from_a_full_list_is_named_once() {
    let k = key(PW);
    let max = pf_core::ROOMS_MAX as u64;
    // the account's list is full, and another computer joined one more
    let (http, doc, _, _) = server(
        json!({"rooms": sealed(&k, "rooms", &rooms_at((2..=max + 1).rev()), 5)}),
        &[],
        LATER,
    );
    let st = signed_in(PW);
    st.set("rooms", &rooms_at((1..=max).rev()));
    let mut core = synced(&st, http.clone()).await;
    let said = |core: &mut AccountCore| {
        let mut out = vec![];
        while let Ok(e) = core.events.try_recv() {
            if let AccountEvent::RoomsCut(t) = e {
                out.push(t);
            }
        }
        out
    };
    assert_eq!(said(&mut core), [pf_core::rooms_cut(&["r1".into()]).unwrap()]);
    assert_eq!(joined_at(st.get("rooms")).len() as u64, max);
    drop(core);
    // today's app still had it and sends it once more: dropped again, without a word
    let t = doc.lock().unwrap()["rooms"]["t"].as_u64().unwrap() + 1;
    doc.lock().unwrap()["rooms"] = sealed(&k, "rooms", &rooms_at((1..=10).rev()), t);
    let mut core = synced(&st, http).await;
    assert_eq!(said(&mut core), [""; 0]);
    assert!(!opened(&doc, &k, "rooms").unwrap().contains(r#""r1""#));
}

/// What a sync said about Your rooms.
fn rooms_said(core: &mut AccountCore) -> Vec<String> {
    let mut out = vec![];
    while let Ok(e) = core.events.try_recv() {
        if let AccountEvent::RoomsCut(t) = e {
            out.push(t);
        }
    }
    out
}

#[tokio::test(start_paused = true)]
async fn forgetting_most_of_a_long_list_brings_none_back() {
    let k = key(PW);
    let all = rooms_at((1..=50).rev());
    let (http, doc, _, _) = server(json!({"rooms": sealed(&k, "rooms", &all, 5)}), &[], LATER);
    let (here, away) = (signed_in(PW), signed_in(PW));
    away.set("rooms", &all);
    here.set("rooms", &rooms_at((46..=50).rev()));
    let gone: Vec<Value> = (1..=45)
        .map(|i| json!({"address": format!("r{i}"), "t": 100 + i}))
        .collect();
    here.set("roomsGone", &json!(gone).to_string());
    drop(synced(&here, http.clone()).await);
    drop(synced(&away, http.clone()).await);
    drop(synced(&here, http.clone()).await);
    for held in [here.get("rooms"), away.get("rooms"), opened(&doc, &k, "rooms")] {
        assert_eq!(joined_at(held), [50, 49, 48, 47, 46]);
    }
    // today's app keeps 30 of the forgets, so its own old rooms come back with its launch: gone again at our next sync
    let t = doc.lock().unwrap()["rooms"]["t"].as_u64().unwrap() + 1;
    let back = rooms_at((46..=50).rev().chain((6..=10).rev()));
    doc.lock().unwrap()["rooms"] = sealed(&k, "rooms", &back, t);
    let cut = json!(gone.iter().rev().take(30).collect::<Vec<_>>()).to_string();
    doc.lock().unwrap()["roomsGone"] = sealed(&k, "roomsGone", &cut, t);
    let _core = synced(&here, http).await;
    assert_eq!(joined_at(here.get("rooms")), [50, 49, 48, 47, 46]);
    assert_eq!(joined_at(opened(&doc, &k, "rooms")), [50, 49, 48, 47, 46]);
    assert_eq!(joined_at(opened(&doc, &k, "roomsGone")).len(), 45);
}

/// 50 rooms with passwords of 200 characters are more than the 8,000 the server takes sealed.
#[tokio::test(start_paused = true)]
async fn rooms_too_long_for_the_account_stay_here_and_are_named_once() {
    let k = key(PW);
    let list: Vec<Value> = (1..=50)
        .rev()
        .map(|t| json!({"address": format!("r{t}"), "password": "p".repeat(200), "t": t}))
        .collect();
    let (http, doc, sets, _) = server(json!({"rooms": sealed(&k, "rooms", "[]", 5)}), &[], LATER);
    let st = signed_in(PW);
    st.set("rooms", &json!(list).to_string());
    let mut core = synced(&st, http.clone()).await;
    assert_eq!(joined_at(st.get("rooms")).len(), 50, "none is lost here");
    let v: Value = serde_json::from_str(doc.lock().unwrap()["rooms"]["v"].as_str().unwrap()).unwrap();
    assert!(
        v["ct"].as_str().unwrap().len() <= 8000,
        "the server would refuse it whole"
    );
    let sent = joined_at(opened(&doc, &k, "rooms"));
    assert!(sent.len() > 10 && sent[0] == 50, "the newest go: {sent:?}");
    let said = rooms_said(&mut core);
    assert!(said.len() == 1 && said[0].contains("only on this device"), "{said:?}");
    drop(core);
    let mut core = synced(&st, http).await;
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(rooms_said(&mut core), [""; 0]);
    assert_eq!(sets.lock().unwrap().len(), 1, "the account holds what fits");
    assert_eq!(joined_at(st.get("rooms")).len(), 50);
}

#[tokio::test(start_paused = true)]
async fn rooms_a_full_account_refuses_stay_here_and_that_is_said_once() {
    let (http, _, sets, _) = server(json!({}), &["rooms"], LATER);
    let st = signed_in(PW);
    st.set("rooms", &rooms_at((1..=50).rev()));
    let mut core = synced(&st, http.clone()).await;
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(sets.lock().unwrap().len(), 1, "not sent again and again");
    let said = rooms_said(&mut core);
    assert!(said.len() == 1 && said[0].contains("account is full"), "{said:?}");
    drop(core);
    let mut core = synced(&st, http).await;
    assert_eq!(rooms_said(&mut core), [""; 0]);
    assert_eq!(joined_at(st.get("rooms")).len(), 50);
}

#[tokio::test(start_paused = true)]
async fn fifty_rooms_here_go_up_once_over_a_newer_ten() {
    let k = key(PW);
    let (http, doc, sets, _) = server(json!({}), &[], LATER);
    let st = signed_in(PW);
    st.set("rooms", &rooms_at((1..=50).rev()));
    drop(synced(&st, http.clone()).await);
    let sent = sets.lock().unwrap().len();
    // stamped long after this device's clock
    let t = LATER / 1_000_000;
    doc.lock().unwrap()["rooms"] = sealed(&k, "rooms", &rooms_at((41..=50).rev()), t);
    let _core = synced(&st, http).await;
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(sets.lock().unwrap().len(), sent + 1);
    assert_eq!(joined_at(opened(&doc, &k, "rooms")).len(), 50);
}

/// #550: the app tells only the room on screen its status, so a background (lite) connection carries none: someone
/// invisible would look online through it. Only their app is there: they are listed as not here (Offline).
#[tokio::test(start_paused = true)]
async fn someone_only_watching_in_the_background_is_never_shown_online() {
    use pf_core::people::{Shown, presence_of};
    let (socket, mut net) = FakeSocket::new();
    let (mut core, task) = spawn_with(socket, TestClock::default(), pf_core::NoIdentity);
    tokio::spawn(task);
    let req = JoinRequest {
        url: RoomUrl("ws://x/room/jam".into()),
        name: "me".into(),
        ..JoinRequest::default()
    };
    core.commands.send(Command::Join(Box::new(req))).unwrap();
    let s = net.accept().await.unwrap();
    let welcome = json!({"t":"welcome","v":2,"id":1,"resume":"s","channels":["general"],"topics":{},"voiceChannels":[],"history":{},
        "mine":[],"pics":{},"profiles":{},"board":[],"emoji":[],"jams":[]});
    s.to_client.send(welcome.to_string()).unwrap();
    // as the server lists them: bob's lite connection has no presence, whatever bob set where bob is looking; ann is
    // idle on one device while the other only watches
    let members = json!({"t":"members","members":[
        {"id":1,"name":"me","who":"a:me","voice":false,"admin":false},
        {"id":2,"name":"bob","who":"a:bob","voice":false,"admin":false,"lite":true},
        {"id":3,"name":"ann","who":"a:ann","voice":false,"admin":false,"presence":"idle"},
        {"id":4,"name":"ann","who":"a:ann","voice":false,"admin":false,"lite":true}]});
    s.to_client.send(members.to_string()).unwrap();
    let p = tokio::time::timeout(Duration::from_secs(5), core.people.wait_for(|p| !p.members.is_empty()))
        .await
        .unwrap()
        .unwrap()
        .clone();
    let shown: Vec<_> = (p.members.iter())
        .map(|m| (m.name.as_str(), presence_of(m.presence.as_ref())))
        .collect();
    assert_eq!(
        shown,
        [("me", Shown::Online), ("bob", Shown::Offline), ("ann", Shown::Idle)]
    );
}

// ---------- direct message history between a person's own devices (#625)

/// id -> (rev, sealed)
type DmRows = std::collections::BTreeMap<String, (u64, String)>;

/// The account's rows and how many writes came; `room` is how much sealed text it takes.
#[derive(Default)]
#[allow(clippy::struct_excessive_bools)] // what goes wrong, a test each
struct DmServer {
    rows: DmRows,
    writes: usize,
    asked: usize,
    room: usize,
    /// The next fetch fails.
    down: bool,
    /// Nothing more is taken today.
    busy: bool,
    /// Rows in one answer; 0: all.
    part: usize,
    /// Nothing is reached at all.
    off: bool,
    /// Every second answer about messages is lost.
    flaky: bool,
    /// The session was ended on another device.
    ended: bool,
    /// Ann writes to this device while it signs out.
    late: Option<MemStorage>,
}

type Dms = Arc<Mutex<DmServer>>;

fn dm_server() -> Dms {
    Arc::new(Mutex::new(DmServer {
        room: 2_000_000,
        ..DmServer::default()
    }))
}

/// As `server/accounts.ts`. `keeps`: false is the server as deployed before it.
fn dm_http(s: &Dms, keeps: bool) -> FakeHttp {
    let s = s.clone();
    FakeHttp::new(move |url, body| {
        let (w, b) = what(url, body);
        let mut s = s.lock().unwrap();
        s.asked += usize::from(w == "dms");
        if s.off || s.flaky && w == "dms" && s.asked.is_multiple_of(2) {
            return None;
        }
        if s.ended {
            return Some(HttpAnswer {
                status: 401,
                body: json!({"error": "Sign in again."}).to_string(),
            });
        }
        if w == "logout"
            && let Some(st) = s.late.take()
        {
            let mut inbox = pf_core::inbox::Inbox::new(st);
            inbox.set_owner("sam");
            inbox.take("a:7", "ann", &[dm(false, "late", 9)]);
        }
        match w.as_str() {
            "refresh" => ok(json!({"user": "sam", "device": "d", "discord": false})),
            "settings" if keeps => ok(json!({"settings": {}, "ksalt": SALT, "dms": true})),
            "settings" => ok(json!({"settings": {}, "ksalt": SALT})),
            "devices" => ok(json!({"devices": [], "pass": true, "discord": false})),
            "unlock" | "password" if b["password"] != PW => Some(HttpAnswer {
                status: 403,
                body: json!({"error": "Wrong username or password."}).to_string(),
            }),
            "unlock" | "logout" => ok(json!({"ok": true})),
            "password" => {
                s.rows.clear();
                ok(json!({"ok": true, "ksalt": SALT}))
            }
            "dms" if !keeps => panic!("an old server was asked"),
            "dms" if s.down => None,
            "dms" if s.busy && b["set"].is_object() => Some(HttpAnswer {
                status: 429,
                body: json!({"error": "Sync is busy today. Try again later."}).to_string(),
            }),
            "dms" => {
                let row = |r: &(u64, String)| json!({"rev": r.0, "v": r.1});
                let Some(set) = b["set"].as_object() else {
                    let part = if s.part == 0 { usize::MAX } else { s.part };
                    let new = (s.rows.iter()).filter(|(id, r)| b["known"][id.as_str()] != r.0);
                    let more = new.clone().count() > part;
                    let rows: Value = new
                        .take(part)
                        .map(|(id, r)| (id.clone(), row(r)))
                        .collect::<serde_json::Map<_, _>>()
                        .into();
                    return ok(json!({ "rows": rows, "more": more }));
                };
                let (mut rows, mut revs, mut full) = (json!({}), json!({}), vec![]);
                let mut set: Vec<_> = set.iter().collect();
                let grows = |id: &str, e: &Value| {
                    let was = s.rows.get(id).map_or(0, |r| r.1.len());
                    i64::try_from(e["v"].as_str().unwrap().len()).unwrap() - i64::try_from(was).unwrap()
                };
                set.sort_by_key(|(id, e)| grows(id, e));
                for (id, e) in set {
                    let (v, base) = (e["v"].as_str().unwrap(), e["base"].as_u64().unwrap());
                    let was = s.rows.get(id).cloned().unwrap_or_default();
                    let total: usize = s.rows.values().map(|r| r.1.len()).sum();
                    if was.0 != base {
                        rows[id] = s.rows.get(id).map_or(Value::Null, row);
                    } else if v.len() > was.1.len() && total + v.len() - was.1.len() > s.room {
                        full.push(id.clone());
                    } else {
                        s.rows.insert(id.clone(), (base + 1, v.to_owned()));
                        s.writes += 1;
                        revs[id] = json!(base + 1);
                    }
                }
                ok(json!({"rows": rows, "revs": revs, "full": full}))
            }
            _ => None,
        }
    })
}

fn dm(mine: bool, text: &str, ts: u64) -> pf_core::MessageVm {
    let mut m = testing::message("x", text, ts);
    m.mine = mine;
    m
}

struct DmDevice {
    st: MemStorage,
    core: AccountCore,
    inbox: pf_core::inbox::Inbox<MemStorage>,
}

impl DmDevice {
    async fn new(s: &Dms, keeps: bool, st: MemStorage) -> Self {
        let mut inbox = pf_core::inbox::Inbox::new(st.clone());
        inbox.set_owner("sam");
        let mut core = start(dm_http(s, keeps), st.clone());
        until(&mut core.vm, |v| v.ready).await;
        Self { st, core, inbox }
    }

    /// The app quit and opened again.
    async fn again(s: &Dms, was: Self) -> Self {
        let st = MemStorage::default();
        for k in was.st.keys() {
            st.set(&k, &was.st.get(&k).unwrap());
        }
        drop(was);
        Self::new(s, true, st).await
    }

    /// The person opens the inbox.
    async fn look(&mut self) {
        self.inbox.pull();
        self.wait(5).await;
    }

    async fn wait(&mut self, secs: u64) {
        tokio::time::sleep(Duration::from_secs(secs)).await;
        self.inbox.take_in();
    }

    fn texts(&self, key: &str) -> Vec<String> {
        let lines = self.inbox.conv(key).map_or_default(|c| c.lines.clone());
        lines.into_iter().map(|l| l.text).collect()
    }

    fn sync(&self) -> pf_core::DmSync {
        self.core.vm.borrow().signed_in.as_ref().unwrap().dms
    }

    /// The next event that isn't news of an arrival.
    async fn event(&mut self) -> AccountEvent {
        loop {
            let e = next_event(&mut self.core).await;
            if e != AccountEvent::DmsArrived {
                return e;
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn direct_messages_reach_my_other_device_batched_sealed_and_deletes_stay_deleted() {
    let s = dm_server();
    let mut a = DmDevice::new(&s, true, signed_in(PW)).await;
    let mut b = DmDevice::new(&s, true, signed_in(PW)).await;
    a.wait(5).await;
    for t in 0..200 {
        a.inbox
            .take("a:7", "ann", &[dm(t % 2 == 0, &format!("secret {t}"), 100 + t)]);
        a.wait(1).await;
    }
    a.wait(310).await;
    let writes = s.lock().unwrap().writes;
    assert!((1..=2).contains(&writes), "200 messages, {writes} writes");
    {
        let s = s.lock().unwrap();
        let (id, row) = s.rows.first_key_value().unwrap();
        assert!(!format!("{id}{}", row.1).contains("secret") && id.len() == 43 && !id.contains("a:7"));
    }
    b.look().await;
    assert_eq!(b.texts("a:7").len(), 200);
    assert_eq!(b.sync(), pf_core::DmSync::Synced);
    // both write from the same rev: neither is lost
    a.inbox.take("a:7", "ann", &[dm(false, "to a", 500)]);
    b.inbox.take("a:7", "ann", &[dm(false, "to b", 501)]);
    a.wait(700).await;
    a.look().await;
    b.look().await;
    assert_eq!(a.texts("a:7")[200..], ["to a", "to b"]);
    assert_eq!(a.texts("a:7"), b.texts("a:7"));
    b.inbox.close("a:7");
    b.wait(700).await;
    a.look().await;
    assert!(a.texts("a:7").is_empty() && b.texts("a:7").is_empty());
    // quiet now: nothing more is written, or asked
    let writes = s.lock().unwrap().writes;
    let asked = s.lock().unwrap().asked;
    a.wait(3600).await;
    assert_eq!(s.lock().unwrap().writes, writes);
    assert_eq!(s.lock().unwrap().asked, asked);
}

#[tokio::test(start_paused = true)]
async fn an_old_server_is_never_asked_and_an_app_without_an_inbox_gets_none() {
    let s = dm_server();
    let mut a = DmDevice::new(&s, false, signed_in(PW)).await;
    a.inbox.take("a:7", "ann", &[dm(false, "hi", 1)]);
    a.wait(700).await;
    assert_eq!((a.sync(), a.texts("a:7").len()), (pf_core::DmSync::Not, 1));
    let http = FakeHttp::new(|url, body| match what(url, body).0.as_str() {
        "refresh" => ok(json!({"user": "sam", "device": "d", "discord": false})),
        "settings" => ok(json!({"settings": {}, "ksalt": SALT, "dms": true})),
        _ => None,
    });
    let mut c = start(http.clone(), signed_in(PW));
    until(&mut c.vm, |v| v.ready).await;
    tokio::time::sleep(Duration::from_secs(700)).await;
    let asked = http.requests();
    assert!(asked.iter().any(|(url, _)| url.ends_with("/settings")));
    assert!(!asked.iter().any(|(url, _)| url.ends_with("/dms")), "{asked:?}");
}

#[tokio::test(start_paused = true)]
async fn a_row_that_cant_be_read_is_left_alone_and_said_once() {
    let s = dm_server();
    let mut a = DmDevice::new(&s, true, signed_in(PW)).await;
    a.inbox.take("a:7", "ann", &[dm(false, "hi", 1)]);
    a.wait(5).await;
    let id = s.lock().unwrap().rows.first_key_value().unwrap().0.clone();
    let newer = r#"{"format":2,"key":"a:7","name":"ann","named":1,"gone":0,"lines":[]}"#;
    for bad in [
        seal(&key(PW), &format!("dm:{id}"), newer),
        seal(&key("other"), &format!("dm:{id}"), newer),
    ] {
        s.lock().unwrap().rows.insert(id.clone(), (7, bad.clone()));
        let st = MemStorage::default();
        for k in a.st.keys().iter().filter(|k| !k.starts_with("inboxSync")) {
            st.set(k, &a.st.get(k).unwrap());
        }
        let mut b = DmDevice::new(&s, true, st).await;
        b.inbox.take("a:7", "ann", &[dm(false, "more", 2)]);
        b.wait(5).await;
        assert_eq!(b.event().await, AccountEvent::DmsUnreadable);
        let asked = s.lock().unwrap().asked;
        b.wait(700).await;
        assert!(s.lock().unwrap().asked == asked, "nothing to send, so nothing asked");
        while let Ok(e) = b.core.events.try_recv() {
            assert_ne!(e, AccountEvent::DmsUnreadable, "said once");
        }
        assert_eq!(s.lock().unwrap().rows[&id], (7, bad), "never written over");
        assert_eq!(b.texts("a:7"), ["hi", "more"]);
        let mut again = DmDevice::again(&s, b).await;
        again.wait(700).await;
        while let Ok(e) = again.core.events.try_recv() {
            assert_ne!(e, AccountEvent::DmsUnreadable, "nor at the next launch");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_full_account_keeps_the_newest_conversations_and_the_device_all() {
    let s = dm_server();
    s.lock().unwrap().room = 9000;
    let mut a = DmDevice::new(&s, true, signed_in(PW)).await;
    for n in 0..6 {
        a.inbox
            .take(&format!("a:{n}"), "x", &[dm(false, &"x".repeat(1900), 100 + n)]);
        a.wait(310).await;
    }
    assert_eq!(a.sync(), pf_core::DmSync::Full);
    let mut b = DmDevice::new(&s, true, signed_in(PW)).await;
    b.wait(10).await;
    assert_eq!(b.texts("a:5").len(), 1, "the newest is there");
    assert!(b.texts("a:0").is_empty(), "the oldest made room");
    assert!((0..6).all(|n| a.texts(&format!("a:{n}")).len() == 1));
    let writes = s.lock().unwrap().writes;
    let asked = s.lock().unwrap().asked;
    a.wait(3600).await;
    b.wait(1).await;
    assert_eq!(s.lock().unwrap().writes, writes, "two devices don't take turns");
    assert!(s.lock().unwrap().asked == asked, "nothing asked or sent again");
    // a new run forgot what made room: it's refused once, and nobody's newer messages go for it
    let mut a = DmDevice::again(&s, a).await;
    let asked = s.lock().unwrap().asked;
    a.wait(3600).await;
    assert_eq!((a.sync(), s.lock().unwrap().writes), (pf_core::DmSync::Full, writes));
    assert!(
        s.lock().unwrap().asked - asked <= 8,
        "refused once each, not every round"
    );
}

#[tokio::test(start_paused = true)]
async fn a_password_change_brings_them_here_first_and_sends_them_again() {
    let s = dm_server();
    let mut b = DmDevice::new(&s, true, signed_in(PW)).await;
    b.inbox.take("a:7", "ann", &[dm(false, "only b got this", 1)]);
    b.wait(5).await;
    let mut a = DmDevice::new(&s, true, signed_in(PW)).await;
    let change = |a: &DmDevice, from: &str, to: &str| {
        let (current, next) = (from.into(), to.into());
        a.core
            .commands
            .send(AccountCommand::ChangePassword { current, next })
            .unwrap();
    };
    a.wait(5).await;
    // the account can't be reached for them: asked, and No changes nothing
    s.lock().unwrap().down = true;
    change(&a, PW, "new password!");
    assert_eq!(a.event().await, AccountEvent::AskPasswordDms);
    a.core.commands.send(AccountCommand::PasswordAnyway(false)).unwrap();
    a.wait(5).await;
    assert_eq!(
        (a.st.get("accountKey"), s.lock().unwrap().rows.len()),
        (Some(key(PW)), 1)
    );
    s.lock().unwrap().down = false;
    change(&a, PW, "new password!");
    let saved = AccountEvent::Toast("Password saved. Your other devices are signed out.".into());
    assert_eq!(a.event().await, saved);
    assert_eq!(a.texts("a:7"), ["only b got this"]);
    a.wait(10).await;
    let s = s.lock().unwrap();
    let (id, row) = s.rows.first_key_value().unwrap();
    let text = testing::open(&key("new password!"), &format!("dm:{id}"), &row.1).unwrap();
    assert!(text.contains("only b got this"));
}

#[tokio::test(start_paused = true)]
async fn signing_out_says_how_many_are_only_here_and_remove_them_takes_all_of_them() {
    for (keeps, yes, lost) in [(true, true, 2), (false, true, 3), (true, false, 2)] {
        let s = dm_server();
        let mut a = DmDevice::new(&s, keeps, signed_in(PW)).await;
        a.wait(5).await;
        a.inbox.take("a:7", "ann", &[dm(false, "hi", 1)]); // goes up with the sign-out
        a.inbox.take("one g:1", "guest", &[dm(false, "from a guest", 2)]);
        a.inbox.queue("a:7", "waiting", 3);
        a.core
            .commands
            .send(AccountCommand::SignOut { everywhere: false })
            .unwrap();
        let ask = AccountEvent::AskRemoveSecrets {
            some_stay: false,
            dms: true,
            dms_lost: lost,
        };
        assert_eq!(a.event().await, ask);
        a.core.commands.send(AccountCommand::RemoveSecrets(yes)).unwrap();
        assert_eq!(a.event().await, AccountEvent::SignedOut);
        assert_eq!(a.st.keys().iter().any(|k| k.starts_with("inbox:sam")), !yes);
        assert!(!a.st.keys().iter().any(|k| k.starts_with("inboxSync:")));
        assert_eq!(
            s.lock().unwrap().rows.len(),
            usize::from(keeps),
            "the account's copy stays"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_launch_offline_still_knows_whose_messages_they_are() {
    let st = signed_in(PW);
    st.set("accountUser", "sam");
    let mut core = start(FakeHttp::new(|_, _| None), st);
    let vm = until(&mut core.vm, |v| v.ready).await;
    assert_eq!(vm.signed_in.unwrap().user, "sam");
}

#[tokio::test(start_paused = true)]
async fn a_message_the_account_refused_is_counted_even_between_two_it_has() {
    let s = dm_server();
    let mut a = DmDevice::new(&s, true, signed_in(PW)).await;
    a.inbox.take("a:7", "ann", &[dm(false, "one", 1), dm(false, "ten", 10)]);
    a.wait(5).await;
    assert_eq!(s.lock().unwrap().rows.len(), 1);
    a.inbox.take("a:7", "ann", &[dm(false, "five", 5)]);
    s.lock().unwrap().busy = true;
    a.core
        .commands
        .send(AccountCommand::SignOut { everywhere: false })
        .unwrap();
    let AccountEvent::AskRemoveSecrets { dms_lost, .. } = a.event().await else {
        panic!("not asked")
    };
    assert_eq!(dms_lost, 3, "what isn't there as it is here counts whole");
}

#[tokio::test(start_paused = true)]
async fn signing_out_offline_counts_them_all_the_account_may_have_lost_its_copy() {
    let s = dm_server();
    let mut a = DmDevice::new(&s, true, signed_in(PW)).await;
    a.inbox.take("a:7", "ann", &[dm(false, "one", 1), dm(false, "ten", 10)]);
    a.wait(5).await;
    assert_eq!(a.sync(), pf_core::DmSync::Synced);
    s.lock().unwrap().off = true;
    a.core
        .commands
        .send(AccountCommand::SignOut { everywhere: false })
        .unwrap();
    let AccountEvent::AskRemoveSecrets { dms_lost, .. } = a.event().await else {
        panic!("not asked")
    };
    assert_eq!(dms_lost, 2);
}

#[tokio::test(start_paused = true)]
async fn remove_them_after_the_session_ended_elsewhere_takes_that_persons_inbox_not_the_signed_out_one() {
    let s = dm_server();
    let st = signed_in(PW);
    let mut nobody = pf_core::inbox::Inbox::new(st.clone());
    nobody.take("one g:1", "guest", &[dm(false, "signed out", 1)]);
    let mut a = DmDevice::new(&s, true, st.clone()).await;
    a.inbox.take("a:7", "ann", &[dm(false, "sam's", 1)]);
    s.lock().unwrap().ended = true;
    a.core
        .commands
        .send(AccountCommand::SignOut { everywhere: false })
        .unwrap();
    let AccountEvent::AskRemoveSecrets { dms_lost, .. } = a.event().await else {
        panic!("not asked")
    };
    assert_eq!(dms_lost, 1);
    a.core.commands.send(AccountCommand::RemoveSecrets(true)).unwrap();
    assert_eq!(a.event().await, AccountEvent::SignedOut);
    assert_eq!(st.get("inbox:sam"), None);
    assert!(st.get("inbox:").unwrap().contains("signed out"));
}

#[tokio::test(start_paused = true)]
async fn a_message_that_comes_while_signing_out_is_counted() {
    let s = dm_server();
    let mut a = DmDevice::new(&s, true, signed_in(PW)).await;
    a.inbox.take("a:7", "ann", &[dm(false, "hi", 1)]);
    a.wait(5).await;
    s.lock().unwrap().late = Some(a.st.clone());
    a.core
        .commands
        .send(AccountCommand::SignOut { everywhere: false })
        .unwrap();
    let AccountEvent::AskRemoveSecrets { dms_lost, .. } = a.event().await else {
        panic!("not asked")
    };
    assert_eq!(dms_lost, 2, "its conversation isn't on the account as it is here now");
}

#[tokio::test(start_paused = true)]
async fn started_offline_it_syncs_once_the_server_answers() {
    let s = dm_server();
    s.lock().unwrap().off = true;
    let mut a = DmDevice::new(&s, true, signed_in(PW)).await;
    a.inbox.take("a:7", "ann", &[dm(false, "hi", 1)]);
    a.wait(100).await;
    assert_eq!(a.sync(), pf_core::DmSync::Not);
    s.lock().unwrap().off = false;
    a.wait(60).await;
    assert_eq!((a.sync(), s.lock().unwrap().rows.len()), (pf_core::DmSync::Synced, 1));
    // an older server still is never asked for them (`dm_http` panics)
    let old = dm_server();
    old.lock().unwrap().off = true;
    let mut b = DmDevice::new(&old, false, signed_in(PW)).await;
    b.inbox.take("a:7", "ann", &[dm(false, "hi", 1)]);
    b.wait(100).await;
    old.lock().unwrap().off = false;
    b.wait(700).await;
    assert_eq!((b.sync(), old.lock().unwrap().asked), (pf_core::DmSync::Not, 0));
}

#[tokio::test(start_paused = true)]
async fn a_full_account_comes_in_parts_and_a_failed_one_goes_on_from_what_arrived() {
    let s = dm_server();
    let mut a = DmDevice::new(&s, true, signed_in(PW)).await;
    for n in 0..9 {
        a.inbox.take(&format!("a:{n}"), "x", &[dm(false, "hi", 100 + n)]);
    }
    a.wait(310).await;
    assert_eq!(s.lock().unwrap().rows.len(), 9);
    // starting over each time would never end
    s.lock().unwrap().part = 2;
    s.lock().unwrap().flaky = true;
    let mut b = DmDevice::new(&s, true, signed_in(PW)).await;
    b.wait(300).await;
    assert_eq!(b.inbox.list().len(), 9);
}

#[tokio::test(start_paused = true)]
async fn a_busy_server_is_said_until_it_takes_them_again() {
    let s = dm_server();
    let mut a = DmDevice::new(&s, true, signed_in(PW)).await;
    a.wait(5).await;
    s.lock().unwrap().busy = true;
    a.inbox.take("a:7", "ann", &[dm(false, "hi", 1)]);
    a.wait(310).await;
    assert_eq!((a.sync(), a.texts("a:7").len()), (pf_core::DmSync::Busy, 1));
    s.lock().unwrap().busy = false;
    a.wait(310).await;
    assert_eq!((a.sync(), s.lock().unwrap().rows.len()), (pf_core::DmSync::Synced, 1));
}

#[tokio::test(start_paused = true)]
async fn a_typo_in_the_password_is_said_before_anything_about_messages() {
    let s = dm_server();
    let mut b = DmDevice::new(&s, true, signed_in(PW)).await;
    b.inbox.take("a:7", "ann", &[dm(false, "hi", 1)]);
    b.wait(5).await;
    // signed in with Discord: no key here
    let st = signed_in(PW);
    st.remove("accountKey");
    let mut a = DmDevice::new(&s, true, st).await;
    a.wait(5).await;
    let change = |current: &str| {
        let (current, next) = (current.into(), "new password!".into());
        a.core
            .commands
            .send(AccountCommand::ChangePassword { current, next })
            .unwrap();
    };
    change("a typo in it");
    change(PW);
    assert_eq!(
        a.event().await,
        AccountEvent::Error("Wrong username or password.".into())
    );
    let saved = AccountEvent::Toast("Password saved. Your other devices are signed out.".into());
    assert_eq!(a.event().await, saved);
    a.wait(1).await;
    assert_eq!(a.texts("a:7"), ["hi"]);
}

#[tokio::test(start_paused = true)]
async fn who_we_are_in_rooms_is_known_only_for_the_session_it_was_given_to() {
    let st = signed_in(PW);
    let http = FakeHttp::new(|url, body| match what(url, body).0.as_str() {
        "refresh" => ok(json!({"user": "sam", "device": "d", "discord": false})),
        "settings" => ok(json!({"settings": {}, "ksalt": SALT})),
        "identity" => ok(json!({"identity": testing::identity("7f"), "exp": 1})),
        _ => None,
    });
    let (mut core, identity, task) = spawn_account("ws://h", "test", http, st.clone(), TestClock::default());
    tokio::spawn(task);
    until(&mut core.vm, |v| v.ready).await;
    assert_eq!(pf_core::account_who(&st, "sam"), None);
    identity.fresh(RoomUrl("ws://h/room/a".into())).await.unwrap();
    assert_eq!(pf_core::account_who(&st, "sam").as_deref(), Some("a:7f"));
    assert_eq!(pf_core::account_who(&st, "zoe"), None);
    st.set("account", "another session");
    assert_eq!(pf_core::account_who(&st, "sam"), None);
}

/// The files hold the account's rooms and settings by then, and an app that still has the old ones would save them over
/// them: told at once, whatever becomes of the dialog with the code, or of what's sent up meanwhile.
#[tokio::test(start_paused = true)]
async fn a_reset_says_the_settings_changed_before_it_sends_anything_or_shows_the_code() {
    let st = MemStorage::default();
    st.set("theme", "dark");
    let http = FakeHttp::new(|url, body| {
        let (what, body) = what(url, body);
        match what.as_str() {
            "recover" => ok(json!({"token": TOKEN, "user": "sam", "ksalt": SALT, "recovery": "made-up-code"})),
            "settings" if body.get("set").is_none() => {
                ok(json!({"settings": {"name": {"v": "there", "t": 20}}, "ksalt": SALT}))
            }
            _ => None,
        }
    });
    let mut core = start(http, st.clone());
    core.commands
        .send(AccountCommand::Recover {
            user: "sam".into(),
            code: "old".into(),
            password: "a new password".into(),
        })
        .unwrap();
    assert_eq!(next_event(&mut core).await, AccountEvent::SettingsChanged);
    assert_eq!(st.get("name").as_deref(), Some("there"));
    while !matches!(next_event(&mut core).await, AccountEvent::Recovery { .. }) {}
}

/// A computer signed in to one server (the live site) opens on another (the test site, its own accounts): the token is
/// never sent there, and signing in to a new, empty account leaves what the computer has saved (#1599).
#[tokio::test(start_paused = true)]
async fn another_servers_session_is_never_sent_and_an_empty_account_wipes_nothing() {
    let saved = [
        (
            "rooms",
            r#"[{"address":"mine","password":"secret-pw","t":1}]"#.to_owned(),
        ),
        ("adminKey:wss://x/room/mine", "admin-secret".to_owned()),
        ("scenes", json!([scene(1, "A")]).to_string()),
        ("stripPresets", json!([preset(2)]).to_string()),
        ("theme", "dark".to_owned()),
        ("name", "sam".to_owned()),
    ];
    let st = signed_in("pw pw pw pw");
    st.set("accountServer", "https://live.test/account");
    for (k, v) in &saved {
        st.set(k, v);
    }
    let sent = Arc::new(Mutex::new(Vec::<Value>::new()));
    let log = sent.clone();
    let http = FakeHttp::new(move |url, body| {
        let (w, b) = what(url, body);
        log.lock().unwrap().push(b);
        match w.as_str() {
            "login" => ok(json!({"token": "new-token", "user": "sam", "ksalt": SALT})),
            "settings" => ok(json!({"settings": {}, "ksalt": SALT})),
            "devices" => ok(json!({"devices": [], "pass": true, "discord": false})),
            _ => None,
        }
    });
    let mut core = start(http, st.clone());
    assert_eq!(
        next_event(&mut core).await,
        AccountEvent::Error("Signed out. Sign in again.".into())
    );
    assert_eq!(st.get("account"), None);
    core.commands
        .send(AccountCommand::SignIn {
            user: "sam".into(),
            password: "pw pw pw pw".into(),
        })
        .unwrap();
    while next_event(&mut core).await != AccountEvent::AskAddRooms {}
    core.commands.send(AccountCommand::AddRooms(true)).unwrap();
    until(&mut core.vm, |v| {
        v.signed_in.as_ref().is_some_and(|s| s.pass == Some(true))
    })
    .await;
    tokio::time::sleep(Duration::from_secs(20)).await;
    for (k, v) in &saved {
        assert_eq!(st.get(k).as_ref(), Some(v), "{k}");
    }
    assert_eq!(st.get("accountServer").as_deref(), Some("https://example.test/account"));
    assert!(sent.lock().unwrap().iter().all(|b| b["token"] != TOKEN));
}
