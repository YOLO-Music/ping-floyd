//! Rooms joined on this device and the name last used, in Next's own settings folder (ADR-003, ADR-040).
//! `rooms.json` has today's `localStorage.rooms` shape: `[{address, password, t}]`, newest first.
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError, mpsc};
use std::{fs, time::Duration};

use pf_core::{ROOMS_MAX, RoomUrl};
use serde::{Deserialize, Serialize};

/// The room server the app uses unless `--server` says otherwise.
pub const DEFAULT_SERVER: &str = "wss://ping.shittydev.com";

/// A room joined on this device and the password that worked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRoom {
    /// A room name, or a host's address as typed.
    pub address: String,
    /// Kept as typed, like today's app (plain text on the device).
    pub password: String,
    /// When it was saved (ms), as `t` in today's file.
    #[serde(default)]
    pub t: u64,
    /// When this password was saved, if before `t`: joining again moves `t` but proves nothing about the password (the
    /// server lets a remembered person in with any), so of two computers' passwords the later `p` is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p: Option<u64>,
}

/// The display name and picture a saved room last said it has (#621, #622), for the rail before connecting. Next's own
/// file: `rooms.json` is synced and keeps today's shape.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Look {
    /// The admin's display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A PNG or GIF data URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pic: Option<String>,
}

/// The saved rooms and name, on disk.
#[derive(Debug, Clone)]
pub struct Saved {
    dir: PathBuf,
    /// Newest first.
    pub rooms: Vec<SavedRoom>,
    /// The name last used.
    pub name: String,
    /// Admin keys by room URL.
    keys: BTreeMap<String, String>,
    /// The room last joined on this computer. Not synced: the list's order follows every computer's joins.
    last: String,
    /// Looks by room id.
    looks: BTreeMap<String, Look>,
}

/// A room's id: a room name is case-less, a host's address stays as typed.
#[must_use]
pub fn room_id(address: &str) -> String {
    let a = address.trim();
    if is_room(a) { a.to_lowercase() } else { a.to_string() }
}

/// A name is a room on the room server; a dot or colon means a friend hosting.
#[must_use]
pub fn is_room(address: &str) -> bool {
    !address.contains(['.', ':'])
}

/// The WebSocket address for what the user typed (as `urlFor` in today's app.ts).
#[must_use]
pub fn room_url(server: &str, address: &str) -> RoomUrl {
    let a = address.trim();
    RoomUrl(if a.starts_with("ws://") || a.starts_with("wss://") {
        a.to_string()
    } else if is_room(a) {
        format!("{}/room/{}", server.trim_end_matches('/'), a.to_lowercase())
    } else if a.contains(':') {
        format!("ws://{a}")
    } else {
        format!("ws://{a}:7777")
    })
}

/// Files a copy in memory was to be made of, that couldn't be read: that copy is blank, so it's never written over them.
static UNREADABLE: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// `path`'s bytes, trying again for a moment (a scanner or a backup may hold it).
pub(crate) fn read_settled(path: &Path) -> io::Result<Vec<u8>> {
    let mut tries = 0;
    loop {
        // a write not in place yet is what the file says
        let read = {
            let late = late();
            fs::read(late.get(path).map_or(path, PathBuf::as_path))
        };
        match read {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                tries += 1;
                if tries == 4 {
                    tracing::warn!("reading {}: {e}; leaving it as it is", path.display());
                    return Err(e);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            done => return done,
        }
    }
}

/// Notes whether the copy in memory of `path` holds what the file does (`writable`).
pub(crate) fn loaded(path: &Path, ok: bool) {
    if let Ok(mut u) = UNREADABLE.lock() {
        if ok {
            u.remove(path);
        } else {
            u.insert(path.to_path_buf());
        }
    }
}

pub(crate) fn writable(path: &Path) -> io::Result<()> {
    if UNREADABLE.lock().is_ok_and(|u| u.contains(path)) {
        return Err(io::Error::other(
            "the file couldn't be read, so it isn't written over. Restart the app to try again.",
        ));
    }
    Ok(())
}

/// What to tell the user about the files under `dir` this run won't write, if any.
pub(crate) fn cant_read(dir: &Path) -> Option<String> {
    let u = UNREADABLE.lock().ok()?;
    let names: Vec<String> = (u.iter().filter(|p| p.parent() == Some(dir)))
        .filter_map(|p| Some(p.file_name()?.to_string_lossy().into_owned()))
        .collect();
    (!names.is_empty()).then(|| {
        format!(
            "Couldn't read {}, so changes to it aren't saved. Restart the app to try again.",
            names.join(", ")
        )
    })
}

/// Writes a copy kept in memory to its file (`write_fresh`), unless that copy never held what the file does.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    writable(path)?;
    write_fresh(path, bytes)
}

