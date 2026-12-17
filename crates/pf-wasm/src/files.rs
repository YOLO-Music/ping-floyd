//! Files in chat in the browser (chat.md "Files in chat"): what pf-rtc's `Files` does on desktop, on the browser's
//! own `RTCPeerConnection` and data channel, one per transfer, signalled through the room's `signal` relay. The rules
//! (the name check, the pace, the caps) are pf-rtc's `transfer`; the page picks, previews and saves.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use pf_core::{Clock, Command, FileEvent, RoomVm};
use pf_proto::{FileError, FileSignal, IceServer, MemberId, SessionDescription, Signal};
use pf_rtc::transfer::{
    BUFFERED_MAX, CHUNK, FILE_MAX, Failure, Meta, PING_EVERY_MS, Pace, RATE_WITHOUT_PINGS, SERVE_MAX, meta_ok, piece_ms,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    Blob, BlobPropertyBag, File, MessageEvent, RtcConfiguration, RtcDataChannel, RtcDataChannelEvent,
    RtcDataChannelType, RtcIceGatheringState, RtcPeerConnection, RtcPeerConnectionState, RtcSdpType,
    RtcSessionDescriptionInit,
};

use crate::browser::WebClock;

/// Gathering candidates waits at most this long (today's `gathered`).
const GATHER: Duration = Duration::from_secs(3);
/// An asker gives up when no file has started this long after asking.
const ASK_WAIT: Duration = Duration::from_secs(20);
/// A sender drops a transfer whose channel never opened (or was never ready) by then.
const SERVE_WAIT: Duration = Duration::from_secs(30);
/// The sender reads the file this much at a time.
const READ: f64 = 1_048_576.0;

/// The page's end of the files: share one of ours, fetch a friend's.
#[derive(Clone)]
pub(crate) struct Files(Rc<RefCell<State>>);

struct State {
    ice: Vec<IceServer>,
    /// Ours by id, while the page lives.
    shared: HashMap<String, File>,
    /// Our asks by transfer id: who must answer, and where their answer goes.
    downloads: HashMap<String, (MemberId, UnboundedSender<FileSignal>)>,
    serving: usize,
    voice: bool,
    commands: UnboundedSender<Command>,
}

/// Runs the files until `events` ends; `room` says when we're in voice (transfers then pace themselves).
pub(crate) fn spawn(
    mut events: UnboundedReceiver<FileEvent>,
    commands: UnboundedSender<Command>,
    mut room: watch::Receiver<RoomVm>,
) -> Files {
    let files = Files(Rc::new(RefCell::new(State {
        ice: Vec::new(),
        shared: HashMap::new(),
        downloads: HashMap::new(),
        serving: 0,
        voice: false,
        commands,
    })));
    let f = files.clone();
    spawn_local(async move {
        while let Some(e) = events.recv().await {
            match e {
                FileEvent::Ice(servers) => f.0.borrow_mut().ice = servers,
                FileEvent::Signal { from, file } => f.signal(from, file),
            }
        }
    });
    let f = files.clone();
    spawn_local(async move {
        while room.changed().await.is_ok() {
            let voice = room.borrow_and_update().call.voice.is_some();
            f.0.borrow_mut().voice = voice;
        }
    });
    files
}

impl Files {
    /// Shares a file under a new id; gives back its chat message (`📎 name (size)` and its tag), or `None` over 1 GB.
    pub(crate) fn share(&self, file: File) -> Option<String> {
        let size = file.size() as u64;
        if size > FILE_MAX {
            return None;
        }
        let id = pf_core::chat::files::new_id();
        let text = pf_core::chat::files::message(&file.name(), size, &id);
        self.0.borrow_mut().shared.insert(id, file);
        Some(text)
    }

