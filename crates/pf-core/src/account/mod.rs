//! Accounts (optional) and settings sync (accounts.md, parity.md "Accounts and sync"): sign-in, sign-up, recovery,
//! sessions and devices, Sign in with Discord, the synced settings with their secrets sealed on the device, and the
//! signed identities rooms check. Its own task beside the `Store`, which it reaches only through [`AccountIdentity`]
//! (the [`Identity`] the `Store` asks on every connect). Guests never need it.

mod api;
mod dms;
mod flows;
mod kept;
mod owner;
mod person;
pub(crate) mod seal;
mod sync;

pub use kept::{ROOMS_GONE_MAX, ROOMS_MAX, rooms_cut};
pub use owner::is_ours;

pub(crate) use sync::{as_kept, sync_hash};

use std::collections::VecDeque;
use std::time::Duration;

use base64::Engine as _;
use pf_proto::{IdentityAnswer, Ms, SettingsAnswer};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{mpsc, watch};

use crate::platform::BoxFuture;
use crate::vm::Revised;
use crate::{Clock, Http, Identity, MaybeSend, RoomUrl, Storage};
use api::{Api, Fail};
pub(crate) use person::one_per_person;
use sync::Stamps;

/// Every 2 s a scan stamps what changed; what waited goes up at the next one.
const TICK: Duration = Duration::from_secs(2);
/// A send that failed waits this many ticks (30 s).
const RETRY_TICKS: u32 = 15;
/// The launch's sync: past this the app joins anyway and nothing is applied (the next launch brings it).
const LAUNCH: Duration = Duration::from_secs(5);
/// A join waits this long for an identity, then goes on as a guest.
const IDENTITY_WAIT: Duration = Duration::from_secs(1);

/// What the UI asks of the account (ADR-026). Questions the account asks come as [`AccountEvent`]s and are answered with
/// the matching command.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "t", content = "c", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AccountCommand {
    SignIn {
        user: String,
        password: String,
    },
    SignUp {
        user: String,
        password: String,
    },
    /// Forgot your password?: the recovery code sets a new password.
    Recover {
        user: String,
        code: String,
        password: String,
    },
    /// The answer to [`AccountEvent::AskAddRooms`].
    AddRooms(bool),
    /// Sign out here, or on every device.
    SignOut {
        everywhere: bool,
    },
    /// The answer to [`AccountEvent::AskRemoveSecrets`].
    RemoveSecrets(bool),
    /// The answer to [`AccountEvent::AskSignOutUnsaved`]: sign out although they're lost.
    SignOutUnsaved(bool),
    /// The answer to [`AccountEvent::AskPasswordDms`]: change it although messages only on the account go.
    PasswordAnyway(bool),
    /// Sign out one device from the list (this one: as [`AccountCommand::SignOut`]).
    SignOutDevice(String),
    /// Load the devices list, how the account signs in, and Server access.
    Devices,
    /// A new password (`current` empty for a Discord-only account's first one).
    ChangePassword {
        current: String,
        next: String,
    },
    /// A new recovery code (the old one stops working).
    NewRecoveryCode {
        password: String,
    },
    /// A device without the sync key: the account's password, or a Discord-only account's passphrase.
    Unlock(String),
    /// Server access (private server): add or remove a Discord username.
    AccessAdd(String),
    AccessRemove(String),
    /// Sign in with Discord, or link it (`link`) to this account. `web`: the page goes to Discord and back.
    DiscordStart {
        link: bool,
        web: bool,
    },
    /// Desktop: the code the browser showed, typed or from the `pingfloyd://` link.
    DiscordCode(String),
    /// Web, back from Discord: the flow this page started (its proof is in the browser's cookie).
    DiscordResume(String),
    DiscordCancel,
    DiscordUnlink,
    /// The app is back in front: look for invites (#548), at most every [`LOOK_EVERY`].
    LookForInvites,
    /// Invites to `room` were answered (accepted, declined, or their sender blocked: `by`): they stop waiting.
    AnswerInvite {
        room: String,
        #[serde(default)]
        by: Option<String>,
    },
}

/// An invite left while this account was away (#548), always to a room on this app's own server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaitingInvite {
    pub room: String,
    /// Who sent it (`a:<id>`), for Block, and the name they had then.
    pub by: String,
    pub name: String,
}

