//! What the account stores (`pf_core::Storage`): its own session in `account.json`, and the settings an account syncs that
//! Next keeps in its own files: the name (`name.txt`), Your rooms (`rooms.json`) and admin keys (`admin-keys.json`).
//! Those files are read and written as they are, so the join card and the account see one copy. Everything else it syncs
//! (`roomsGone`, `ownerKey`, ...) lives in `account.json` until Next has screens for it.
use std::collections::BTreeMap;
use std::path::PathBuf;

use pf_core::Storage;
use pf_proto::Presence;

use crate::me::MeFile;
use crate::mixer::FileStorage;
use crate::prefs;
use crate::rooms::{read_json, write_atomic};

/// How many forgotten rooms are kept (today's `ROOMS_GONE_MAX`).
const GONE_MAX: usize = 30;
const ADMIN: &str = "adminKey:";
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

fn is_notify(k: &str) -> bool {
    NOTIFY.contains(&k) || NOTIFY_PREFIXES.iter().any(|p| k.starts_with(p))
}

/// The account's storage over Next's own files (see the module).
#[derive(Clone)]
pub struct SyncStorage {
    dir: PathBuf,
    own: FileStorage,
    /// `mixer.json`, shared with the mixer: its scenes and strip presets, the effect racks saved to the account, and
    /// whether they're offered.
    mixer: FileStorage,
    /// `notify.json`: the notification settings by today's keys, shared with the `Notifier`.
    notify: FileStorage,
}

impl SyncStorage {
    /// `dir`: this copy's settings folder.
    #[must_use]
    pub fn open(dir: PathBuf) -> Self {
        Self {
            own: FileStorage::open(dir.join("account.json")),
            notify: FileStorage::open(dir.join("notify.json")),
            mixer: FileStorage::open(dir.join("mixer.json")),
            dir,
        }
    }

    /// The notification settings' store: the `Notifier` and the account share it, so a synced change is live at once.
    #[must_use]
    pub fn notify_store(&self) -> FileStorage {
        self.notify.clone()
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
        let m = MeFile::load(&self.dir).me;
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
        let mut f = MeFile::load(&self.dir);
        let s = &mut f.me.status;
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
            "chatFont" => f.me.chat_font = v,
            "pic" => f.me.pic = v.filter(|p| p.starts_with("data:image/")),
            "profile" => f.me.profile = value.and_then(|p| serde_json::from_str(p).ok()),
            _ => return,
        }
        if let Err(e) = f.save() {
            tracing::warn!("saving {key}: {e}");
        }
    }

    fn pref_get(&self, key: &str) -> Option<String> {
        let p = prefs::load(&self.dir);
        if key == "theme" { Some(p.theme) } else { p.accent }
    }

    fn pref_set(&self, key: &str, value: Option<&str>) {
        let mut p = prefs::load(&self.dir);
        if key == "theme" {
            if let Some(v) = value {
                v.clone_into(&mut p.theme);
            }
        } else {
            p.accent = value.map(str::to_owned);
        }
        if let Err(e) = prefs::save(&self.dir, &p) {
            tracing::warn!("saving {key}: {e}");
        }
    }

    fn file(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.dir.join(name))
            .ok()
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
    }

    fn admin_keys(&self) -> BTreeMap<String, String> {
        read_json(&self.dir.join("admin-keys.json"))
    }

    fn save_admin_keys(&self, keys: &BTreeMap<String, String>) {
        let done = serde_json::to_vec(keys)
            .map_err(std::io::Error::other)
            .and_then(|b| write_atomic(&self.dir.join("admin-keys.json"), &b));
        if let Err(e) = done {
            tracing::warn!("saving admin keys: {e}");
        }
    }

    /// Signed in, a forgotten room reaches the account's other devices (`roomsGone`: the newest forget per room).
    pub fn forgot(&self, address: &str, now_ms: u64) {
        let mut gone: Vec<serde_json::Value> = self
            .get("roomsGone")
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        gone.retain(|g| g.get("address").and_then(|a| a.as_str()) != Some(address));
        gone.insert(0, serde_json::json!({ "address": address, "t": now_ms }));
        gone.truncate(GONE_MAX);
        self.set("roomsGone", &serde_json::Value::from(gone).to_string());
    }
}

impl Storage for SyncStorage {
    fn get(&self, key: &str) -> Option<String> {
        match key {
            "name" => self.file("name.txt"),
            "rooms" => {
                // a damaged one is set aside first, never sent up as it is
                let _: serde_json::Value = read_json(&self.dir.join("rooms.json"));
                self.file("rooms.json")
            }
            "saved" => self.file("saved.json"),
            k if is_mixer(k) => self.mixer.get(k),
            k if ME.contains(&k) => self.me_get(k),
            "theme" | "accent" => self.pref_get(key),
            k if is_notify(k) => self.notify.get(k),
            _ => match key.strip_prefix(ADMIN) {
                Some(url) => self.admin_keys().get(url).cloned(),
                None => self.own.get(key),
            },
        }
    }

    fn set(&self, key: &str, value: &str) {
        let written = match key {
            "name" => write_atomic(&self.dir.join("name.txt"), value.as_bytes()),
            "rooms" => write_atomic(&self.dir.join("rooms.json"), value.as_bytes()),
            "saved" => write_atomic(&self.dir.join("saved.json"), value.as_bytes()),
            k if ME.contains(&k) => return self.me_set(k, Some(value)),
            "theme" | "accent" => return self.pref_set(key, Some(value)),
            k if is_notify(k) => return self.notify.set(k, value),
            k if is_mixer(k) => return self.mixer.set(k, value),
            _ => {
                if let Some(url) = key.strip_prefix(ADMIN) {
                    let mut keys = self.admin_keys();
                    keys.insert(url.to_owned(), value.to_owned());
                    self.save_admin_keys(&keys);
                } else {
                    self.own.set(key, value);
                    if matches!(key, "racksTaken" | "accountKey") {
                        self.offer_racks();
                    }
                }
                return;
            }
        };
        if let Err(e) = written {
            tracing::warn!("saving {key}: {e}");
        }
    }

    fn remove(&self, key: &str) {
        match key {
            "name" => drop(std::fs::remove_file(self.dir.join("name.txt"))),
            "rooms" => drop(std::fs::remove_file(self.dir.join("rooms.json"))),
            "saved" => drop(std::fs::remove_file(self.dir.join("saved.json"))),
            k if ME.contains(&k) => self.me_set(k, None),
            "theme" | "accent" => self.pref_set(key, None),
            k if is_notify(k) => self.notify.remove(k),
            k if is_mixer(k) => self.mixer.remove(k),
            _ => {
                if let Some(url) = key.strip_prefix(ADMIN) {
                    let mut keys = self.admin_keys();
                    if keys.remove(url).is_some() {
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
        keys.extend(self.admin_keys().into_keys().map(|u| format!("{ADMIN}{u}")));
        keys
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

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
        std::fs::remove_dir_all(&dir).unwrap();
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
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
