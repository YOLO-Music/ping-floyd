//! Files in chat in the browser (chat.md "Files in chat"): what pf-rtc's `Files` does on desktop, on the browser's
//! own `RTCPeerConnection` and data channel, one per transfer, signalled through the room's `signal` relay. The rules
//! (the name check, the pace, the caps) are pf-rtc's `transfer`; the page picks, previews and saves.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use pf_core::{Clock, Command, FileEvent, RoomVm};
use pf_proto::{FileError, FileSignal, IceServer, MemberId, SessionDescription, Signal};
use pf_rtc::transfer::{
    BUFFERED_MAX, CHUNK, FILE_MAX, Failure, Meta, PING_EVERY_MS, Pace, RANGE_MAX, RANGED, RATE_WITHOUT_PINGS,
    SERVE_MAX, fits_shown, meta_ok, piece_ms, range_ok, range_text,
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
/// A sender whose asker has pulled nothing this long closes the connection (the asker then opens a new one).
const RANGE_IDLE: Duration = Duration::from_secs(30);
/// What arrives is folded into one Blob every this many bytes: a browser keeps a big Blob off its JS heap.
const FOLD: u64 = 64 << 20;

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

    /// Fetches file `id` from `from`, checked against the chat's `name` and `size`; `progress(percent)` as it comes.
    pub(crate) async fn download(
        &self,
        from: MemberId,
        id: String,
        shown: (String, String),
        progress: js_sys::Function,
    ) -> Result<Blob, Failure> {
        match self.session(&from, &id, &shown, &progress, None).await? {
            (Asked::Whole(b), _) => Ok(b),
            (Asked::Ranged(_), _) => Err(Failure::Wrong),
        }
    }

    /// Opens file `id` of `from` to play as it comes: a [`DirectFile`] to pull ranges from, or, when the sender can't
    /// serve ranges (an older app), the whole file as a `Blob` (`TooBig` over `max_whole` bytes).
    pub(crate) async fn stream(
        &self,
        from: MemberId,
        id: String,
        shown: (String, String),
        progress: js_sys::Function,
        max_whole: u64,
    ) -> Result<JsValue, Failure> {
        Ok(
            match self.session(&from, &id, &shown, &progress, Some(max_whole)).await? {
                (Asked::Whole(b), _) => b.into(),
                (Asked::Ranged(m), live) => DirectFile(Rc::new(Direct {
                    files: self.clone(),
                    from,
                    id,
                    shown,
                    size: m.size,
                    live: tokio::sync::Mutex::new(Some(live)),
                    pulled: Cell::new(0.0),
                }))
                .into(),
            },
        )
    }

    /// One ask: a connection, our offer, the sender's answer and what follows. `ranged` is `None` for a plain download,
    /// or `Some(most to take whole)` to also ask for ranges.
    async fn session(
        &self,
        from: &MemberId,
        id: &str,
        shown: &(String, String),
        progress: &js_sys::Function,
        ranged: Option<u64>,
    ) -> Result<(Asked, Live), Failure> {
        let xfer = pf_core::chat::files::new_id();
        let (tx, answers) = unbounded_channel();
        let (ice, voice) = {
            let mut st = self.0.borrow_mut();
            st.downloads.retain(|_, (_, tx)| !tx.is_closed());
            st.downloads.insert(xfer.clone(), (from.clone(), tx));
            (st.ice.clone(), st.voice)
        };
        let mut c = Conn::new(&ice).map_err(|_| Failure::Connect)?;
        let mut offered = c.offer().await;
        if offered.is_none() {
            // Chrome now and then refuses a new connection's description (files.ts): once more, on a fresh one
            c = Conn::new(&ice).map_err(|_| Failure::Connect)?;
            offered = c.offer().await;
        }
        let r = match offered {
            Some((dc, sdp)) => {
                let ask = Ask {
                    from,
                    id,
                    xfer: &xfer,
                    shown,
                    voice,
                    ranged,
                };
                self.ask(&mut c, &dc, sdp, &ask, answers, progress)
                    .await
                    .map(|a| (a, Live { c, dc }))
            }
            None => Err(Failure::Connect),
        };
        self.0.borrow_mut().downloads.remove(&xfer);
        r
    }

    async fn ask(
        &self,
        c: &mut Conn,
        dc: &RtcDataChannel,
        sdp: String,
        ask: &Ask<'_>,
        mut answers: UnboundedReceiver<FileSignal>,
        progress: &js_sys::Function,
    ) -> Result<Asked, Failure> {
        let (name, size, ranged) = (ask.shown.0.as_str(), ask.shown.1.as_str(), ask.ranged);
        self.send_ask(ask, sdp);
        let events = &mut c.events;
        // before the file starts: the ask's deadline; after: a sender gone quiet this long has stalled. One timer at a
        // time (a dropped sleep's setTimeout still runs): it's re-armed when it fires early.
        let mut until = js_sys::Date::now() + ASK_WAIT.as_secs_f64() * 1000.0;
        let mut timer = Box::pin(WebClock.sleep(ASK_WAIT));
        let (mut meta, mut got, mut shown): (Option<Meta>, u64, u64) = (None, 0, u64::MAX);
        let (parts, mut held) = (js_sys::Array::new(), 0);
        loop {
            if meta.is_some() {
                until = js_sys::Date::now() + SERVE_WAIT.as_secs_f64() * 1000.0;
            }
            tokio::select! {
                () = &mut timer => {
                    let left = until - js_sys::Date::now();
                    if left <= 0.0 {
                        return Err(if meta.is_some() { Failure::Lost } else { Failure::Connect });
                    }
                    timer = Box::pin(WebClock.sleep(Duration::from_millis(left as u64 + 1)));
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
                    let init = RtcSessionDescriptionInit::new(RtcSdpType::Answer);
                    init.set_sdp(&answer.sdp);
                    JsFuture::from(c.pc.set_remote_description(&init)).await.map_err(|_| Failure::Connect)?;
                }
                e = events.recv() => match e.ok_or(Failure::Lost)? {
                    // the sender waits for it (#412)
                    Ev::Open => drop(dc.send_with_str("ready")),
                    Ev::Ping(s, _) => drop(dc.send_with_str(&s)),
                    // a sender that serves ranges says so right after the name line, before any byte
                    Ev::Text(s) if s == RANGED && ranged.is_some() && got == 0 && meta.is_some() => {
                        return meta.take().map(Asked::Ranged).ok_or(Failure::Wrong);
                    }
                    Ev::Text(s) => {
                        let m = meta_ok(&s, name)
                            .filter(|m| meta.is_none() && fits_shown(m.size, size))
                            .ok_or(Failure::Wrong)?;
                        if m.size == 0 {
                            return blob(&parts).map(Asked::Whole);
                        }
                        meta = Some(m);
                    }
                    Ev::Bytes(b) => {
                        let m = meta.as_ref().ok_or(Failure::Wrong)?;
                        // no ranges from this sender: it sends the whole file, which only a small one is worth taking
                        if ranged.is_some_and(|most| m.size > most) {
                            return Err(Failure::TooBig);
                        }
                        got += u64::from(b.byte_length());
                        if got > m.size {
                            return Err(Failure::Wrong);
                        }
                        parts.push(&b);
                        held += u64::from(b.byte_length());
                        if held >= FOLD {
                            let whole = blob(&parts)?;
                            parts.set_length(0);
                            parts.push(&whole);
                            held = 0;
                        }
                        let pct = got * 100 / m.size;
                        if pct != shown {
                            shown = pct;
                            let _ = progress.call1(&JsValue::NULL, &JsValue::from(pct as u32));
                        }
                        if got == m.size {
                            return blob(&parts).map(Asked::Whole);
                        }
                    }
                    Ev::Closed => return Err(Failure::Lost),
                    Ev::Failed => return Err(Failure::Connect),
                    Ev::Channel(_) | Ev::Gathered => {}
                },
            }
        }
    }

    /// The ask: a full offer, and what we can do (pings, ranges).
    fn send_ask(&self, ask: &Ask<'_>, sdp: String) {
        self.send(
            ask.from,
            FileSignal {
                want: Some(ask.id.to_owned()),
                xfer: ask.xfer.to_owned(),
                description: Some(SessionDescription {
                    kind: "offer".into(),
                    sdp,
                }),
                voice: Some(ask.voice),
                pings: Some(true),
                ready: Some(true),
                ranged: ask.ranged.map(|_| true),
                error: None,
            },
        );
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
        let shared = self.0.borrow().shared.get(&want).cloned();
        let Some(shared) = shared else {
            return self.refuse(&from, &file.xfer, FileError::Gone);
        };
        if self.0.borrow().serving >= SERVE_MAX {
            return self.refuse(&from, &file.xfer, FileError::Busy);
        }
        let Some(offer) = file.description.clone() else { return };
        self.0.borrow_mut().serving += 1;
        let me = self.clone();
        spawn_local(async move {
            let ice = me.0.borrow().ice.clone();
            // Chrome now and then refuses a new connection's answer (files.ts): once more, on a fresh one
            let mut served = Err(Served::Never);
            for _ in 0..2 {
                let Ok(mut c) = Conn::new(&ice) else { break };
                served = me.serve(&mut c, &from, &file, &offer.sdp, &shared).await;
                c.pc.close();
                if served != Err(Served::Never) {
                    break;
                }
            }
            if served == Err(Served::Never) {
                me.refuse(&from, &file.xfer, FileError::Failed); // the asker needn't wait out its 20 s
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
                ranged: None,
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

    /// The name line, then the bytes, paced in a call (by pings when the asker echoes them): the whole file, or, to an
    /// asker that pulls ranges, only what it asks for.
    async fn send_file(
        &self,
        dc: &RtcDataChannel,
        events: &mut UnboundedReceiver<Ev>,
        ask: &FileSignal,
        file: &File,
    ) -> Result<(), JsValue> {
        let size = file.size() as u64;
        let meta = Meta {
            name: pf_proto::un_bidi(&file.name()),
            size,
            kind: file.type_(),
        };
        dc.send_with_str(&serde_json::to_string(&meta).map_err(|e| e.to_string())?)?;
        let mut pacing = Pacing {
            pace: Pace::new(),
            next: 0.0,
            pinged: f64::NEG_INFINITY,
            pings: ask.pings == Some(true),
        };
        if ask.ranged == Some(true) && size > 0 {
            dc.send_with_str(RANGED)?;
            return self.serve_ranges(dc, events, ask, file, &mut pacing).await;
        }
        self.send_span(dc, events, ask, file, (0, size), &mut pacing).await?;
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

    /// Sends the bytes of each `range:<start>-<end>` the asker sends, until it leaves or sits idle ([`RANGE_IDLE`]).
    async fn serve_ranges(
        &self,
        dc: &RtcDataChannel,
        events: &mut UnboundedReceiver<Ev>,
        ask: &FileSignal,
        file: &File,
        pacing: &mut Pacing,
    ) -> Result<(), JsValue> {
        loop {
            let e = tokio::select! {
                e = events.recv() => e,
                () = WebClock.sleep(RANGE_IDLE) => return Ok(()),
            };
            match e {
                None | Some(Ev::Closed | Ev::Failed) => return Ok(()),
                Some(Ev::Text(s)) => match range_ok(&s, file.size() as u64) {
                    Some(span) => self.send_span(dc, events, ask, file, span, pacing).await?,
                    None => return Ok(()), // not a request we know: the asker is not one of ours
                },
                Some(_) => {}
            }
        }
    }

    /// Sends bytes `span.0..span.1` of the file in pieces, paced in a call.
    async fn send_span(
        &self,
        dc: &RtcDataChannel,
        events: &mut UnboundedReceiver<Ev>,
        ask: &FileSignal,
        file: &File,
        span: (u64, u64),
        pacing: &mut Pacing,
    ) -> Result<(), JsValue> {
        let end = span.1 as f64;
        let mut off = span.0 as f64;
        while off < end {
            let piece = file.slice_with_f64_and_f64(off, (off + READ).min(end))?;
            let buf = js_sys::Uint8Array::new(&JsFuture::from(piece.array_buffer()).await?);
            let len = buf.length();
            let mut i = 0;
            while i < len {
                while let Ok(e) = events.try_recv() {
                    match e {
                        Ev::Ping(s, at) => {
                            if let Some(sent) = s.strip_prefix("ping:").and_then(|t| t.parse::<f64>().ok()) {
                                pacing.pace.ping(at - sent);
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
                    if pacing.pings && now - pacing.pinged >= PING_EVERY_MS as f64 {
                        pacing.pinged = now;
                        let _ = dc.send_with_str(&format!("ping:{now}"));
                    }
                    let rate = if pacing.pings {
                        pacing.pace.rate()
                    } else {
                        RATE_WITHOUT_PINGS
                    };
                    pacing.next = pacing.next.max(now) + piece_ms(rate);
                    let wait = pacing.next - js_sys::Date::now();
                    if wait > 20.0 {
                        WebClock.sleep(Duration::from_millis(wait as u64)).await;
                    }
                }
                let to = (i + CHUNK as u32).min(len);
                dc.send_with_array_buffer_view(&buf.subarray(i, to))?;
                i = to;
            }
            off += f64::from(len);
        }
        Ok(())
    }
}

/// A transfer's pace: the in-call rate and when the next piece may go and the last ping did.
struct Pacing {
    pace: Pace,
    next: f64,
    pinged: f64,
    pings: bool,
}

/// How a serve ended badly: before its answer went (the asker is told), or after.
#[derive(PartialEq)]
enum Served {
    Never,
    Stopped,
}

/// Who a download asks, for what, and what the chat's card shows of it (name, size).
struct Ask<'a> {
    from: &'a MemberId,
    id: &'a str,
    xfer: &'a str,
    shown: &'a (String, String),
    voice: bool,
    /// Also ask for ranges: the most a sender without them may send whole.
    ranged: Option<u64>,
}

/// What an ask came to: the whole file, or a sender that serves ranges (with its name line).
enum Asked {
    Whole(Blob),
    Ranged(Meta),
}

/// A transfer's connection and its channel, closed with it.
struct Live {
    c: Conn,
    dc: RtcDataChannel,
}

impl Files {
    fn refuse(&self, to: &MemberId, xfer: &str, error: FileError) {
        self.send(
            to,
            FileSignal {
                want: None,
                xfer: xfer.to_owned(),
                description: None,
                voice: None,
                pings: None,
                ready: None,
                ranged: None,
                error: Some(error),
            },
        );
    }
}

/// What arrived, as bytes only: the sender's `type` isn't needed to save it, nor trusted.
fn blob(parts: &js_sys::Array) -> Result<Blob, Failure> {
    let opts = BlobPropertyBag::new();
    opts.set_type("application/octet-stream");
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
    /// Its channels, whose callbacks go with the handlers: a late one would call a dropped closure.
    channels: Rc<RefCell<Vec<RtcDataChannel>>>,
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.pc.close();
        self.pc.set_onicegatheringstatechange(None);
        self.pc.set_onconnectionstatechange(None);
        self.pc.set_ondatachannel(None);
        self.handlers.borrow_mut().clear(); // the channel handler holds `handlers`: a cycle until this
        for dc in self.channels.borrow().iter() {
            dc.set_onopen(None);
            dc.set_onclose(None);
            dc.set_onmessage(None);
        }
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
        let channels: Rc<RefCell<Vec<RtcDataChannel>>> = Rc::default();
        let (t, hs, chs) = (tx.clone(), Rc::clone(&handlers), Rc::clone(&channels));
        let channel = Handler::new(move |e: JsValue| {
            let dc = e.unchecked_into::<RtcDataChannelEvent>().channel();
            // its handlers before anything can arrive on it
            hs.borrow_mut().extend(wire(&dc, &t));
            chs.borrow_mut().push(dc.clone());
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
            channels,
        })
    }

    /// Our channel and our offer with its candidates; `None` when the browser refused it.
    async fn offer(&mut self) -> Option<(RtcDataChannel, String)> {
        let dc = self.pc.create_data_channel("file");
        self.handlers.borrow_mut().extend(wire(&dc, &self.tx));
        self.channels.borrow_mut().push(dc.clone());
        let offer: RtcSessionDescriptionInit = JsFuture::from(self.pc.create_offer()).await.ok()?.unchecked_into();
        JsFuture::from(self.pc.set_local_description(&offer)).await.ok()?;
        Some((dc, self.gathered().await?))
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

/// A friend's file the page plays as it comes: pulls any byte range from the sender over one open channel (the
/// service worker's range proxy asks for them as the player reads and seeks). A channel the sender dropped while idle
/// is opened again by the next pull.
#[wasm_bindgen]
pub struct DirectFile(Rc<Direct>);

struct Direct {
    files: Files,
    from: MemberId,
    id: String,
    shown: (String, String),
    size: u64,
    /// One pull at a time: the bytes of a range follow its request on one ordered channel.
    live: tokio::sync::Mutex<Option<Live>>,
    pulled: Cell<f64>,
}

#[wasm_bindgen]
impl DirectFile {
    /// The file's size in bytes, as the sender says.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn size(&self) -> f64 {
        self.0.size as f64
    }

    /// Bytes pulled so far (seeks pull again what they pass over).
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn pulled(&self) -> f64 {
        self.0.pulled.get()
    }

    /// Bytes `start..end` (at most 16 MB), as a `Uint8Array`, or a rejection with the status line's words.
    pub fn read(&self, start: f64, end: f64) -> js_sys::Promise {
        let d = Rc::clone(&self.0);
        wasm_bindgen_futures::future_to_promise(async move {
            d.read(start as u64, end as u64)
                .await
                .map(JsValue::from)
                .map_err(|why| JsValue::from_str(why.text()))
        })
    }

    /// Closes the connection (the file can still be read: the next pull opens a new one).
    pub fn close(&self) {
        wasm_bindgen_futures::spawn_local({
            let d = Rc::clone(&self.0);
            async move { *d.live.lock().await = None }
        });
    }
}

impl Direct {
    async fn read(&self, start: u64, end: u64) -> Result<js_sys::Uint8Array, Failure> {
        if start >= end || end > self.size || end - start > RANGE_MAX {
            return Err(Failure::Wrong);
        }
        let mut live = self.live.lock().await;
        for tries in 0..2 {
            if live.is_none() {
                let none = js_sys::Function::new_no_args("");
                let (asked, l) = self
                    .files
                    .session(&self.from, &self.id, &self.shown, &none, Some(0))
                    .await?;
                // the same file again, and one that serves ranges
                if !matches!(asked, Asked::Ranged(m) if m.size == self.size) {
                    return Err(Failure::Wrong);
                }
                *live = Some(l);
            }
            let Some(l) = live.as_mut() else { break };
            match self.pull(l, start, end).await {
                Err(Failure::Lost | Failure::Connect) if tries == 0 => *live = None, // dropped while idle: once more, fresh
                r => {
                    if r.is_err() {
                        *live = None;
                    }
                    return r;
                }
            }
        }
        Err(Failure::Lost)
    }

    async fn pull(&self, l: &mut Live, start: u64, end: u64) -> Result<js_sys::Uint8Array, Failure> {
        let want = end - start;
        if l.dc.ready_state() != web_sys::RtcDataChannelState::Open {
            return Err(Failure::Lost);
        }
        // what came while idle: pings are stale (echoed now, the sender would read the wait as a queue), a close ends this session
        while let Ok(e) = l.c.events.try_recv() {
            if matches!(e, Ev::Closed | Ev::Failed) {
                return Err(Failure::Lost);
            }
        }
        l.dc.send_with_str(&range_text(start, end)).map_err(|_| Failure::Lost)?;
        let out = js_sys::Uint8Array::new_with_length(want as u32);
        let mut got = 0;
        // a sender gone quiet this long has stalled: one timer at a time, re-armed when it fires early
        let mut until = js_sys::Date::now() + SERVE_WAIT.as_secs_f64() * 1000.0;
        let mut timer = Box::pin(WebClock.sleep(SERVE_WAIT));
        while got < want {
            tokio::select! {
                () = &mut timer => {
                    let left = until - js_sys::Date::now();
                    if left <= 0.0 {
                        return Err(Failure::Lost);
                    }
                    timer = Box::pin(WebClock.sleep(Duration::from_millis(left as u64 + 1)));
                }
                e = l.c.events.recv() => match e.ok_or(Failure::Lost)? {
                    Ev::Ping(s, _) => drop(l.dc.send_with_str(&s)),
                    Ev::Bytes(b) => {
                        let n = u64::from(b.byte_length());
                        if got + n > want {
                            return Err(Failure::Wrong);
                        }
                        out.set(&js_sys::Uint8Array::new(&b), got as u32);
                        got += n;
                        until = js_sys::Date::now() + SERVE_WAIT.as_secs_f64() * 1000.0;
                    }
                    Ev::Closed => return Err(Failure::Lost),
                    Ev::Failed => return Err(Failure::Connect),
                    _ => {}
                },
            }
        }
        self.pulled.set(self.pulled.get() + want as f64);
        Ok(out)
    }
}
