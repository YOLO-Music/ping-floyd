//! In-memory fakes of the platform traits (ADR-021), so the session is tested without sockets or real time.
//! Run tests with `#[tokio::test(start_paused = true)]`: time then jumps to the next timer when everything is idle.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::mpsc;

use crate::{Clock, Conn, Error, MaybeSend, Socket};

/// A clock on tokio's (pausable) time that remembers every sleep it was asked for.
#[derive(Clone, Default)]
pub struct TestClock {
    sleeps: Arc<Mutex<Vec<Duration>>>,
}

impl TestClock {
    /// Every duration passed to `sleep` so far, except the 30 s keep-alive pings.
    pub fn sleeps(&self) -> Vec<Duration> {
        self.sleeps.lock().map_or_default(|s| s.clone())
    }
}

impl Clock for TestClock {
    fn now_ms(&self) -> u64 {
        1_700_000_000_000
    }

    fn sleep(&self, d: Duration) -> impl Future<Output = ()> + MaybeSend + use<> {
        if d != Duration::from_secs(30)
            && let Ok(mut s) = self.sleeps.lock()
        {
            s.push(d);
        }
        tokio::time::sleep(d)
    }
}

/// The server's end of one fake connection.
pub struct ServerEnd {
    /// The URL the client asked for.
    pub url: String,
    /// What the client sent (`ping` frames included).
    pub from_client: mpsc::UnboundedReceiver<String>,
    /// Send frames to the client; dropping this closes the connection.
    pub to_client: mpsc::UnboundedSender<String>,
}

/// The test's view of a [`FakeSocket`]: take each connection the client opens, or make the next ones fail.
pub struct FakeNet {
    accepted: mpsc::UnboundedReceiver<ServerEnd>,
    fail: Arc<Mutex<u32>>,
    hang: Arc<Mutex<u32>>,
}

impl FakeNet {
    /// Waits for the client to connect.
    pub async fn accept(&mut self) -> Option<ServerEnd> {
        self.accepted.recv().await
    }

    /// A connection the client already opened, if any (does not wait).
    pub fn accept_now(&mut self) -> Option<ServerEnd> {
        self.accepted.try_recv().ok()
    }

    /// Makes the next `n` connections never open (a half-open network).
    pub fn hang_next(&self, n: u32) {
        if let Ok(mut h) = self.hang.lock() {
            *h = n;
        }
    }

    /// Refuses the next `n` connections.
    pub fn fail_next(&self, n: u32) {
        if let Ok(mut f) = self.fail.lock() {
            *f = n;
        }
    }
}

/// A [`Socket`] whose servers are [`ServerEnd`]s.
#[derive(Clone)]
pub struct FakeSocket {
    accepted: mpsc::UnboundedSender<ServerEnd>,
    fail: Arc<Mutex<u32>>,
    hang: Arc<Mutex<u32>>,
}

impl FakeSocket {
    /// A socket and the net that sees what connects to it.
    pub fn new() -> (Self, FakeNet) {
        let (accepted, rx) = mpsc::unbounded_channel();
        let fail = Arc::new(Mutex::new(0));
        let hang = Arc::new(Mutex::new(0));
        (
            Self {
                accepted,
                fail: fail.clone(),
                hang: hang.clone(),
            },
            FakeNet {
                accepted: rx,
                fail,
                hang,
            },
        )
    }
}

impl Socket for FakeSocket {
    fn connect(&self, url: String) -> impl Future<Output = Result<Conn, Error>> + MaybeSend + use<> {
        let hung = self.hang.lock().is_ok_and(|mut h| {
            let r = *h > 0;
            *h = h.saturating_sub(1);
            r
        });
        let refused = self.fail.lock().is_ok_and(|mut f| {
            let r = *f > 0;
            *f = f.saturating_sub(1);
            r
        });
        let (tx, from_client) = mpsc::unbounded_channel();
        let (to_client, rx) = mpsc::unbounded_channel();
        if !refused && !hung {
            let _ = self.accepted.send(ServerEnd {
                url,
                from_client,
                to_client,
            });
        }
        async move {
            if hung {
                std::future::pending::<()>().await;
            }
            if refused {
                Err(Error::Connect("refused".into()))
            } else {
                Ok(Conn { tx, rx })
            }
        }
    }
}

