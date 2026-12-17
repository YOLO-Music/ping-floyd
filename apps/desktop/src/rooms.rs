//! Rooms joined on this device and the name last used, in Next's own settings folder (ADR-003, ADR-040).
//! `rooms.json` has today's `localStorage.rooms` shape: `[{address, password, t}]`, newest first.
use std::path::{Path, PathBuf};
use std::{fs, io};

use pf_core::RoomUrl;
use serde::{Deserialize, Serialize};

/// The room server the app uses unless `--server` says otherwise.
pub const DEFAULT_SERVER: &str = "wss://ping.shittydev.com";
/// Rooms kept, newest first (as today).
const KEEP: usize = 10;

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
}

/// The saved rooms and name, on disk.
#[derive(Debug, Clone)]
pub struct Saved {
    dir: PathBuf,
    /// Newest first.
    pub rooms: Vec<SavedRoom>,
    /// The name last used.
    pub name: String,
}

/// A room's id: a room name is case-less, a host's address stays as typed.
#[must_use]
pub fn room_id(address: &str) -> String {
    let a = address.trim();
    if is_room(a) { a.to_lowercase() } else { a.to_string() }
}

/// A name is a room on the room server; a dot or colon means a friend hosting.
fn is_room(address: &str) -> bool {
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

impl Saved {
    /// Reads `dir`; a missing or broken file is an empty list (nothing to lose, the next save rewrites it).
    #[must_use]
    pub fn load(dir: &Path) -> Self {
        let rooms = fs::read_to_string(dir.join("rooms.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let name = fs::read_to_string(dir.join("name.txt"))
            .unwrap_or_default()
            .trim()
            .to_string();
        Self {
            dir: dir.to_path_buf(),
            rooms,
            name,
        }
    }

    /// Puts a room first (replacing its older entry) and remembers the name.
    pub fn remember(&mut self, address: &str, password: &str, name: &str, now_ms: u64) -> io::Result<()> {
        let id = room_id(address);
        self.rooms.retain(|r| r.address != id);
        self.rooms.insert(
            0,
            SavedRoom {
                address: id,
                password: password.to_string(),
                t: now_ms,
            },
        );
        self.rooms.truncate(KEEP);
        self.name = name.trim().to_string();
        self.write()
    }

    /// Forgets a room.
    pub fn forget(&mut self, address: &str) -> io::Result<()> {
        self.rooms.retain(|r| r.address != address);
        self.write()
    }

    fn write(&self) -> io::Result<()> {
        fs::write(self.dir.join("rooms.json"), serde_json::to_string(&self.rooms)?)?;
        fs::write(self.dir.join("name.txt"), &self.name)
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
}
