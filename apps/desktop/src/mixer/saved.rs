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

/// Quitting waits this long for what isn't on disk yet: a stuck disk can't hang it.
const QUIT_WAIT: Duration = Duration::from_secs(1);

/// The stores with a write on its way, one entry per writer thread: what quitting has to finish.
static UNSAVED: Mutex<Vec<FileStorage>> = Mutex::new(Vec::new());

/// Flushes the stores as the app quits.
pub fn save_on_quit(cx: &mut gpui::App) {
    cx.on_app_quit(|_| {
        flush_saves();
        async {}
    })
    .detach();
}

/// Writes what every store still holds. For the ways out of the app: a writer thread dies with the process.
pub fn flush_saves() {
    let stores = UNSAVED.lock().map_or_default(|s| s.clone());
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        stores.iter().for_each(FileStorage::write_pending);
        crate::rooms::flush_late();
        let _ = done.send(());
    });
    if wait.recv_timeout(QUIT_WAIT).is_err() {
        tracing::warn!("quitting before everything was saved");
    }
}

/// A `pf_core::Storage` over `<settings>/mixer.json`; its clones share one map.
#[derive(Clone)]
pub struct FileStorage {
    path: PathBuf,
    map: Arc<Mutex<BTreeMap<String, String>>>,
    /// The map has changes no write has taken yet.
    pending: Arc<AtomicBool>,
    /// The last write failed: what's in memory isn't on the disk.
    failed: Arc<AtomicBool>,
    /// Held while writing, so an older map never lands after a newer one.
    writing: Arc<Mutex<()>>,
    /// Today's settings folder, read for racks Next hasn't saved yet.
    today: Option<PathBuf>,
}

impl FileStorage {
    /// Reads `path`. A missing file is empty; a damaged one is set aside first, so no save writes over it.
    #[must_use]
    pub fn open(path: PathBuf) -> Self {
        // one that can't be read at all stays where it is and is never written (`rooms::writable`)
        let read = crate::rooms::read_settled(&path);
        let found = !matches!(&read, Err(e) if e.kind() == std::io::ErrorKind::NotFound);
        crate::rooms::loaded(&path, read.is_ok() || !found);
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
            failed: Arc::default(),
            writing: Arc::default(),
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
    fn save_soon(&self) {
        if self.pending.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Ok(mut unsaved) = UNSAVED.lock() {
            unsaved.push(self.clone());
        }
        let this = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(SETTLE);
            this.write_pending();
            if let Ok(mut unsaved) = UNSAVED.lock()
                && let Some(i) = unsaved.iter().position(|s| Arc::ptr_eq(&s.map, &this.map))
            {
                unsaved.swap_remove(i);
            }
        });
    }

    /// Writes what no write has taken yet; returns once any write under way is done too.
    pub(crate) fn write_pending(&self) {
        let _writing = self.writing.lock();
        if !self.pending.swap(false, Ordering::AcqRel) {
            return;
        }
        let snapshot = self.map.lock().map(|m| m.clone());
        if let Ok(m) = snapshot {
            self.write(&m);
        }
    }

    fn write(&self, map: &BTreeMap<String, String>) {
        let done = serde_json::to_vec(map)
            .map_err(std::io::Error::other)
            .and_then(|b| crate::rooms::write_atomic(&self.path, &b));
        self.failed.store(done.is_err(), Ordering::Release);
        if let Err(e) = done {
            tracing::warn!("not saving {}: {e}", self.path.display());
        }
    }

    /// The last write failed; it's tried again.
    pub(crate) fn failing(&self) -> bool {
        let failed = self.failed.load(Ordering::Acquire);
        if failed {
            self.save_soon();
        }
        failed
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

    #[gpui::test]
    fn what_was_just_set_is_on_disk_after_quitting(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("pf-mixer-flush-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("reads.json");
        let st = FileStorage::open(path.clone());
        st.set("seen:a", "1");
        cx.update(super::save_on_quit);
        cx.quit(); // well inside SETTLE
        assert_eq!(FileStorage::open(path).get("seen:a").as_deref(), Some("1"));
        st.write_pending(); // a quit that timed out may still be writing in the folder
        std::fs::remove_dir_all(&dir).unwrap();
    }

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

    /// #1576's review: "Restart to update" ends the process right after `flush_saves`; a save still on its way to the
    /// disk must be there by then.
    #[test]
    fn flushing_puts_the_windows_saves_on_disk() {
        let dir = std::env::temp_dir().join(format!("pf-flush-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        crate::rooms::mark_ui_thread(); // this test's thread only
        crate::rooms::write_fresh(&dir.join("saved.json"), b"[1]").unwrap();
        super::flush_saves();
        assert_eq!(std::fs::read(dir.join("saved.json")).unwrap(), b"[1]");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