    /// Fetches file `id` from `from`, checked against the chat's `name`; `progress(percent)` as it comes.
    pub(crate) async fn download(
        &self,
        from: MemberId,
        id: String,
        name: String,
        progress: js_sys::Function,
    ) -> Result<Blob, Failure> {
        let xfer = pf_core::chat::files::new_id();
        let (tx, answers) = unbounded_channel();
        let (ice, voice) = {
            let mut st = self.0.borrow_mut();
            st.downloads.retain(|_, (_, tx)| !tx.is_closed());
            st.downloads.insert(xfer.clone(), (from.clone(), tx));
            (st.ice.clone(), st.voice)
        };
        let mut c = Conn::new(&ice).map_err(|_| Failure::Connect)?;
        let r = self
            .ask(&mut c, &from, &id, &xfer, &name, voice, answers, &progress)
            .await;
        c.pc.close();
        self.0.borrow_mut().downloads.remove(&xfer);
        r
    }

    #[allow(clippy::too_many_arguments)] // one transfer's parts
    async fn ask(
        &self,
        c: &mut Conn,
        from: &MemberId,
        id: &str,
        xfer: &str,
        name: &str,
        voice: bool,
        mut answers: UnboundedReceiver<FileSignal>,
        progress: &js_sys::Function,
    ) -> Result<Blob, Failure> {
        let dc = c.pc.create_data_channel("file");
        c.channel(&dc);
        let offer = JsFuture::from(c.pc.create_offer())
            .await
            .map_err(|_| Failure::Connect)?;
        let offer: RtcSessionDescriptionInit = offer.unchecked_into();
        JsFuture::from(c.pc.set_local_description(&offer))
            .await
            .map_err(|_| Failure::Connect)?;
        let sdp = c.gathered().await.ok_or(Failure::Connect)?;
        self.send(
            from,
            FileSignal {
                want: Some(id.to_owned()),
                xfer: xfer.to_owned(),
                description: Some(SessionDescription {
                    kind: "offer".into(),
                    sdp,
                }),
                voice: Some(voice),
                pings: Some(true),
                ready: Some(true),
                error: None,
            },
        );
        let events = &mut c.events;
        let deadline = js_sys::Date::now() + ASK_WAIT.as_secs_f64() * 1000.0;
        let (mut meta, mut got, mut shown): (Option<Meta>, u64, u64) = (None, 0, u64::MAX);
        let parts = js_sys::Array::new();
        loop {
            // before the file starts: the ask's deadline; after: a sender gone quiet this long has stalled
            let started = meta.is_some();
            let wait = if started {
                SERVE_WAIT
            } else {
                Duration::from_millis((deadline - js_sys::Date::now()).max(0.0) as u64)
            };
            tokio::select! {
                () = WebClock.sleep(wait) => return Err(if started { Failure::Lost } else { Failure::Connect }),
                Some(a) = answers.recv() => {
                    if let Some(e) = a.error {
                        return Err(match e {
                            FileError::Gone => Failure::Gone,
                            FileError::Busy => Failure::Busy,
                            FileError::Failed => Failure::Wrong,
                        });
                    }
                    let answer = a.description.filter(|d| d.kind == "answer").ok_or(Failure::Wrong)?;
                    let init = RtcSessionDescriptionInit::new(RtcSdpType::Answer);
                    init.set_sdp(&answer.sdp);
                    JsFuture::from(c.pc.set_remote_description(&init)).await.map_err(|_| Failure::Connect)?;
                }
                e = events.recv() => match e.ok_or(Failure::Lost)? {
                    // the sender waits for it (#412)
                    Ev::Open => drop(dc.send_with_str("ready")),
                    Ev::Ping(s, _) => drop(dc.send_with_str(&s)),
                    Ev::Text(s) => {
                        let m = meta_ok(&s, name).filter(|_| meta.is_none()).ok_or(Failure::Wrong)?;
                        if m.size == 0 {
                            return blob(&parts, &m.kind);
                        }
                        meta = Some(m);
                    }
                    Ev::Bytes(b) => {
                        let m = meta.as_ref().ok_or(Failure::Wrong)?;
                        got += u64::from(b.byte_length());
                        if got > m.size {
                            return Err(Failure::Wrong);
                        }
                        parts.push(&b);
                        let pct = got * 100 / m.size;
                        if pct != shown {
                            shown = pct;
                            let _ = progress.call1(&JsValue::NULL, &JsValue::from(pct as u32));
                        }
                        if got == m.size {
                            return blob(&parts, &m.kind);
                        }
                    }
                    Ev::Closed => return Err(Failure::Lost),
                    Ev::Failed => return Err(Failure::Connect),
                    Ev::Channel(_) | Ev::Gathered => {}
                },
            }
        }
    }

