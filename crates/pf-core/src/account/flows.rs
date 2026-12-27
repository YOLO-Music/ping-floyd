//! The account's actions, as today's `renderer/account.ts`, `account-dialog.ts` and `account-discord.ts`.

use std::collections::BTreeMap;
use std::time::Duration;

use pf_proto::{Ms, SettingEntry};
use serde_json::{Value, json};

use super::api::{self, Fail};
use super::kept::rooms_unsent;
use super::sync::{self, Doc};
use super::{AccessVm, Account, AccountCommand, AccountEvent, DeviceVm, RETRY_TICKS, SignedInVm, seal};
use crate::inbox::shared;
use crate::{Clock, Http, Storage};

/// The web polls a Discord sign-in this often, for 10 minutes at most.
const POLL: Duration = Duration::from_millis(1500);
/// Longer than a shell takes to write a setting to the disk (the desktop's `SETTLE`, 400 ms).
const MARKED: Duration = Duration::from_millis(700);
const POLL_FOR_MS: u64 = 10 * 60_000;

/// How a sign-in came.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// A new account (sign-up, or Discord's first): this device's settings become the account's.
    New,
    /// An existing account: a first sign-in's merge.
    Existing,
}

impl<H: Http, St: Storage, C: Clock> Account<H, St, C> {
    pub(super) async fn command(&mut self, c: AccountCommand) {
        use AccountCommand as C;
        // these merge or seal what's here, so all of it has to be readable
        let merges = matches!(
            c,
            C::SignIn { .. }
                | C::SignUp { .. }
                | C::Recover { .. }
                | C::ChangePassword { .. }
                | C::Unlock(_)
                | C::DiscordStart { .. }
                | C::DiscordCode(_)
        );
        if merges && self.api.st.unsure() {
            return self.event(AccountEvent::Error(
                "Couldn't read your settings files. Try again, or restart the app.".into(),
            ));
        }
        match c {
            AccountCommand::SignIn { user, password } => {
                let body = json!({ "user": user.trim(), "password": password, "device": self.device });
                self.password_sign_in("login", body, &password, Mode::Existing).await;
            }
            AccountCommand::SignUp { user, password } => {
                let body = json!({ "user": user.trim(), "password": password, "device": self.device });
                self.password_sign_in("signup", body, &password, Mode::New).await;
            }
            AccountCommand::Recover { user, code, password } => {
                let body = json!({ "user": user.trim(), "code": code, "password": password, "device": self.device });
                self.password_sign_in("recover", body, &password, Mode::Existing).await;
            }
            // an answer nobody asked for, and the two `run` takes itself
            AccountCommand::AddRooms(_)
            | AccountCommand::RemoveSecrets(_)
            | AccountCommand::SignOutUnsaved(_)
            | AccountCommand::PasswordAnyway(_)
            | AccountCommand::LookForInvites
            | AccountCommand::AnswerInvite { .. } => {}
            AccountCommand::SignOut { everywhere } => self.sign_out(everywhere).await,
            AccountCommand::SignOutDevice(id) => self.sign_out_device(&id).await,
            AccountCommand::Devices => self.devices().await,
            AccountCommand::ChangePassword { current, next } => self.change_password(&current, &next).await,
            AccountCommand::NewRecoveryCode { password } => {
                match self
                    .call::<api::Recovery>("recovery", json!({ "password": password }))
                    .await
                {
                    Ok(r) => self.event(AccountEvent::Recovery { code: r.recovery }),
                    Err(e) => self.error(&e),
                }
            }
            AccountCommand::Unlock(phrase) => self.unlock(&phrase).await,
            AccountCommand::AccessAdd(name) => self.access(json!({ "add": name })).await,
            AccountCommand::AccessRemove(name) => self.access(json!({ "remove": name })).await,
            AccountCommand::DiscordStart { link, web } => self.discord_start(link, web).await,
            AccountCommand::DiscordCode(code) => self.discord_code(code).await,
            AccountCommand::DiscordResume(flow) => self.discord_poll(flow).await,
            AccountCommand::DiscordCancel => {
                self.flow = None;
                self.vm.discord_waiting = false;
            }
            AccountCommand::DiscordUnlink => match self.call::<Value>("discord/unlink", json!({})).await {
                Ok(_) => {
                    if let Some(s) = &mut self.vm.signed_in {
                        s.discord = false;
                    }
                }
                Err(e) => self.error(&e),
            },
        }
    }

    fn error(&self, e: &Fail) {
        match e {
            Fail::Refused {
                code: Some(code),
                name: Some(name),
                ..
            } if code == "privateServer" => self.event(AccountEvent::NotListed(name.clone())),
            _ => self.event(AccountEvent::Error(e.message())),
        }
    }

