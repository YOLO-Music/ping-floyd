//! What waits to go out on one socket.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use tokio::sync::{Notify, mpsc};

use super::Out;

/// A socket is ended when this much still waits for it as the next message comes. The biggest normal welcome is about
/// half of it (`WELCOME_MAX`), so a slow phone gets its welcome and what the room says meanwhile.
pub const BACKLOG_MAX: usize = 16 * 1024 * 1024;

#[derive(Default)]
struct State {
    waiting: AtomicUsize,
    dead: Notify,
}

/// The room's end.
#[derive(Clone)]
pub struct Line {
    tx: mpsc::UnboundedSender<Out>,
    state: Arc<State>,
}

/// The socket's end.
pub struct LineRx {
    rx: mpsc::UnboundedReceiver<Out>,
    state: Arc<State>,
}

pub fn line() -> (Line, LineRx) {
    let (tx, rx) = mpsc::unbounded_channel();
    let state = Arc::<State>::default();
    (
        Line {
            tx,
            state: state.clone(),
        },
        LineRx { rx, state },
    )
}

impl Line {
    pub(super) fn text(&self, s: String) {
        if self.state.waiting.load(Ordering::Relaxed) > BACKLOG_MAX {
            return self.kill();
        }
        self.state.waiting.fetch_add(s.len(), Ordering::Relaxed);
        let _ = self.tx.send(Out::Text(s));
    }
    /// A close frame, after what waits.
    pub(super) fn close(&self) {
        let _ = self.tx.send(Out::Close);
    }
    /// Now, whatever waits.
    pub(super) fn kill(&self) {
        let _ = self.tx.send(Out::Kill);
        self.state.dead.notify_one();
    }
}

impl LineRx {
    fn took(&self, o: Out) -> Out {
        if let Out::Text(t) = &o {
            self.state.waiting.fetch_sub(t.len(), Ordering::Relaxed);
        }
        o
    }
    pub async fn recv(&mut self) -> Option<Out> {
        let o = self.rx.recv().await?;
        Some(self.took(o))
    }
    pub fn try_recv(&mut self) -> Option<Out> {
        let o = self.rx.try_recv().ok()?;
        Some(self.took(o))
    }
    /// The room gave this socket up.
    pub async fn dead(&self) {
        self.state.dead.notified().await;
    }
}