const LOOK_EVERY: u64 = 60_000;

/// One-off things for the UI.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "t", content = "c", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AccountEvent {
    /// The form's error line.
    Error(String),
    /// "Add this device's rooms and admin keys to this account? If not, they stay on this device only."
    AskAddRooms,
    /// "Also remove your rooms, admin keys and jam key from this device?" `some_stay`: add "Rooms and admin keys only on
    /// this device stay, so you don't lose admin."
    /// `dms`: this device's direct messages go too; `dms_lost`: how many of them are nowhere else.
    AskRemoveSecrets {
        some_stay: bool,
        dms: bool,
        dms_lost: usize,
    },
    /// "The racks you saved haven't reached your account. Sign out and lose that save?"
    AskSignOutUnsaved,
    /// "Your direct messages couldn't be fetched from your account. …": change the password although some may be lost?
    AskPasswordDms,
    /// Direct messages came from the account: the inbox takes them in.
    DmsArrived,
    /// Some on the account can't be read by this app (a newer one's, or damaged): left alone, said once.
    DmsUnreadable,
    /// The recovery code: show it once (monospace, Copy, I saved it). `reload`: settings came from the account too, so
    /// after I saved it do what `SettingsChanged` says (today's reload waits for the code).
    Recovery { code: String, reload: bool },
    /// Invites that waited for this account: at launch, a sign-in, and when the app comes back.
    Invites(Vec<WaitingInvite>),
    /// Settings came from the account: read them again and rejoin (today's reload).
    SettingsChanged,
    /// A sync changed the saved scenes or strip presets: the mixer reads them again.
    ListsChanged,
    /// A sync dropped rooms because Your rooms was full, or the account has no room for some: the words, naming them.
    RoomsCut(String),
    /// A sign-out you asked for is done: the join screen, nothing auto-joins.
    SignedOut,
    /// Discord's page: desktop opens it in the browser and waits for the code; web goes there (keeping `flow` for
    /// [`AccountCommand::DiscordResume`]).
    OpenDiscord { url: String, flow: String },
    /// "That code doesn't match. Check the one in your browser."
    DiscordWrongCode,
    /// A private server refused this Discord user: "You're not on this server's list. Ask an admin to add <name>".
    NotListed(String),
    /// "Signed in with Discord as <name>", "Discord linked: <name>", "Password saved. …".
    Toast(String),
}

/// A signed-in device in the devices list.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceVm {
    pub id: String,
    pub label: String,
    pub current: bool,
    pub last: Ms,
}

/// Server access (private server): the built-in names and the ones added in the app.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessVm {
    pub built_in: Vec<String>,
    /// Name and who added it.
    pub added: Vec<(String, Option<String>)>,
}

/// Signed in.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedInVm {
    pub user: String,
    /// Discord is linked (the mark by your name, Unlink).
    pub discord: bool,
    /// Has a password; `None` until the devices list says (Set a password, Unlink).
    pub pass: Option<bool>,
    /// No sync key here (signed in with Discord): rooms, admin keys and the jam key stay on this device until Unlock.
    pub keyless: bool,
    pub devices: Vec<DeviceVm>,
    pub access: Option<AccessVm>,
    /// A private server wants "Sign in with Discord again to confirm your access".
    pub relink: bool,
    /// Settings the account had no room for (skipped by the server).
    pub full: Vec<String>,
    /// Where the direct message history stands between your devices.
    pub dms: DmSync,
}

/// The direct message history on the account (#625).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DmSync {
    /// Not synced yet this run, or the server doesn't keep it.
    #[default]
    Not,
    Synced,
    /// Synced, but some of the oldest messages are only on this device: the account has no room for them.
    Full,
    /// The server refused for now (too many today, or no room at all): new ones wait on this device.
    Busy,
}

/// The account as the UI draws it.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_excessive_bools)] // the account's flags, as the UI draws them
pub struct AccountVm {
    pub revision: u64,
    /// The launch's sync is done (or gave up): the app may join now.
    pub ready: bool,
    pub signed_in: Option<SignedInVm>,
    /// The server has Sign in with Discord (else every Discord button hides).
    pub discord_on: bool,
    /// A private server: the join card leads with Sign in with Discord.
    pub private: bool,
    /// Waiting for Discord in the browser: the calm card with Cancel.
    pub discord_waiting: bool,
    /// An action is running.
    pub busy: bool,
}

