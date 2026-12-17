//! The notification settings and per-room read times on this device: `notify.json` in Next's settings folder, one flat
//! map by today's localStorage names (`notify:<url>`, `mute:<url>`, `dnd`, `seen:<url>` …, data.md), so pf-core's
//! `Storage` and `ReadStore` read them as the web app's localStorage does and an account can sync them.
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use pf_core::{ReadStore, RoomUrl, Storage};
use pf_proto::Ms;

/// The file, shared by its clones (the UI's `Notifier` and every room's `Store`).
#[derive(Clone)]
pub struct NotifyStore {
    path: PathBuf,
    map: Arc<Mutex<BTreeMap<String, String>>>,
}

impl NotifyStore {
    /// Reads `<dir>/notify.json` (missing: empty; damaged: set aside, as `rooms.json`).
    #[must_use]
    pub fn open(dir: &Path) -> Self {
        let path = dir.join("notify.json");
        Self {
            map: Arc::new(Mutex::new(crate::rooms::read_json(&path))),
            path,
        }
    }

    fn change(&self, f: impl FnOnce(&mut BTreeMap<String, String>)) {
        let Ok(mut m) = self.map.lock() else { return };
        f(&mut m);
        // shortcut: the whole (small) file on each change; batch it if read times ever write often enough to matter
        let tmp = self.path.with_extension("tmp");
        let written = serde_json::to_vec_pretty(&*m)
            .map_err(std::io::Error::other)
            .and_then(|b| fs::write(&tmp, b))
            .and_then(|()| fs::rename(&tmp, &self.path));
        if let Err(e) = written {
            tracing::warn!("saving {}: {e}", self.path.display());
        }
    }
}

impl Storage for NotifyStore {
    fn get(&self, key: &str) -> Option<String> {
        self.map.lock().ok()?.get(key).cloned()
    }
    fn set(&self, key: &str, value: &str) {
        self.change(|m| {
            m.insert(key.to_owned(), value.to_owned());
        });
    }
    fn remove(&self, key: &str) {
        self.change(|m| {
            m.remove(key);
        });
    }
    fn keys(&self) -> Vec<String> {
        self.map.lock().map_or_default(|m| m.keys().cloned().collect())
    }
}

impl ReadStore for NotifyStore {
    fn load(&self, url: &RoomUrl) -> BTreeMap<String, Ms> {
        self.get(&format!("seen:{}", url.0))
            .and_then(|v| serde_json::from_str::<BTreeMap<String, u64>>(&v).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|(c, t)| (c, Ms(t)))
            .collect()
    }
    fn save(&self, url: &RoomUrl, reads: &BTreeMap<String, Ms>) {
        let plain: BTreeMap<&str, u64> = reads.iter().map(|(c, t)| (c.as_str(), t.0)).collect();
        if let Ok(v) = serde_json::to_string(&plain) {
            self.set(&format!("seen:{}", url.0), &v);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn settings_and_read_times_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("pf-notify-store-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let s = NotifyStore::open(&dir);
        s.set("dnd", "1");
        s.set("mute:ws://x", "0");
        s.remove("mute:ws://x");
        let url = RoomUrl("ws://s/room/jam".into());
        s.save(&url, &BTreeMap::from([("general".to_string(), Ms(42))]));
        let again = NotifyStore::open(&dir);
        assert_eq!(again.get("dnd").as_deref(), Some("1"));
        assert_eq!(again.keys(), ["dnd", "seen:ws://s/room/jam"]);
        assert_eq!(again.load(&url)["general"], Ms(42));
        assert_eq!(
            again.get("seen:ws://s/room/jam").as_deref(),
            Some(r#"{"general":42}"#),
            "today's shape"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