    /// Launch: refresh the session (30 more days), send what waited, take what's newer. Signed out: nothing.
    pub(super) async fn launch(&mut self) {
        if self.api.st.get("account").is_none() {
            return;
        }
        // another server's session (a test build shares this folder): its token is never sent here
        if (self.api.st.get("accountServer")).is_some_and(|s| s != self.api.base) {
            self.forget();
            return self.event(AccountEvent::Error("Signed out. Sign in again.".into()));
        }
        // the app quit while the password was changing: the key here may be the old one, and would seal what comes next.
        // Or during a sign-in, before the account's settings were merged: everything here would go over them
        if self.api.st.get("accountChanging").is_some() {
            self.forget();
            return self.event(AccountEvent::Error(
                "Your last sign-in or password change didn't finish. Sign in again.".into(),
            ));
        }
        let Ok(me) = self.call::<api::Refresh>("refresh", json!({})).await else {
            return;
        };
        // a session from before this was kept: the server that just took it is its own
        self.api.st.set("accountServer", &self.api.base);
        self.this_is(me);
        if self.api.st.unsure() {
            return; // the ticks go on once everything can be read; what's newer waits for the next launch
        }
        // changes made while offline
        sync::relaunched(&self.api.st, &mut self.stamps);
        sync::scan(&self.api.st, &mut self.stamps, self.clock.now_ms());
        self.save_stamps();
        let remote = match self.push().await {
            Some(doc) => Some(doc),
            None => self.settings(json!({})).await.ok().map(|a| a.settings),
        };
        if let Some(remote) = remote
            && self.apply_remote(&remote, false, false).await == Some(true)
        {
            self.event(AccountEvent::SettingsChanged);
        }
    }

    pub(super) fn this_is(&mut self, me: api::Refresh) {
        self.paint();
        self.api.st.set("accountUser", &me.user);
        if let Some(s) = &mut self.vm.signed_in {
            s.user = me.user;
            s.discord = me.discord;
        }
    }

    /// Sends everything that waits now (the racks take a write of their own), before something that would drop it.
    async fn send_waiting(&mut self) {
        sync::scan(&self.api.st, &mut self.stamps, self.clock.now_ms());
        self.save_stamps();
        for _ in 0..3 {
            if self.push().await.is_none() {
                break;
            }
        }
    }

    /// Whether a save of the racks is only here, so forgetting the session would lose it.
    pub(super) fn racks_unsaved(&self) -> bool {
        self.api.st.get("racks").is_some()
            && (self.stamps.get("racks").is_some_and(|s| s.up)
                || (self.vm.signed_in.as_ref()).is_some_and(|s| s.full.iter().any(|k| k == "racks")))
    }

    /// Where the last save of the racks stands, for the mixer (`racksSaving`): "saved", "lost" (another computer's is
    /// newer), "full", or why it hasn't gone up yet.
    pub(super) fn racks_said(&self, said: &str) {
        if self.api.st.get("racksSaving").is_some_and(|was| was != said) {
            self.api.st.set("racksSaving", said);
            self.event(AccountEvent::ListsChanged);
        }
    }

    pub(super) fn settle_racks(&self) {
        let said = self.api.st.get("racksSaving");
        if said.is_none_or(|s| sync::racks_settled(&s)) {
            return;
        }
        let here = self.api.st.get("racks").map(|v| sync::sync_hash(&v));
        if self.stamps.get("racks").is_none_or(|s| s.up || s.hash != here) {
            return;
        }
        let no_room = (self.vm.signed_in.as_ref()).is_some_and(|s| s.full.iter().any(|k| k == "racks"));
        self.racks_said(if no_room { "full" } else { "saved" });
    }

    /// Another computer's racks and lists, as they arrive mid-session. What changed here since stays (the newer wins);
    /// the other settings wait for the next launch.
    pub(super) fn take(&mut self, remote: &Doc) {
        let st = self.api.st.clone();
        if st.get("account").is_none() {
            return;
        }
        let now = self.clock.now_ms();
        sync::scan(&st, &mut self.stamps, now);
        let mut changed = sync::unite(&st, &mut self.stamps, remote, now);
        changed |= self.unite_rooms(remote, now);
        if let Some(e) = remote.get("racks")
            && self.stamps.get("racks").is_none_or(|s| e.t.0 > s.t)
            && let Some(key) = st.get("accountKey")
            && let Some(v) = e.v.as_deref().and_then(|v| seal::open(&key, "racks", v))
        {
            // saved here and not yet up: theirs is newer, so ours was not saved
            if self.stamps.get("racks").is_some_and(|s| s.up) {
                self.racks_said("lost");
            }
            st.set("racks", &v);
            let stamp = sync::Stamp {
                t: e.t.0,
                hash: Some(sync::sync_hash(&v)),
                up: false,
            };
            self.stamps.insert("racks".into(), stamp);
            changed = true;
        }
        self.save_stamps();
        if changed {
            self.event(AccountEvent::ListsChanged);
        }
    }