/// Writes `bytes` to `path` through a temp file, flushed to disk before it is renamed over, so a crash or a power cut
/// leaves the old file or the new one, never half or empty. A flush takes milliseconds, so the window's thread leaves
/// it and the rename to the saver's (`mark_ui_thread`).
/// For what was just read from the file; a copy kept in memory goes by `write_atomic`.
// shortcut: a flush or rename that fails on the saver's thread is only logged; tell the user if it ever shows up
pub(crate) fn write_fresh(path: &Path, bytes: &[u8]) -> io::Result<()> {
    // each write its own: the app and the account task may save one file at once
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let tmp = path.with_extension(format!("{}.tmp", NEXT.fetch_add(1, Ordering::Relaxed)));
    let later = ON_UI.get();
    let done = fs::File::create(&tmp)
        .and_then(|mut f| {
            f.write_all(bytes)?;
            if later { Ok(()) } else { f.sync_all() }
        })
        .and_then(|()| {
            let mut late = late();
            if later {
                late.insert(path.to_path_buf(), tmp.clone());
                let _ = SAVER.send(Job::Place(path.to_path_buf(), tmp.clone()));
                Ok(())
            } else {
                late.remove(path); // an older write still waiting mustn't land over this one
                fs::rename(&tmp, path)
            }
        });
    if done.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    done
}

/// Removes a file `write_fresh` writes, and any write of it still on the way.
pub(crate) fn remove_fresh(path: &Path) {
    let mut late = late();
    late.remove(path);
    let _ = fs::remove_file(path);
}

/// Whether the file is there, or on its way.
pub(crate) fn exists_fresh(path: &Path) -> bool {
    late().contains_key(path) || path.exists()
}

thread_local! {
    static ON_UI: Cell<bool> = const { Cell::new(false) };
}

/// Says this is the window's thread: its writes never wait for the disk.
pub fn mark_ui_thread() {
    ON_UI.set(true);
}

/// The writes not in place yet: the file, and the temp file that holds its newest bytes.
static LATE: LazyLock<Mutex<HashMap<PathBuf, PathBuf>>> = LazyLock::new(Mutex::default);

fn late() -> MutexGuard<'static, HashMap<PathBuf, PathBuf>> {
    LATE.lock().unwrap_or_else(PoisonError::into_inner)
}

enum Job {
    Place(PathBuf, PathBuf),
    Done(mpsc::Sender<()>),
}

static SAVER: LazyLock<mpsc::Sender<Job>> = LazyLock::new(|| {
    let (send, jobs) = mpsc::channel();
    std::thread::spawn(move || {
        for job in jobs {
            match job {
                Job::Place(path, tmp) => place(&path, &tmp),
                Job::Done(done) => drop(done.send(())),
            }
        }
    });
    send
});

fn place(path: &Path, tmp: &Path) {
    let current = |late: &HashMap<PathBuf, PathBuf>| late.get(path).is_some_and(|t| t == tmp);
    if current(&late()) {
        // Windows flushes only a file open for writing
        let flushed = fs::File::options().write(true).open(tmp).and_then(|f| f.sync_all());
        let mut late = late();
        if current(&late) {
            late.remove(path);
            match flushed.and_then(|()| fs::rename(tmp, path)) {
                Ok(()) => return,
                Err(e) => tracing::warn!("not saving {}: {e}", path.display()),
            }
        }
    }
    let _ = fs::remove_file(tmp); // a newer write took its place, or it failed
}

/// Waits for the saver to finish what it was given (as the app quits).
pub(crate) fn flush_late() {
    let (done, wait) = mpsc::channel();
    if SAVER.send(Job::Done(done)).is_ok() {
        let _ = wait.recv();
    }
}

/// Reads a JSON file into a copy kept in memory: one that can't be read is the default, and is never written over.
pub(crate) fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    let read = read_fresh(path);
    loaded(path, read.is_ok());
    read.unwrap_or_default()
}

