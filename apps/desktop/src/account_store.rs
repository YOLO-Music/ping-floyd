//! What the account stores (`pf_core::Storage`): its own session in `account.json`, and the settings an account syncs that
//! Next keeps in its own files: the name (`name.txt`), Your rooms (`rooms.json`) and admin keys (`admin-keys.json`).
//! Those files are read and written as they are, so the join card and the account see one copy. Everything else it syncs
//! (`roomsGone`, `ownerKey`, ...) lives in `account.json` until Next has screens for it.
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use pf_core::Storage;
use pf_proto::Presence;

use crate::me::Me;
use crate::mixer::FileStorage;
use crate::prefs::Prefs;
use crate::rooms::{exists_fresh, read_fresh, read_settled, remove_fresh, writable, write_fresh};

const ADMIN: &str = "adminKey:";
const SEEN: &str = "seen:";
/// The synced keys the mixer keeps, so they're in its file; each with what a sync keeps beside it (`scenes:more`).
const MIXER: [&str; 6] = [
    "racks",
    "racksSaving",
    "racksPull",
    "scenes",
    "stripPresets",
    "presetsGone",
];

fn is_mixer(k: &str) -> bool {
    MIXER.contains(&k.split(':').next().unwrap_or_default())
}
/// The inbox's keys (`inbox:`, `inboxIn:`, `inboxSync:<user>`, `inboxPull`).
fn is_dms(k: &str) -> bool {
    k.starts_with("inbox")
}

/// The synced keys `me.json` holds (today's `localStorage` names).
const ME: [&str; 9] = [
    "dnd",
    "statusText",
    "statusEmoji",
    "statusUntil",
    "presence",
    "presenceUntil",
    "chatFont",
    "pic",
    "profile",
];
/// The synced keys `notify.json` holds.
const NOTIFY: [&str; 13] = [
    "notify",
    "notifyToast",
    "notifyBadge",
    "notifyFlash",
    "msgSound",
    "msgSoundKind",
    "soundJoin",
    "soundMute",
    "soundBoard",
    "songLevel",
    "jamVoice",
    "jamSongs",
    "jamTakes",
];
const NOTIFY_PREFIXES: [&str; 3] = ["notify:", "notifyRoom:", "mute:"];

pub(crate) fn is_notify(k: &str) -> bool {
    NOTIFY.contains(&k) || NOTIFY_PREFIXES.iter().any(|p| k.starts_with(p))
}

/// The account's storage over Next's own files (see the module).
#[derive(Clone)]
pub struct SyncStorage {
    dir: PathBuf,
    own: FileStorage,
    /// `reads.json`: when each room's channels were last read, this device's own (never synced).
    seen: FileStorage,
    /// `mixer.json`, shared with the mixer: its scenes and strip presets, the effect racks saved to the account, and
    /// whether they're offered.
    mixer: FileStorage,
    /// `notify.json`: the notification settings by today's keys, shared with the `Notifier`.
    notify: FileStorage,
    /// `dms.json`: the direct message history, shared with the inbox, and what the account holds of it.
    dms: FileStorage,
    /// Files whose last read or write here failed: not written from a value that was never seen, and told by `unsure`.
    failed: Arc<Mutex<BTreeSet<&'static str>>>,
}

impl SyncStorage {
    /// `dir`: this copy's settings folder.
    #[must_use]
    pub fn open(dir: PathBuf) -> Self {
        Self {
            own: FileStorage::open(dir.join("account.json")),
            seen: FileStorage::open(dir.join("reads.json")),
            notify: FileStorage::open(dir.join("notify.json")),
            dms: FileStorage::open(dir.join("dms.json")),
            mixer: FileStorage::open(dir.join("mixer.json")),
            dir,
            failed: Arc::default(),
        }
    }

    /// Notes whether `file` was read or written, and says why not.
    fn noted<T>(&self, file: &'static str, done: io::Result<T>) -> Option<T> {
        if let Ok(mut f) = self.failed.lock() {
            if done.is_ok() {
                f.remove(file);
            } else {
                f.insert(file);
            }
        }
        done.map_err(|e| tracing::warn!("{file}: {e}")).ok()
    }

