use std::collections::BTreeMap;
use std::pin::Pin;
use std::time::Duration;

use pf_proto::Ms;
use tokio::sync::mpsc;

use crate::{Error, RoomUrl};

/// `Send` on desktop, where the `Store` runs on tokio's threads; nothing on wasm32, where the browser's socket and timers
/// are `!Send` and everything runs on one thread (ADR-021).
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSend: Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send> MaybeSend for T {}
#[cfg(target_arch = "wasm32")]
pub trait MaybeSend {}
#[cfg(target_arch = "wasm32")]
impl<T> MaybeSend for T {}

/// A boxed platform future, `Send` where [`MaybeSend`] is.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;
#[cfg(target_arch = "wasm32")]
pub(crate) type BoxFuture<T> = Pin<Box<dyn Future<Output = T>>>;

/// Time, from the platform (ADR-021). Tests use `testing::TestClock`.
pub trait Clock: Clone + MaybeSend + 'static {
    /// Milliseconds since the epoch.
    fn now_ms(&self) -> u64;
    /// Completes after `d`.
    fn sleep(&self, d: Duration) -> impl Future<Output = ()> + MaybeSend + use<Self>;
}

/// An open socket as two channels: text frames out and in. The receiver ends when the socket closes; dropping the
/// sender closes the socket.
pub struct Conn {
    /// Text frames to send.
    pub tx: mpsc::UnboundedSender<String>,
    /// Text frames received.
    pub rx: mpsc::UnboundedReceiver<String>,
}

/// Opens a WebSocket to a room server (ADR-021).
pub trait Socket: Clone + MaybeSend + 'static {
    /// Opens `url`; resolves once the socket is open.
    fn connect(&self, url: String) -> impl Future<Output = Result<Conn, Error>> + MaybeSend + use<Self>;
}

/// Where a signed identity comes from (ADR-021). A token lasts about an hour and the room checks it on every join, a
/// resume included, so the core asks for a fresh one on every connect and never keeps one.
pub trait Identity: Clone + MaybeSend + 'static {
    /// A fresh identity for this room server, or `None` for a guest.
    fn fresh(&self, url: RoomUrl) -> impl Future<Output = Option<String>> + MaybeSend + use<Self>;

    /// Signed in on this device, whether or not `fresh` got an identity just now.
    fn signed_in(&self) -> bool {
        false
    }

    /// This install's ownerKey (who made what) as this room may know it, then up to 2 from before an account's replaced
    /// it. Asked on every connect too: a sign-in changes them. Secrets: never logged.
    fn owner_keys(&self, _url: &RoomUrl) -> Vec<String> {
        Vec::new()
    }
}

/// No account: always a guest (`JoinRequest.identity` is used for the first connect only).
#[derive(Clone, Copy, Default)]
pub struct NoIdentity;

impl Identity for NoIdentity {
    fn fresh(&self, _url: RoomUrl) -> impl Future<Output = Option<String>> + MaybeSend + use<> {
        std::future::ready(None)
    }
}
/// An HTTP answer: its status and body text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpAnswer {
    pub status: u16,
    pub body: String,
}

/// HTTP to the account server (ADR-021).
pub trait Http: Clone + MaybeSend + 'static {
    /// `POST url` with `body` as `text/plain` (no CORS preflight), or `GET url` with `None`. An error: no answer at all
    /// (offline, a timeout of about 15 s).
    fn fetch(
        &self,
        url: String,
        body: Option<String>,
    ) -> impl Future<Output = Result<HttpAnswer, Error>> + MaybeSend + use<Self>;
}

/// The device's settings by today's localStorage names and values (ADR-021, ADR-040): what an account syncs and the
/// account's own keys (`account`, `accountKey`, ...). Writes are at once (SQLite on desktop, localStorage on the web).
pub trait Storage: Clone + MaybeSend + 'static {
    fn get(&self, key: &str) -> Option<String>;
    fn set(&self, key: &str, value: &str);
    fn remove(&self, key: &str);
    /// Every key there is.
    fn keys(&self) -> Vec<String>;
    /// Something couldn't be read or written since this was last asked (or still can't be): what's missing is unknown,
    /// not removed, so an account's sync waits.
    fn unsure(&self) -> bool {
        false
    }
    /// `key` has no value because what holds it is gone: lost, not removed on purpose.
    fn lost(&self, _key: &str) -> bool {
        false
    }
}

/// Where per-device read times are kept between launches (ADR-021): the UI's storage, keyed by room. A channel's time
/// is when we last read it; the room's own (signed in) replaces nothing here, it only moves them forward.
pub trait ReadStore: Clone + MaybeSend + 'static {
    /// The saved read times for this room (channel -> ms), empty on a new device.
    fn load(&self, url: &RoomUrl) -> BTreeMap<String, Ms>;
    /// Keeps the current ones (called after each change; the UI may batch the write).
    fn save(&self, url: &RoomUrl, reads: &BTreeMap<String, Ms>);
    /// Your own mix of each friend (My ears), in today's `people` shape, which the account syncs; `None`: none kept.
    fn people(&self) -> Option<String> {
        None
    }
    fn keep_people(&self, _people: &str) {}
}

/// Keeps both in a [`Storage`]: your mix of each friend in the settings the account syncs, and the read times under
/// `seen:<room url>` (today's key, never synced).
#[derive(Clone)]
pub struct KeepPeople<St>(pub St);

impl<St: Storage> ReadStore for KeepPeople<St> {
    fn load(&self, url: &RoomUrl) -> BTreeMap<String, Ms> {
        (self.0.get(&format!("seen:{}", url.0)))
            .and_then(|j| serde_json::from_str::<BTreeMap<String, serde_json::Value>>(&j).ok())
            .map_or_default(|m| {
                // today's apps may have written fractions
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                m.into_iter()
                    .filter_map(|(c, t)| Some((c, Ms(t.as_f64()? as u64))))
                    .collect()
            })
    }
    fn save(&self, url: &RoomUrl, reads: &BTreeMap<String, Ms>) {
        if let Ok(j) = serde_json::to_string(reads) {
            self.0.set(&format!("seen:{}", url.0), &j);
        }
    }
    fn people(&self) -> Option<String> {
        self.0.get("people")
    }
    fn keep_people(&self, people: &str) {
        self.0.set("people", people);
    }
}

/// Keeps nothing: every launch starts with the room's history read.
#[derive(Clone, Copy, Default)]
pub struct NoReads;

impl ReadStore for NoReads {
    fn load(&self, _url: &RoomUrl) -> BTreeMap<String, Ms> {
        BTreeMap::new()
    }
    fn save(&self, _url: &RoomUrl, _reads: &BTreeMap<String, Ms>) {}
}

// The split's check, built by `cargo build -p pf-wasm --target wasm32-unknown-unknown`: a `!Send` socket and clock (as
// the browser's are) drive the `Store`.
#[cfg(target_arch = "wasm32")]
const _: () = {
    use std::rc::Rc;

    #[derive(Clone, Default)]
    struct Local(Rc<()>);

    impl Clock for Local {
        fn now_ms(&self) -> u64 {
            0
        }
        fn sleep(&self, _: Duration) -> impl Future<Output = ()> + use<> {
            let rc = self.0.clone();
            async move { drop(rc) }
        }
    }

    impl Socket for Local {
        fn connect(&self, _: String) -> impl Future<Output = Result<Conn, Error>> + use<> {
            let rc = self.0.clone();
            async move {
                drop(rc);
                Err(Error::Connect(String::new()))
            }
        }
    }

    let _: fn() = || drop(crate::spawn(Local::default(), Local::default()));
};
