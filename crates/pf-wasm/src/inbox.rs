//! The browser's host for pf-core's inbox (#625), as the desktop's `views/inbox.rs`: every room's DMs and roster go in,
//! what is waiting goes out through any connected room, and the page gets one `inbox` view model. The rules are
//! pf-core's; how the browser keeps it is all in [`InboxStore`].

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::time::Duration;

use pf_core::inbox::{Inbox, Send, Target, key_of};
use pf_core::{
    AccountIdentity, AccountVm, ChatVm, Clock as _, Command, Delivery, Identity, MaybeSend, MessageVm, PeopleVm,
    PersonVm, RoomUrl, Storage as _,
};
use pf_proto::{MemberId, Ms};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::browser::{LocalStore, WebClock, WebHttp, tell};

/// How long a refused message waits: past the room's own ration.
const RETRY: Duration = Duration::from_secs(5);
/// How long another tab leaves a message to the one that just sent it (under [`RETRY`]).
const CLAIMED: u64 = 4000;
const CLAIM: &str = "inboxSent:";
const NOT_KEPT: &str = "This browser won't keep your direct messages (its storage is full or off).";

/// The inbox's history in localStorage (`inbox:<user>`). A write that doesn't stick is said, never swallowed: what was
/// waiting would be gone on reload.
#[derive(Clone)]
pub(crate) struct InboxStore {
    cb: js_sys::Function,
    /// The history as this tab last read or wrote it: anything else there is another tab's.
    last: Rc<RefCell<Option<String>>>,
}

impl pf_core::Storage for InboxStore {
    fn get(&self, key: &str) -> Option<String> {
        let v = LocalStore.get(key);
        if key.starts_with("inbox:") {
            self.last.borrow_mut().clone_from(&v);
        }
        v
    }
    fn set(&self, key: &str, value: &str) {
        LocalStore.set(key, value);
        if self.get(key).as_deref() != Some(value) {
            tell(&self.cb, "event", &json!({"t": "notice", "c": NOT_KEPT}));
        }
    }
    fn remove(&self, key: &str) {
        LocalStore.remove(key);
    }
    fn keys(&self) -> Vec<String> {
        LocalStore.keys()
    }
}

/// Our own id in rooms (`a:<id>`), with the session it came with.
type Who = Rc<RefCell<Option<(String, String)>>>;

/// The account's identity for the rooms, noting whom each one is for: that's how the inbox knows a room that knows us as
/// whoever is signed in from one still holding the last account.
// shortcut: #1559 keeps this in the account (`account_who`); use that once it's merged
#[derive(Clone)]
pub(crate) struct Identified {
    pub(crate) inner: AccountIdentity<WebHttp, LocalStore, WebClock>,
    pub(crate) who: Who,
}

impl Identity for Identified {
    fn fresh(&self, url: RoomUrl) -> impl Future<Output = Option<String>> + MaybeSend + use<> {
        let session = LocalStore.get("account");
        let (fresh, who) = (self.inner.fresh(url), self.who.clone());
        async move {
            let identity = fresh.await;
            // only while it's still the session that asked
            if let Some(w) = identity.as_deref().and_then(who_of)
                && let Some(session) = session
                && LocalStore.get("account").as_ref() == Some(&session)
            {
                *who.borrow_mut() = Some((session, w));
            }
            identity
        }
    }
    fn signed_in(&self) -> bool {
        self.inner.signed_in()
    }
    fn owner_keys(&self, url: &RoomUrl) -> Vec<String> {
        self.inner.owner_keys(url)
    }
}

/// Who a signed identity is for, as rooms name them. Not checked: it's our own.
fn who_of(identity: &str) -> Option<String> {
    let body = identity.split('.').next()?.replace('-', "+").replace('_', "/");
    let claims: Value = serde_json::from_str(&web_sys::window()?.atob(&body).ok()?).ok()?;
    Some(format!("a:{}", claims.get("sub")?.as_str()?))
}

/// A connected room: who is there, and where to send through it.
pub(crate) type Room = (watch::Receiver<PeopleVm>, mpsc::UnboundedSender<Command>);
/// The background rooms by URL (also what "Also in" reads).
pub(crate) type Lites = Rc<RefCell<BTreeMap<String, Room>>>;