/// Reads a JSON file. A file that is missing is the default. One that won't parse is set aside as `<file>.bad-<ms>`
/// (never overwritten by the next save) and the default is used.
pub(crate) fn read_fresh<T: serde::de::DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    let bytes = match read_settled(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
        read => read?,
    };
    serde_json::from_slice(&bytes).or_else(|e| {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let bad = path.with_extension(format!("json.bad-{ms}"));
        tracing::warn!("{} is damaged ({e}); kept as {}", path.display(), bad.display());
        fs::rename(path, &bad)?;
        Ok(T::default())
    })
}

/// Why `address` can't be a room, in today's words (connect.ts `addressError`); `None` when it can.
#[must_use]
pub fn address_error(address: &str) -> Option<&'static str> {
    let a = address.trim();
    if a.is_empty() {
        return Some("Enter a room name or the host's address, or host a server yourself.");
    }
    if a.contains("#join=") {
        return Some("That invite link isn't valid: ask for a new one.");
    }
    let name_ok = a.len() <= 40 && a.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if is_room(a) && !name_ok {
        return Some("Room names use letters, numbers and dashes (up to 40).");
    }
    None
}

impl Saved {
    /// Reads `dir`. A missing file is an empty list; a damaged one is kept as `.bad-<time>` and not overwritten.
    #[must_use]
    pub fn load(dir: &Path) -> Self {
        let name = read_text(&dir.join("name.txt"));
        loaded(&dir.join("name.txt"), name.is_ok());
        Self {
            dir: dir.to_path_buf(),
            rooms: read_json(&dir.join("rooms.json")),
            name: name.unwrap_or_default(),
            keys: read_json(&dir.join("admin-keys.json")),
            last: read_text(&dir.join("last-room.txt")).unwrap_or_default(),
            looks: read_json(&dir.join("room-looks.json")),
        }
    }

    /// Reads the files again (the account may have changed them). What can't be read now stays as it is here.
    pub fn reload(&mut self) {
        fn again<T>(path: &Path, read: io::Result<T>, here: &mut T) {
            if let Ok(new) = read {
                *here = new;
                loaded(path, true);
            }
        }
        let at = |f: &str| self.dir.join(f);
        let (rooms, name, keys) = (at("rooms.json"), at("name.txt"), at("admin-keys.json"));
        again(&rooms, read_fresh(&rooms), &mut self.rooms);
        again(&name, read_text(&name), &mut self.name);
        again(&keys, read_fresh(&keys), &mut self.keys);
    }

    /// The saved room the user typed, ignoring case (a host's address is kept as typed).
    #[must_use]
    pub fn find(&self, typed: &str) -> Option<&SavedRoom> {
        let id = room_id(typed);
        self.rooms.iter().find(|r| r.address.eq_ignore_ascii_case(&id))
    }

    /// The room to open at launch: the last joined here (else the newest), if it is a named room (a friend's host is often
    /// off and would sit retrying every launch) and a name is saved (boot.js).
    #[must_use]
    pub fn launch(&self) -> Option<&SavedRoom> {
        (self.rooms.iter().find(|r| r.address == self.last))
            .or(self.rooms.first())
            .filter(|r| is_room(&r.address) && !self.name.is_empty())
    }

    /// Puts a joined room first (replacing its older entry) and remembers the name. Its saved password joining again, or
    /// none typed, doesn't make that password any newer (`SavedRoom::p`). The oldest ones past the limit go (`ROOMS_MAX`): their
    /// addresses.
    pub fn remember(&mut self, address: &str, password: &str, name: &str, now_ms: u64) -> io::Result<Vec<String>> {
        let id = room_id(address);
        let (password, p) = match self.find(&id) {
            Some(had) if password.is_empty() || password == had.password => {
                (had.password.clone(), Some(had.p.unwrap_or(had.t)))
            }
            _ => (password.to_string(), None),
        };
        self.rooms.retain(|r| !r.address.eq_ignore_ascii_case(&id));
        self.last.clone_from(&id);
        self.rooms.insert(
            0,
            SavedRoom {
                address: id,
                password,
                t: now_ms,
                p,
            },
        );
        let cut = self.rooms.split_off(self.rooms.len().min(ROOMS_MAX));
        self.write()?;
        write_atomic(&self.dir.join("last-room.txt"), self.last.as_bytes())?;
        self.set_name(name)?;
        Ok(cut.into_iter().map(|r| r.address).collect())
    }

