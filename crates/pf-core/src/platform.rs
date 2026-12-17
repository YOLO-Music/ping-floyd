use std::time::Duration;

use tokio::sync::mpsc;

use crate::{Error, RoomUrl};

/// Time, from the platform (ADR-021). Tests use `testing::TestClock`.
pub trait Clock: Clone + Send + 'static {
    /// Milliseconds since the epoch.
    fn now_ms(&self) -> u64;
    /// Completes after `d`.
    fn sleep(&self, d: Duration) -> impl Future<Output = ()> + Send + use<Self>;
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
pub trait Socket: Clone + Send + 'static {
    /// Opens `url`; resolves once the socket is open.
    fn connect(&self, url: String) -> impl Future<Output = Result<Conn, Error>> + Send + use<Self>;
}

/// Where a signed identity comes from (ADR-021). A token lasts about an hour and the room checks it on every join, a
/// resume included, so the core asks for a fresh one on every connect and never keeps one.
pub trait Identity: Clone + Send + 'static {
    /// A fresh identity for this room server, or `None` for a guest.
    fn fresh(&self, url: RoomUrl) -> impl Future<Output = Option<String>> + Send + use<Self>;
}

/// No account: always a guest (`JoinRequest.identity` is used for the first connect only).
#[derive(Clone, Copy, Default)]
pub struct NoIdentity;

impl Identity for NoIdentity {
    fn fresh(&self, _url: RoomUrl) -> impl Future<Output = Option<String>> + Send + use<> {
        std::future::ready(None)
    }
}