    /// The account's rooms into this device's. One this device can't open is left as it is: ours never goes over it.
    fn unite_rooms(&mut self, remote: &Doc, now: u64) -> bool {
        let key = self.api.st.get("accountKey");
        let (doc, _) = sync::open_secrets(key.as_deref(), remote);
        let changed = sync::unite_rooms(&self.api.st, &mut self.stamps, &doc, false, now);
        for k in ["rooms", "roomsGone"] {
            if !doc.contains_key(k)
                && remote.get(k).is_some_and(|e| e.v.is_some())
                && let Some(s) = self.stamps.get_mut(k)
            {
                s.up = false;
            }
        }
        changed
    }

    /// Sends what waits; the answer is the account's whole doc. A failure waits 30 s.
    pub(super) async fn push(&mut self) -> Option<Doc> {
        if self.api.st.get("account").is_none() || !self.stamps.values().any(|s| s.up) || self.api.st.unsure() {
            return None;
        }
        // a list replaces the account's whole: what it holds now is united into ours first, so nothing unseen is lost
        let mut doc = None;
        let united = sync::LISTS.iter().chain(&["rooms", "roomsGone"]);
        if { united }.any(|k| self.stamps.get(*k).is_some_and(|s| s.up)) {
            let a = match self.settings(json!({})).await {
                Ok(a) => a,
                Err(e) => return self.not_sent(&e),
            };
            let now = self.clock.now_ms();
            let lists = sync::unite(&self.api.st, &mut self.stamps, &a.settings, now);
            if self.unite_rooms(&a.settings, now) || lists {
                self.event(AccountEvent::ListsChanged);
            }
            self.save_stamps();
            doc = Some(a.settings);
        }
        let (mut set, held_back) = sync::waiting(&self.api.st, &self.stamps);
        if held_back {
            self.wait = RETRY_TICKS; // a write here failed: not asked again every 2 s
        }
        if set.is_empty() {
            return doc;
        }
        // the racks in a write of their own, next tick: beside 64 KB of settings they'd pass the server's body limit
        if set.len() > 1 {
            set.remove("racks");
        }
        match self.settings(json!({ "set": set })).await {
            Ok(out) => {
                let skipped = out.skipped.unwrap_or_default();
                if set.contains_key("rooms") {
                    self.rooms_unsent(skipped.iter().any(|k| k == "rooms"));
                }
                for (k, e) in &set {
                    // what the account now holds, to tell a later rename here from one elsewhere
                    if matches!(k.as_str(), "scenes" | "stripPresets")
                        && !skipped.contains(k)
                        && let Some(v) = &e.v
                    {
                        self.api.st.set(&format!("{k}:base"), v);
                    }
                    // sent (a skipped one too: never kept)
                    if let Some(s) = self.stamps.get_mut(k)
                        && s.t == e.t.0
                    {
                        s.up = false;
                        // the server stamps no later than its own time: with ours ahead, newer ones would look old
                        if !skipped.contains(k)
                            && let Some(kept) = out.settings.get(k)
                        {
                            s.t = s.t.min(kept.t.0);
                        }
                    }
                }
                if let Some(s) = &mut self.vm.signed_in {
                    s.full.retain(|k| !set.contains_key(k));
                    s.full.extend(skipped.into_iter().filter(|k| set.contains_key(k)));
                }
                self.save_stamps();
                // the server keeps a newer one without a word: then ours was not saved
                if let Some(sent) = set.get("racks")
                    && out.settings.get("racks").is_none_or(|kept| kept.v != sent.v)
                {
                    let full = (self.vm.signed_in.as_ref()).is_some_and(|s| s.full.iter().any(|k| k == "racks"));
                    self.racks_said(if full { "full" } else { "lost" });
                }
                Some(out.settings)
            }
            Err(e) => self.not_sent(&e),
        }
    }

