//! The core on the browser's own socket, timers and localStorage (ADR-012, ADR-021), and the one class the page uses.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use crate::pictures::{Pictured, Pictures};
use pf_core::jam::tree;
use pf_core::jam::vm::JamVm;
use pf_core::{AccountCommand, Clock, Command, Conn, Error, Http, HttpAnswer, KeepPeople, Socket, Storage};
use pf_core::{ChatVm, PeopleVm};
use tokio::sync::{mpsc, oneshot, watch};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{MessageEvent, WebSocket};

/// `Date.now()` and `setTimeout`.
#[derive(Clone, Copy, Default)]
pub(crate) struct WebClock;

impl Clock for WebClock {
    fn now_ms(&self) -> u64 {
        js_sys::Date::now() as u64
    }

    fn sleep(&self, d: Duration) -> impl Future<Output = ()> + use<> {
        let ms = i32::try_from(d.as_millis()).unwrap_or(i32::MAX);
        let p = js_sys::Promise::new(&mut |resolve, _| {
            if let Some(w) = web_sys::window() {
                let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
            }
        });
        async move {
            let _ = JsFuture::from(p).await;
        }
    }
}

type Handlers = (
    Closure<dyn FnMut()>,
    Closure<dyn FnMut()>,
    Closure<dyn FnMut(MessageEvent)>,
);

/// Unhooks and closes the socket when dropped: a connect the core gave up on, or a socket it's done with. Without it a
/// late event would call a dropped closure.
struct Open {
    ws: WebSocket,
    _handlers: Handlers,
}

impl Drop for Open {
    fn drop(&mut self) {
        self.ws.set_onopen(None);
        self.ws.set_onclose(None);
        self.ws.set_onmessage(None);
        let _ = self.ws.close();
    }
}

/// The browser's `WebSocket` as the core's [`Conn`].
#[derive(Clone, Copy, Default)]
struct WebSock;

impl Socket for WebSock {
    fn connect(&self, url: String) -> impl Future<Output = Result<Conn, Error>> + use<> {
        async move {
            let ws = WebSocket::new(&url).map_err(|e| Error::Connect(format!("{e:?}")))?;
            let (inbox, rx) = mpsc::unbounded_channel();
            let inbox = Rc::new(RefCell::new(Some(inbox)));
            let (opened, is_open) = oneshot::channel();
            let opened = Rc::new(RefCell::new(Some(opened)));
            let on_open = {
                let o = opened.clone();
                Closure::<dyn FnMut()>::new(move || {
                    if let Some(t) = o.borrow_mut().take() {
                        let _ = t.send(true);
                    }
                })
            };
            // a close (an error is always followed by one) before the open fails the connect; after it, ends `rx`
            let on_close = {
                let i = inbox.clone();
                Closure::<dyn FnMut()>::new(move || {
                    if let Some(t) = opened.borrow_mut().take() {
                        let _ = t.send(false);
                    }
                    i.borrow_mut().take();
                })
            };
            let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
                if let (Some(t), Some(s)) = (inbox.borrow().as_ref(), e.data().as_string()) {
                    let _ = t.send(s);
                }
            });
            ws.set_onopen(Some(on_open.as_ref().unchecked_ref()));
            ws.set_onclose(Some(on_close.as_ref().unchecked_ref()));
            ws.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
            let open = Open {
                ws,
                _handlers: (on_open, on_close, on_message),
            };
            if is_open.await != Ok(true) {
                return Err(Error::Connect(format!("couldn't reach {url}")));
            }
            let (tx, mut out) = mpsc::unbounded_channel::<String>();
            spawn_local(async move {
                while let Some(t) = out.recv().await {
                    if open.ws.send_with_str(&t).is_err() {
                        break;
                    }
                }
                drop(open); // the core dropped its end
            });
            Ok(Conn { tx, rx })
        }
    }
}

/// `fetch` to the account server (same origin: its Discord proof cookie goes too), as today's `accountCall`.
#[derive(Clone, Copy, Default)]
struct WebHttp;