    /// Writes a file whole, unless its last read failed: `value` was made without what it holds.
    fn write(&self, file: &'static str, value: &[u8]) {
        if !self.failed.lock().is_ok_and(|f| f.contains(file)) {
            self.noted(file, write_fresh(&self.dir.join(file), value));
        }
    }

    fn json<T: serde::de::DeserializeOwned + Default>(&self, file: &'static str) -> Option<T> {
        self.noted(file, read_fresh(&self.dir.join(file)))
    }

    /// The notification settings' store: the `Notifier` and the account share it, so a synced change is live at once.
    #[must_use]
    pub fn notify_store(&self) -> FileStorage {
        self.notify.clone()
    }

    /// The inbox's store: the account syncs what the inbox keeps, and leaves there what it brings.
    #[must_use]
    pub fn dm_store(&self) -> FileStorage {
        self.dms.clone()
    }

    /// The mixer's store: the mixer and the account share it, so what one saves the other reads.
    #[must_use]
    pub fn mixer_store(&self) -> FileStorage {
        self.mixer.clone()
    }

    /// The mixer offers the racks only while the server keeps them and this device can seal them.
    fn offer_racks(&self) {
        if self.own.get("racksTaken").is_some() && self.own.get("accountKey").is_some() {
            self.mixer.set("racksOffered", "1");
        } else {
            self.mixer.remove("racksOffered");
        }
    }

    fn me_get(&self, key: &str) -> Option<String> {
        let m: Me = self.json("me.json")?;
        let s = &m.status;
        let text = |t: &str| (!t.is_empty()).then(|| t.to_owned());
        match key {
            "statusText" => text(&s.text),
            "statusEmoji" => text(&s.emoji),
            "statusUntil" => s.status_until.map(|t| t.to_string()),
            // today's `dnd` ("1") is Do Not Disturb; `presence` is only idle or invisible (the server refuses "dnd")
            "dnd" => (s.presence == Some(Presence::Dnd)).then(|| "1".to_owned()),
            "presence" => s
                .presence
                .as_ref()
                .filter(|p| **p != Presence::Dnd)
                .and_then(|p| serde_json::to_value(p).ok()?.as_str().map(str::to_owned)),
            "presenceUntil" => s.presence_until.map(|t| t.to_string()),
            "chatFont" => m.chat_font,
            "pic" => m.pic,
            "profile" => m.profile.and_then(|p| serde_json::to_string(&p).ok()),
            _ => None,
        }
    }

    /// `value` None removes the key.
    fn me_set(&self, key: &str, value: Option<&str>) {
        let Some(mut me) = self.json::<Me>("me.json") else {
            return;
        };
        let s = &mut me.status;
        let v = value.map(str::to_owned);
        let n = || value.and_then(|v| v.trim().parse::<u64>().ok());
        match key {
            "statusText" => {
                s.text = v
                    .unwrap_or_default()
                    .chars()
                    .take(pf_core::people::STATUS_MAX)
                    .collect();
            }
            "statusEmoji" => s.emoji = v.unwrap_or_default(),
            "statusUntil" => s.status_until = n(),
            "dnd" if value == Some("1") => s.presence = Some(Presence::Dnd),
            "dnd" => {
                if s.presence == Some(Presence::Dnd) {
                    s.presence = None;
                }
            }
            // Do Not Disturb (the `dnd` key) wins over a presence set beside it
            "presence" if s.presence == Some(Presence::Dnd) => return,
            "presence" => s.presence = value.and_then(|p| serde_json::from_value(p.into()).ok()),
            "presenceUntil" => s.presence_until = n(),
            "chatFont" => me.chat_font = v,
            "pic" => me.pic = v.filter(|p| p.starts_with("data:image/")),
            "profile" => me.profile = value.and_then(|p| serde_json::from_str(p).ok()),
            _ => return,
        }
        self.write("me.json", &serde_json::to_vec(&me).unwrap_or_default());
    }

    fn pref_get(&self, key: &str) -> Option<String> {
        let p: Prefs = self.json("settings.json")?;
        if key == "theme" { Some(p.theme) } else { p.accent }
    }