#[derive(Deserialize)]
#[serde(tag = "t", content = "c", rename_all = "camelCase")]
enum Ask {
    /// Opens (or starts) the conversation with a member of the open room: gives its key.
    Open(MemberId),
    /// That member's key.
    Key(MemberId),
    /// The conversation the page shows, and whether you can see it (it's read then).
    Look {
        key: Option<String>,
        seen: bool,
    },
    /// Writes into a conversation; "true" when it was taken.
    Send {
        key: String,
        text: String,
    },
    Close(String),
    Block {
        key: String,
        name: String,
    },
    Unblock(String),
    Off(bool),
    /// Another tab wrote the history.
    Reload,
    /// "Remove them" after signing out: the history of who was signed in goes. The off switch stays.
    Wipe,
}

struct State {
    core: Inbox<InboxStore>,
    owner: String,
    /// The last account signed in here, for "Remove them".
    was: String,
    /// (room URL, member) -> (key, name), from each roster seen: a room's DMs name members by id.
    seen: BTreeMap<(String, MemberId), (String, String)>,
    open: Option<String>,
    looking: bool,
    /// The view model last told.
    told: String,
}

#[derive(Clone)]
pub(crate) struct Host {
    s: Rc<RefCell<State>>,
    st: InboxStore,
    cb: js_sys::Function,
    /// Our own server: only its rooms' accounts are believed.
    origin: Rc<str>,
    account: watch::Receiver<AccountVm>,
    who: Who,
    /// The open room: its roster, chat as the core has it, and commands.
    main: Room,
    chat: watch::Receiver<ChatVm>,
    /// The chat the page and the notifications get: without what's blocked or off.
    shown: Rc<watch::Sender<ChatVm>>,
    lites: Lites,
    notify: crate::notify::Host,
}

/// The room's name in a key, as the desktop's `room_id`.
fn room_id(url: &str) -> &str {
    url.rsplit_once("/room/").map_or(url, |(_, r)| r)
}

impl Host {
    #[allow(clippy::too_many_arguments)] // the app's parts, once
    pub(crate) fn new(
        cb: js_sys::Function,
        origin: &str,
        account: watch::Receiver<AccountVm>,
        who: Who,
        main: Room,
        chat: watch::Receiver<ChatVm>,
        lites: Lites,
        notify: crate::notify::Host,
        shown: watch::Sender<ChatVm>,
    ) -> Host {
        let st = InboxStore {
            cb: cb.clone(),
            last: Rc::default(),
        };
        let host = Host {
            s: Rc::new(RefCell::new(State {
                core: Inbox::new(st.clone()),
                owner: String::new(),
                was: String::new(),
                seen: BTreeMap::new(),
                open: None,
                looking: false,
                told: String::new(),
            })),
            st,
            cb,
            origin: origin.into(),
            account,
            who,
            main,
            chat,
            shown: Rc::new(shown),
            lites,
            notify,
        };
        // the chat, its roster and whose inbox it is each arrive on their own
        macro_rules! follow {
            ($rx:expr) => {{
                let (h, mut rx) = (host.clone(), $rx);
                spawn_local(async move {
                    while rx.changed().await.is_ok() {
                        rx.borrow_and_update();
                        h.feed();
                    }
                });
            }};
        }
        follow!(host.chat.clone());
        follow!(host.main.0.clone());
        follow!(host.account.clone());
        sweep();
        host.feed();
        host
    }

    /// The inbox is the signed-in user's.
    fn set_owner(&self) {
        let owner = (self.account.borrow().signed_in.as_ref()).map_or_else(String::new, |a| a.user.clone());
        let mut s = self.s.borrow_mut();
        if s.core.set_owner(&owner) {
            if !owner.is_empty() {
                s.was.clone_from(&owner);
            }
            s.owner = owner;
            s.seen.clear();
            s.open = None;
        }
    }