impl Http for WebHttp {
    fn fetch(&self, url: String, body: Option<String>) -> impl Future<Output = Result<HttpAnswer, Error>> + use<> {
        async move {
            let fail = |e: JsValue| Error::Connect(format!("{e:?}"));
            let init = web_sys::RequestInit::new();
            if let Some(b) = &body {
                init.set_method("POST");
                init.set_body(&b.into()); // a string body goes as text/plain: no CORS preflight
            }
            init.set_signal(Some(&web_sys::AbortSignal::timeout_with_u32(15_000)));
            let w = web_sys::window().ok_or_else(|| Error::Connect("no window".into()))?;
            let res: web_sys::Response = JsFuture::from(w.fetch_with_str_and_init(&url, &init))
                .await
                .map_err(fail)?
                .unchecked_into();
            let text = JsFuture::from(res.text().map_err(fail)?).await.map_err(fail)?;
            Ok(HttpAnswer {
                status: res.status(),
                body: text.as_string().unwrap_or_default(),
            })
        }
    }
}

/// The account's keys in localStorage under today's names (`account`, `accountKey`, ...), as today's web app keeps them.
#[derive(Clone, Copy, Default)]
pub(crate) struct LocalStore;

fn local() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

impl Storage for LocalStore {
    fn get(&self, key: &str) -> Option<String> {
        local()?.get_item(key).ok()?
    }
    fn set(&self, key: &str, value: &str) {
        if let Some(s) = local() {
            let _ = s.set_item(key, value);
        }
    }
    fn remove(&self, key: &str) {
        if let Some(s) = local() {
            let _ = s.remove_item(key);
        }
    }
    fn keys(&self) -> Vec<String> {
        let Some(s) = local() else { return Vec::new() };
        (0..s.length().unwrap_or(0)).filter_map(|i| s.key(i).ok()?).collect()
    }
}

// shortcut: the whole view model as JSON on every change (a typing note re-sends the chat), pictures apart; split the
// hot fields into their own feed if a big room lags on a phone.
pub(crate) fn tell(cb: &js_sys::Function, kind: &str, v: &impl serde::Serialize) {
    // a throwing handler is the page's bug; the core goes on (and a view model always serializes)
    if let Ok(json) = serde_json::to_string(v) {
        let _ = cb.call2(&JsValue::NULL, &kind.into(), &json.into());
    }
}

/// [`tell`] for a view model with pictures: they go as keys, the new ones beside as `[key, picture]` pairs.
fn tell_pictured(cb: &js_sys::Function, kind: &str, mut v: impl Pictured + serde::Serialize, pictures: &mut Pictures) {
    let new: js_sys::Array = (pictures.swap(&mut v).iter())
        .map(|(key, pic)| js_sys::Array::of2(&JsValue::from_str(key), &JsValue::from_str(pic)))
        .collect();
    if let Ok(json) = serde_json::to_string(&v) {
        let _ = cb.call3(&JsValue::NULL, &kind.into(), &json.into(), &new);
    }
}

/// The core for one page: `new App((kind, json) => …)` gets every view model (`room`, `chat`, `people`, `account`) as it
/// changes (`chat`, `people` and `room` with a third argument, their new pictures) and each `event` and `accountEvent`,
/// as pf-core's serde JSON; `send(json)` sends a command, `account(json)` an account command.
#[wasm_bindgen]
pub struct App {
    commands: mpsc::UnboundedSender<Command>,
    account: mpsc::UnboundedSender<AccountCommand>,
    calls: crate::calls::Handle,
    files: crate::files::Files,
    notify: crate::notify::Host,
    inbox: crate::inbox::Host,
    /// The view models the sidebar's song tree is made from.
    jam: watch::Receiver<JamVm>,
    chat: watch::Receiver<ChatVm>,
    people: watch::Receiver<PeopleVm>,
    /// The background rooms' rosters by URL, for "Also in" (#550).
    lites: Lites,
    /// Who we are to a room, for the saved rooms kept live in the background.
    identity: pf_core::AccountIdentity<WebHttp, LocalStore, WebClock>,
}

impl App {
    fn tree(&self, fold: &str, muted: &str) -> Vec<tree::SongNode> {
        let (jam, chat, people) = (self.jam.borrow(), self.chat.borrow(), self.people.borrow());
        tree::song_tree(
            &jam.songs,
            jam.open.as_ref().map(|o| o.id.as_str()),
            people.members.iter().map(|p| (&p.id, &p.voice)),
            people.members.iter().find(|p| p.is_me).map(|p| &p.id),
            &chat.songs,
            &serde_json::from_str::<BTreeSet<String>>(muted).unwrap_or_default(),
            &serde_json::from_str::<BTreeMap<String, bool>>(fold).unwrap_or_default(),
        )
    }
}

