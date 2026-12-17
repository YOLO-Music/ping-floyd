use std::pin::Pin;
use std::time::Duration;

use tokio::sync::mpsc;

use crate::Error;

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
