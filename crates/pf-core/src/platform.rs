use std::time::Duration;

use tokio::sync::mpsc;

use crate::Error;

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