#[wasm_bindgen]
impl App {
    /// Starts the core; `on_update(kind, json)` is called with each view model at once and on every change.
    /// `origin`: the page's own (the account server); `device`: its label in the devices list ("iPhone browser").
    #[wasm_bindgen(constructor)]
    pub fn new(on_update: js_sys::Function, origin: &str, device: &str) -> App {
        let (account, identity, run) = pf_core::spawn_account(origin, device, WebHttp, LocalStore, WebClock);
        spawn_local(run);
        let (core, run) = pf_core::spawn_with_reads(WebSock, WebClock, identity.clone(), KeepPeople(LocalStore));
        spawn_local(run);
        macro_rules! watch_pictured {
            ($rx:expr, $kind:literal) => {{
                let (mut rx, cb) = ($rx, on_update.clone());
                spawn_local(async move {
                    let mut pictures = Pictures::default();
                    loop {
                        let vm = rx.borrow_and_update().clone();
                        tell_pictured(&cb, $kind, vm, &mut pictures);
                        if rx.changed().await.is_err() {
                            break;
                        }
                    }
                });
            }};
        }
        macro_rules! watch {
            ($rx:expr, $kind:literal) => {{
                let (mut rx, cb) = ($rx, on_update.clone());
                spawn_local(async move {
                    loop {
                        tell(&cb, $kind, &*rx.borrow_and_update());
                        if rx.changed().await.is_err() {
                            break;
                        }
                    }
                });
            }};
        }
        // the page and the notifications get the chat as the inbox lets it through
        let (shown, chat_shown) = watch::channel(ChatVm::default());
        let notify = crate::notify::Host::spawn(chat_shown.clone(), on_update.clone());
        let lites = Lites::default();
        let inbox = crate::inbox::Host::new(
            on_update.clone(),
            origin,
            account.vm.clone(),
            (core.people.clone(), core.commands.clone()),
            core.chat,
            lites.clone(),
            notify.clone(),
            shown,
        );
        let room = core.room.clone(); // the files' too: in voice, transfers pace themselves
        let (jam, chat, people) = (core.jam.clone(), chat_shown.clone(), core.people.clone());
        watch_pictured!(core.room, "room");
        watch!(core.jam, "jam");
        watch_pictured!(chat_shown, "chat");
        watch_pictured!(core.people, "people");
        watch!(account.vm, "account");
        let (mut events, cb, dms) = (account.events, on_update.clone(), inbox.clone());
        spawn_local(async move {
            while let Some(e) = events.recv().await {
                if matches!(e, pf_core::AccountEvent::DmsArrived) {
                    dms.arrived();
                }
                tell(&cb, "accountEvent", &e);
            }
        });
        let mut events = core.events;
        spawn_local(async move {
            while let Some(e) = events.recv().await {
                tell(&on_update, "event", &e);
            }
        });
        let calls = crate::calls::spawn(core.calls, core.commands.clone());
        let files = crate::files::spawn(core.files, core.commands.clone(), room);
        App {
            commands: core.commands,
            account: account.commands,
            calls,
            files,
            notify,
            inbox,
            jam,
            chat,
            people,
            lites,
            identity,
        }
    }

    /// "Also in" for the member `id` (JSON) of the open room (#550): `[[url, inVoice], …]` of the background rooms where
    /// their account is now. `server`: the page's origin.
    #[wasm_bindgen(js_name = alsoIn)]
    pub fn also_in(&self, id: &str, server: &str) -> String {
        let here = self.people.borrow();
        let id = serde_json::from_str::<pf_proto::MemberId>(id).ok();
        let Some(person) = here.members.iter().find(|p| Some(&p.id) == id.as_ref()) else {
            return "[]".into();
        };
        let lites = self.lites.borrow();
        let others: Vec<_> = lites.iter().map(|(url, (v, _))| (url, v.borrow())).collect();
        let rooms = pf_core::people::also_in(person, &here, others.iter().map(|(url, v)| (*url, &**v)), server);
        serde_json::json!(rooms).to_string()
    }

