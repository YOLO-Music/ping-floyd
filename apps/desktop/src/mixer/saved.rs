//! The mixer's saved values (`inputs`, `protect`, `rack:<key>`) in one JSON file in the settings folder.
// shortcut: a small JSON file written whole on each change; move it into the settings database (ADR-020) when that lands.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// A `pf_core::Storage` over `<settings>/mixer.json`; its clones share one map.
#[derive(Clone)]
pub struct FileStorage {
    path: PathBuf,
    map: Arc<Mutex<BTreeMap<String, String>>>,
}

impl FileStorage {
    /// Reads `path` (a missing or broken file is empty).
    #[must_use]
    pub fn open(path: PathBuf) -> Self {
        let map = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Self {
            path,
            map: Arc::new(Mutex::new(map)),
        }
    }

    fn write(&self, map: &BTreeMap<String, String>) {
        // through a temp file and a rename, so a crash mid-write never leaves half a file
        let tmp = self.path.with_extension("json.tmp");
        let done = serde_json::to_vec(map)
            .map_err(std::io::Error::other)
            .and_then(|b| std::fs::write(&tmp, b))
            .and_then(|()| std::fs::rename(&tmp, &self.path));
        if let Err(e) = done {
            tracing::warn!("saving the mixer: {e}");
        }
    }
}

impl pf_core::Storage for FileStorage {
    fn get(&self, key: &str) -> Option<String> {
        self.map.lock().ok()?.get(key).cloned()
    }

    fn set(&self, key: &str, value: &str) {
        if let Ok(mut m) = self.map.lock() {
            m.insert(key.to_owned(), value.to_owned());
            self.write(&m);
        }
    }

    fn remove(&self, key: &str) {
        if let Ok(mut m) = self.map.lock()
            && m.remove(key).is_some()
        {
            self.write(&m);
        }
    }

    fn keys(&self) -> Vec<String> {
        self.map
            .lock()
            .map_or_else(|_| Vec::new(), |m| m.keys().cloned().collect())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use pf_core::Storage as _;

    use super::FileStorage;

    #[test]
    fn values_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("pf-mixer-saved-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mixer.json");
        let st = FileStorage::open(path.clone());
        st.set("protect", "off");
        st.set("rack:a", "{}");
        st.remove("rack:a");
        let back = FileStorage::open(path);
        assert_eq!(back.get("protect").as_deref(), Some("off"));
        assert_eq!(back.keys(), ["protect"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