    /// A password this computer set for the room, which the room took: newer than any other, even one saved before.
    pub fn changed(&mut self, address: &str, password: &str, now_ms: u64) -> io::Result<Vec<String>> {
        let (id, name) = (room_id(address), self.name.clone());
        self.rooms.retain(|r| r.address != id);
        self.remember(&id, password, &name, now_ms)
    }

    /// Remembers the name.
    pub fn set_name(&mut self, name: &str) -> io::Result<()> {
        self.name = name.trim().to_string();
        write_atomic(&self.dir.join("name.txt"), self.name.as_bytes())
    }

    /// Forgets a room (case-insensitively), with its admin key.
    pub fn forget(&mut self, address: &str) -> io::Result<()> {
        let id = room_id(address);
        self.rooms.retain(|r| !r.address.eq_ignore_ascii_case(&id));
        if self.looks.remove(&id).is_some() {
            self.write_looks()?;
        }
        self.write()
    }

    /// What to call a room: its display name, else its address.
    #[must_use]
    pub fn title(&self, address: &str) -> String {
        let name = self.looks.get(&room_id(address)).and_then(|l| l.name.clone());
        name.unwrap_or_else(|| address.to_string())
    }

    /// The title with the address beside it when they differ: an admin picks the name, so two rooms can share one.
    #[must_use]
    pub fn title_at(&self, address: &str) -> String {
        let title = self.title(address);
        if title.eq_ignore_ascii_case(address) {
            title
        } else {
            format!("{title} ({})", room_id(address))
        }
    }

    /// The room's picture, a data URL, if it has one.
    #[must_use]
    pub fn pic(&self, address: &str) -> Option<&str> {
        self.looks.get(&room_id(address))?.pic.as_deref()
    }

    /// Keeps what a room says it looks like; writes only on a change.
    pub fn set_look(&mut self, address: &str, name: Option<&str>, pic: Option<&str>) -> io::Result<()> {
        let id = room_id(address);
        let look = Look {
            name: name.map(str::to_string),
            pic: pic.map(str::to_string),
        };
        if self.looks.get(&id).cloned().unwrap_or_default() == look {
            return Ok(());
        }
        if look == Look::default() {
            self.looks.remove(&id);
        } else {
            self.looks.insert(id, look);
        }
        self.write_looks()
    }

    fn write_looks(&self) -> io::Result<()> {
        write_atomic(
            &self.dir.join("room-looks.json"),
            serde_json::to_string(&self.looks)?.as_bytes(),
        )
    }

    /// This room's admin key, if the room gave us one.
    #[must_use]
    pub fn key_for(&self, url: &str) -> Option<String> {
        self.keys.get(url).cloned()
    }

    /// Keeps the admin key a room gave us (`adminKey:<url>` today).
    pub fn set_key(&mut self, url: &str, key: &str) -> io::Result<()> {
        self.keys.insert(url.to_string(), key.to_string());
        write_atomic(
            &self.dir.join("admin-keys.json"),
            serde_json::to_string(&self.keys)?.as_bytes(),
        )
    }

    fn write(&self) -> io::Result<()> {
        write_atomic(
            &self.dir.join("rooms.json"),
            serde_json::to_string(&self.rooms)?.as_bytes(),
        )
    }
}