    /// Says which of Your rooms the account didn't take, once until that changes; `refused`: none of them.
    fn rooms_unsent(&self, refused: bool) {
        let st = &self.api.st;
        let said = if refused {
            Some("Your account is full, so changes to Your rooms are only on this device.".to_owned())
        } else {
            rooms_unsent(&sync::as_sent("rooms", st.get("rooms").unwrap_or_default()).1)
        };
        if said == st.get("roomsUnsent") {
            return;
        }
        let Some(said) = said else {
            return st.remove("roomsUnsent");
        };
        st.set("roomsUnsent", &said);
        // beside what the union just dropped, if any: said together at the next tick
        let said = st.get("roomsCut").map_or(said.clone(), |cut| format!("{cut} {said}"));
        st.set("roomsCut", &said);
    }

    fn not_sent(&mut self, e: &Fail) -> Option<Doc> {
        self.wait = RETRY_TICKS;
        if self.stamps.get("racks").is_some_and(|s| s.up) {
            self.racks_said(&e.message());
        }
        None
    }

    /// The account's doc as it comes: secrets opened with this device's key (one it can't open is left out, so this
    /// device keeps its own), then applied. `ask`: a first sign-in asks before this device's rooms go up. True when
    /// anything here changed.
    async fn apply_remote(&mut self, remote: &Doc, first: bool, ask: bool) -> Option<bool> {
        let key = self.api.st.get("accountKey");
        let (doc, plain) = sync::open_secrets(key.as_deref(), remote);
        if ask {
            self.keep_rooms_here(&doc).await;
        }
        let now = self.clock.now_ms();
        // the account's values this device can't open: applying never sends its own over them
        let shut: Vec<(String, Option<sync::Stamp>)> = (remote.keys())
            .filter(|k| !doc.contains_key(*k))
            .map(|k| (k.clone(), self.stamps.get(k).cloned()))
            .collect();
        let changed = sync::apply(&self.api.st, &mut self.stamps, &doc, first, now)?;
        for (k, was) in shut {
            let here = self.api.st.get(&k).map(|v| sync::Stamp {
                t: remote[&k].t.0,
                hash: Some(sync::sync_hash(&v)),
                up: false,
            });
            match was.or(here) {
                Some(s) => self.stamps.insert(k, s),
                None => self.stamps.remove(&k),
            };
        }
        // the account still holds these in plain text (an older app's): up again, sealed
        for k in plain {
            if let Some(s) = self.stamps.get_mut(&k)
                && s.hash.is_some()
                && !s.up
            {
                s.t = now;
                s.up = true;
            }
        }
        self.save_stamps();
        Some(changed)
    }

    /// The merge of a first sign-in (or a first key) stopped at a settings file: signed out, so that nothing here goes
    /// over the account's.
    fn not_merged(&mut self) {
        self.forget();
        self.event(AccountEvent::Error(
            "Couldn't read or save your settings files, so you're signed out. Sign in again.".into(),
        ));
    }

    /// A first sign-in would send this device's rooms (with their passwords) and admin keys up: asked first. No keeps
    /// them on this device only (`syncSkip`): never sent, and the account's rooms don't replace them here.
    async fn keep_rooms_here(&mut self, doc: &Doc) {
        let st = &self.api.st;
        if st.get("accountKey").is_none() {
            return; // no key: they stay here anyway
        }
        let addresses = |v: Option<&str>| -> Vec<String> {
            let rooms: Vec<Value> = v.and_then(|v| serde_json::from_str(v).ok()).unwrap_or_default();
            rooms
                .iter()
                .filter_map(|r| r.get("address")?.as_str().map(str::to_owned))
                .collect()
        };
        let theirs = addresses(doc.get("rooms").and_then(|e| e.v.as_deref()));
        let keys: Vec<String> = st
            .keys()
            .into_iter()
            .filter(|k| k.starts_with("adminKey:") && doc.get(k).is_none_or(|e| e.v.is_none()))
            .collect();
        let rooms = addresses(st.get("rooms").as_deref());
        if keys.is_empty() && rooms.iter().all(|r| theirs.contains(r)) {
            return;
        }
        if !self.ask(AccountEvent::AskAddRooms).await {
            let skip: Vec<String> = std::iter::once("rooms".to_owned()).chain(keys).collect();
            self.api
                .st
                .set("syncSkip", &serde_json::to_string(&skip).unwrap_or_default());
        }
    }

    async fn password_sign_in(&mut self, what: &str, body: Value, password: &str, mode: Mode) {
        let out = match self.call::<api::SignedIn>(what, body).await {
            // no salt: the secrets would go up in plain text
            Ok(o) if o.ksalt.is_empty() => {
                return self.event(AccountEvent::Error(
                    "The account server needs an update. Try again later.".into(),
                ));
            }
            Ok(o) => o,
            Err(e) => return self.error(&e),
        };
        if let Err(e) = self.signed_in(out, mode, Some(password)).await {
            self.half_signed_in(mode, &e);
        }
    }

