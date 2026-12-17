//! Files in chat over libwebrtc (chat.md "Files in chat", today's files.ts): one data-only `PeerConnection` per
//! transfer, signalled with `{ file: { want, xfer, description } }` through the room's `signal` relay, so anyone in
//! the room can fetch a file, in voice or not. Offers and answers carry their candidates (no trickling).
//!
//! The rules (the name check, the pace, the caps) are [`crate::transfer`]'s. Feed this the room's file signals; send
//! what it gives back on the room socket.
#![allow(missing_docs)] // fields named as files.ts names them; each type and variant says what it is

use std::collections::HashMap;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use libwebrtc::data_channel::{DataChannel, DataChannelInit, DataChannelState};
use libwebrtc::prelude::{
    AnswerOptions, ContinualGatheringPolicy, IceGatheringState, OfferOptions, PeerConnection, PeerConnectionFactory,
    PeerConnectionState, RtcConfiguration, SdpType, SessionDescription,
};
use pf_proto::{FileError, FileSignal, MemberId};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::transfer::{
    BUFFERED_MAX, CHUNK, Failure, Meta, PING_EVERY_MS, Pace, RATE_WITHOUT_PINGS, SERVE_MAX, meta_ok, piece_ms,
    with_candidates,
};

/// Gathering candidates waits at most this long (today's `gathered`).
const GATHER: Duration = Duration::from_secs(3);
/// An asker gives up when no file has started this long after asking.
const ASK_WAIT: Duration = Duration::from_secs(20);
/// A sender drops a transfer whose channel never opened by then (the asker gave up after 20 s).
const SERVE_WAIT: Duration = Duration::from_secs(30);
/// The sender reads the file this much at a time.
const READ: usize = 1 << 20;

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

/// A transfer's connection: the room's servers, gathering once (continual gathering never completes, and a whole
/// description waits for it).
fn config(servers: &[pf_proto::IceServer]) -> RtcConfiguration {
    let mut c = crate::call::rtc_config(servers);
    c.continual_gathering_policy = ContinualGatheringPolicy::GatherOnce;
    c
}

