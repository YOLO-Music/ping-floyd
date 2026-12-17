//! Files in chat end to end (#998): pf-core's file events drive pf-rtc's `Files`, whose signals go back to the room
//! as commands; each download's progress lands in one status map the chat's cards read. In a call (our voice
//! channel set) transfers pace themselves.

use std::collections::BTreeMap;
use std::sync::Arc;

use pf_core::{Command, FileEvent, RoomVm};
use pf_proto::ClientMsg;
use pf_rtc::transfer::Failure;
use pf_rtc::{FileInput, FileOutput, Files};
use tokio::sync::{mpsc, watch};

/// How a card's download goes, by file id.
#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// Asked; no bytes yet.
    Connecting,
    /// Receiving: percent done.
    Progress(u8),
    /// Saved where the user picked.
    Saved,
    /// In memory (a player's), whole.
    Fetched(Arc<[u8]>),
    /// Stopped, and why.
    Failed(Failure),
}

/// What the UI holds of the files.
#[derive(Clone)]
pub struct FilesView {
    /// Shares and downloads (a download marks its card `Connecting` at once).
    pub inputs: mpsc::UnboundedSender<FileInput>,
    /// Each card's download.
    pub status: watch::Receiver<BTreeMap<String, Status>>,
}

/// Runs the files on `runtime` until `events` ends. `loopback`: a test copy on one computer (`--mute-audio`), whose
/// transfers stay on loopback as its calls do.
pub fn spawn(
    runtime: &tokio::runtime::Handle,
    mut events: mpsc::UnboundedReceiver<FileEvent>,
    commands: mpsc::UnboundedSender<Command>,
    mut room: watch::Receiver<RoomVm>,
    loopback: bool,
) -> FilesView {
    let (inputs, mut ui) = mpsc::unbounded_channel::<FileInput>();
    let (status_tx, status) = watch::channel(BTreeMap::new());
    runtime.spawn(async move {
        let (files, mut out) = Files::start(loopback);
        let mut voice = false;
        loop {
            tokio::select! {
                e = events.recv() => match e {
                    Some(FileEvent::Ice(servers)) => drop(files.send(FileInput::Ice(servers))),
                    Some(FileEvent::Signal { from, file }) => drop(files.send(FileInput::Signal { from, file })),
                    None => break,
                },
                Some(input) = ui.recv() => {
                    if let FileInput::Download { id, .. } = &input {
                        status_tx.send_modify(|s| drop(s.insert(id.clone(), Status::Connecting)));
                    }
                    let _ = files.send(input);
                }
                Some(o) = out.recv() => match o {
                    FileOutput::Send(ClientMsg::Signal { to, data }) => drop(commands.send(Command::Signal { to, data })),
                    FileOutput::Send(_) => {}
                    FileOutput::Progress { id, got, size } => {
                        let pct = u8::try_from(got * 100 / size.max(1)).unwrap_or(100);
                        status_tx.send_modify(|s| drop(s.insert(id, Status::Progress(pct))));
                    }
                    FileOutput::Done { id, bytes } => {
                        let done = bytes.map_or(Status::Saved, |b| Status::Fetched(b.into()));
                        status_tx.send_modify(|s| drop(s.insert(id, done)));
                    }
                    FileOutput::Failed { id, why } => {
                        status_tx.send_modify(|s| drop(s.insert(id, Status::Failed(why))));
                    }
                },
                Ok(()) = room.changed() => {
                    let now = room.borrow_and_update().call.voice.is_some();
                    if now != voice {
                        voice = now;
                        let _ = files.send(FileInput::Voice(now));
                    }
                }
            }
        }
    });
    FilesView { inputs, status }
}

/// A received file's name as a save dialog's suggestion: no folders, no control or reserved characters, no leading
/// dots (a hidden file), never empty. The name check already matched it to the chat's 📎 line.
#[must_use]
pub fn safe_name(name: &str) -> String {
    let clean: String = pf_proto::un_bidi(name)
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim().trim_start_matches('.').trim_end_matches(['.', ' ']);
    if clean.is_empty() {
        "file".into()
    } else {
        clean.chars().take(200).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_received_name_never_leaves_the_folder() {
        assert_eq!(safe_name("../../.ssh/authorized_keys"), "_.._.ssh_authorized_keys");
        assert_eq!(safe_name("..\\..\\boot.ini"), "_.._boot.ini");
        assert_eq!(safe_name("C:\\x.txt"), "C__x.txt");
        assert_eq!(safe_name(".bashrc"), "bashrc");
        assert_eq!(safe_name("..."), "file");
        assert_eq!(safe_name("a\u{0}b\nc.txt"), "a_b_c.txt");
        assert_eq!(safe_name("photo\u{202e}gpj.exe"), "photogpj.exe");
        assert_eq!(safe_name("song.wav. "), "song.wav");
        assert_eq!(safe_name("x".repeat(300).as_str()).len(), 200);
    }
}