    /// Signed in but the account's settings never came down: staying signed in with no stamps would push every local
    /// value at the next launch over the account's.
    fn half_signed_in(&mut self, mode: Mode, e: &Fail) {
        let half = mode != Mode::New && self.api.st.get("account").is_some();
        if half {
            self.forget();
            self.event(AccountEvent::Error(format!(
                "{} You're not signed in: sign in again.",
                e.message()
            )));
        } else {
            self.error(e);
        }
    }

    /// Signed in (a password, a new account, a recovery code, or Discord: no password, so no sync key yet): the session,
    /// the key, then the settings (a first sign-in's merge).
    async fn signed_in(&mut self, out: api::SignedIn, mode: Mode, password: Option<&str>) -> Result<(), Fail> {
        let st = self.api.st.clone();
        match password {
            Some(p) if !out.ksalt.is_empty() => st.set("accountKey", &seal::sync_key(p, &out.ksalt)),
            // no password (Discord): never another account's key
            _ => st.remove("accountKey"),
        }
        st.set("accountKsalt", &out.ksalt);
        // until the merge is done: cut off before, the next launch signs out (`launch`)
        st.set("accountChanging", "1");
        st.set("account", &out.token);
        st.set("accountServer", &self.api.base);
        st.set("accountUser", &out.user);
        self.dms_forget(); // another sign-in's book
        st.remove("accountSync");
        self.stamps.clear();
        self.vm.signed_in = Some(SignedInVm {
            user: out.user,
            pass: out.pass,
            ..SignedInVm::default()
        });
        self.paint();
        if mode == Mode::New {
            // this device's settings become the account's
            sync::scan(&st, &mut self.stamps, self.clock.now_ms());
            self.save_stamps();
            st.remove("accountChanging");
            self.push().await;
        } else {
            let remote = self.settings(json!({})).await?.settings;
            let changed = self.apply_remote(&remote, true, true).await;
            if self.cmds.is_closed() {
                return Ok(()); // the app closed under the question: that wasn't an answer
            }
            let Some(changed) = changed else {
                self.not_merged();
                return Ok(());
            };
            st.remove("accountChanging");
            // at once: an app that still has the old lists would save them over these
            if changed {
                self.event(AccountEvent::SettingsChanged);
            }
            self.push().await;
        }
        if let Some(code) = out.recovery {
            self.event(AccountEvent::Recovery { code });
        }
        self.devices().await;
        Ok(())
    }

    async fn devices(&mut self) {
        match self.call::<api::DeviceList>("devices", json!({})).await {
            Ok(d) => {
                if let Some(s) = &mut self.vm.signed_in {
                    s.pass = Some(d.pass);
                    s.discord = d.discord;
                    s.devices = d
                        .devices
                        .into_iter()
                        .map(|d| DeviceVm {
                            id: d.id,
                            label: d.label,
                            current: d.current,
                            last: Ms(d.last),
                        })
                        .collect();
                    s.access = d.access.map(access_vm);
                }
            }
            Err(e) => self.error(&e),
        }
    }

    async fn access(&mut self, body: Value) {
        match self.call::<api::Access>("access", body).await {
            Ok(a) => {
                if let Some(s) = &mut self.vm.signed_in {
                    s.access = Some(access_vm(a));
                }
            }
            Err(e) => self.error(&e),
        }
    }

    /// A sign-out you asked for (a 401 only forgets the token): the settings stay, and you choose whether this device
    /// keeps the secrets that came with the account. Remove takes only what the account holds (the same value, so the
    /// next sign-in brings it back); what only this device has stays, so admin is never lost.
    async fn sign_out(&mut self, everywhere: bool) {
        let st = self.api.st.clone();
        // first: any call may find the session ended elsewhere and forget it
        let user = st.get("accountUser").unwrap_or_default();
        self.send_waiting().await;
        // never blocked for good: asked, and a yes goes through
        if self.racks_unsaved() && !self.ask(AccountEvent::AskSignOutUnsaved).await {
            return;
        }
        let key = st.get("accountKey");
        let doc = match &key {
            Some(_) => self
                .settings(json!({}))
                .await
                .map_or_else(|_| Doc::new(), |a| a.settings),
            None => Doc::new(),
        };
        let mine: Vec<String> = st
            .keys()
            .into_iter()
            .filter(|k| k == "rooms" || k == "ownerKey" || k.starts_with("adminKey:"))
            .collect();
        let held: Vec<String> = mine
            .iter()
            .filter(|k| {
                let there = key.as_deref().zip(doc.get(*k).and_then(|e| e.v.as_deref()));
                let Some(v) = there.and_then(|(key, v)| seal::open(key, k, v)) else {
                    return false;
                };
                let here = st.get(k).unwrap_or_default();
                if *k == "rooms" { rooms_in(&here, &v) } else { v == here }
            })
            .cloned()
            .collect();
        // another account signing in here must not lose what this one forgot or deleted (the account has them now)
        for k in ["roomsGone", "presetsGone"] {
            if self.stamps.get(k).is_some_and(|s| !s.up) {
                st.remove(k);
            }
        }
        let on_account = self.dms_held(&user).await;
        let body = if everywhere { json!({ "all": true }) } else { json!({}) };
        // signed out here either way
        let _ = self.api.call::<Value>("logout", body).await;
        self.forget();
        let lost = self.dms_only_here(&user, &on_account); // now: some may have come during the request
        if (!held.is_empty() || lost.is_some())
            && self
                .ask(AccountEvent::AskRemoveSecrets {
                    some_stay: held.len() < mine.len(),
                    dms: lost.is_some(),
                    dms_lost: lost.unwrap_or(0),
                })
                .await
        {
            for k in held {
                st.remove(&k);
            }
            if lost.is_some() {
                shared::wipe(&st, &user);
            }
        }
        self.event(AccountEvent::SignedOut);
    }