/// One of the [`SERVE_MAX`] serving slots, freed when dropped.
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(n: &Arc<AtomicUsize>) -> Option<Self> {
        n.try_update(Ordering::AcqRel, Ordering::Acquire, |v| {
            (v < SERVE_MAX).then_some(v + 1)
        })
        .ok()
        .map(|_| Self(Arc::clone(n)))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// A transfer's connection and its way back to the room.
struct Transfer {
    pc: Result<PeerConnection, libwebrtc::RtcError>,
    out: UnboundedSender<FileOutput>,
    peer: MemberId,
    xfer: String,
}

impl Transfer {
    fn pc(&self) -> Option<&PeerConnection> {
        self.pc.as_ref().ok()
    }

    fn signal(&self, file: FileSignal) {
        send(&self.out, &self.peer, file);
    }
}

fn send(out: &UnboundedSender<FileOutput>, to: &MemberId, file: FileSignal) {
    let _ = out.send(FileOutput::Signal { to: to.clone(), file });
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

/// A connection's events (its sender, for a channel of our own), and its candidates (`None`: gathering is complete).
type Wired = (
    UnboundedSender<Ev>,
    UnboundedReceiver<Ev>,
    UnboundedReceiver<Option<String>>,
);

/// Wires a connection's callbacks into one channel and its candidates into another.
fn wire(pc: &PeerConnection) -> Wired {
    let (ev, ev_rx) = unbounded_channel();
    let (cand, cand_rx) = unbounded_channel();
    let c = cand.clone();
    pc.on_ice_candidate(Some(Box::new(move |x| drop(c.send(Some(x.candidate()))))));
    pc.on_ice_gathering_state_change(Some(Box::new(move |s| {
        if s == IceGatheringState::Complete {
            let _ = cand.send(None);
        }
    })));
    let (e, tx) = (ev.clone(), ev.clone());
    pc.on_connection_state_change(Some(Box::new(move |s| {
        if s == PeerConnectionState::Failed {
            let _ = e.send(Ev::Failed);
        }
    })));
    pc.on_data_channel(Some(Box::new(move |dc| {
        // its handlers before anything can arrive on it
        channel_events(&dc, &ev);
        let _ = ev.send(Ev::Channel(dc));
    })));
    (tx, ev_rx, cand_rx)
}

fn channel_events(dc: &DataChannel, ev: &UnboundedSender<Ev>) {
    let e = ev.clone();
    dc.on_state_change(Some(Box::new(move |s| {
        let _ = e.send(match s {
            DataChannelState::Open => Ev::Open,
            DataChannelState::Closing | DataChannelState::Closed => Ev::Closed,
            DataChannelState::Connecting => return,
        });
    })));
    let e = ev.clone();
    dc.on_message(Some(Box::new(move |b| {
        let _ = e.send(if b.binary {
            Ev::Bytes(b.data.to_vec())
        } else {
            let s = String::from_utf8_lossy(b.data).into_owned();
            if s.starts_with("ping:") {
                Ev::Ping(s, Instant::now())
            } else {
                Ev::Text(s)
            }
        });
    })));
}

/// Sets our description and gives it back with its candidates, once gathered (at most [`GATHER`]).
async fn local(
    pc: &PeerConnection,
    desc: SessionDescription,
    cands: &mut UnboundedReceiver<Option<String>>,
) -> Result<String, String> {
    let sdp = desc.to_string();
    pc.set_local_description(desc).await.map_err(|e| e.to_string())?;
    let mut got = Vec::new();
    let _ = tokio::time::timeout(GATHER, async {
        while let Some(Some(c)) = cands.recv().await {
            got.push(c);
        }
    })
    .await;
    Ok(with_candidates(&sdp, &got))
}

/// Asks the sender for the file and takes it in. `Err` says why it stopped.
async fn download(
    t: &Transfer,
    id: &str,
    name: &str,
    to: Dest,
    voice: bool,
    mut answers: UnboundedReceiver<FileSignal>,
) -> Result<(), Failure> {
    let pc = t.pc().ok_or(Failure::Connect)?.clone();
    let result = async {
        let (tx, mut ev, mut cands) = wire(&pc);
        let dc = pc
            .create_data_channel("file", DataChannelInit::default())
            .map_err(|_| Failure::Connect)?;
        channel_events(&dc, &tx);
        drop(tx);
        let offer = pc
            .create_offer(OfferOptions::default())
            .await
            .map_err(|_| Failure::Connect)?;
        let sdp = local(&pc, offer, &mut cands).await.map_err(|_| Failure::Connect)?;
        t.signal(FileSignal {
            want: Some(id.to_owned()),
            xfer: t.xfer.clone(),
            description: Some(pf_proto::SessionDescription {
                kind: "offer".into(),
                sdp,
            }),
            voice: Some(voice),
            pings: Some(true),
            ready: Some(true),
            ranged: None,
            error: None,
        });
        let mut sink = Sink::open(&to)?;
        let (mut meta, mut got, mut shown): (Option<Meta>, u64, u64) = (None, 0, u64::MAX);
        let deadline = tokio::time::Instant::now() + ASK_WAIT;
        loop {
            // before the file starts: the ask's deadline; after: a sender gone quiet this long has stalled
            let (started, quiet) = (meta.is_some(), tokio::time::Instant::now() + SERVE_WAIT);
            tokio::select! {
                () = tokio::time::sleep_until(if started { quiet } else { deadline }) => {
                    return Err(if started { Failure::Lost } else { Failure::Connect });
                }
                Some(a) = answers.recv() => {
                    if let Some(e) = a.error {
                        return Err(match e {
                            FileError::Gone => Failure::Gone,
                            FileError::Busy => Failure::Busy,
                            FileError::Failed => Failure::Wrong,
                        });
                    }
                    let answer = a.description.filter(|d| d.kind == "answer").ok_or(Failure::Wrong)?;
                    let answer = SessionDescription::parse(&answer.sdp, SdpType::Answer).map_err(|_| Failure::Connect)?;
                    pc.set_remote_description(answer).await.map_err(|_| Failure::Connect)?;
                }
                e = ev.recv() => match e.ok_or(Failure::Lost)? {
                    // the sender waits for it: sent at once from its side's open, the name line was sometimes lost (#412)
                    Ev::Open => drop(dc.send(b"ready", false)),
                    Ev::Ping(s, _) => drop(dc.send(s.as_bytes(), false)),
                    Ev::Text(s) => {
                        let m = meta_ok(&s, name).filter(|_| meta.is_none()).ok_or(Failure::Wrong)?;
                        if let Dest::Memory(max) = to && m.size > max {
                            return Err(Failure::TooBig);
                        }
                        if m.size == 0 {
                            return sink.finish(&t.out, id);
                        }
                        meta = Some(m);
                    }
                    Ev::Bytes(b) => {
                        let size = meta.as_ref().ok_or(Failure::Wrong)?.size;
                        got += b.len() as u64;
                        if got > size {
                            return Err(Failure::Wrong);
                        }
                        sink.write(&b)?;
                        let pct = got * 100 / size;
                        if pct != shown {
                            shown = pct;
                            let _ = t.out.send(FileOutput::Progress { id: id.to_owned(), got, size });
                        }
                        if got == size {
                            return sink.finish(&t.out, id);
                        }
                    }
                    Ev::Closed => return Err(Failure::Lost),
                    Ev::Failed => return Err(Failure::Connect),
                    Ev::Channel(_) => {}
                },
            }
        }
    }
    .await;
    pc.close();
    result
}

/// Where a download's bytes go: a `.part` file renamed when whole, or memory.
enum Sink {
    Disk {
        part: PathBuf,
        to: PathBuf,
        file: std::io::BufWriter<std::fs::File>,
        done: bool,
    },
    Memory(Vec<u8>),
}

impl Sink {
    fn open(to: &Dest) -> Result<Self, Failure> {
        Ok(match to {
            Dest::Disk(path) => {
                let mut part = path.clone().into_os_string();
                part.push(".part");
                let part = PathBuf::from(part);
                let file = std::fs::File::create(&part).map_err(|_| Failure::Disk)?;
                Self::Disk {
                    part,
                    to: path.clone(),
                    file: std::io::BufWriter::new(file),
                    done: false,
                }
            }
            Dest::Memory(_) => Self::Memory(Vec::new()),
        })
    }

    fn write(&mut self, b: &[u8]) -> Result<(), Failure> {
        match self {
            // shortcut: buffered writes on the runtime's thread (page cache, 16 KiB each); move to a writer
            // thread if a slow disk ever stalls the core
            Self::Disk { file, .. } => file.write_all(b).map_err(|_| Failure::Disk),
            Self::Memory(v) => {
                v.extend_from_slice(b);
                Ok(())
            }
        }
    }

    fn finish(&mut self, out: &UnboundedSender<FileOutput>, id: &str) -> Result<(), Failure> {
        let bytes = match self {
            Self::Disk { part, to, file, done } => {
                file.flush().map_err(|_| Failure::Disk)?;
                std::fs::rename(&*part, &*to).map_err(|_| Failure::Disk)?;
                *done = true;
                None
            }
            Self::Memory(v) => Some(std::mem::take(v)),
        };
        let _ = out.send(FileOutput::Done {
            id: id.to_owned(),
            bytes,
        });
        Ok(())
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        if let Self::Disk { part, done: false, .. } = self {
            let _ = std::fs::remove_file(part); // a download that stopped leaves nothing behind
        }
    }
}

/// Answers a friend's ask and sends them the file once their end says it's ready.
async fn serve(t: &Transfer, file: &Shared, ask: &FileSignal, offer: &str, ours: &AtomicBool) -> Result<(), String> {
    let answered = AtomicBool::new(false);
    let pc = t.pc().cloned();
    let result = async {
        let pc = pc.as_ref().ok_or("no connection")?.clone();
        let (_, mut ev, mut cands) = wire(&pc);
        let offer = SessionDescription::parse(offer, SdpType::Offer).map_err(|e| e.to_string())?;
        pc.set_remote_description(offer).await.map_err(|e| e.to_string())?;
        let answer = pc
            .create_answer(AnswerOptions::default())
            .await
            .map_err(|e| e.to_string())?;
        let sdp = local(&pc, answer, &mut cands).await?;
        answered.store(true, Ordering::Relaxed);
        t.signal(FileSignal {
            want: None,
            xfer: t.xfer.clone(),
            description: Some(pf_proto::SessionDescription {
                kind: "answer".into(),
                sdp,
            }),
            voice: None,
            pings: None,
            ready: None,
            ranged: None,
            error: None,
        });
        // their channel, then (askers since #412) their "ready"; older askers: its open
        let start = tokio::time::Instant::now() + SERVE_WAIT;
        // the channel's events are wired before it's handed over, so its open or "ready" can come first
        let (mut dc, mut go): (Option<DataChannel>, bool) = (None, false);
        let dc = loop {
            if go && let Some(c) = &dc {
                break c.clone();
            }
            match tokio::time::timeout_at(start, ev.recv()).await {
                Ok(Some(Ev::Channel(c))) => {
                    go |= c.state() == DataChannelState::Open && ask.ready != Some(true);
                    dc = Some(c);
                }
                Ok(Some(Ev::Open)) if ask.ready != Some(true) => go = true,
                Ok(Some(Ev::Text(_))) if ask.ready == Some(true) => go = true,
                Ok(Some(Ev::Closed | Ev::Failed) | None) | Err(_) => return Err("never opened".to_owned()),
                Ok(Some(_)) => {}
            }
        };
        send_file(&dc, &mut ev, file, ask, ours).await
    }
    .await;
    if let Some(pc) = &pc {
        pc.close();
    }
    if result.is_err() && !answered.load(Ordering::Relaxed) {
        // today's files.ts: an asker isn't left waiting out its 20 s
        t.signal(FileSignal {
            want: None,
            xfer: t.xfer.clone(),
            description: None,
            voice: None,
            pings: None,
            ready: None,
            ranged: None,
            error: Some(FileError::Failed),
        });
    }
    result
}

/// The name line, then the bytes, paced in a call (by pings when the asker echoes them).
async fn send_file(
    dc: &DataChannel,
    ev: &mut UnboundedReceiver<Ev>,
    file: &Shared,
    ask: &FileSignal,
    ours: &AtomicBool,
) -> Result<(), String> {
    let meta = serde_json::to_string(&Meta {
        name: file.name.clone(),
        size: file.size,
        kind: file.kind.clone(),
    })
    .map_err(|e| e.to_string())?;
    dc.send(meta.as_bytes(), false).map_err(|e| e.to_string())?;
    let pings = ask.pings == Some(true);
    let in_call = || ask.voice == Some(true) || ours.load(Ordering::Relaxed);
    let clock = Instant::now();
    let ms = || clock.elapsed().as_secs_f64() * 1000.0;
    let (mut pace, mut next, mut pinged) = (Pace::new(), 0.0_f64, f64::NEG_INFINITY);
    let mut reader = Reader::open(&file.data)?;
    let mut off = 0u64;
    while off < file.size {
        let piece = reader.read(off, file.size)?;
        for chunk in piece.chunks(CHUNK) {
            // echoes and a closed channel, between pieces
            while let Ok(e) = ev.try_recv() {
                match e {
                    Ev::Ping(s, at) => {
                        if let Some(sent) = s.strip_prefix("ping:").and_then(|t| t.parse::<f64>().ok()) {
                            pace.ping(at.duration_since(clock).as_secs_f64() * 1000.0 - sent);
                        }
                    }
                    Ev::Closed | Ev::Failed => return Err("closed".into()),
                    _ => {}
                }
            }
            while dc.buffered_amount() > BUFFERED_MAX {
                tokio::time::sleep(Duration::from_millis(5)).await;
                if dc.state() != DataChannelState::Open {
                    return Err("closed".into());
                }
            }
            if in_call() {
                if pings && ms() - pinged >= PING_EVERY_MS as f64 {
                    pinged = ms();
                    let _ = dc.send(format!("ping:{pinged}").as_bytes(), false);
                }
                let rate = if pings { pace.rate() } else { RATE_WITHOUT_PINGS };
                next = next.max(ms()) + piece_ms(rate);
                let wait = next - ms();
                if wait > 20.0 {
                    tokio::time::sleep(Duration::from_secs_f64(wait / 1000.0)).await;
                }
            }
            dc.send(chunk, true).map_err(|e| e.to_string())?;
        }
        off += piece.len() as u64;
    }
    // the asker closes once it has it all; wait for that (or give up) so the last pieces aren't cut off
    let _ = tokio::time::timeout(SERVE_WAIT, async {
        while let Some(e) = ev.recv().await {
            if matches!(e, Ev::Closed | Ev::Failed) {
                break;
            }
        }
    })
    .await;
    Ok(())
}

/// Reads a shared file a megabyte at a time.
enum Reader {
    Disk(std::fs::File),
    Bytes(Arc<[u8]>),
}

impl Reader {
    fn open(data: &Data) -> Result<Self, String> {
        Ok(match data {
            Data::Path(p) => Self::Disk(std::fs::File::open(p).map_err(|e| e.to_string())?),
            Data::Bytes(b) => Self::Bytes(Arc::clone(b)),
        })
    }

    /// The next piece from `off`; an error when the file is shorter than it was shared as.
    fn read(&mut self, off: u64, size: u64) -> Result<Vec<u8>, String> {
        let want = usize::try_from((size - off).min(READ as u64)).unwrap_or(READ);
        let mut buf = vec![0; want];
        match self {
            // shortcut: a 1 MiB blocking read on the runtime's thread per piece; spawn_blocking it if a slow disk
            // ever shows
            Self::Disk(f) => {
                f.seek(SeekFrom::Start(off)).map_err(|e| e.to_string())?;
                f.read_exact(&mut buf).map_err(|e| e.to_string())?;
            }
            Self::Bytes(b) => {
                let start = usize::try_from(off).map_err(|e| e.to_string())?;
                buf.copy_from_slice(b.get(start..start + want).ok_or("short")?);
            }
        }
        Ok(buf)
    }
}

/// A random transfer id (a v4 UUID's shape, as `crypto.randomUUID`).
fn new_id() -> String {
    libwebrtc::native::create_random_uuid()
}