    /// The sidebar's songs (#631, pf-core's `jam::tree`) as JSON. `fold`: the ones opened or closed by hand,
    /// `{id: open}`; `muted`: the muted song chats.
    #[wasm_bindgen(js_name = songTree)]
    pub fn song_tree(&self, fold: &str, muted: &str) -> String {
        let rows: Vec<_> = (self.tree(fold, muted).iter())
            .map(|s| {
                serde_json::json!({
                    "id": s.id, "name": s.name, "news": s.news, "expanded": s.expanded, "unread": s.unread,
                    "mentions": s.mentions, "voice": s.voice, "here": s.here,
                })
            })
            .collect();
        serde_json::Value::from(rows).to_string()
    }

    /// What an arrow key (`up`, `down`, `left`, `right`) does on the tree's `cursor`th row: `{to}`, `{fold, open}` or
    /// `null`.
    #[wasm_bindgen(js_name = songKey)]
    pub fn song_key(&self, fold: &str, muted: &str, cursor: usize, key: &str) -> String {
        match tree::key(&self.tree(fold, muted), cursor, key) {
            Some(tree::Step::To(to)) => serde_json::json!({ "to": to }),
            Some(tree::Step::Fold(id, open)) => serde_json::json!({ "fold": id, "open": open }),
            None => serde_json::Value::Null,
        }
        .to_string()
    }

    /// Keeps a saved room live in the background (#543): its own lite session (no voice, only the newest history), given
    /// the join as the page's `join` sends it. `on_update({unread, mentions, reads, alerts, refused})` runs as its chats change: the counts and alerts follow that room's own levels and mutes.
    #[wasm_bindgen(js_name = openLite)]
    pub fn open_lite(&self, on_update: js_sys::Function, join: &str) -> Result<Lite, JsError> {
        let mut c: Command = serde_json::from_str(join).map_err(|e| JsError::new(&e.to_string()))?;
        let Command::Join(req) = &mut c else {
            return Err(JsError::new("not a join"));
        };
        req.lite = Some(std::collections::BTreeMap::new());
        let req_url = req.url.0.clone();
        let (core, run) = pf_core::spawn_with_reads(WebSock, WebClock, self.identity.clone(), KeepPeople(LocalStore));
        spawn_local(run);
        let pf_core::Core {
            commands,
            mut room,
            mut chat,
            mut people,
            mut events,
            calls,
            files,
            jam,
        } = core;
        let _ = commands.send(c);
        let inbox_takes = self.inbox.add_lite(&req_url, &people, &commands);
        let listed = Listed(self.lites.clone(), req_url.clone());
        let mut notify = self.notify.lite(req_url);
        let cb = on_update.clone();
        let reads = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = reads.clone();
        spawn_local(async move {
            while chat.changed().await.is_ok() {
                let mut seen_chat = chat.borrow_and_update().clone();
                inbox_takes(&mut seen_chat);
                let (v, r) = notify.feed(&seen_chat);
                *seen.borrow_mut() = r;
                tell(&cb, "lite", &v);
            }
        });
        // its roster changed (the card's Also in line reads `lites`); who you could invite, and what it says of invites (#547)
        let (cb, roster) = (on_update.clone(), people.clone());
        spawn_local(async move {
            while people.changed().await.is_ok() {
                let near = pf_core::inviting::near_people(&people.borrow_and_update());
                tell(&cb, "lite", &serde_json::json!({ "people": near }));
            }
        });
        let cb = on_update.clone();
        spawn_local(async move {
            while let Some(e) = events.recv().await {
                match e {
                    pf_core::Event::InviteAnswer { who, error } => {
                        tell(
                            &cb,
                            "lite",
                            &serde_json::json!({ "answer": { "who": who, "error": error } }),
                        );
                    }
                    pf_core::Event::Invited { from, room } => {
                        let by = (roster.borrow().members.iter())
                            .find(|p| p.id == from && !p.is_me)
                            .map(|p| (p.who.clone(), p.name.clone()));
                        if let Some((who, name)) = by {
                            tell(
                                &cb,
                                "lite",
                                &serde_json::json!({ "invited": { "who": who, "name": name, "room": room } }),
                            );
                        }
                    }
                    _ => {}
                }
            }
        });
        // its name and picture, for the rail; and a room that refused a lite join (a changed password, a ban) goes back
        // to being a plain saved room
        spawn_local(async move {
            while room.changed().await.is_ok() {
                let (phase, look) = {
                    let v = room.borrow_and_update();
                    (
                        v.phase.clone(),
                        serde_json::json!({ "name": v.name, "pic": v.pic, "may": v.may_invite }),
                    )
                };
                tell(
                    &on_update,
                    "lite",
                    &serde_json::json!({ "joined": matches!(phase, pf_core::Phase::Joined), "may": look["may"] }),
                );
                if matches!(phase, pf_core::Phase::Joined) {
                    tell(&on_update, "lite", &serde_json::json!({ "look": look }));
                }
                if matches!(phase, pf_core::Phase::Failed(_) | pf_core::Phase::Removed(_)) {
                    tell(
                        &on_update,
                        "lite",
                        &serde_json::json!({ "unread": 0, "mentions": 0, "refused": true }),
                    );
                    break;
                }
            }
        });
        Ok(Lite {
            commands,
            reads,
            _hold: Box::new((calls, files, jam, listed)),
        })
    }

