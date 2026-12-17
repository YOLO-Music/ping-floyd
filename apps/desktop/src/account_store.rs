//! What the account stores (`pf_core::Storage`): its own session in `account.json`, and the settings an account syncs that
//! Next keeps in its own files: the name (`name.txt`), Your rooms (`rooms.json`) and admin keys (`admin-keys.json`).
//! Those files are read and written as they are, so the join card and the account see one copy. Everything else it syncs
//! (`roomsGone`, `ownerKey`, ...) lives in `account.json` until Next has screens for it.
use std::collections::BTreeMap;
use std::path::PathBuf;

use pf_core::Storage;

use crate::mixer::FileStorage;
use crate::rooms::write_atomic;

/// How many forgotten rooms are kept (today's `ROOMS_GONE_MAX`).
const GONE_MAX: usize = 30;
const ADMIN: &str = "adminKey:";

/// The account's storage over Next's own files (see the module).
#[derive(Clone)]
pub struct SyncStorage {
    dir: PathBuf,
    own: FileStorage,
}

impl SyncStorage {
    /// `dir`: this copy's settings folder.
    #[must_use]
    pub fn open(dir: PathBuf) -> Self {
        Self {
            own: FileStorage::open(dir.join("account.json")),
            dir,
        }
    }

    fn file(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.dir.join(name))
            .ok()
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
    }

    fn admin_keys(&self) -> BTreeMap<String, String> {
        self.file("admin-keys.json")
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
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
            "rooms" => self.file("rooms.json"),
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
            _ => {
                if let Some(url) = key.strip_prefix(ADMIN) {
                    let mut keys = self.admin_keys();
                    keys.insert(url.to_owned(), value.to_owned());
                    self.save_admin_keys(&keys);
                } else {
                    self.own.set(key, value);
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
            _ => {
                if let Some(url) = key.strip_prefix(ADMIN) {
                    let mut keys = self.admin_keys();
                    if keys.remove(url).is_some() {
                        self.save_admin_keys(&keys);
                    }
                } else {
                    self.own.remove(key);
                }
            }
        }
    }

    fn keys(&self) -> Vec<String> {
        let mut keys = self.own.keys();
        keys.extend(
            ["name", "rooms"]
                .into_iter()
                .filter(|k| self.get(k).is_some())
                .map(String::from),
        );
        keys.extend(self.admin_keys().into_keys().map(|u| format!("{ADMIN}{u}")));
        keys
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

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
        let mut keys = s.keys();
        keys.sort();
        assert_eq!(keys, ["account", "adminKey:wss://x/room/jam", "name", "rooms"]);
        s.forgot("old", 5);
        s.forgot("older", 6);
        s.forgot("old", 7);
        assert_eq!(
            s.get("roomsGone").unwrap(),
            r#"[{"address":"old","t":7},{"address":"older","t":6}]"#
        );
        s.remove("rooms");
        s.remove("adminKey:wss://x/room/jam");
        assert_eq!(s.get("rooms"), None);
        assert_eq!(s.get("adminKey:wss://x/room/jam"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