impl Revised for AccountVm {
    fn revision_mut(&mut self) -> &mut u64 {
        &mut self.revision
    }
}

/// The UI's end of the account task.
pub struct AccountCore {
    pub commands: mpsc::UnboundedSender<AccountCommand>,
    pub vm: watch::Receiver<AccountVm>,
    pub events: mpsc::UnboundedReceiver<AccountEvent>,
}

/// Makes the account task. `server`: the room server's origin (`wss://ping.shittydev.com`, or `http(s)`); `device`: this
/// device's label in the devices list ("Mac app", "Windows browser"). Give the [`AccountIdentity`] to the `Store`
/// (`spawn_with`) and spawn the future; the app joins once `AccountVm.ready`.
pub fn spawn_account<H: Http, St: Storage, C: Clock>(
    server: &str,
    device: &str,
    http: H,
    storage: St,
    clock: C,
) -> (
    AccountCore,
    AccountIdentity<H, St, C>,
    impl Future<Output = ()> + MaybeSend + use<H, St, C>,
) {
    let base = format!("{}/account", { http_url(server.trim_end_matches('/')) });
    let api = Api {
        http,
        st: storage,
        base,
    };
    let (commands, cmds) = mpsc::unbounded_channel();
    let (vm_tx, vm) = watch::channel(AccountVm::default());
    let (events_tx, events) = mpsc::unbounded_channel();
    let (relink_tx, relink) = mpsc::unbounded_channel();
    let identity = AccountIdentity {
        api: api.clone(),
        clock: clock.clone(),
        relink: relink_tx,
    };
    let timer = Box::pin(clock.sleep(TICK));
    let account = Account {
        stamps: sync::stamps_of(api.st.get("accountSync").as_deref()),
        api,
        clock,
        device: device.to_owned(),
        cmds,
        later: VecDeque::new(),
        relink,
        vm: AccountVm::default(),
        vm_tx,
        events: events_tx,
        wait: 0,
        flow: None,
        dms: dms::Dms::default(),
        timer,
        looking: None,
        looked: 0,
        answered: Vec::new(),
        telling: 0,
    };
    (AccountCore { commands, vm, events }, identity, account.run())
}

/// A room's signed identity from the account (#541), for the `Store`: proves the account to that room's origin only,
/// never sending the session token there. A guest, or no answer within 1 s, joins as a guest.
/// shortcut: no per-origin cache (today keeps one until 5 minutes before it runs out); every connect asks once, rationed
/// 60 a minute per address by the server. Cache it if reconnect storms ever hit that ration.
#[derive(Clone)]
pub struct AccountIdentity<H, St, C> {
    api: Api<H, St>,
    clock: C,
    /// `Some(relink)` with each identity; `None`: the session is gone (a 401).
    relink: mpsc::UnboundedSender<Option<bool>>,
}

impl<H: Http, St: Storage, C: Clock> Identity for AccountIdentity<H, St, C> {
    fn fresh(&self, url: RoomUrl) -> impl Future<Output = Option<String>> + MaybeSend + use<H, St, C> {
        let (api, clock, relink) = (self.api.clone(), self.clock.clone(), self.relink.clone());
        async move {
            let token = api.st.get("account")?;
            let aud = origin(&url.0)?;
            let out: IdentityAnswer = match tokio::select! {
                r = api.call("identity", json!({ "aud": aud })) => Some(r),
                () = clock.sleep(IDENTITY_WAIT) => None,
            }? {
                Ok(out) => out,
                Err(Fail::SignedOut(_)) => {
                    // the account task forgets the session (it may have ended with the app: nothing to tell then)
                    let _ = relink.send(None);
                    return None;
                }
                Err(_) => return None,
            };
            let _ = relink.send(Some(out.relink == Some(true)));
            // before the room hears it, and only while it's still this session's
            if let Some(who) = who_of(&out.identity)
                && api.st.get("account").as_deref() == Some(&token)
            {
                api.st.set("accountWho", &format!("{} {who}", sync::sync_hash(&token)));
            }
            Some(out.identity)
        }
    }