    /// Opens the mic for a call, in the tap that joins voice (a refusal rejects, in the browser's words).
    #[wasm_bindgen(js_name = openMic)]
    pub fn open_mic(&self) -> js_sys::Promise {
        self.calls.resume_audio();
        let calls = self.calls.clone();
        wasm_bindgen_futures::future_to_promise(async move { calls.open_mic().await.map(|()| JsValue::UNDEFINED) })
    }

    /// Closes the mic once we left voice.
    #[wasm_bindgen(js_name = closeMic)]
    pub fn close_mic(&self) {
        self.calls.close_mic();
    }

    /// Sends this camera stream (opened by the page's camera dialog) on every call; one already on is swapped in place.
    #[wasm_bindgen(js_name = setCamera)]
    pub fn set_camera(&self, stream: web_sys::MediaStream) {
        self.calls.set_camera(stream);
    }

    /// Turns the camera off.
    #[wasm_bindgen(js_name = closeCamera)]
    pub fn close_camera(&self) {
        self.calls.close_camera();
    }

    /// Our camera's stream while it's on, for our own tile.
    #[wasm_bindgen(js_name = myCamera)]
    pub fn my_camera(&self) -> Option<web_sys::MediaStream> {
        self.calls.my_camera()
    }

    /// A friend's camera stream while it's on (their id).
    pub fn camera(&self, id: u32) -> Option<web_sys::MediaStream> {
        self.calls.camera(id)
    }

