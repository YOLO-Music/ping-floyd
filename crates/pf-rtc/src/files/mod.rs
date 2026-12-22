//! Files in chat over libwebrtc (chat.md "Files in chat", today's files.ts): one data-only `PeerConnection` per
//! transfer, signalled with `{ file: { want, xfer, description } }` through the room's `signal` relay, so anyone in
//! the room can fetch a file, in voice or not. Offers and answers carry their candidates (no trickling).
//!
//! The rules (the name check, the pace, the caps) are [`crate::transfer`]'s. Feed this the room's file signals; send
//! what it gives back on the room socket.
#![allow(missing_docs)] // fields named as files.ts names them; each type and variant says what it is

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use libwebrtc::data_channel::DataChannel;
use libwebrtc::prelude::{PeerConnection, PeerConnectionFactory, RtcConfiguration};
use pf_proto::{FileError, FileSignal, MemberId};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::transfer::Failure;

mod download;
mod link;
mod serve;
use download::download;
use link::{Slot, channel_events, config, local, send, wire};
use serve::serve;

/// Gathering candidates waits at most this long (today's `gathered`).
const GATHER: Duration = Duration::from_secs(3);
/// An asker gives up when no file has started this long after asking.
const ASK_WAIT: Duration = Duration::from_secs(20);
/// A sender drops a transfer whose channel never opened by then (the asker gave up after 20 s).
const SERVE_WAIT: Duration = Duration::from_secs(30);
/// The sender reads the file this much at a time.
const READ: usize = 1 << 20;
/// A ranged transfer whose asker asks for nothing this long is dropped (as on the web); short in tests.
const RANGE_IDLE: Duration = if cfg!(test) {
    Duration::from_millis(2000)
} else {
    Duration::from_secs(30)
};
/// Why a serve ended on a request it won't answer: the asker is told `failed`.
const BAD_RANGE: &str = "bad range";

/// Where a shared file's bytes are.
#[derive(Clone)]
pub enum Data {
    /// A file on disk (the paperclip, a drop): read as it's sent, so a moved or deleted one is gone.
    Path(PathBuf),
    /// Bytes in memory (a pasted picture).
    Bytes(Arc<[u8]>),
}

/// A file of ours friends may download while we're in the room.
#[derive(Clone)]
pub struct Shared {
    /// Its name as the chat's 📎 line shows it.
    pub name: String,
    pub size: u64,
    /// Its MIME type, or empty.
    pub kind: String,
    pub data: Data,
}

/// Where a download goes.
#[derive(Debug, Clone)]
pub enum Dest {
    /// This file (the user's pick); written as `<path>.part` and renamed once whole.
    Disk(PathBuf),
    /// Into memory, up to this many bytes (a player's).
    Memory(u64),
}

/// What the files task takes.
pub enum FileInput {
    /// The room's TURN/STUN servers (`welcome.iceServers`).
    Ice(Vec<pf_proto::IceServer>),
    /// A friend's file signal, as the room relayed it.
    Signal { from: MemberId, file: FileSignal },
    /// Share one of ours under this id (the chat's `[file:<id>]`).
    Share { id: String, file: Shared },
    /// Whether we're in a call: transfers then pace themselves.
    Voice(bool),
    /// Fetch file `id` from `from`; `name` is the chat's 📎 line's.
    Download {
        id: String,
        from: MemberId,
        name: String,
        to: Dest,
    },
}

/// What the files task gives back; `id` is the file's.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)] // a few per transfer: not worth a box
pub enum FileOutput {
    /// Send this file signal to `to` through the room.
    Signal { to: MemberId, file: FileSignal },
    /// Connected and receiving: `got` of `size` bytes.
    Progress { id: String, got: u64, size: u64 },
    /// Done: saved to its path, or these bytes for [`Dest::Memory`].
    Done { id: String, bytes: Option<Vec<u8>> },
    /// It stopped, and why.
    Failed { id: String, why: Failure },
}

/// The handle to the files task; dropping it ends the task (transfers running finish on their own).
pub struct Files {
    inputs: UnboundedSender<FileInput>,
}

impl Files {
    /// Starts the files task. Call it inside a tokio runtime. `loopback`: ICE on loopback adapters only (tests and test
    /// copies; it applies to every factory in the process, as the calls' does).
    #[must_use]
    pub fn start(loopback: bool) -> (Self, UnboundedReceiver<FileOutput>) {
        let (inputs, rx) = unbounded_channel();
        let (out, out_rx) = unbounded_channel();
        let task = Task {
            loopback,
            factory: None,
            rtc: config(&[]),
            shared: HashMap::new(),
            voice: Arc::new(AtomicBool::new(false)),
            serving: Arc::new(AtomicUsize::new(0)),
            downloads: HashMap::new(),
            out,
        };
        tokio::spawn(task.run(rx));
        (Self { inputs }, out_rx)
    }