/// A text file, trimmed; a missing one is empty.
fn read_text(path: &Path) -> io::Result<String> {
    match read_settled(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        read => Ok(String::from_utf8_lossy(&read?).trim().to_string()),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn addresses_become_urls() {
        let s = DEFAULT_SERVER;
        assert_eq!(room_url(s, " Jam ").0, "wss://ping.shittydev.com/room/jam");
        assert_eq!(room_url("ws://127.0.0.1:8787/", "x").0, "ws://127.0.0.1:8787/room/x");
        assert_eq!(room_url(s, "100.1.2.3").0, "ws://100.1.2.3:7777");
        assert_eq!(room_url(s, "10.0.0.2:9000").0, "ws://10.0.0.2:9000");
        assert_eq!(room_url(s, "ws://h/room/a").0, "ws://h/room/a");
    }

    #[test]
    fn rooms_are_kept_newest_first_and_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("pf-rooms-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut s = Saved::load(&dir);
        assert_eq!(s.rooms, []);
        s.remember("Jam", "pw", " Ann ", 1).unwrap();
        s.remember("other", "", "Ann", 2).unwrap();
        s.remember("JAM", "pw2", "Ann", 3).unwrap();
        let back = Saved::load(&dir);
        let names: Vec<_> = back.rooms.iter().map(|r| r.address.as_str()).collect();
        assert_eq!(names, ["jam", "other"]);
        assert_eq!((back.rooms[0].password.as_str(), back.name.as_str()), ("pw2", "Ann"));
        let mut back = back;
        back.forget("jam").unwrap();
        assert_eq!(Saved::load(&dir).rooms.len(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_saved_room_keeps_its_name_and_picture_until_it_is_forgotten() {
        let dir = tmp("look");
        let mut s = Saved::load(&dir);
        s.remember("jam", "pw", "Ann", 1).unwrap();
        assert_eq!((s.title("jam"), s.pic("jam")), ("jam".to_string(), None));
        s.set_look("Jam", Some("The Band"), Some("data:image/png;base64,AA"))
            .unwrap();
        let mut s = Saved::load(&dir);
        assert_eq!(
            (s.title("jam").as_str(), s.pic("JAM")),
            ("The Band", Some("data:image/png;base64,AA"))
        );
        let synced = fs::read_to_string(dir.join("rooms.json")).unwrap();
        assert_eq!(synced, r#"[{"address":"jam","password":"pw","t":1}]"#, "today's shape");
        assert_eq!(
            (s.title_at("Jam"), s.title_at("other")),
            ("The Band (jam)".to_string(), "other".to_string())
        );
        s.set_look("jam", None, None).unwrap();
        assert_eq!(Saved::load(&dir).title("jam"), "jam");
        s.set_look("jam", Some("Again"), None).unwrap();
        s.forget("jam").unwrap();
        assert_eq!(Saved::load(&dir).title("jam"), "jam");
        fs::remove_dir_all(&dir).unwrap();
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pf-rooms-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn past_the_limit_the_oldest_room_goes_and_is_named() {
        let dir = tmp("limit");
        let mut s = Saved::load(&dir);
        let max = pf_core::ROOMS_MAX;
        for i in 0..max {
            assert_eq!(s.remember(&format!("r{i}"), "pw", "Ann", i as u64).unwrap(), [""; 0]);
        }
        assert_eq!(s.remember("one-more", "pw", "Ann", 99).unwrap(), ["r0"]);
        assert_eq!(s.changed("one-more", "new", 100).unwrap(), [""; 0]);
        let back = Saved::load(&dir);
        assert_eq!(back.rooms.len(), max);
        assert!(back.find("r0").is_none() && back.find("r1").is_some());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_torn_rooms_file_is_kept_aside_not_overwritten() {
        let dir = tmp("torn");
        let mut s = Saved::load(&dir);
        for (i, a) in ["a", "b", "c"].iter().enumerate() {
            s.remember(a, "pw", "Ann", i as u64).unwrap();
        }
        let full = fs::read_to_string(dir.join("rooms.json")).unwrap();
        fs::write(dir.join("rooms.json"), &full[..full.len() / 2]).unwrap();
        let mut s = Saved::load(&dir);
        assert_eq!(s.rooms, []);
        s.remember("d", "pw", "Ann", 9).unwrap();
        let aside: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("rooms.json.bad-"))
            .collect();
        assert_eq!(aside.len(), 1);
        let kept = fs::read_to_string(dir.join(&aside[0])).unwrap();
        assert_eq!(kept, full[..full.len() / 2], "the damaged file is kept as it was");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saving_leaves_no_temp_file_and_names_survive() {
        let dir = tmp("atomic");
        let mut s = Saved::load(&dir);
        s.remember("jam", "", "Ann", 1).unwrap();
        s.set_key("ws://h/room/jam", "k1").unwrap();
        let mut names: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["admin-keys.json", "last-room.txt", "name.txt", "rooms.json"]);
        assert_eq!(Saved::load(&dir).key_for("ws://h/room/jam").as_deref(), Some("k1"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_hosts_address_is_found_and_forgotten_whatever_its_case() {
        let dir = tmp("host");
        let mut s = Saved::load(&dir);
        s.remember("MyPC.tail1234.ts.net", "", "Ann", 1).unwrap();
        assert!(s.find(" mypc.TAIL1234.ts.net ").is_some());
        s.forget("MYPC.tail1234.ts.net").unwrap();
        assert_eq!(s.rooms, []);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn launch_opens_only_a_named_room_and_only_with_a_name() {
        let dir = tmp("launch");
        let mut s = Saved::load(&dir);
        s.remember("jam", "pw", "Ann", 1).unwrap();
        assert_eq!(s.launch().map(|r| r.address.as_str()), Some("jam"));
        s.remember("100.1.2.3", "", "Ann", 2).unwrap();
        assert!(s.launch().is_none(), "a host's address is not launched into");
        s.name.clear();
        s.remember("jam", "pw", "", 3).unwrap();
        assert!(s.launch().is_none(), "no name, no launch");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn joining_again_never_makes_the_saved_password_newer() {
        let dir = tmp("again");
        let mut s = Saved::load(&dir);
        s.remember("jam", "pw", "Ann", 1).unwrap();
        s.remember("jam", "pw", "Ann", 5).unwrap();
        s.remember("jam", "", "Ann", 6).unwrap();
        let r = Saved::load(&dir).rooms[0].clone();
        assert_eq!((r.password.as_str(), r.t, r.p), ("pw", 6, Some(1)));
        s.remember("jam", "new", "Ann", 7).unwrap();
        let r = Saved::load(&dir).rooms[0].clone();
        assert_eq!((r.password.as_str(), r.t, r.p), ("new", 7, None));
        s.remember("jam", "new", "Ann", 8).unwrap();
        s.changed("jam", "new", 9).unwrap();
        let r = Saved::load(&dir).rooms[0].clone();
        assert_eq!((r.t, r.p), (9, None), "set again on purpose");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn launch_opens_the_room_last_joined_here_not_the_one_another_computer_joined() {
        let dir = tmp("last");
        let mut s = Saved::load(&dir);
        s.remember("theirs", "pw", "Ann", 1).unwrap();
        s.remember("ours", "pw", "Ann", 2).unwrap();
        // a sync puts the other computer's newer join first
        let synced = r#"[{"address":"theirs","password":"pw","t":9},{"address":"ours","password":"pw","t":2}]"#;
        fs::write(dir.join("rooms.json"), synced).unwrap();
        s.reload();
        assert_eq!(s.launch().unwrap().address, "ours");
        assert_eq!(Saved::load(&dir).launch().unwrap().address, "ours");
        s.forget("ours").unwrap();
        assert_eq!(s.launch().unwrap().address, "theirs");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bad_addresses_get_todays_words() {
        assert!(address_error("jam").is_none());
        assert!(address_error("10.0.0.2:9000").is_none());
        assert!(address_error("").unwrap().starts_with("Enter a room name"));
        assert!(address_error("my room").unwrap().starts_with("Room names use"));
        assert!(address_error(&"a".repeat(41)).unwrap().starts_with("Room names use"));
        assert!(address_error("x#join=abc").unwrap().contains("invite link"));
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_is_never_written_over() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tmp("locked");
        let path = dir.join("admin-keys.json");
        fs::write(&path, r#"{"a":"made-up"}"#).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        let mut s = Saved::load(&dir);
        assert!(s.set_key("b", "k").is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(
            s.set_key("c", "k").is_err(),
            "nor once it reads again: what's in it was never loaded"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), r#"{"a":"made-up"}"#);
        assert!(cant_read(&dir).unwrap().contains("admin-keys.json"));
        // reading it again brings what it holds: then it can be saved
        s.reload();
        s.set_key("c", "k").unwrap();
        let back = Saved::load(&dir);
        assert_eq!(
            (back.key_for("a"), back.key_for("c")),
            (Some("made-up".into()), Some("k".into()))
        );
        // a copy that was read stays, and still saves, when a later read fails
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        s.reload();
        s.set_key("d", "k").unwrap();
        assert_eq!(Saved::load(&dir).key_for("a").as_deref(), Some("made-up"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_write_from_the_window_is_read_at_once_and_lands_the_newest() {
        let dir = std::env::temp_dir().join(format!("pf-late-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("late.json");
        mark_ui_thread(); // this test's thread only
        write_fresh(&file, b"one").unwrap();
        write_fresh(&file, b"two").unwrap();
        assert_eq!(read_settled(&file).unwrap(), b"two");
        assert!(exists_fresh(&file));
        flush_late();
        assert_eq!(fs::read(&file).unwrap(), b"two");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "no temp file is left");
        write_fresh(&file, b"three").unwrap();
        remove_fresh(&file);
        flush_late();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "a removed file stays gone");
        let _ = fs::remove_dir_all(&dir);
    }
}
