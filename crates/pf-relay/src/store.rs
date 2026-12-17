//! `chat.json`: the room's history and settings, in the shape today's host reads and writes (ADR-040): `{ channel: [msgs],
//! '!key': value }`. Saved asynchronously and coalesced (only the newest state is ever written), through `.tmp` and a
//! rename; `flush()` writes the last state before quitting. A file that doesn't parse is kept aside as `.bad-<ms>`; a file
//! that can't be read refuses to host (starting empty would let the next message overwrite the history).
use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde_json::Value;
use tokio::sync::watch;

/// A chat file that couldn't be read: hosting refuses to start.
#[derive(Debug)]
pub struct Busy(pub io::Error);

impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Couldn't read the chat history ({}). Try again.", self.0)
    }
}
impl std::error::Error for Busy {}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

fn sibling(path: &Path, ext: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(ext);
    PathBuf::from(s)
}

/// Reads the saved state, or `None` when there is none (or it was corrupt and kept aside).
pub fn load(path: &Path) -> Result<Option<Value>, Busy> {
    // flush()'s rename at the last quit failed: its .quit is the newest chat (a half-written one is ignored)
    let quit = sibling(path, ".quit");
    match std::fs::read(&quit) {
        Ok(bytes) if serde_json::from_slice::<Value>(&bytes).is_ok() => std::fs::rename(&quit, path).map_err(Busy)?,
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(Busy(e)),
        _ => {}
    }
    match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) => Ok(Some(v)),
            Err(_) => {
                // corrupt (a crash mid-write): kept aside under its own name, so an older .bad is never replaced
                let bad = sibling(path, &format!(".bad-{}", now_ms()));
                tracing::error!("chat history unreadable, kept as {}", bad.display());
                std::fs::rename(path, bad).map_err(Busy)?;
                Ok(None)
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Busy(e)),
    }
}

fn write_now(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = sibling(path, ".tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// The writer: `save` replaces any state still waiting, so a busy room never queues writes.
pub struct Saver {
    path: PathBuf,
    tx: watch::Sender<Option<Arc<String>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Saver {
    pub fn start(path: PathBuf) -> Self {
        let (tx, mut rx) = watch::channel(None::<Arc<String>>);
        let p = path.clone();
        let task = tokio::spawn(async move {
            while rx.changed().await.is_ok() {
                let Some(text) = rx.borrow_and_update().clone() else {
                    continue;
                };
                let p = p.clone();
                // one write at a time; whatever arrived meanwhile is the next one
                let done = tokio::task::spawn_blocking(move || write_now(&p, &text)).await;
                if !matches!(done, Ok(Ok(()))) {
                    tracing::error!("chat save failed");
                }
            }
        });
        Self { path, tx, task }
    }

    pub fn save(&self, text: String) {
        self.tx.send_replace(Some(Arc::new(text)));
    }

    /// Quitting: the last state is on disk when this returns, and nothing is written after it.
    pub async fn flush(self, last: Option<String>) {
        let Self { path, tx, task } = self;
        drop(tx);
        let _ = task.await; // finishes a write in progress; the sender is gone, so the loop ends
        if let Some(text) = last {
            let p = path.clone();
            let t = text.clone();
            if !matches!(tokio::task::spawn_blocking(move || write_now(&p, &t)).await, Ok(Ok(()))) {
                // the rename failed (a virus scanner holding chat.json): the newest chat stays as .quit for the next start
                let q = sibling(&path, ".quit");
                let _ = tokio::task::spawn_blocking(move || std::fs::write(q, text)).await;
            }
        }
    }
}