    fn pref_set(&self, key: &str, value: Option<&str>) {
        let Some(mut p) = self.json::<Prefs>("settings.json") else {
            return;
        };
        if key == "theme" {
            if let Some(v) = value {
                v.clone_into(&mut p.theme);
            }
        } else {
            p.accent = value.map(str::to_owned);
        }
        self.write("settings.json", &serde_json::to_vec_pretty(&p).unwrap_or_default());
    }

    fn name(&self) -> Option<String> {
        let read = match read_settled(&self.dir.join("name.txt")) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
            read => read,
        };
        let text = self.noted("name.txt", read)?;
        Some(String::from_utf8_lossy(&text).trim().to_owned()).filter(|t| !t.is_empty())
    }

    /// A JSON file's text as it is; a damaged one is set aside first, never sent up.
    fn text(&self, file: &'static str) -> Option<String> {
        let v: Option<Box<serde_json::value::RawValue>> = self.json(file)?;
        v.map(|v| v.get().to_owned())
    }

    /// `None`: unknown, the file can't be read now.
    fn admin_keys(&self) -> Option<BTreeMap<String, String>> {
        self.json("admin-keys.json")
    }

    fn save_admin_keys(&self, keys: &BTreeMap<String, String>) {
        self.write("admin-keys.json", &serde_json::to_vec(keys).unwrap_or_default());
    }

    /// Signed in, a forgotten room reaches the account's other devices (`roomsGone`: the newest forget per room).
    pub fn forgot(&self, address: &str, now_ms: u64) {
        let mut gone: Vec<serde_json::Value> = self
            .get("roomsGone")
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        gone.retain(|g| g.get("address").and_then(|a| a.as_str()) != Some(address));
        gone.insert(0, serde_json::json!({ "address": address, "t": now_ms }));
        gone.truncate(pf_core::ROOMS_GONE_MAX);
        self.set("roomsGone", &serde_json::Value::from(gone).to_string());
    }
}

impl Storage for SyncStorage {
    fn get(&self, key: &str) -> Option<String> {
        match key {
            k if k.starts_with(SEEN) => self.seen.get(k),
            "name" => self.name(),
            "rooms" => self.text("rooms.json"),
            "saved" => self.text("saved.json"),
            k if is_mixer(k) => self.mixer.get(k),
            k if is_dms(k) => self.dms.get(k),
            k if ME.contains(&k) => self.me_get(k),
            "theme" | "accent" => self.pref_get(key),
            k if is_notify(k) => self.notify.get(k),
            _ => match key.strip_prefix(ADMIN) {
                Some(url) => self.admin_keys()?.get(url).cloned(),
                None => self.own.get(key),
            },
        }
    }

    fn set(&self, key: &str, value: &str) {
        match key {
            k if k.starts_with(SEEN) => self.seen.set(k, value),
            "name" => self.write("name.txt", value.as_bytes()),
            "rooms" => self.write("rooms.json", value.as_bytes()),
            "saved" => self.write("saved.json", value.as_bytes()),
            k if ME.contains(&k) => self.me_set(k, Some(value)),
            "theme" | "accent" => self.pref_set(key, Some(value)),
            k if is_notify(k) => self.notify.set(k, value),
            k if is_mixer(k) => self.mixer.set(k, value),
            k if is_dms(k) => self.dms.set(k, value),
            _ => {
                if let Some(url) = key.strip_prefix(ADMIN) {
                    if let Some(mut keys) = self.admin_keys() {
                        keys.insert(url.to_owned(), value.to_owned());
                        self.save_admin_keys(&keys);
                    }
                } else {
                    self.own.set(key, value);
                    if matches!(key, "racksTaken" | "accountKey") {
                        self.offer_racks();
                    }
                }
            }
        }
    }