    /// Shares the screen: the browser's picker, capped at `width` x `height` (0: the source's own) and `fps`, with its
    /// sound if `sound` and the browser offers it. Friends get it once they watch. `ended` runs when the browser's own
    /// Stop sharing ends it. Resolves to whether the share has sound; a refusal rejects, in the browser's words.
    #[wasm_bindgen(js_name = openShare)]
    pub fn open_share(
        &self,
        width: u32,
        height: u32,
        fps: u32,
        sound: bool,
        ended: js_sys::Function,
    ) -> js_sys::Promise {
        let calls = self.calls.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let sound = calls.open_share((width, height), fps, sound, ended).await?;
            Ok(JsValue::from(sound))
        })
    }

    /// Stops our share.
    #[wasm_bindgen(js_name = closeShare)]
    pub fn close_share(&self) {
        self.calls.close_share();
    }

    /// Our share's stream while it's on (our own preview).
    #[wasm_bindgen(js_name = myShare)]
    pub fn my_share(&self) -> Option<web_sys::MediaStream> {
        self.calls.my_share()
    }

    /// A friend's share stream (their id), once they send it: they do while we watch.
    pub fn share(&self, id: u32) -> Option<web_sys::MediaStream> {
        self.calls.share(id)
    }

    /// The friends (their ids) watching our share now.
    pub fn watchers(&self) -> Vec<u32> {
        self.calls.watchers()
    }

    /// Watches a friend's share (or stops): they send it only to those who do.
    pub fn watch(&self, id: u32, on: bool) {
        self.calls.watch(id, on);
    }

    /// The open mic (or nothing): the mixer's Web Audio graph listens to it.
    #[wasm_bindgen(js_name = micStream)]
    pub fn mic_stream(&self) -> Option<web_sys::MediaStream> {
        self.calls.mic()
    }

    /// The mic was unplugged in a call: the page opens another with `setInputDevice`.
    #[wasm_bindgen(js_name = micLost)]
    pub fn mic_lost(&self) -> bool {
        self.calls.mic_lost()
    }

    /// The mixer's Send is off: the mic itself is never sent.
    #[wasm_bindgen(js_name = holdMic)]
    pub fn hold_mic(&self, on: bool) {
        self.calls.set_hold(on);
    }

    /// Sends this track (the mixer graph's output) as our voice in place of the mic, or the mic itself on `undefined`.
    #[wasm_bindgen(js_name = setSentTrack)]
    pub fn set_sent_track(&self, track: Option<web_sys::MediaStreamTrack>) {
        self.calls.set_sent(track);
    }

    /// The packet-loss hint ("Audio to friends is losing packets: try High."), or "" while no friend keeps losing our audio.
    #[wasm_bindgen(js_name = lossHint)]
    pub fn loss_hint(&self) -> String {
        self.calls.loss_hint().unwrap_or_default()
    }

    /// Each connected friend's `[id, round trip ms, loss 0 to 1 on our audio]` from `getStats`, as JSON.
    #[wasm_bindgen(js_name = linkStats)]
    pub fn link_stats(&self) -> String {
        serde_json::to_string(&self.calls.links()).unwrap_or_default()
    }

    /// Each connected friend's `[id, voice level, instrument level]` (0 to 1) now, as JSON.
    #[wasm_bindgen(js_name = friendLevels)]
    pub fn friend_levels(&self) -> String {
        serde_json::to_string(&self.calls.levels()).unwrap_or_default()
    }

    /// iPhone: friends from the loudspeaker (Web Audio, `true`) or the earpiece (an `<audio>` each).
    #[wasm_bindgen(js_name = setSpeaker)]
    pub fn set_speaker(&self, on: bool) {
        self.calls.set_speaker(on);
    }

    /// The browser's noise suppression on the mic; in a call the mic is opened again with it.
    #[wasm_bindgen(js_name = setNoise)]
    pub fn set_noise(&self, on: bool) -> js_sys::Promise {
        let calls = self.calls.clone();
        wasm_bindgen_futures::future_to_promise(async move { calls.set_noise(on).await.map(|()| JsValue::UNDEFINED) })
    }

    /// Settings: the microphone (a `deviceId`; empty: the default): the next join opens it, a call in progress
    /// switches to it now; a refusal rejects, the old mic stays.
    #[wasm_bindgen(js_name = setInputDevice)]
    pub fn set_input_device(&self, id: String) -> js_sys::Promise {
        let calls = self.calls.clone();
        wasm_bindgen_futures::future_to_promise(async move { calls.set_input(&id).await.map(|()| JsValue::UNDEFINED) })
    }

    /// Settings: where friends are heard, by `setSinkId` where the browser has it (empty: the default).
    #[wasm_bindgen(js_name = setOutputDevice)]
    pub fn set_output_device(&self, id: &str) {
        self.calls.set_output(id);
    }

    /// Call in every tap: browsers keep sound started outside one silent.
    #[wasm_bindgen(js_name = resumeAudio)]
    pub fn resume_audio(&self) {
        self.calls.resume_audio();
    }

    /// Shares a file in chat: friends download it from this page while it's in the room. Gives back the chat
    /// message to send for it (`📎 name (size)` and its `[file:<id>]` tag); throws over 1 GB.
    #[wasm_bindgen(js_name = shareFile)]
    pub fn share_file(&self, file: web_sys::File) -> Result<String, JsError> {
        let name = file.name();
        self.files
            .share(file)
            .ok_or_else(|| JsError::new(&format!("{name} is over 1 GB, too big to send here.")))
    }

    /// Downloads a friend's file straight from them, checked against the card's `name` and `size`: a `Blob`, or a
    /// rejection with the status line's words. `progress(percent)` as it comes.
    #[wasm_bindgen(js_name = downloadFile)]
    pub fn download_file(
        &self,
        from: u32,
        id: String,
        name: String,
        size: String,
        progress: js_sys::Function,
    ) -> js_sys::Promise {
        let files = self.files.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            files
                .download(pf_proto::MemberId(from), id, (name, size), progress)
                .await
                .map(JsValue::from)
                .map_err(|why| JsValue::from_str(why.text()))
        })
    }

    /// Opens a friend's file to play as it comes: a `DirectFile` to pull byte ranges from, or, from a sender that can't
    /// serve ranges, the whole file as a `Blob` (rejected as too big over `max_whole` MB). `progress(percent)` is for the
    /// whole-file case.
    #[wasm_bindgen(js_name = streamFile)]
    pub fn stream_file(
        &self,
        from: u32,
        id: String,
        name: String,
        size: String,
        progress: js_sys::Function,
        max_whole: f64,
    ) -> js_sys::Promise {
        let files = self.files.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            files
                .stream(
                    pf_proto::MemberId(from),
                    id,
                    (name, size),
                    progress,
                    (max_whole * 1_048_576.0) as u64,
                )
                .await
                .map_err(|why| JsValue::from_str(why.text()))
        })
    }

    /// Where the user looks (`{url, away, channel, dm, dnd, deafened}`): the notifications follow it.
    #[wasm_bindgen(js_name = notifyView)]
    pub fn notify_view(&self, json: &str) -> Result<(), JsError> {
        self.notify.looking(json)
    }

    /// A change in Notifications (`{t: 'switch', c: {key, on}}`, `level`, `roomLevel`, `mute`).
    #[wasm_bindgen(js_name = notifyChange)]
    pub fn notify_change(&self, json: &str) -> Result<(), JsError> {
        self.notify.change(json)
    }

    /// The Saved list as JSON.
    #[wasm_bindgen(js_name = savedList)]
    #[must_use]
    pub fn saved_list(&self) -> String {
        crate::notify::saved_list()
    }

    /// Saves (`true`) or unsaves a message, given as a Saved row's JSON; throws when the list is full.
    #[wasm_bindgen(js_name = savedToggle)]
    pub fn saved_toggle(&self, json: &str) -> Result<bool, JsError> {
        crate::notify::saved_toggle(json)
    }

    /// Removes a message from Saved.
    #[wasm_bindgen(js_name = savedRemove)]
    pub fn saved_remove(&self, room: &str, channel: &str, id: u32) {
        crate::notify::saved_remove(room, channel, id);
    }

    /// A reminder for a Saved row: `none`, `inAnHour`, `inThreeHours` or `tomorrow`.
    #[wasm_bindgen(js_name = savedRemind)]
    pub fn saved_remind(&self, room: &str, channel: &str, id: u32, when: &str) -> Result<(), JsError> {
        crate::notify::saved_remind(room, channel, id, when)
    }

    /// The reminders that are due now (each once), as JSON.
    #[wasm_bindgen(js_name = savedDue)]
    #[must_use]
    pub fn saved_due(&self) -> String {
        crate::notify::saved_due()
    }

    /// One ask of the direct message inbox (#625), as `{t, c}`: `open`, `key`, `look`, `send`, `close`, `block`,
    /// `unblock`, `off`, `reload`. Its answer (a key, or "true" for a message taken), if it has one.
    pub fn inbox(&self, json: &str) -> Result<Option<String>, JsError> {
        self.inbox.ask(json)
    }

    /// Sends one command, in its serde form (`{t: 'sendChat', c: {channel, text}}`); a malformed one throws.
    pub fn send(&self, json: &str) -> Result<(), JsError> {
        let c: Command = serde_json::from_str(json).map_err(|e| JsError::new(&e.to_string()))?;
        self.commands.send(c).map_err(|_| JsError::new("the core stopped"))
    }

    /// Sends one account command, in its serde form (`{t: 'discordStart', c: {link: false, web: true}}`); a malformed one
    /// throws.
    pub fn account(&self, json: &str) -> Result<(), JsError> {
        let c: AccountCommand = serde_json::from_str(json).map_err(|e| JsError::new(&e.to_string()))?;
        self.account.send(c).map_err(|_| JsError::new("the account stopped"))
    }
}