/// Settings in memory, shared by its clones.
#[derive(Clone, Default)]
pub struct MemStorage(Arc<Mutex<std::collections::BTreeMap<String, String>>>);

impl crate::Storage for MemStorage {
    fn get(&self, key: &str) -> Option<String> {
        self.0.lock().ok()?.get(key).cloned()
    }
    fn set(&self, key: &str, value: &str) {
        if let Ok(mut m) = self.0.lock() {
            m.insert(key.to_owned(), value.to_owned());
        }
    }
    fn remove(&self, key: &str) {
        if let Ok(mut m) = self.0.lock() {
            m.remove(key);
        }
    }
    fn keys(&self) -> Vec<String> {
        self.0.lock().map_or_default(|m| m.keys().cloned().collect())
    }
}

type Requests = Arc<Mutex<Vec<(String, Option<String>)>>>;
type Handler = dyn Fn(&str, Option<&str>) -> Option<crate::HttpAnswer> + Send + Sync;

/// An account server in the test: `answer(url, body)` gives the answer, or `None` for no answer (offline). Every request
/// is kept.
#[derive(Clone)]
pub struct FakeHttp {
    answer: Arc<Handler>,
    log: Requests,
}

impl FakeHttp {
    /// A server answering with `answer`.
    pub fn new(answer: impl Fn(&str, Option<&str>) -> Option<crate::HttpAnswer> + Send + Sync + 'static) -> Self {
        Self {
            answer: Arc::new(answer),
            log: Arc::default(),
        }
    }

    /// Every request so far: its URL and body.
    pub fn requests(&self) -> Vec<(String, Option<String>)> {
        self.log.lock().map_or_default(|l| l.clone())
    }
}

impl crate::Http for FakeHttp {
    fn fetch(
        &self,
        url: String,
        body: Option<String>,
    ) -> impl Future<Output = Result<crate::HttpAnswer, Error>> + MaybeSend + use<> {
        let out = (self.answer)(&url, body.as_deref()).ok_or_else(|| Error::Http("offline".into()));
        if let Ok(mut l) = self.log.lock() {
            l.push((url, body));
        }
        std::future::ready(out)
    }
}

/// The account's sync key (PBKDF2 on the account's salt), as the app makes it: for tests that play an account server.
pub fn sync_key(password: &str, ksalt: &str) -> String {
    crate::account::seal::sync_key(password, ksalt)
}

/// A secret sealed as the app seals it (`{"enc":"v1","iv","ct"}`).
pub fn seal(key: &str, name: &str, plain: &str) -> String {
    crate::account::seal::seal(key, name, plain).unwrap_or_default()
}

/// A sealed secret opened, or `None` (another key, another setting's, not sealed).
pub fn open(key: &str, name: &str, sealed: &str) -> Option<String> {
    crate::account::seal::open(key, name, sealed)
}

/// A [`ReadStore`](crate::ReadStore) in memory, shared between clones, so a test can see what was saved and start a
/// second "launch" from it.
#[derive(Clone, Default)]
pub struct MemReads(Arc<Mutex<BTreeMap<String, BTreeMap<String, pf_proto::Ms>>>>);

impl crate::ReadStore for MemReads {
    fn load(&self, url: &crate::RoomUrl) -> BTreeMap<String, pf_proto::Ms> {
        self.0
            .lock()
            .map_or_default(|m| m.get(&url.0).cloned().unwrap_or_default())
    }
    fn save(&self, url: &crate::RoomUrl, reads: &BTreeMap<String, pf_proto::Ms>) {
        if let Ok(mut m) = self.0.lock() {
            m.insert(url.0.clone(), reads.clone());
        }
    }
}

/// Capture with made-up sources, cameras and MIDI inputs (ADR-021). A handle counts as running until it drops; one
/// camera at a time, as the real one; [`FakeCapture::midi`] sends to every open MIDI input.
#[derive(Clone, Default)]
pub struct FakeCapture(Arc<Mutex<FakeCaptureState>>);

#[derive(Default)]
struct FakeCaptureState {
    sources: Vec<crate::ShareSource>,
    cameras: Vec<crate::Camera>,
    ports: Vec<crate::MidiPort>,
    running: Vec<String>,
    midi: Vec<mpsc::UnboundedSender<crate::MidiMessage>>,
}

/// A fake capture's handle: what it is, removed from [`FakeCapture::running`] on drop.
pub struct FakeRunning(FakeCapture, String);