    fn remove(&self, key: &str) {
        match key {
            k if k.starts_with(SEEN) => self.seen.remove(k),
            "name" => remove_fresh(&self.dir.join("name.txt")),
            "rooms" => remove_fresh(&self.dir.join("rooms.json")),
            "saved" => remove_fresh(&self.dir.join("saved.json")),
            k if ME.contains(&k) => self.me_set(k, None),
            "theme" | "accent" => self.pref_set(key, None),
            k if is_notify(k) => self.notify.remove(k),
            k if is_mixer(k) => self.mixer.remove(k),
            k if is_dms(k) => self.dms.remove(k),
            _ => {
                if let Some(url) = key.strip_prefix(ADMIN) {
                    if let Some(mut keys) = self.admin_keys()
                        && keys.remove(url).is_some()
                    {
                        self.save_admin_keys(&keys);
                    }
                } else {
                    self.own.remove(key);
                    if matches!(key, "racksTaken" | "accountKey") {
                        self.offer_racks();
                    }
                }
            }
        }
    }

    fn keys(&self) -> Vec<String> {
        let mut keys = self.own.keys();
        keys.extend(self.notify.keys());
        keys.extend(self.dms.keys());
        keys.extend(ME.into_iter().filter(|k| self.me_get(k).is_some()).map(String::from));
        keys.extend(
            ["theme", "accent", "saved"]
                .into_iter()
                .filter(|k| self.get(k).is_some())
                .map(String::from),
        );
        keys.extend(
            ["name", "rooms"]
                .into_iter()
                .filter(|k| self.get(k).is_some())
                .map(String::from),
        );
        keys.extend(MIXER.into_iter().filter(|k| self.get(k).is_some()).map(String::from));
        keys.extend(
            self.admin_keys()
                .unwrap_or_default()
                .into_keys()
                .map(|u| format!("{ADMIN}{u}")),
        );
        keys
    }

    fn unsure(&self) -> bool {
        let failed = self.failed.lock().map_or_default(|mut f| std::mem::take(&mut *f));
        for f in &failed {
            // still not there to read: said again next time
            if let Err(e) = read_settled(&self.dir.join(f))
                && e.kind() != io::ErrorKind::NotFound
            {
                self.noted::<()>(f, Err(e));
            }
        }
        // these are kept in memory, blank for the whole run if they couldn't be read at launch
        !failed.is_empty()
            || self.dms.failing()
            || (["account.json", "mixer.json", "notify.json", "dms.json"].iter())
                .any(|f| writable(&self.dir.join(f)).is_err())
    }

