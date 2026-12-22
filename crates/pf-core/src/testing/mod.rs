//! In-memory fakes of the platform traits (ADR-021), so the session is tested without sockets or real time.
//! Run tests with `#[tokio::test(start_paused = true)]`: time then jumps to the next timer when everything is idle.

#[cfg(test)]
pub(crate) mod ts;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::mpsc;

use crate::{Clock, Conn, Error, MaybeSend, Socket};

/// A clock on tokio's (pausable) time that remembers every sleep it was asked for.
#[derive(Clone, Default)]
pub struct TestClock {
    sleeps: Arc<Mutex<Vec<Duration>>>,
    ahead_ms: Arc<AtomicU64>,
}

impl TestClock {
    /// The wall clock jumps ahead, as when a computer wakes.
    pub fn skip(&self, d: Duration) {
        self.ahead_ms.fetch_add(d.as_millis() as u64, Ordering::Relaxed);
    }

    /// Every duration passed to `sleep` so far, except the 30 s keep-alive pings.
    pub fn sleeps(&self) -> Vec<Duration> {
        self.sleeps.lock().map_or_default(|s| s.clone())
    }
}

impl Clock for TestClock {
    fn now_ms(&self) -> u64 {
        1_700_000_000_000 + self.ahead_ms.load(Ordering::Relaxed)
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

/// Signed in as `user`, whom rooms know as `a:<id>`.
pub fn signed_in_as(st: &impl crate::Storage, user: &str, id: &str) {
    let token = format!("token of {user}");
    st.set("accountUser", user);
    st.set("account", &token);
    let hash = crate::account::sync_hash(&token);
    st.set("accountWho", &format!("{hash} a:{id}"));
}

/// A signed identity as the account server gives it, for the account `id`.
#[must_use]
pub fn identity(id: &str) -> String {
    use base64::Engine as _;
    let claims = serde_json::json!({ "sub": id }).to_string();
    format!("{}.signature", crate::account::seal::B64.encode(claims))
}

/// A friend's message, as a room delivered it.
#[must_use]
pub fn message(name: &str, text: &str, ts: u64) -> crate::MessageVm {
    let mut m = crate::store::blank(ts.to_string(), None, name.into(), text.into(), ts);
    (m.mine, m.delivery) = (false, crate::Delivery::Sent);
    m
}
