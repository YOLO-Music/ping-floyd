//! The mixer's saved values (`inputs`, `protect`, `rack:<key>`) in one JSON file in the settings folder. A rack Next
//! hasn't saved yet is read from today's settings folder (`racks`), never written there.
// shortcut: one JSON file written whole; move it into the settings database (ADR-020) when that lands.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Changes within this long go to disk as one write (a fader drag is ~60 a second).
const SETTLE: Duration = Duration::from_millis(400);

/// A `pf_core::Storage` over `<settings>/mixer.json`; its clones share one map.
#[derive(Clone)]
pub struct FileStorage {
    path: PathBuf,
    map: Arc<Mutex<BTreeMap<String, String>>>,
    /// A write is on its way.
    pending: Arc<AtomicBool>,
    /// Today's settings folder, read for racks Next hasn't saved yet.
    today: Option<PathBuf>,
}

impl FileStorage {
    /// Reads `path`. A missing file is empty; a damaged one is set aside first, so no save writes over it.
    #[must_use]
    pub fn open(path: PathBuf) -> Self {
        // one that can't be read at all stays where it is and is never written (`read_settled`)
        let read = crate::rooms::read_settled(&path);
        let damaged = matches!(&read, Ok(b) if serde_json::from_slice::<BTreeMap<String, String>>(b).is_err());
        let map = read.ok().and_then(|b| serde_json::from_slice(&b).ok());
        if damaged {
            let at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            if let Err(e) = std::fs::rename(&path, path.with_extension(format!("json.broken-{at}"))) {
                tracing::warn!("setting a broken {} aside: {e}", path.display());
            }
        }
        let map = map.unwrap_or_default();
        Self {
            path,
            map: Arc::new(Mutex::new(map)),
            pending: Arc::new(AtomicBool::new(false)),
            today: None,
        }
    }

    /// Reads racks Next hasn't saved yet from today's settings folder `dir` (read-only).
    // shortcut: only racks under keys Next already holds come across; today's strips (`inputs`, in Electron's
    // localStorage) and scenes aren't imported, so this answers once account sync or an import brings their keys
    #[must_use]
    pub fn reading(mut self, dir: PathBuf) -> Self {
        self.today = Some(dir);
        self
    }

    /// Writes the map once things settle, on a thread of its own (never on the core's workers).
    // shortcut: a quit within SETTLE of the last change loses it; flush on quit when the app gets a quit hook.
    fn save_soon(&self) {
        if self.pending.swap(true, Ordering::AcqRel) {
            return;
        }
        let this = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(SETTLE);
            this.pending.store(false, Ordering::Release);
            let snapshot = this.map.lock().map(|m| m.clone());
            if let Ok(m) = snapshot {
                this.write(&m);
            }
        });
    }

    fn write(&self, map: &BTreeMap<String, String>) {
        if let Err(e) = crate::rooms::writable(&self.path) {
            tracing::warn!("not saving {}: {e}", self.path.display());
            return;
        }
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
        let mine = self.map.lock().ok()?.get(key).cloned();
        mine.or_else(|| super::racks::legacy(self.today.as_deref()?, key))
            .filter(|v| !v.is_empty())
    }

    fn set(&self, key: &str, value: &str) {
        if let Ok(mut m) = self.map.lock() {
            m.insert(key.to_owned(), value.to_owned());
            self.save_soon();
        }
    }

    fn remove(&self, key: &str) {
        // a key today's folder answers is kept empty, so it stays gone (an empty value reads as none)
        if self
            .today
            .as_deref()
            .and_then(|t| super::racks::legacy(t, key))
            .is_some()
        {
            return self.set(key, "");
        }
        if let Ok(mut m) = self.map.lock()
            && m.remove(key).is_some()
        {
            self.save_soon();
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
    fn a_broken_file_is_set_aside_not_written_over() {
        let dir = std::env::temp_dir().join(format!("pf-mixer-broken-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mixer.json");
        std::fs::write(&path, "{\"scenes\": half").unwrap();
        assert_eq!(FileStorage::open(path.clone()).keys(), Vec::<String>::new());
        let aside: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|f| f.unwrap().path()).collect();
        assert_eq!(aside.len(), 1);
        assert_ne!(aside[0], path);
        assert_eq!(std::fs::read_to_string(&aside[0]).unwrap(), "{\"scenes\": half");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_stays_as_it_is() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("pf-mixer-locked-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mixer.json");
        std::fs::write(&path, "{\"protect\":\"off\"}").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let st = FileStorage::open(path.clone());
        st.set("protect", "on");
        while std::sync::Arc::strong_count(&st.map) > 1 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"protect\":\"off\"}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn values_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("pf-mixer-saved-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mixer.json");
        let st = FileStorage::open(path.clone());
        st.set("protect", "off");
        st.set("rack:a", "{}");
        st.remove("rack:a");
        // each save thread holds a clone of the map until its write is done
        while std::sync::Arc::strong_count(&st.map) > 1 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let back = FileStorage::open(path);
        assert_eq!(back.get("protect").as_deref(), Some("off"));
        assert_eq!(back.keys(), ["protect"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