    fn wipe(&self) {
        let key = format!("inbox:{}", self.s.borrow().was);
        let off = (LocalStore
            .get(&key)
            .and_then(|v| serde_json::from_str::<Value>(&v).ok()))
        .is_some_and(|v| v["off"] == true);
        if off {
            LocalStore.set(&key, r#"{"off":true}"#);
        } else {
            LocalStore.remove(&key);
        }
    }

    /// Another tab wrote the history: read it again before acting on ours, or our write would drop what it saved.
    fn sync(&self) {
        let now = LocalStore.get(&format!("inbox:{}", self.s.borrow().owner));
        if now == *self.st.last.borrow() {
            return;
        }
        {
            // shortcut: pf-core can't re-read in place, so a fresh one forgets what's on its way; sending again at once
            // notes it (`claim` stops a second copy). Give `Inbox` a reload if tabs ever need more.
            let mut s = self.s.borrow_mut();
            s.core = Inbox::new(self.st.clone());
            let owner = s.owner.clone();
            s.core.set_owner(&owner);
        }
        self.send_due();
    }

    fn key(&self, url: &str, p: &PersonVm) -> String {
        let ours = pf_core::is_ours(url, &self.origin);
        key_of(room_id(url), ours, p.who.as_deref(), &p.id, &p.name)
    }

    /// Whether the room knows us as this inbox's owner. Else nothing of its goes in, and nothing goes out through it.
    fn owns(&self, url: &str, people: &PeopleVm) -> bool {
        let account = (people.members.iter().find(|p| p.is_me))
            .and_then(|p| p.who.as_deref())
            .filter(|w| w.starts_with("a:"));
        let signed_in = self.account.borrow().signed_in.as_ref().map(|a| a.user.clone());
        let Some(user) = signed_in else {
            return account.is_none();
        };
        match account {
            // the session's own id: the last account's room has another
            Some(a) => (self.who.borrow().as_ref()).is_some_and(|(session, w)| {
                w == a
                    && LocalStore.get("account").as_ref() == Some(session)
                    && LocalStore.get("accountUser").as_ref() == Some(&user)
            }),
            // a hosted room knows nobody's account, and its conversations stay with it
            None => !pf_core::is_ours(url, &self.origin),
        }
    }

    /// Notes who is in `url`. False when its DMs aren't this inbox's.
    fn roster(&self, url: &str, people: &PeopleVm) -> bool {
        if !self.owns(url, people) {
            return false;
        }
        for p in people.members.iter().filter(|p| !p.is_me) {
            let who = (self.key(url, p), p.name.clone());
            self.s.borrow_mut().seen.insert((url.to_owned(), p.id.clone()), who);
        }
        true
    }

    /// A room's live DMs go into the inbox; the blocked ones (all, with DMs off) leave `chat`, so nothing else on the
    /// page sees them either.
    fn take(&self, people: &PeopleVm, chat: &mut ChatVm, commands: &mpsc::UnboundedSender<Command>) {
        // another room's roster (a switch under way): its ids mean nothing for these
        let url = match &people.room {
            Some(u) if chat.room.as_ref() == Some(u) && self.roster(&u.0, people) => u.0.clone(),
            _ => return chat.dms.clear(),
        };
        self.sync();
        chat.dms.retain(|d| {
            let mut s = self.s.borrow_mut();
            let Some((key, name)) = s.seen.get(&(url.clone(), d.with.clone())).cloned() else {
                // nobody we've seen: with DMs off, nothing of theirs shows
                return !s.core.off();
            };
            if s.core.take(&key, &name, &d.messages) {
                let (h, key) = (self.clone(), key.clone());
                spawn_local(async move {
                    WebClock.sleep(RETRY).await;
                    h.sync();
                    h.s.borrow_mut().core.retry(&key);
                    h.flush();
                });
            }
            // on screen: read, here and in the room
            if s.looking && s.open.as_deref() == Some(key.as_str()) {
                s.core.read(&key);
                if d.unread > 0 {
                    let _ = commands.send(Command::ReadDm { with: d.with.clone() });
                }
            }
            !s.core.hidden(&key)
        });
    }

    /// The open room changed.
    pub(crate) fn feed(&self) {
        self.set_owner();
        let people = self.main.0.borrow().clone();
        let mut chat = self.chat.borrow().clone();
        self.take(&people, &mut chat, &self.main.1);
        self.shown.send_if_modified(|v| {
            let new = *v != chat;
            if new {
                *v = chat;
            }
            new
        });
        self.flush();
    }

    /// A background room joins in: what was waiting goes to someone who turns up there, and its DMs are taken in by
    /// the returned call, which strips the blocked ones from the chat.
    pub(crate) fn add_lite(
        &self,
        url: &str,
        people: &watch::Receiver<PeopleVm>,
        commands: &mpsc::UnboundedSender<Command>,
    ) -> impl Fn(&mut ChatVm) + use<> {
        let entry = (people.clone(), commands.clone());
        self.lites.borrow_mut().insert(url.to_owned(), entry);
        let (h, mut changes) = (self.clone(), people.clone());
        spawn_local(async move {
            while changes.changed().await.is_ok() {
                changes.borrow_and_update();
                h.flush();
            }
        });
        let (h, roster, commands) = (self.clone(), people.clone(), commands.clone());
        move |chat| {
            let people = roster.borrow().clone();
            h.set_owner();
            h.take(&people, chat, &commands);
            h.flush();
        }
    }

    /// Every connected room, the open one first.
    fn rooms(&self) -> Vec<(PeopleVm, mpsc::UnboundedSender<Command>)> {
        let mut all = vec![(self.main.0.borrow().clone(), self.main.1.clone())];
        all.extend((self.lites.borrow().values()).map(|(p, c)| (p.borrow().clone(), c.clone())));
        all
    }

    /// Sends what was waiting for whoever is reachable now, then tells the page.
    pub(crate) fn flush(&self) {
        self.sync();
        self.send_due();
        self.emit();
    }

    fn send_due(&self) {
        let rooms = self.rooms();
        let mine = (rooms.iter())
            .flat_map(|(p, _)| p.members.iter())
            .find(|p| p.is_me && p.who.as_deref().is_some_and(|w| w.starts_with("a:")))
            .and_then(|p| p.who.clone());
        let mut here: BTreeMap<String, Target> = BTreeMap::new();
        for (people, _) in &rooms {
            let Some(url) = &people.room else { continue };
            if !self.roster(&url.0, people) {
                continue;
            }
            for p in people.members.iter().filter(|p| !p.is_me && !p.ghost) {
                if mine.is_none() || p.who != mine {
                    here.entry(self.key(&url.0, p))
                        .or_insert_with(|| (url.0.clone(), p.id.clone()));
                }
            }
        }
        let due = self.s.borrow_mut().core.due(&here);
        for send in due {
            let room = (rooms.iter()).find(|(p, _)| p.room.as_ref().is_some_and(|u| u.0 == send.session));
            if let Some((_, commands)) = room {
                self.transmit(commands.clone(), send);
            }
        }
    }

    fn transmit(&self, commands: mpsc::UnboundedSender<Command>, send: Send) {
        let go = move |commands: &mpsc::UnboundedSender<Command>, send: Send| {
            let _ = commands.send(Command::SendDm {
                to: send.to,
                text: send.text,
                image: None,
                w: None,
                h: None,
            });
        };
        if claim(&send.session, &send.to, &send.text) {
            return go(&commands, send);
        }
        // another tab has just sent these words: ours only if they are still waiting once it has had its turn
        let h = self.clone();
        spawn_local(async move {
            WebClock.sleep(Duration::from_millis(CLAIMED)).await;
            h.sync();
            // and the room still knows us as who wrote it
            let ours = (h.rooms().iter())
                .any(|(p, _)| p.room.as_ref().is_some_and(|u| u.0 == send.session) && h.owns(&send.session, p));
            let waiting = {
                let s = h.s.borrow();
                let words = |k: &str| {
                    s.core
                        .conv(k)
                        .is_some_and(|c| c.lines.iter().any(|l| l.waiting && l.text == send.text))
                };
                s.core.list().iter().any(|(k, _)| words(k))
            };
            if ours && waiting && claim(&send.session, &send.to, &send.text) {
                go(&commands, send);
            }
        });
    }

    fn emit(&self) {
        let v = self.vm();
        let unread = v["unread"].as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
        let text = v.to_string();
        if self.s.borrow().told == text {
            return;
        }
        self.s.borrow_mut().told = text;
        self.notify.set_dms(unread);
        tell(&self.cb, "inbox", &v);
    }

    fn vm(&self) -> Value {
        let people = self.main.0.borrow();
        let s = self.s.borrow();
        let url = people.room.as_ref().map_or("", |u| u.0.as_str());
        let ours = self.owns(url, &people);
        let person = |key: &str| (people.members.iter()).find(|p| ours && !p.is_me && self.key(url, p) == key);
        let convs: Vec<Value> = (s.core.list().into_iter())
            .map(|(k, c)| json!({"key": k, "name": c.name, "unread": c.unread, "member": person(k).map(|p| &p.id)}))
            .collect();
        let blocked: Vec<Value> = (s.core.blocked().iter())
            .map(|(k, name)| json!({"key": k, "name": name}))
            .collect();
        let open = s.open.as_deref().filter(|k| !s.core.hidden(k));
        let thread = open.and_then(|k| {
            let c = s.core.conv(k)?;
            let me = people.members.iter().find(|p| p.is_me).map_or("You", |p| &p.name);
            let messages: Vec<Value> = (c.lines.iter())
                .map(|l| {
                    let m = MessageVm {
                        key: format!("dm-{}", l.id),
                        id: None,
                        from: None,
                        name: if l.mine { me.to_owned() } else { c.name.clone() },
                        text: l.text.clone(),
                        ts: Ms(l.ts),
                        mine: l.mine,
                        edited: false,
                        delivery: Delivery::Sent,
                        pinned: false,
                        reply: None,
                        image: l.image.clone(),
                        poll: None,
                        reactions: Vec::new(),
                        fwd: None,
                        mentions_me: false,
                        file: None,
                        riff: None,
                        system: false,
                    };
                    let mut v = serde_json::to_value(&m).unwrap_or_default();
                    v["waiting"] = l.waiting.into();
                    v["pictured"] = l.pictured.into();
                    v
                })
                .collect();
            let member = person(k).filter(|p| !p.ghost).map(|p| &p.id);
            Some(json!({"key": k, "name": c.name, "member": member, "messages": messages}))
        });
        json!({"off": s.core.off(), "unread": s.core.unread(), "convs": convs, "blocked": blocked, "thread": thread})
    }

    /// One of the page's asks, as `{t, c}`.
    pub(crate) fn ask(&self, json: &str) -> Result<Option<String>, JsError> {
        let ask: Ask = serde_json::from_str(json).map_err(|e| JsError::new(&e.to_string()))?;
        self.set_owner();
        self.sync();
        let person = |id: &MemberId| {
            let people = self.main.0.borrow();
            let url = &people.room.as_ref()?.0;
            if !self.owns(url, &people) {
                return None;
            }
            let p = people.members.iter().find(|p| &p.id == id && !p.is_me)?;
            Some((self.key(url, p), p.name.clone()))
        };
        let mut out = None;
        match ask {
            Ask::Key(id) => return Ok(person(&id).map(|(k, _)| k)),
            Ask::Open(id) => {
                let url = self.main.0.borrow().room.as_ref().map(|u| u.0.clone());
                let mut s = self.s.borrow_mut();
                // someone who just left (a click on their notification): as they were seen
                let found = person(&id).or_else(|| s.seen.get(&(url?, id.clone())).cloned());
                if let Some((key, name)) = found {
                    s.core.open(&key, &name);
                    out = Some(key);
                }
            }
            Ask::Look { key, seen } => {
                {
                    let mut s = self.s.borrow_mut();
                    (s.open, s.looking) = (key.clone(), seen);
                    if seen && let Some(k) = &key {
                        s.core.read(k);
                    }
                }
                if seen {
                    self.feed(); // the room's own count too
                    return Ok(None);
                }
            }
            Ask::Send { key, text } => {
                let taken = (self.s.borrow_mut().core).queue(&key, &text, js_sys::Date::now() as u64);
                out = taken.then(|| "true".to_owned());
            }
            Ask::Close(key) => self.s.borrow_mut().core.close(&key),
            Ask::Block { key, name } => self.s.borrow_mut().core.block(&key, &name),
            Ask::Unblock(key) => self.s.borrow_mut().core.unblock(&key),
            Ask::Off(off) => self.s.borrow_mut().core.set_off(off),
            Ask::Reload => {} // `sync` above read it
            Ask::Wipe => self.wipe(),
        }
        self.flush();
        Ok(out)
    }
}

/// Takes the send of `text` to `to`, unless this or another tab just did. The mark holds a hash, never the words, and
/// goes once the other tabs have had their turn.
fn claim(room: &str, to: &MemberId, text: &str) -> bool {
    let key = format!("{CLAIM}{room}:{}", to.0);
    let now = js_sys::Date::now() as u64;
    let mut hash = DefaultHasher::new();
    text.hash(&mut hash);
    let words = format!("{:x}", hash.finish());
    let taken = LocalStore.get(&key).is_some_and(|v| {
        v.split_once(' ')
            .is_some_and(|(t, w)| w == words && now.saturating_sub(t.parse().unwrap_or(0)) < CLAIMED)
    });
    if !taken {
        let mark = format!("{now} {words}");
        LocalStore.set(&key, &mark);
        spawn_local(async move {
            WebClock.sleep(Duration::from_millis(CLAIMED)).await;
            if LocalStore.get(&key).as_ref() == Some(&mark) {
                LocalStore.remove(&key);
            }
        });
    }
    !taken
}

/// Marks left by a tab that closed before its turn was over.
fn sweep() {
    let now = js_sys::Date::now() as u64;
    for key in LocalStore.keys().into_iter().filter(|k| k.starts_with(CLAIM)) {
        let at = LocalStore
            .get(&key)
            .and_then(|v| v.split(' ').next()?.parse::<u64>().ok());
        if at.is_none_or(|t| now.saturating_sub(t) >= CLAIMED) {
            LocalStore.remove(&key);
        }
    }
}