    fn send(&self, to: &MemberId, file: FileSignal) {
        let _ = self.0.borrow().commands.send(Command::Signal {
            to: to.clone(),
            data: Signal::File { file },
        });
    }

    fn signal(&self, from: MemberId, file: FileSignal) {
        let Some(want) = file.want.clone() else {
            let st = self.0.borrow();
            if let Some((peer, tx)) = st.downloads.get(&file.xfer)
                && *peer == from
            {
                let _ = tx.send(file);
            }
            return;
        };
        let reply = |error| {
            let f = FileSignal {
                want: None,
                xfer: file.xfer.clone(),
                description: None,
                voice: None,
                pings: None,
                ready: None,
                error: Some(error),
            };
            self.send(&from, f);
        };
        let shared = self.0.borrow().shared.get(&want).cloned();
        let Some(shared) = shared else {
            return reply(FileError::Gone);
        };
        if self.0.borrow().serving >= SERVE_MAX {
            return reply(FileError::Busy);
        }
        let Some(offer) = file.description.clone() else { return };
        self.0.borrow_mut().serving += 1;
        let me = self.clone();
        spawn_local(async move {
            let ice = me.0.borrow().ice.clone();
            if let Ok(mut c) = Conn::new(&ice) {
                if me.serve(&mut c, &from, &file, &offer.sdp, &shared).await == Err(Served::Never) {
                    reply_failed(&me, &from, &file.xfer); // today's files.ts: the asker needn't wait out its 20 s
                }
                c.pc.close();
            } else {
                reply_failed(&me, &from, &file.xfer);
            }
            me.0.borrow_mut().serving -= 1;
        });
    }

    async fn serve(
        &self,
        c: &mut Conn,
        to: &MemberId,
        ask: &FileSignal,
        offer: &str,
        file: &File,
    ) -> Result<(), Served> {
        let init = RtcSessionDescriptionInit::new(RtcSdpType::Offer);
        init.set_sdp(offer);
        let never = |_| Served::Never;
        JsFuture::from(c.pc.set_remote_description(&init))
            .await
            .map_err(never)?;
        let answer: RtcSessionDescriptionInit = JsFuture::from(c.pc.create_answer())
            .await
            .map_err(never)?
            .unchecked_into();
        JsFuture::from(c.pc.set_local_description(&answer))
            .await
            .map_err(never)?;
        let sdp = c.gathered().await.ok_or(Served::Never)?;
        self.send(
            to,
            FileSignal {
                want: None,
                xfer: ask.xfer.clone(),
                description: Some(SessionDescription {
                    kind: "answer".into(),
                    sdp,
                }),
                voice: None,
                pings: None,
                ready: None,
                error: None,
            },
        );
        // their channel, then (askers since #412) their "ready"; older askers: its open
        let events = &mut c.events;
        let ready = ask.ready == Some(true);
        let mut dc = None;
        let start = async {
            loop {
                match events.recv().await {
                    Some(Ev::Channel(d)) => {
                        let open = d.ready_state() == web_sys::RtcDataChannelState::Open;
                        dc = Some(d);
                        if open && !ready {
                            return true;
                        }
                    }
                    Some(Ev::Open) if !ready => return true,
                    Some(Ev::Text(_)) if ready => return true,
                    Some(Ev::Closed | Ev::Failed) | None => return false,
                    Some(_) => {}
                }
            }
        };
        let started = tokio::select! {
            s = start => s,
            () = WebClock.sleep(SERVE_WAIT) => false,
        };
        let dc = dc.filter(|_| started).ok_or(Served::Stopped)?;
        self.send_file(&dc, events, ask, file)
            .await
            .map_err(|_| Served::Stopped)
    }