    async fn sign_out_device(&mut self, id: &str) {
        let current = self
            .vm
            .signed_in
            .as_ref()
            .is_some_and(|s| s.devices.iter().any(|d| d.id == id && d.current));
        if current {
            return self.sign_out(false).await;
        }
        if let Err(e) = self.call::<Value>("logout", json!({ "device": id })).await {
            self.error(&e);
        }
        self.devices().await;
    }

    /// The account's secrets (`doc`) sealed under `key`, opened with `old`; a change waiting here goes in instead of
    /// the account's value. Also which did, to mark as sent.
    fn resealed(
        &self,
        doc: &Doc,
        old: Option<&str>,
        key: Option<&str>,
    ) -> (BTreeMap<String, SettingEntry>, Vec<(String, String)>) {
        let st = &self.api.st;
        let mut set = BTreeMap::new();
        // what went in from here, not yet on the account: marked sent once the change is through
        let mut mine = Vec::new();
        if let Some(key) = key {
            for (k, e) in doc {
                let Some(v) = e.v.as_deref().filter(|_| seal::is_secret(k)) else {
                    continue;
                };
                // as `sync::waiting`: only the value that was stamped
                let waiting = (self.stamps.get(k).filter(|s| s.up && s.t >= e.t.0))
                    .and_then(|s| st.get(k).filter(|v| s.hash == Some(sync::sync_hash(v))));
                let plain = if let Some(here) = waiting {
                    mine.push((k.clone(), here.clone()));
                    Some(sync::as_sent(k, here).0)
                } else if seal::is_envelope(k, v) {
                    old.and_then(|old| seal::open(old, k, v))
                } else {
                    Some(v.to_owned())
                };
                if let Some(sealed) = plain.and_then(|p| seal::seal(key, k, &p)) {
                    set.insert(
                        k.clone(),
                        SettingEntry {
                            v: Some(sealed),
                            t: Ms(self.clock.now_ms()),
                        },
                    );
                }
            }
        }
        (set, mine)
    }