use crate::inbox::Lites;

/// Takes a background room's roster off the list when its session is dropped.
struct Listed(Lites, String);

impl Drop for Listed {
    fn drop(&mut self) {
        self.0.borrow_mut().remove(&self.1);
    }
}

/// One saved room kept live in the background; `leave()` ends it (dropping it does too).
#[wasm_bindgen]
pub struct Lite {
    commands: mpsc::UnboundedSender<Command>,
    /// What Mark as read sends as of the last update: every channel and conversation with unread.
    reads: std::rc::Rc<std::cell::RefCell<Vec<Command>>>,
    /// What the core hands to the calls and files: nothing reads them here, and they must stay open.
    _hold: Box<dyn std::any::Any>,
}

#[wasm_bindgen]
impl Lite {
    /// Leaves the room.
    pub fn leave(&self) {
        let _ = self.commands.send(Command::Leave);
    }

    /// Sends it a command, as the page's `send` does.
    pub fn send(&self, command: &str) -> Result<(), JsError> {
        let c: Command = serde_json::from_str(command).map_err(|e| JsError::new(&e.to_string()))?;
        let _ = self.commands.send(c);
        Ok(())
    }

    /// Marks every channel and conversation with unread read (the rail's Mark as read for a room in the background).
    #[wasm_bindgen(js_name = markRead)]
    pub fn mark_read(&self) {
        for c in self.reads.borrow().iter() {
            let _ = self.commands.send(c.clone());
        }
    }
}