    fn signed_in(&self) -> bool {
        self.api.st.get("account").is_some()
    }

    fn owner_keys(&self, url: &RoomUrl) -> Vec<String> {
        owner::keys(&self.api.st, &url.0, &self.api.base)
    }
}

/// Who a signed identity is for, as rooms name them (`a:<id>`). Not checked: it's our own.
pub(crate) fn who_of(identity: &str) -> Option<String> {
    let body = seal::B64.decode(identity.split('.').next()?).ok()?;
    let claims: serde_json::Value = serde_json::from_slice(&body).ok()?;
    Some(format!("a:{}", claims.get("sub")?.as_str()?))
}

/// `user`'s id in rooms (`a:<id>`), if they are who is signed in here now and a room was joined as them. Tied to the
/// session, so it's never the last person's.
pub fn account_who<St: Storage>(st: &St, user: &str) -> Option<String> {
    let (token, kept) = (st.get("account")?, st.get("accountWho")?);
    let (of, who) = kept.split_once(' ')?;
    (st.get("accountUser")? == user && of == sync::sync_hash(&token)).then(|| who.to_owned())
}

/// A socket's address as the HTTP one beside it (`wss://h` → `https://h`); any other URL as it is.
#[must_use]
pub fn http_url(url: &str) -> String {
    url.strip_prefix("ws")
        .map_or_else(|| url.to_owned(), |rest| format!("http{rest}"))
}

/// A URL's origin as a browser gives it: scheme, host and a port that isn't the scheme's default.
fn origin(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    matches!(u.scheme(), "ws" | "wss" | "http" | "https").then(|| u.origin().ascii_serialization())
}

type Sleep = BoxFuture<()>;

/// The one owner of the account's state.
struct Account<H, St, C> {
    api: Api<H, St>,
    clock: C,
    device: String,
    cmds: mpsc::UnboundedReceiver<AccountCommand>,
    /// Commands that came while an action waited for an answer: run next.
    later: VecDeque<AccountCommand>,
    relink: mpsc::UnboundedReceiver<Option<bool>>,
    vm: AccountVm,
    vm_tx: watch::Sender<AccountVm>,
    events: mpsc::UnboundedSender<AccountEvent>,
    stamps: Stamps,
    /// Ticks to wait after a failed send before trying again.
    wait: u32,
    /// A Discord sign-in waiting for its code.
    flow: Option<String>,
    dms: dms::Dms,
    timer: Sleep,
    /// Asking for waiting invites, beside the commands: a slow server mustn't hold them up.
    looking: Option<BoxFuture<Option<Vec<WaitingInvite>>>>,
    looked: u64,
    /// Answered here, not yet told: kept until the server heard it.
    answered: Vec<serde_json::Value>,
    telling: usize,
}

impl<H: Http, St: Storage, C: Clock> Account<H, St, C> {
    async fn run(mut self) {
        self.paint();
        let deadline = self.clock.sleep(LAUNCH);
        // past 5 s the app is in use: the launch stops, and the newer values wait for the next one
        tokio::select! {
            () = self.launch() => {}
            () = deadline => {}
        }
        self.paint();
        self.vm.ready = true;
        self.publish();
        // asked beside the commands: a slow server mustn't hold up Sign in
        let discord = self.api.discord_on();
        tokio::pin!(discord);
        let mut asked = false;
        self.look();
        loop {
            let cmd = if let Some(c) = self.later.pop_front() {
                c
            } else {
                tokio::select! {
                    c = self.cmds.recv() => match c {
                        Some(c) => c,
                        None => break,
                    },
                    Some(r) = self.relink.recv() => {
                        match (r, &mut self.vm.signed_in) {
                            (Some(r), Some(s)) => s.relink = r,
                            (None, Some(_)) => {
                                self.forget();
                                self.event(AccountEvent::Error("Signed out. Sign in again.".into()));
                            }
                            (_, None) => {}
                        }
                        self.publish();
                        continue;
                    }
                    on = &mut discord, if !asked => {
                        asked = true;
                        if let Some(on) = on {
                            self.vm.discord_on = on.on;
                            self.vm.private = on.private;
                            self.publish();
                        }
                        continue;
                    }
                    found = async {
                        match &mut self.looking {
                            Some(l) => l.await,
                            None => std::future::pending().await,
                        }
                    } => {
                        self.looking = None;
                        self.found(found);
                        continue;
                    }
                    () = &mut self.timer => {
                        self.timer = Box::pin(self.clock.sleep(TICK));
                        self.tick().await;
                        self.publish();
                        continue;
                    }
                }
            };
            match cmd {
                AccountCommand::LookForInvites => {
                    if self.clock.now_ms().saturating_sub(self.looked) >= LOOK_EVERY {
                        self.look();
                    }
                    continue;
                }
                AccountCommand::AnswerInvite { room, by } => {
                    self.answered.push(json!({ "room": room, "by": by }));
                    self.look();
                    continue;
                }
                _ => {}
            }
            let was = self.api.st.get("account");
            self.vm.busy = true;
            self.publish();
            self.command(cmd).await;
            if self.api.st.get("account") != was {
                self.answered.clear(); // someone else's
                self.look();
            }
            self.vm.busy = false;
            self.paint();
            self.publish();
        }
    }