    /// The name line, then the bytes, paced in a call (by pings when the asker echoes them).
    async fn send_file(
        &self,
        dc: &RtcDataChannel,
        events: &mut UnboundedReceiver<Ev>,
        ask: &FileSignal,
        file: &File,
    ) -> Result<(), JsValue> {
        let meta = Meta {
            name: pf_proto::un_bidi(&file.name()),
            size: file.size() as u64,
            kind: file.type_(),
        };
        dc.send_with_str(&serde_json::to_string(&meta).map_err(|e| e.to_string())?)?;
        let pings = ask.pings == Some(true);
        let (mut pace, mut next, mut pinged) = (Pace::new(), 0.0_f64, f64::NEG_INFINITY);
        let mut off = 0.0;
        while off < file.size() {
            let piece = file.slice_with_f64_and_f64(off, (off + READ).min(file.size()))?;
            let buf = js_sys::Uint8Array::new(&JsFuture::from(piece.array_buffer()).await?);
            let len = buf.length();
            let mut i = 0;
            while i < len {
                while let Ok(e) = events.try_recv() {
                    match e {
                        Ev::Ping(s, at) => {
                            if let Some(sent) = s.strip_prefix("ping:").and_then(|t| t.parse::<f64>().ok()) {
                                pace.ping(at - sent);
                            }
                        }
                        Ev::Closed | Ev::Failed => return Err("closed".into()),
                        _ => {}
                    }
                }
                while dc.buffered_amount() > BUFFERED_MAX as u32 {
                    WebClock.sleep(Duration::from_millis(5)).await;
                    if dc.ready_state() != web_sys::RtcDataChannelState::Open {
                        return Err("closed".into());
                    }
                }
                if ask.voice == Some(true) || self.0.borrow().voice {
                    let now = js_sys::Date::now();
                    if pings && now - pinged >= PING_EVERY_MS as f64 {
                        pinged = now;
                        let _ = dc.send_with_str(&format!("ping:{now}"));
                    }
                    let rate = if pings { pace.rate() } else { RATE_WITHOUT_PINGS };
                    next = next.max(now) + piece_ms(rate);
                    let wait = next - js_sys::Date::now();
                    if wait > 20.0 {
                        WebClock.sleep(Duration::from_millis(wait as u64)).await;
                    }
                }
                let end = (i + CHUNK as u32).min(len);
                dc.send_with_array_buffer_view(&buf.subarray(i, end))?;
                i = end;
            }
            off += f64::from(len);
        }
        // the asker closes once it has it all; wait for that so the last pieces aren't cut off
        let closed = async {
            while let Some(e) = events.recv().await {
                if matches!(e, Ev::Closed | Ev::Failed) {
                    break;
                }
            }
        };
        tokio::select! {
            () = closed => {},
            () = WebClock.sleep(SERVE_WAIT) => {},
        }
        Ok(())
    }
}

/// How a serve ended badly: before its answer went (the asker is told), or after.
#[derive(PartialEq)]
enum Served {
    Never,
    Stopped,
}

fn reply_failed(files: &Files, to: &MemberId, xfer: &str) {
    files.send(
        to,
        FileSignal {
            want: None,
            xfer: xfer.to_owned(),
            description: None,
            voice: None,
            pings: None,
            ready: None,
            error: Some(FileError::Failed),
        },
    );
}

fn blob(parts: &js_sys::Array, kind: &str) -> Result<Blob, Failure> {
    let opts = BlobPropertyBag::new();
    opts.set_type(kind);
    Blob::new_with_buffer_source_sequence_and_options(parts, &opts).map_err(|_| Failure::Wrong)
}

/// What a transfer's connection and channel say.
enum Ev {
    Gathered,
    Failed,
    Channel(RtcDataChannel),
    Open,
    Closed,
    Text(String),
    /// A pace ping (`ping:<ms>`) and when it arrived: an echo is timed then, not when the sender gets round to it.
    Ping(String, f64),
    Bytes(js_sys::ArrayBuffer),
}

type Handler = Closure<dyn FnMut(JsValue)>;