/// Saved mixer scenes as pf-core keeps them (`localStorage.scenes`, today's shapes): the good ones of `text`, as JSON.
/// A scene that doesn't pass (no uuid, name or input, past 12) is left out, so a save that comes back unchanged failed.
#[wasm_bindgen(js_name = scenesFrom)]
#[allow(clippy::needless_pass_by_value)] // wasm-bindgen hands over an owned string
#[must_use]
pub fn scenes_from(text: Option<String>) -> String {
    pf_core::presets::Json::Arr(pf_core::presets::scenes_from(text.as_deref())).stringify()
}

/// How many of Your rooms are kept, newest first.
#[wasm_bindgen(js_name = roomsMax)]
#[must_use]
pub fn rooms_max() -> usize {
    pf_core::ROOMS_MAX
}

/// What to say about the rooms that went (their addresses), if any (pf-core's `rooms_cut`).
#[wasm_bindgen(js_name = roomsCut)]
#[allow(clippy::needless_pass_by_value)] // wasm-bindgen hands over owned strings
#[must_use]
pub fn rooms_cut(gone: Vec<String>) -> Option<String> {
    pf_core::rooms_cut(&gone)
}

/// An invite link, or text with one in it, as `{room, password, code}` (pf-core's `invite`); undefined when it isn't one.
#[wasm_bindgen(js_name = inviteOf)]
#[must_use]
pub fn invite_of(text: &str) -> Option<String> {
    serde_json::to_string(&pf_core::invite::invite_of(text)?).ok()
}

/// The invite link that carries the password, for a room that makes no one-time ones.
#[wasm_bindgen(js_name = inviteLink)]
#[must_use]
pub fn invite_link(origin: &str, room: &str, password: &str) -> String {
    pf_core::invite::invite_link(origin, room, password)
}

/// A file's 📎 line as every app writes it (`📎 name (size)`): a DM's small GIF goes with it.
#[wasm_bindgen(js_name = fileLine)]
#[must_use]
pub fn file_line(name: &str, size: f64) -> String {
    let m = pf_core::chat::files::message(name, size as u64, "");
    m.lines().next().unwrap_or_default().to_owned()
}

/// How a shared file plays in its card: "audio", "video" or "" (a plain file).
/// Whether a notice is about something failing (desktop's rule): it stays until closed; news fades.
#[wasm_bindgen(js_name = noticeIsError)]
#[must_use]
pub fn notice_is_error(text: &str) -> bool {
    pf_core::notice::tone(text) == pf_core::notice::Tone::Error
}

#[wasm_bindgen(js_name = fileKind)]
#[must_use]
pub fn file_kind(name: &str) -> String {
    use pf_core::chat::files::{is_audio, is_video};
    (if is_audio(name) {
        "audio"
    } else if is_video(name) {
        "video"
    } else {
        ""
    })
    .to_owned()
}

/// The Room box's WebSocket address on this page's server, or why it can't be joined (thrown, in today's words).
#[wasm_bindgen(js_name = roomUrl)]
pub fn room_url(origin: &str, typed: &str) -> Result<String, JsError> {
    crate::address::room_url(origin, typed).map_err(JsError::new)
}