    /// Asks for the invites that wait, telling which were answered. An older server has none: nothing happens.
    fn look(&mut self) {
        self.looking = None;
        if self.api.st.get("account").is_none() {
            return;
        }
        self.looked = self.clock.now_ms();
        self.telling = self.answered.len();
        let ask = self
            .api
            .call::<api::Waiting>("invites", json!({ "answered": self.answered }));
        self.looking = Some(Box::pin(async move { ask.await.ok().map(|w| w.invites) }));
    }

    fn found(&mut self, found: Option<Vec<WaitingInvite>>) {
        let Some(mut invites) = found else { return };
        self.answered.drain(..self.telling.min(self.answered.len()));
        // a room's name only: an address would point the app at someone's own server
        invites.retain(|i| crate::invite::is_name(&i.room) && i.by.starts_with("a:"));
        if !invites.is_empty() && self.api.st.get("account").is_some() {
            self.event(AccountEvent::Invites(invites));
        }
    }

    fn publish(&self) {
        let cur = &self.vm;
        self.vm_tx.send_if_modified(|old| {
            let mut next = cur.clone();
            next.revision = old.revision;
            if next == *old {
                return false;
            }
            next.revision += 1;
            *old = next;
            true
        });
    }

    fn event(&self, e: AccountEvent) {
        // the UI may have dropped its end; nothing to tell then
        let _ = self.events.send(e);
    }

    /// The parts of the view model that come from the device's own keys.
    fn paint(&mut self) {
        let signed = self.api.st.get("account").is_some();
        if !signed {
            self.vm.signed_in = None;
            return;
        }
        let keyless = self.api.st.get("accountKey").is_none();
        let s = self.vm.signed_in.get_or_insert_with(SignedInVm::default);
        s.keyless = keyless;
        // offline at launch, `refresh` never says who this is: their messages must not go with a signed-out inbox's
        if s.user.is_empty() {
            s.user = self.api.st.get("accountUser").unwrap_or_default();
        }
    }

    fn save_stamps(&self) {
        if self.api.st.get("account").is_some() {
            self.api.st.set("accountSync", &sync::stamps_text(&self.stamps));
        }
    }

    /// Every 2 s while signed in: send what waited since the last scan, then stamp what changed since.
    async fn tick(&mut self) {
        if self.api.st.get("account").is_none() {
            return;
        }
        // some of it can't be read: nothing goes up or is merged until it can
        if self.api.st.unsure() {
            if self.api.st.get("racksSaving").is_some_and(|s| !sync::racks_settled(&s)) {
                self.racks_said("A settings file can't be read.");
            }
            if self.api.st.get("racksPull").is_some() {
                self.api.st.remove("racksPull");
                self.event(AccountEvent::ListsChanged);
            }
            return;
        }
        // kept until now: past a sign-in's own toast, and the reload the web app does after it
        if let Some(said) = self.api.st.get("roomsCut") {
            self.api.st.remove("roomsCut");
            self.event(AccountEvent::RoomsCut(said));
        }
        let waited = self.stamps.values().any(|s| s.up);
        if self.wait > 0 {
            self.wait -= 1;
        } else if waited && let Some(doc) = self.push().await {
            self.take(&doc);
        }
        // the racks panel was opened
        if self.api.st.get("racksPull").is_some() {
            if let Ok(a) = self.settings(json!({})).await {
                self.take(&a.settings);
            }
            // answered or failed (offline): the mixer lets saving go again
            self.api.st.remove("racksPull");
            self.event(AccountEvent::ListsChanged);
        }
        if sync::scan(&self.api.st, &mut self.stamps, self.clock.now_ms()) {
            self.save_stamps();
        }
        self.settle_racks();
        self.dms_tick().await;
    }

