//! The listener: one port for the WebSocket relay and the jam audio HTTP. Every socket is a pair of tasks (read, write);
//! the room actor owns all state. A socket's error ends that socket only.
use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::{
        Arc,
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
    sync::{Semaphore, mpsc, oneshot},
    task::JoinHandle,
};

use crate::{
    jamhttp::{self, HttpEvent},
    room::{Config, Out, Room},
    rules::chat::{JOIN_WAIT_MS, MESSAGE_MAX, lockout_key},
    store::{self, Saver},
};

const MAX_CONNECTIONS: usize = 512;
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// What the actor is told.
pub enum Event {
    Open {
        conn: u64,
        ip: String,
        host: String,
        tx: mpsc::UnboundedSender<Out>,
    },
    Frame {
        conn: u64,
        text: String,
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
        let people = Arc::new(AtomicUsize::new(0));
        let actor = tokio::spawn(run(room, rx, saver, tx.clone(), jam_dir, people.clone()));
        let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        let listeners = std::iter::once(primary)
            .chain(second)
            .map(|l| tokio::spawn(accept(l, shared.clone(), slots.clone())))
            .collect();
        Ok(Relay {
            addr,
            tx,
            actor,
            listeners,
            people,
        })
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
                    Event::Frame { conn, text } => room.frame(conn, &text),
                    Event::Closed { conn } => { room.close_conn(conn); room.dirty = true; }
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
            _ = sweep.tick() => room.sweep(),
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

async fn accept(listener: TcpListener, shared: Shared, slots: Arc<Semaphore>) {
    loop {
        let Ok((stream, peer)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        // at most MAX_CONNECTIONS in all: the rest are refused until one ends
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let shared = shared.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let app = Router::new().fallback(any).with_state(shared);
            let svc = TowerToHyperService::new(tower::ServiceExt::map_request(
                app,
                move |mut r: Request<hyper::body::Incoming>| {
                    r.extensions_mut().insert(ConnectInfo(peer));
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
        let ip = lockout_key(match peer.ip() {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
            v4 => v4,
        });
        return ws
            .max_message_size(MESSAGE_MAX)
            .max_frame_size(MESSAGE_MAX)
            .on_upgrade(move |socket| socket_task(socket, ip, host, shared));
    }
    jamhttp::handle(req, shared).await
}

async fn socket_task(socket: WebSocket, ip: String, host: String, shared: Shared) {
    let conn = shared.next_conn.fetch_add(1, Ordering::Relaxed);
    let (mut sink, mut stream) = socket.split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Out>();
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
        while let Some(o) = out_rx.recv().await {
            let msg = match o {
                Out::Text(t) => Message::Text(t.into()),
                Out::Close => {
                    let _ = tokio::time::timeout(WRITE_TIMEOUT, sink.send(Message::Close(None))).await;
                    break;
                }
                Out::Kill => break,
            };
            // a peer that stopped reading ends here, not in memory
            if !matches!(tokio::time::timeout(WRITE_TIMEOUT, sink.send(msg)).await, Ok(Ok(()))) {
                break;
            }
        }
    });
    let reader = async {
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
            if shared.tx.send(Event::Frame { conn, text }).is_err() {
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