impl Drop for FakeRunning {
    fn drop(&mut self) {
        if let Ok(mut s) = self.0.0.lock()
            && let Some(i) = s.running.iter().position(|r| *r == self.1)
        {
            s.running.remove(i);
        }
    }
}

impl FakeCapture {
    /// A capture offering these.
    pub fn new(sources: Vec<crate::ShareSource>, cameras: Vec<crate::Camera>, ports: Vec<crate::MidiPort>) -> Self {
        Self(Arc::new(Mutex::new(FakeCaptureState {
            sources,
            cameras,
            ports,
            ..FakeCaptureState::default()
        })))
    }

    /// What runs now: `share:<id>:<size>:<fps>:<sound>`, `camera:<id>:<size>`, `midi:<id>`.
    pub fn running(&self) -> Vec<String> {
        self.0.lock().map_or_default(|s| s.running.clone())
    }

    /// Sends a message to every open MIDI input.
    pub fn midi(&self, message: crate::MidiMessage) {
        if let Ok(mut s) = self.0.lock() {
            s.midi.retain(|tx| tx.send(message).is_ok());
        }
    }

    fn start(&self, what: String, busy: bool) -> Result<FakeRunning, crate::CaptureError> {
        let mut s = self.0.lock().map_err(|_| crate::CaptureError::Os("poisoned".into()))?;
        if busy && s.running.iter().any(|r| r.starts_with("camera:")) {
            return Err(crate::CaptureError::CameraBusy);
        }
        s.running.push(what.clone());
        Ok(FakeRunning(self.clone(), what))
    }

    fn has(&self, found: impl Fn(&FakeCaptureState) -> bool) -> Result<(), crate::CaptureError> {
        self.0
            .lock()
            .is_ok_and(|s| found(&s))
            .then_some(())
            .ok_or(crate::CaptureError::NotFound)
    }
}

impl crate::Capture for FakeCapture {
    type Share = FakeRunning;
    type Camera = FakeRunning;
    type Midi = FakeRunning;

    fn sources(
        &self,
    ) -> impl Future<Output = Result<Vec<crate::ShareSource>, crate::CaptureError>> + MaybeSend + use<> {
        std::future::ready(Ok(self.0.lock().map_or_default(|s| s.sources.clone())))
    }

    fn share(
        &self,
        source: crate::ShareSource,
        size: crate::ShareSize,
        fps: crate::ShareFps,
        sound: bool,
    ) -> impl Future<Output = Result<FakeRunning, crate::CaptureError>> + MaybeSend + use<> {
        let started = self
            .has(|s| s.sources.iter().any(|x| x.id == source.id))
            .and_then(|()| self.start(format!("share:{}:{size:?}:{fps:?}:{sound}", source.id.0), false));
        std::future::ready(started)
    }

    fn cameras(&self) -> impl Future<Output = Result<Vec<crate::Camera>, crate::CaptureError>> + MaybeSend + use<> {
        std::future::ready(Ok(self.0.lock().map_or_default(|s| s.cameras.clone())))
    }

    fn camera(
        &self,
        id: crate::CameraId,
        size: crate::CameraSize,
    ) -> impl Future<Output = Result<FakeRunning, crate::CaptureError>> + MaybeSend + use<> {
        let started = self
            .has(|s| s.cameras.iter().any(|c| c.id == id))
            .and_then(|()| self.start(format!("camera:{}:{size:?}", id.0), true));
        std::future::ready(started)
    }

    fn midi_inputs(
        &self,
    ) -> impl Future<Output = Result<Vec<crate::MidiPort>, crate::CaptureError>> + MaybeSend + use<> {
        std::future::ready(Ok(self.0.lock().map_or_default(|s| s.ports.clone())))
    }

    fn open_midi(
        &self,
        id: crate::MidiPortId,
    ) -> impl Future<Output = Result<(FakeRunning, mpsc::UnboundedReceiver<crate::MidiMessage>), crate::CaptureError>>
    + MaybeSend
    + use<> {
        let opened = self.has(|s| s.ports.iter().any(|p| p.id == id)).and_then(|()| {
            let running = self.start(format!("midi:{}", id.0), false)?;
            let (tx, rx) = mpsc::unbounded_channel();
            if let Ok(mut s) = self.0.lock() {
                s.midi.push(tx);
            }
            Ok((running, rx))
        });
        std::future::ready(opened)
    }
}