    /// Hands the files task something to act on.
    pub fn send(&self, input: FileInput) -> Result<(), crate::Error> {
        self.inputs.send(input).map_err(|_| crate::Error::Stopped)
    }
}

struct Task {
    loopback: bool,
    /// Made at the first transfer and kept: one per process beside the calls' (a factory dropping beside another
    /// was suspected of a crash, #1074).
    factory: Option<PeerConnectionFactory>,
    rtc: RtcConfiguration,
    /// Ours by id; never forgotten while the app runs (a path or a pasted picture's bytes).
    shared: HashMap<String, Arc<Shared>>,
    voice: Arc<AtomicBool>,
    serving: Arc<AtomicUsize>,
    /// Our asks by transfer id: who must answer, and where their answer goes.
    downloads: HashMap<String, (MemberId, UnboundedSender<FileSignal>)>,
    out: UnboundedSender<FileOutput>,
}

impl Task {
    async fn run(mut self, mut inputs: UnboundedReceiver<FileInput>) {
        while let Some(input) = inputs.recv().await {
            self.downloads.retain(|_, (_, tx)| !tx.is_closed());
            match input {
                FileInput::Ice(servers) => self.rtc = config(&servers),
                FileInput::Share { id, file } => drop(self.shared.insert(id, Arc::new(file))),
                FileInput::Voice(on) => self.voice.store(on, Ordering::Relaxed),
                FileInput::Signal { from, file } => self.signal(from, file),
                FileInput::Download { id, from, name, to } => {
                    let xfer = new_id();
                    let (tx, rx) = unbounded_channel();
                    self.downloads.insert(xfer.clone(), (from.clone(), tx));
                    let t = Transfer {
                        pc: self.connection(),
                        out: self.out.clone(),
                        peer: from,
                        xfer,
                    };
                    let voice = self.voice.load(Ordering::Relaxed);
                    tokio::spawn(async move {
                        if let Err(why) = download(&t, &id, &name, to, voice, rx).await {
                            let _ = t.out.send(FileOutput::Failed { id, why });
                        }
                    });
                }
            }
        }
    }

    fn connection(&mut self) -> Result<PeerConnection, libwebrtc::RtcError> {
        let loopback = self.loopback;
        let factory = self.factory.get_or_insert_with(|| {
            webrtc_sys::peer_connection_factory::ffi::set_loopback_only(loopback);
            PeerConnectionFactory::default()
        });
        factory.create_peer_connection(self.rtc.clone())
    }

    fn signal(&mut self, from: MemberId, file: FileSignal) {
        if let Some(want) = file.want.clone() {
            let reply = |error| {
                let error = FileSignal {
                    want: None,
                    xfer: file.xfer.clone(),
                    description: None,
                    voice: None,
                    pings: None,
                    ready: None,
                    ranged: None,
                    error: Some(error),
                };
                send(&self.out, &from, error);
            };
            let Some(shared) = self.shared.get(&want).cloned() else {
                return reply(FileError::Gone);
            };
            let Some(slot) = Slot::take(&self.serving) else {
                return reply(FileError::Busy);
            };
            let Some(offer) = file.description.clone() else { return };
            let pc = self.connection();
            let t = Transfer {
                pc,
                out: self.out.clone(),
                peer: from,
                xfer: file.xfer.clone(),
            };
            let voice = Arc::clone(&self.voice);
            tokio::spawn(async move {
                let _slot = slot;
                if let Err(e) = serve(&t, &shared, &file, &offer.sdp, &voice).await {
                    tracing::debug!("serving a file: {e}");
                }
            });
        } else if let Some((peer, tx)) = self.downloads.get(&file.xfer)
            && *peer == from
        {
            let _ = tx.send(file);
        }
    }
}

/// A transfer's connection and its way back to the room.
struct Transfer {
    pc: Result<PeerConnection, libwebrtc::RtcError>,
    out: UnboundedSender<FileOutput>,
    peer: MemberId,
    xfer: String,
}

/// What a transfer's connection and channel say.
enum Ev {
    Channel(DataChannel),
    Open,
    Closed,
    Text(String),
    /// A pace ping (`ping:<ms>`) and when it arrived: an echo is timed then, not when the sender gets round to it.
    Ping(String, Instant),
    Bytes(Vec<u8>),
    Failed,
}

/// A random transfer id (a v4 UUID's shape, as `crypto.randomUUID`).
fn new_id() -> String {
    libwebrtc::native::create_random_uuid()
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests;
