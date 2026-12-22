//! The listener: one port for the WebSocket relay and the jam audio HTTP. Every socket is a pair of tasks (read, write);
//! the room actor owns all state. A socket's error ends that socket only.
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    extract::{
        ConnectInfo, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{Request, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::{SinkExt, StreamExt};
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use serde_json::Value;
use tokio::{
    net::TcpListener,
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::{
    jamhttp::{self, HttpEvent},
    room::{Config, Line, Out, Room, line},
    rules::chat::{JOIN_WAIT_MS, MESSAGE_MAX, lockout_key},
    store::{self, Saver},
};

const MAX_CONNECTIONS: usize = 512;
/// Of them, one address's: a house of ten people with three devices each, every old socket still lingering as the new one
/// comes, and room for song files on top. Four addresses are needed to fill the host.
const MAX_PER_ADDRESS: usize = 128;
/// A peer that takes nothing for this long ends; a big message gets the time a slow phone needs on top.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// The slowest peer waited for, bytes a second (a bad mobile connection).
const SLOWEST: u64 = 32 * 1024;
/// The most a socket may send before it is let in: a join is well under 4 KB.
const JOIN_MAX: usize = 16 * 1024;

/// What the actor is told.
pub enum Event {
    Open {
        conn: u64,
        ip: String,
        host: String,
        tx: Line,
    },
    Frame {
        conn: u64,
        text: String,
        /// Answered once the room is done with it (is the socket a member's?): its reader waits, so at most one message
        /// a socket is ever in the queue and a flood waits in its sender's own TCP buffers.
        done: oneshot::Sender<bool>,
    },
    Closed {
        conn: u64,
    },
    Password(String),
    Sounds {
        id: u32,
        q: String,
        found: Result<Vec<Value>, String>,
    },
    Http(HttpEvent),
    Close(oneshot::Sender<()>),
}

/// How to start a host.
#[derive(Debug, Clone)]
pub struct Options {
    /// The port (7777 in the app; 0 picks a free one).
    pub port: u16,
    /// The address to listen on; none is every network (friends join over Tailscale). Tests pass `127.0.0.1`.
    pub host: Option<IpAddr>,
    pub password: String,
    /// `chat.json`; the jam audio lives in a `jam` folder beside it.
    pub data_file: PathBuf,
}

/// A running host.
pub struct Relay {
    pub addr: SocketAddr,
    tx: mpsc::UnboundedSender<Event>,
    actor: JoinHandle<()>,
    listeners: Vec<JoinHandle<()>>,
    save_failed: watch::Receiver<bool>,
    people: Arc<AtomicUsize>,
}

#[derive(Clone)]
pub(crate) struct Shared {
    pub tx: mpsc::UnboundedSender<Event>,
    next_conn: Arc<AtomicU64>,
    pub jam_dir: Arc<PathBuf>,
}

/// Why a host didn't start.
#[derive(Debug)]
pub enum StartError {
    /// "Set a room password to host."
    NoPassword,
    Busy(store::Busy),
    Listen(std::io::Error),
}
impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoPassword => write!(f, "Set a room password to host."),
            Self::Busy(b) => write!(f, "{b}"),
            Self::Listen(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for StartError {}

/// The Host button's port: 7777, or for a test copy 7777 plus its `PF_PORT_OFFSET`.
pub fn host_port(offset: Option<&str>) -> u16 {
    let extra = offset
        .filter(|o| (1..=5).contains(&o.len()) && o.bytes().all(|c| c.is_ascii_digit()))
        .and_then(|o| o.parse::<u32>().ok())
        .filter(|o| *o <= 50_000)
        .unwrap_or(0);
    u16::try_from(7777 + extra).unwrap_or(7777)
}

impl Relay {
    pub async fn start(opts: Options) -> Result<Relay, StartError> {
        // the relay listens on every network the host is on, so a blank password is an open room
        if opts.password.is_empty() {
            return Err(StartError::NoPassword);
        }
        let loaded = store::load(&opts.data_file).map_err(StartError::Busy)?;
        let primary = TcpListener::bind((opts.host.unwrap_or(IpAddr::from([0, 0, 0, 0])), opts.port))
            .await
            .map_err(StartError::Listen)?;
        let addr = primary.local_addr().map_err(StartError::Listen)?;
        // no address given: IPv6 too (Tailscale's), best effort: a dual-stack OS already answers it above
        let second = if opts.host.is_none() {
            TcpListener::bind((IpAddr::from([0u16; 8]), addr.port())).await.ok()
        } else {
            None
        };

        let jam_dir = opts
            .data_file
            .parent()
            .map_or_else(|| PathBuf::from("jam"), |p| p.join("jam"));
        store::drop_parts(&jam_dir);
        store::drop_orphans(&jam_dir, loaded.as_ref()); // before any upload is taken
        let room = Room::new(
            &Config {
                password: opts.password,
                data_file: opts.data_file.clone(),
            },
            loaded,
        );
        let (tx, rx) = mpsc::unbounded_channel();
        let shared = Shared {
            tx: tx.clone(),
            next_conn: Arc::new(AtomicU64::new(1)),
            jam_dir: Arc::new(jam_dir.clone()),
        };
        let saver = Saver::start(opts.data_file);
        let save_failed = saver.failed();
        let people = Arc::new(AtomicUsize::new(0));
        let actor = tokio::spawn(run(room, rx, saver, tx.clone(), jam_dir, people.clone()));
        let slots = Slots::default();
        let listeners = std::iter::once(primary)
            .chain(second)
            .map(|l| tokio::spawn(accept(l, shared.clone(), slots.clone())))
            .collect();
        Ok(Relay {
            addr,
            tx,
            actor,
            listeners,
            save_failed,
            people,
        })
    }

    /// Whether the chat can't be saved just now (a full disk): it is tried again every few seconds.
    pub fn save_failed(&self) -> watch::Receiver<bool> {
        self.save_failed.clone()
    }

    /// How many are in the room now.
    pub fn people(&self) -> usize {
        self.people.load(Ordering::Relaxed)
    }

    /// Affects new joins; people already in stay.
    pub fn set_password(&self, p: &str) -> Result<(), StartError> {
        if p.is_empty() {
            return Err(StartError::NoPassword);
        }
        let _ = self.tx.send(Event::Password(p.to_string()));
        Ok(())
    }

    /// The app quitting: the last state is on disk when this returns.
    pub async fn close(self) {
        for l in &self.listeners {
            l.abort();
        }
        let (done, wait) = oneshot::channel();
        if self.tx.send(Event::Close(done)).is_ok() {
            let _ = wait.await;
        }
        let _ = self.actor.await;
    }
}

async fn run(
    mut room: Room,
    mut rx: mpsc::UnboundedReceiver<Event>,
    saver: Saver,
    tx: mpsc::UnboundedSender<Event>,
    jam_dir: PathBuf,
    people: Arc<AtomicUsize>,
) {
    let mut sweep = tokio::time::interval(Duration::from_secs(5));
    let mut save = tokio::time::interval(Duration::from_millis(250));
    let mut saver = Some(saver);
    loop {
        tokio::select! {
            ev = rx.recv() => {
                let Some(ev) = ev else { break };
                match ev {
                    Event::Open { conn, ip, host, tx } => room.open_conn(conn, ip, host, tx),
                    Event::Frame { conn, text, done } => {
                        room.frame(conn, &text);
                        let _ = done.send(room.is_in(conn));
                    }
                    Event::Closed { conn } => { room.close_conn(conn); }
                    Event::Password(p) => room.password_set(p),
                    Event::Sounds { id, q, found } => room.sounds_answer(id, &q, found),
                    Event::Http(h) => jamhttp::on_event(&mut room, h),
                    Event::Close(done) => {
                        room.shutdown();
                        if let Some(s) = saver.take() { s.flush(Some(room.snapshot())).await; }
                        let _ = done.send(());
                        return;
                    }
                }
                people.store(room.people(), Ordering::Relaxed);
                for (id, q) in room.take_sounds() {
                    let tx = tx.clone();
                    tokio::spawn(async move {
                        let found = crate::sounds::search(&q).await;
                        let _ = tx.send(Event::Sounds { id, q, found });
                    });
                }
                for f in room.take_unlinks() {
                    let _ = tokio::fs::remove_file(jam_dir.join(f)).await;
                }
                if room.take_jam_dir_gone() {
                    let _ = tokio::fs::remove_dir_all(&jam_dir).await;
                }
            }
            _ = sweep.tick() => {
                room.sweep();
                // a save that failed is tried again, whether or not anyone says more
                room.dirty |= saver.as_ref().is_some_and(|s| *s.failed().borrow());
            }
            _ = save.tick() => if room.dirty {
                room.dirty = false;
                if let Some(s) = &saver { s.save(room.snapshot()); }
            },
        }
    }
    room.shutdown();
    if let Some(s) = saver.take() {
        s.flush(Some(room.snapshot())).await;
    }
}

/// The open connections, counted by address from the moment they are accepted.
#[derive(Clone, Default)]
struct Slots(Arc<Mutex<HashMap<String, usize>>>);

struct Slot {
    all: Slots,
    ip: String,
}

impl Slots {
    /// None: this address, or the host, has no room for one more. This computer's own connections are counted apart, so
    /// the host's app always gets in.
    fn take(&self, ip: IpAddr) -> Option<Slot> {
        let local = |ip: &str| ip == "127.0.0.1" || ip == "::1";
        let ip = lockout_key(ip);
        let mut by = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mine = by.get(&ip).copied().unwrap_or(0);
        let others: usize = by.iter().filter(|(k, _)| !local(k)).map(|(_, n)| n).sum();
        let full = if local(&ip) {
            mine >= MAX_CONNECTIONS
        } else {
            mine >= MAX_PER_ADDRESS || others >= MAX_CONNECTIONS
        };
        if full {
            return None;
        }
        by.insert(ip.clone(), mine + 1);
        Some(Slot { all: self.clone(), ip })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut by = self.all.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = by.get_mut(&self.ip) {
            *n -= 1;
            if *n == 0 {
                by.remove(&self.ip);
            }
        }
    }
}

async fn accept(listener: TcpListener, shared: Shared, slots: Slots) {
    loop {
        let Ok((stream, peer)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        // the rest are refused until one ends
        let Some(slot) = slots.take(peer.ip()) else {
            continue;
        };
        let shared = shared.clone();
        tokio::spawn(async move {
            let slot = Arc::new(slot);
            let app = Router::new().fallback(any).with_state(shared);
            let svc = TowerToHyperService::new(tower::ServiceExt::map_request(
                app,
                move |mut r: Request<hyper::body::Incoming>| {
                    r.extensions_mut().insert(ConnectInfo(peer));
                    r.extensions_mut().insert(slot.clone());
                    r
                },
            ));
            let mut http = hyper::server::conn::http1::Builder::new();
            // connections that never send a whole request (or never upgrade) go after JOIN_WAIT_MS
            http.timer(hyper_util::rt::TokioTimer::new())
                .header_read_timeout(Duration::from_millis(JOIN_WAIT_MS));
            let _ = http.serve_connection(TokioIo::new(stream), svc).with_upgrades().await; // a malformed request ends only itself
        });
    }
}

async fn any(
    State(shared): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
    req: Request<axum::body::Body>,
) -> Response {
    if let Ok(ws) = ws {
        // Only the app may connect: its page is a file (Electron sends Origin: file://) and Node clients (tests) send none.
        // A website in the host's browser could otherwise reach ws://127.0.0.1, where loopback is the admin with no limits.
        let host = req
            .headers()
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .unwrap_or("")
            .chars()
            .take(255)
            .collect::<String>();
        let origin = req.headers().get(header::ORIGIN).map(|o| o.as_bytes().to_vec());
        if origin.is_some_and(|o| o != b"file://") {
            return StatusCode::FORBIDDEN.into_response();
        }
        let slot = req.extensions().get::<Arc<Slot>>().cloned();
        let ip = lockout_key(match peer.ip() {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
            v4 => v4,
        });
        return ws
            .max_message_size(MESSAGE_MAX)
            .max_frame_size(MESSAGE_MAX)
            .on_upgrade(move |socket| socket_task(socket, ip, host, shared, slot));
    }
    jamhttp::handle(req, shared).await
}

async fn socket_task(socket: WebSocket, ip: String, host: String, shared: Shared, slot: Option<Arc<Slot>>) {
    let conn = shared.next_conn.fetch_add(1, Ordering::Relaxed);
    let (mut sink, mut stream) = socket.split();
    let (out_tx, mut out_rx) = line();
    if shared
        .tx
        .send(Event::Open {
            conn,
            ip,
            host,
            tx: out_tx,
        })
        .is_err()
    {
        return;
    }
    let writer = tokio::spawn(async move {
        let _slot = slot; // an upgraded connection counts until its last write is done
        while let Some(o) = out_rx.recv().await {
            let (msg, last) = match o {
                Out::Text(t) => (Message::Text(t.into()), false),
                Out::Close => (Message::Close(None), true),
                Out::Kill => break,
            };
            let size = if let Message::Text(t) = &msg { t.len() as u64 } else { 0 };
            let wait = WRITE_TIMEOUT + Duration::from_secs(size / SLOWEST);
            // a peer that stopped reading ends here, not in memory
            let sent = tokio::select! {
                biased;
                () = out_rx.dead() => false,
                r = tokio::time::timeout(wait, sink.send(msg)) => matches!(r, Ok(Ok(()))),
            };
            if last || !sent {
                break;
            }
        }
    });
    let reader = async {
        let mut joined = false;
        while let Some(Ok(m)) = stream.next().await {
            let text = match m {
                Message::Text(t) => t.as_str().to_string(),
                Message::Binary(b) => match String::from_utf8(b.to_vec()) {
                    Ok(t) if t != "ping" => t,
                    _ => continue,
                },
                Message::Close(_) => break,
                _ => continue,
            };
            if !joined && text.len() > JOIN_MAX {
                break;
            }
            let ping = text == "ping";
            let (done, wait) = oneshot::channel();
            if shared.tx.send(Event::Frame { conn, text, done }).is_err() {
                break;
            }
            // one message to get in with: a refused join has its answer on the way out already
            match wait.await {
                Ok(is) => joined = is,
                Err(_) => break,
            }
            if !joined && !ping {
                break;
            }
        }
    };
    tokio::pin!(reader);
    tokio::select! {
        () = &mut reader => {}
        _ = writer => {}
    }
    let _ = shared.tx.send(Event::Closed { conn });
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::room::TicketAnswer;

    /// A trickle never idles long enough to be dropped: the upload's total time ends it.
    #[tokio::test(start_paused = true)]
    async fn an_upload_that_trickles_past_its_time_is_ended() {
        let jam = std::env::temp_dir().join(format!("pf-relay-trickle-{}", std::process::id()));
        let (tx, mut rx) = mpsc::unbounded_channel();
        let shared = Shared {
            tx,
            next_conn: Arc::default(),
            jam_dir: Arc::new(jam.clone()),
        };
        tokio::spawn(async move {
            while let Some(e) = rx.recv().await {
                if let Event::Http(HttpEvent::Ticket { reply, .. }) = e {
                    let _ = reply.send(Ok(TicketAnswer::Fresh(
                        serde_json::json!({"size": 10, "ext": "mp3"}),
                        0,
                    )));
                }
            }
        });
        // a byte each 45 s, under the 60 s it may go without one
        let body = futures_util::stream::iter(0..10).then(|_| async {
            tokio::time::sleep(Duration::from_secs(45)).await;
            Ok::<_, std::io::Error>(vec![0u8])
        });
        let req = Request::post("/room/x/jam/t1")
            .body(axum::body::Body::from_stream(body))
            .unwrap();
        let began = tokio::time::Instant::now();
        assert_eq!(jamhttp::handle(req, shared).await.status(), StatusCode::REQUEST_TIMEOUT);
        assert!(began.elapsed() < Duration::from_secs(90), "{:?}", began.elapsed());
        let _ = std::fs::remove_dir_all(&jam);
    }

    #[test]
    fn one_address_never_takes_every_connection() {
        let slots = Slots::default();
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let mut held: Vec<Slot> = (0..MAX_PER_ADDRESS)
            .map(|_| slots.take(ip("10.0.0.1")).unwrap())
            .collect();
        assert!(slots.take(ip("10.0.0.1")).is_none());
        assert!(
            slots.take(ip("::ffff:10.0.0.1")).is_none(),
            "the same address, as IPv6 writes it"
        );
        for n in 0..MAX_PER_ADDRESS {
            held.push(slots.take(ip(&format!("2001:db8:0:1::{n:x}"))).unwrap());
        }
        assert!(
            slots.take(ip("2001:db8:0:1:ffff::1")).is_none(),
            "one /64 is one address"
        );
        for n in 0..MAX_CONNECTIONS - 2 * MAX_PER_ADDRESS {
            held.push(slots.take(ip(&format!("10.1.{}.{}", n / 250, n % 250))).unwrap());
        }
        assert!(slots.take(ip("10.9.9.9")).is_none(), "full");
        let host = slots.take(ip("127.0.0.1"));
        assert!(host.is_some(), "the host's own app still gets in");
        held.remove(0);
        assert!(slots.take(ip("10.0.0.1")).is_some(), "one ended: room for another");
    }
}