    /// A new password: the account's secrets sealed again under its key (opened with this device's key, or the old
    /// password's), sent with the change; the server can't. A Discord-only account sets its first one with no current.
    async fn change_password(&mut self, current: &str, next: &str) {
        let st = self.api.st.clone();
        let was_keyless = st.get("accountKey").is_none();
        let Some(has_pass) = self.has_pass().await else { return };
        let first = !has_pass;
        // the server stamps what's resealed as new, so a change still waiting would lose to the old value
        self.send_waiting().await;
        let a = match self.settings(json!({})).await {
            Ok(a) => a,
            Err(e) => return self.error(&e),
        };
        let sealed = |doc: &Doc| {
            doc.iter()
                .any(|(k, e)| seal::is_secret(k) && e.v.as_deref().and_then(seal::sealed_of).is_some())
        };
        // sealed under a passphrase this device never had: the server would drop what isn't sealed again
        if first && was_keyless && sealed(&a.settings) {
            return self.event(AccountEvent::Error(
                "Type your passphrase under Protect saved room passwords first, so your saved rooms move to the new password."
                    .into(),
            ));
        }
        let ksalt = (!a.ksalt.is_empty()).then_some(a.ksalt.as_str());
        let key = ksalt.map(|s| seal::sync_key(next, s));
        let old = st.get("accountKey").or_else(|| {
            ksalt
                .filter(|_| !current.is_empty())
                .map(|s| seal::sync_key(current, s))
        });
        // a wrong password is said first: with no key here it's also what would open the messages
        if !first
            && self.dms_here()
            && let Err(e) = self.call::<Value>("unlock", json!({ "password": current })).await
        {
            return self.error(&e);
        }
        // the server drops its messages with the old key: what's only there comes here first
        if self.dms_here() && !self.dms_fetch_all(old.as_deref()).await && !self.ask(AccountEvent::AskPasswordDms).await
        {
            return;
        }
        self.unite_rooms(&a.settings, self.clock.now_ms());
        let (set, mine) = self.resealed(&a.settings, old.as_deref(), key.as_deref());
        let body = json!({ "password": current, "next": next, "set": set });
        st.set("accountChanging", "1");
        // on the disk before the change can go through (the desktop writes a moment later)
        self.clock.sleep(MARKED).await;
        if st.unsure() {
            st.remove("accountChanging");
            return self.event(AccountEvent::Error(
                "Couldn't save your settings files, so your password wasn't changed. Try again, or restart the app."
                    .into(),
            ));
        }
        let answer = self.call::<api::Password>("password", body).await;
        let out = match answer {
            Ok(o) => o,
            Err(Fail::Offline) => {
                // the answer was lost: the change may have gone through, and then this device's key is the old one's
                self.forget();
                return self.event(AccountEvent::Error(
                    "Couldn't confirm the password change. Sign in again.".into(),
                ));
            }
            Err(e) => {
                st.remove("accountChanging");
                return self.error(&e);
            }
        };
        st.set("accountKey", &key.unwrap_or_else(|| seal::sync_key(next, &out.ksalt)));
        st.set("accountKsalt", &out.ksalt);
        self.dms_forget(); // the account has none now: all of them go up again under the new key
        st.remove("accountChanging");
        for (k, v) in mine {
            let stamp = sync::Stamp {
                t: self.clock.now_ms(),
                hash: Some(sync::sync_hash(&v)),
                up: false,
            };
            self.stamps.insert(k, stamp);
        }
        self.save_stamps();
        self.event(AccountEvent::Toast(
            if first {
                "Password set: sign in with it or with Discord. Your other devices are signed out."
            } else {
                "Password saved. Your other devices are signed out."
            }
            .into(),
        ));
        if was_keyless && let Ok(a) = self.settings(json!({})).await {
            match self.apply_remote(&a.settings, true, false).await {
                Some(true) => self.event(AccountEvent::SettingsChanged),
                Some(false) => {}
                None => return self.not_merged(),
            }
        }
        if let Some(code) = out.recovery {
            self.event(AccountEvent::Recovery { code });
        }
        self.devices().await;
    }

    /// Whether the account has a password, from the devices list (a relaunch hasn't loaded it); `None`: unknown (the
    /// devices call said why), so nothing that could drop a sealed secret goes ahead.
    async fn has_pass(&mut self) -> Option<bool> {
        if self.vm.signed_in.as_ref().is_some_and(|s| s.pass.is_none()) {
            self.devices().await;
        }
        self.vm.signed_in.as_ref().and_then(|s| s.pass)
    }

    /// A device without the sync key (signed in with Discord): the account's password, or a Discord-only account's
    /// passphrase, makes it, checked against what the account already holds.
    async fn unlock(&mut self, phrase: &str) {
        let Some(has_pass) = self.has_pass().await else { return };
        if !has_pass && phrase.encode_utf16().count() < 10 {
            return self.event(AccountEvent::Error("A passphrase is 10 characters or more.".into()));
        }
        let a = match self.settings(json!({})).await {
            Ok(a) => a,
            Err(e) => return self.error(&e),
        };
        if has_pass && let Err(e) = self.call::<Value>("unlock", json!({ "password": phrase })).await {
            return self.error(&e);
        }
        let key = seal::sync_key(phrase, &a.ksalt);
        let sealed = a.settings.iter().find_map(|(k, e)| {
            Some((
                k,
                e.v.as_deref()
                    .filter(|v| seal::is_secret(k) && seal::sealed_of(v).is_some())?,
            ))
        });
        if let Some((k, v)) = sealed
            && seal::open(&key, k, v).is_none()
        {
            return self.event(AccountEvent::Error(if has_pass {
                "Your password doesn't open this account's saved rooms.".into()
            } else {
                "That isn't the passphrase this account's saved rooms were protected with: type the one you chose on your other device.".into()
            }));
        }
        self.api.st.set("accountKey", &key);
        self.dms_forget(); // what couldn't be read without it is read again
        self.paint();
        match self.apply_remote(&a.settings, true, false).await {
            Some(true) => self.event(AccountEvent::SettingsChanged),
            Some(false) => {}
            None => self.not_merged(),
        }
    }