/// One transfer's connection, its events, and the callbacks kept alive while it lives.
struct Conn {
    pc: RtcPeerConnection,
    tx: UnboundedSender<Ev>,
    events: UnboundedReceiver<Ev>,
    handlers: Rc<RefCell<Vec<Handler>>>,
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.pc.set_onicegatheringstatechange(None);
        self.pc.set_onconnectionstatechange(None);
        self.pc.set_ondatachannel(None);
    }
}

impl Conn {
    fn new(ice: &[IceServer]) -> Result<Self, JsValue> {
        let config: RtcConfiguration = js_sys::Object::new().unchecked_into();
        if let Ok(Ok(ice)) = serde_json::to_string(ice).map(|j| js_sys::JSON::parse(&j)) {
            config.set_ice_servers(&ice);
        }
        let pc = RtcPeerConnection::new_with_configuration(&config)?;
        let (tx, rx) = unbounded_channel();
        let handlers: Rc<RefCell<Vec<Handler>>> = Rc::default();
        let (p, t) = (pc.clone(), tx.clone());
        let gathering = Handler::new(move |_| {
            if p.ice_gathering_state() == RtcIceGatheringState::Complete {
                let _ = t.send(Ev::Gathered);
            }
        });
        let (p, t) = (pc.clone(), tx.clone());
        let state = Handler::new(move |_| {
            if p.connection_state() == RtcPeerConnectionState::Failed {
                let _ = t.send(Ev::Failed);
            }
        });
        let (t, hs) = (tx.clone(), Rc::clone(&handlers));
        let channel = Handler::new(move |e: JsValue| {
            let dc = e.unchecked_into::<RtcDataChannelEvent>().channel();
            // its handlers before anything can arrive on it
            hs.borrow_mut().extend(wire(&dc, &t));
            let _ = t.send(Ev::Channel(dc));
        });
        pc.set_onicegatheringstatechange(Some(gathering.as_ref().unchecked_ref()));
        pc.set_onconnectionstatechange(Some(state.as_ref().unchecked_ref()));
        pc.set_ondatachannel(Some(channel.as_ref().unchecked_ref()));
        handlers.borrow_mut().extend([gathering, state, channel]);
        Ok(Self {
            pc,
            tx,
            events: rx,
            handlers,
        })
    }

    /// Our own channel's events into the same stream.
    fn channel(&self, dc: &RtcDataChannel) {
        self.handlers.borrow_mut().extend(wire(dc, &self.tx));
    }

    /// Our description with its candidates, once gathered (at most [`GATHER`]): no trickling.
    async fn gathered(&mut self) -> Option<String> {
        if self.pc.ice_gathering_state() != RtcIceGatheringState::Complete {
            let events = &mut self.events;
            let done = async {
                while let Some(e) = events.recv().await {
                    if matches!(e, Ev::Gathered) {
                        break;
                    }
                }
            };
            tokio::select! {
                () = done => {},
                () = WebClock.sleep(GATHER) => {},
            }
        }
        self.pc.local_description().map(|d| d.sdp())
    }
}

fn wire(dc: &RtcDataChannel, tx: &UnboundedSender<Ev>) -> [Handler; 3] {
    dc.set_binary_type(RtcDataChannelType::Arraybuffer);
    let t = tx.clone();
    let open = Handler::new(move |_| drop(t.send(Ev::Open)));
    let t = tx.clone();
    let close = Handler::new(move |_| drop(t.send(Ev::Closed)));
    let t = tx.clone();
    let message = Handler::new(move |e: JsValue| {
        let data = e.unchecked_into::<MessageEvent>().data();
        let _ = t.send(match data.as_string() {
            Some(s) if s.starts_with("ping:") => Ev::Ping(s, js_sys::Date::now()),
            Some(s) => Ev::Text(s),
            None => match data.dyn_into::<js_sys::ArrayBuffer>() {
                Ok(b) => Ev::Bytes(b),
                Err(_) => return,
            },
        });
    });
    dc.set_onopen(Some(open.as_ref().unchecked_ref()));
    dc.set_onclose(Some(close.as_ref().unchecked_ref()));
    dc.set_onmessage(Some(message.as_ref().unchecked_ref()));
    [open, close, message]
}