    /// Waits for the UI's answer to a question; other commands meanwhile run after this action.
    async fn ask(&mut self, q: AccountEvent) -> bool {
        self.event(q);
        self.publish();
        loop {
            match self.cmds.recv().await {
                Some(
                    AccountCommand::AddRooms(yes)
                    | AccountCommand::RemoveSecrets(yes)
                    | AccountCommand::SignOutUnsaved(yes)
                    | AccountCommand::PasswordAnyway(yes),
                ) => return yes,
                Some(c) => self.later.push_back(c),
                None => return false,
            }
        }
    }

    /// Forgets the session here: a 401, a stale key, or a sign-out. Settings stay.
    fn forget(&mut self) {
        // the mixer's panel shows the racks: it reads again once they're gone
        let shown = ["racksOffered", "racksSaving"]
            .iter()
            .any(|k| self.api.st.get(k).is_some());
        self.dms_forget();
        for k in [
            "account",
            "accountUser",
            "accountWho",
            "accountKey",
            "accountKsalt",
            "accountSync",
            "syncSkip",
            "racks",
            "racksTaken",
            "racksSaving",
            "racksPull",
            "roomsCut",
            "roomsUnsent",
            "accountChanging",
        ] {
            self.api.st.remove(k);
        }
        self.stamps.clear();
        self.flow = None;
        self.vm.discord_waiting = false;
        self.vm.signed_in = None;
        if shown {
            self.event(AccountEvent::ListsChanged);
        }
    }

    /// `POST /account/settings`, noting whether this server keeps effect racks: only then are they offered.
    async fn settings(&mut self, body: serde_json::Value) -> Result<SettingsAnswer, api::Fail> {
        let a = self.call::<SettingsAnswer>("settings", body).await?;
        if a.racks == Some(true) {
            self.api.st.set("racksTaken", "1");
        } else {
            self.api.st.remove("racksTaken");
        }
        self.dms.kept = Some(a.dms == Some(true));
        Ok(a)
    }

    /// A call; one that signs the device out forgets it here.
    async fn call<T: serde::de::DeserializeOwned>(
        &mut self,
        what: &str,
        body: serde_json::Value,
    ) -> Result<T, api::Fail> {
        let r = self.api.call(what, body).await;
        if let Err(api::Fail::SignedOut(_)) = &r {
            let lost = self.racks_unsaved();
            self.forget();
            if lost {
                self.event(AccountEvent::Toast(
                    "Signed out before the racks you saved reached your account. Sign in and save them again.".into(),
                ));
            }
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::origin;

    #[test]
    fn an_origin_as_a_browser_gives_it() {
        assert_eq!(
            origin("wss://Ping.ShittyDev.com/room/jam").as_deref(),
            Some("wss://ping.shittydev.com")
        );
        assert_eq!(
            origin("wss://ping.shittydev.com:443/room/x").as_deref(),
            Some("wss://ping.shittydev.com")
        );
        assert_eq!(
            origin("ws://127.0.0.1:8787/room/x?y").as_deref(),
            Some("ws://127.0.0.1:8787")
        );
        assert_eq!(origin("ws://u:p@host/room").as_deref(), Some("ws://host"));
        assert_eq!(origin("file:///x"), None);
        // the host a browser goes to, not the one after the @
        assert_eq!(
            origin(r"wss://evil.example\@ping.shittydev.com/room/x").as_deref(),
            Some("wss://evil.example")
        );
    }
}