    fn lost(&self, key: &str) -> bool {
        let file = match key {
            k if ME.contains(&k) => "me.json",
            "theme" | "accent" => "settings.json",
            k if is_notify(k) => "notify.json",
            _ => return false,
        };
        !exists_fresh(&self.dir.join(file))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::me::MeFile;
    use crate::prefs;

    /// Saves now what the stores would write a moment later, on their own threads: that may be into a deleted folder.
    fn save(s: &SyncStorage) {
        for f in [&s.own, &s.seen, &s.notify, &s.dms, &s.mixer] {
            f.write_pending();
        }
    }

    /// The next launch knows what was read, so what came since counts (#631).
    #[test]
    fn read_times_are_kept_between_launches_in_their_own_file() {
        use pf_core::{KeepPeople, ReadStore as _, RoomUrl};
        let dir = std::env::temp_dir().join(format!("pf-acct-reads-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let url = RoomUrl("ws://x/room/a".into());
        let reads = BTreeMap::from([("general".to_owned(), pf_proto::Ms(7))]);
        let s = SyncStorage::open(dir.clone());
        KeepPeople(s.clone()).save(&url, &reads);
        save(&s);
        assert_eq!(KeepPeople(SyncStorage::open(dir.clone())).load(&url), reads);
        assert!(dir.join("reads.json").exists() && !dir.join("account.json").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_racks_live_with_the_mixer_and_are_offered_only_with_a_key_and_a_server_that_keeps_them() {
        let dir = std::env::temp_dir().join(format!("pf-acct-racks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = SyncStorage::open(dir.clone());
        let mixer = s.mixer_store();
        mixer.set("racks", "{}");
        assert_eq!(s.get("racks").as_deref(), Some("{}"));
        assert!(s.keys().iter().any(|k| k == "racks"));
        s.set("racksTaken", "1");
        assert_eq!(mixer.get("racksOffered"), None, "no key: it couldn't be sealed");
        s.set("accountKey", "k");
        assert_eq!(mixer.get("racksOffered").as_deref(), Some("1"));
        s.remove("racksTaken");
        assert_eq!(mixer.get("racksOffered"), None);
        s.remove("racks");
        assert_eq!(mixer.get("racks"), None);
        save(&s);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_inbox_and_the_account_share_one_history_file() {
        let dir = std::env::temp_dir().join(format!("pf-acct-dms-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = SyncStorage::open(dir.clone());
        s.dm_store().set("inbox:sam", "{}");
        s.set("inboxIn:sam 1", "[]");
        assert_eq!(s.get("inbox:sam").as_deref(), Some("{}"));
        assert!(
            s.dm_store().keys().contains(&"inboxIn:sam 1".to_owned()) && s.keys().contains(&"inbox:sam".to_owned())
        );
        save(&s);
        assert!(!s.unsure());
        // the disk refuses it: a password change must not count on it being there
        std::fs::remove_dir_all(&dir).unwrap();
        s.set("inbox:sam", "{}");
        save(&s);
        assert!(s.unsure());
    }

    #[test]
    fn scenes_and_presets_are_the_mixers_own_and_an_older_copy_in_account_json_is_left_alone() {
        let dir = std::env::temp_dir().join(format!("pf-acct-scenes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // a Next before this kept the account's copy here; the mixer never read it
        std::fs::write(dir.join("account.json"), r#"{"scenes":"[\"old\"]","account":"t"}"#).unwrap();
        let s = SyncStorage::open(dir.clone());
        let mixer = s.mixer_store();
        assert_eq!(s.get("scenes"), None);
        for k in ["scenes", "stripPresets", "presetsGone"] {
            mixer.set(k, "[1]");
            assert_eq!(s.get(k).as_deref(), Some("[1]"));
            assert!(s.keys().iter().any(|x| x == k), "{k}");
        }
        s.set("scenes", "[2]");
        s.set("scenes:base", "[3]");
        assert_eq!(mixer.get("scenes").as_deref(), Some("[2]"));
        assert_eq!(mixer.get("scenes:base").as_deref(), Some("[3]"));
        assert!(
            std::fs::read_to_string(dir.join("account.json"))
                .unwrap()
                .contains("old")
        );
        save(&s);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn damaged_keys_and_rooms_are_set_aside_not_saved_over_or_sent() {
        let dir = std::env::temp_dir().join(format!("pf-acct-damaged-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("admin-keys.json"), "{half").unwrap();
        std::fs::write(dir.join("rooms.json"), "[half").unwrap();
        let s = SyncStorage::open(dir.clone());
        assert_eq!(s.get("rooms"), None);
        s.set("adminKey:x", "k");
        let kept: Vec<String> = (std::fs::read_dir(&dir).unwrap())
            .map(|f| f.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".json.bad-"))
            .collect();
        assert_eq!(kept.len(), 2, "{kept:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_is_unknown_not_empty_and_only_until_it_can() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("pf-acct-unread-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = SyncStorage::open(dir.clone());
        let files = [
            "admin-keys.json",
            "rooms.json",
            "saved.json",
            "name.txt",
            "me.json",
            "settings.json",
        ];
        s.set("adminKey:a", "k1");
        s.set("rooms", r#"[{"address":"jam","password":"pw","t":1}]"#);
        s.set("saved", "[]");
        s.set("name", "Riff");
        s.set("statusText", "practising");
        s.set("theme", "midnight");
        assert!(!s.unsure());
        let mode = |m| {
            for f in files {
                std::fs::set_permissions(dir.join(f), std::fs::Permissions::from_mode(m)).unwrap();
            }
        };
        mode(0o000);
        for k in ["adminKey:a", "rooms", "saved", "name", "statusText", "theme"] {
            assert_eq!(s.get(k), None);
            assert!(s.unsure(), "{k}: unknown");
            s.set(k, "[]"); // made without what it holds
        }
        assert!(s.unsure() && s.unsure(), "for as long as they can't be read");
        mode(0o600);
        assert!(s.unsure(), "what was read before this is still unknown");
        assert!(!s.unsure());
        assert_eq!(s.get("adminKey:a").as_deref(), Some("k1"));
        assert!(s.get("rooms").unwrap().contains("jam"));
        assert_eq!(s.get("name").as_deref(), Some("Riff"));
        assert_eq!(s.get("statusText").as_deref(), Some("practising"));
        s.set("adminKey:b", "k2");
        assert_eq!(s.get("adminKey:b").as_deref(), Some("k2"), "saved again, no restart");
        // a mixer.json that can't be read at launch: unsure for the whole run
        std::fs::write(dir.join("mixer.json"), "{}").unwrap();
        std::fs::set_permissions(dir.join("mixer.json"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let s = SyncStorage::open(dir.clone());
        std::fs::set_permissions(dir.join("mixer.json"), std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(s.unsure() && s.unsure());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_missing_settings_file_is_lost_not_cleared() {
        let dir = std::env::temp_dir().join(format!("pf-acct-lost-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = SyncStorage::open(dir.clone());
        assert!(s.lost("pic") && s.lost("accent") && s.lost("notifyToast") && !s.lost("rooms"));
        s.set("statusText", "practising");
        s.remove("statusText");
        assert!(!s.lost("statusText"), "cleared on purpose");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rooms_and_name_are_next_s_own_files_and_the_rest_the_accounts() {
        let dir = std::env::temp_dir().join(format!("pf-acct-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = SyncStorage::open(dir.clone());
        s.set("name", "Riff");
        s.set("rooms", r#"[{"address":"jam","password":"","t":1}]"#);
        s.set("adminKey:wss://x/room/jam", "k1");
        s.set("account", "token");
        assert_eq!(std::fs::read_to_string(dir.join("name.txt")).unwrap(), "Riff");
        assert!(std::fs::read_to_string(dir.join("rooms.json")).unwrap().contains("jam"));
        assert_eq!(s.get("adminKey:wss://x/room/jam").as_deref(), Some("k1"));
        s.forgot("old", 5);
        s.forgot("older", 6);
        s.forgot("old", 7);
        assert_eq!(
            s.get("roomsGone").unwrap(),
            r#"[{"address":"old","t":7},{"address":"older","t":6}]"#
        );
        for i in 0..49 {
            s.forgot(&format!("r{i}"), 10 + i);
        }
        assert!(s.get("roomsGone").unwrap().contains("older"), "none of 50 falls off");
        // what an account syncs lands in Next's own files, by today's keys
        s.set("statusText", "practising");
        s.set("statusEmoji", "🎸");
        s.set("statusUntil", "99");
        s.set("dnd", "1");
        s.set("presence", "idle"); // Do Not Disturb wins
        s.set("theme", "midnight");
        s.set("accent", "#14b8a6");
        s.set("saved", "[]");
        s.set("notifyToast", "off");
        s.set("mute:wss://x/room/jam", "0");
        let me = MeFile::load(&dir).me;
        assert_eq!(
            (me.status.text.as_str(), me.status.emoji.as_str()),
            ("practising", "🎸")
        );
        assert_eq!(me.status.status_until, Some(99));
        assert_eq!(s.get("dnd").as_deref(), Some("1"));
        assert_eq!(s.get("presence"), None, "the server refuses presence dnd");
        s.remove("dnd");
        assert_eq!(s.get("dnd"), None);
        assert_eq!(prefs::load(&dir).theme, "midnight");
        assert_eq!(s.get("accent").as_deref(), Some("#14b8a6"));
        assert_eq!(s.get("saved").as_deref(), Some("[]"));
        assert_eq!(s.notify_store().get("notifyToast").as_deref(), Some("off"));
        assert_eq!(s.get("mute:wss://x/room/jam").as_deref(), Some("0"));
        s.remove("statusText");
        assert_eq!(s.get("statusText"), None);
        s.remove("rooms");
        s.remove("adminKey:wss://x/room/jam");
        assert_eq!(s.get("rooms"), None);
        assert_eq!(s.get("adminKey:wss://x/room/jam"), None);
        save(&s);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