    async fn discord_start(&mut self, link: bool, web: bool) {
        let body = json!({ "link": link, "web": web, "device": self.device });
        match self.call::<api::Start>("discord/start", body).await {
            Ok(s) => {
                if !web {
                    // Cancel, or the server's 10 minutes, end it
                    self.flow = Some(s.flow.clone());
                    self.vm.discord_waiting = true;
                }
                self.event(AccountEvent::OpenDiscord {
                    url: s.url,
                    flow: s.flow,
                });
            }
            Err(e) => self.error(&e),
        }
    }

    /// Desktop: the code the browser showed (3 tries; the server says wrong, or ends the flow with an error).
    async fn discord_code(&mut self, code: String) {
        let Some(flow) = self.flow.clone() else { return };
        match self
            .call::<api::Finish>("discord/finish", json!({ "flow": flow, "code": code }))
            .await
        {
            Ok(api::Finish::Waiting { .. }) => self.event(AccountEvent::DiscordWrongCode),
            Ok(out) => {
                self.flow = None;
                self.vm.discord_waiting = false;
                self.discord_done(out).await;
            }
            Err(e) => {
                self.flow = None;
                self.vm.discord_waiting = false;
                self.error(&e);
            }
        }
    }

    /// Web, back from Discord: polls every 1.5 s for 10 minutes at most, until Cancel. The proof rides in the browser's
    /// cookie, never in the page.
    async fn discord_poll(&mut self, flow: String) {
        self.flow = Some(flow.clone());
        self.vm.discord_waiting = true;
        let end = self.clock.now_ms() + POLL_FOR_MS;
        loop {
            match self
                .call::<api::Finish>("discord/finish", json!({ "flow": flow }))
                .await
            {
                Ok(api::Finish::Waiting { .. }) if self.clock.now_ms() > end => {
                    self.event(AccountEvent::Error("Discord took too long. Try again.".into()));
                    break;
                }
                Ok(api::Finish::Waiting { .. }) => {}
                Ok(out) => {
                    self.flow = None;
                    self.vm.discord_waiting = false;
                    return self.discord_done(out).await;
                }
                Err(e) => {
                    self.error(&e);
                    break;
                }
            }
            self.publish();
            let mut wait = Box::pin(self.clock.sleep(POLL));
            loop {
                tokio::select! {
                    () = &mut wait => break,
                    c = self.cmds.recv() => match c {
                        Some(AccountCommand::DiscordCancel) | None => {
                            self.flow = None;
                            self.vm.discord_waiting = false;
                            return;
                        }
                        Some(c) => self.later.push_back(c),
                    },
                }
            }
        }
        self.flow = None;
        self.vm.discord_waiting = false;
    }

    /// Linked (Discord's name shown this once, never kept), or signed in like a password sign-in, with no sync key.
    async fn discord_done(&mut self, out: api::Finish) {
        match out {
            api::Finish::Linked { name, .. } => {
                if let Some(s) = &mut self.vm.signed_in {
                    s.discord = true;
                }
                let said = name.map_or_else(|| "Discord linked".into(), |n| format!("Discord linked: {n}"));
                self.event(AccountEvent::Toast(said));
            }
            api::Finish::SignedIn(s) => {
                let user = s.user.clone();
                let mode = if s.made { Mode::New } else { Mode::Existing };
                match self.signed_in(s, mode, None).await {
                    Ok(()) => {
                        if let Some(s) = &mut self.vm.signed_in {
                            s.discord = true;
                        }
                        self.event(AccountEvent::Toast(format!("Signed in with Discord as {user}")));
                    }
                    Err(e) => self.half_signed_in(mode, &e),
                }
            }
            api::Finish::Waiting { .. } => {}
        }
    }
}

fn access_vm(a: api::Access) -> AccessVm {
    AccessVm {
        built_in: a.built_in,
        added: a.added.into_iter().map(|x| (x.name, x.by)).collect(),
    }
}

/// Every room saved here (with its password) is in the account's list.
fn rooms_in(here: &str, there: &str) -> bool {
    let list = |s: &str| -> Option<Vec<(String, Value)>> {
        let rooms: Vec<Value> = serde_json::from_str(s).ok()?;
        rooms
            .iter()
            .map(|r| {
                Some((
                    r.get("address")?.as_str()?.to_owned(),
                    r.get("password").cloned().unwrap_or(Value::Null),
                ))
            })
            .collect()
    };
    match (list(here), list(there)) {
        (Some(h), Some(t)) => h.iter().all(|r| t.contains(r)),
        _ => false,
    }
}
