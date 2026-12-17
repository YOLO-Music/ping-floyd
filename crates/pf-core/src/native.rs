use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use crate::{Clock, Conn, Error, Socket};

/// The system clock and tokio's timers.
#[derive(Clone, Copy, Default)]
pub struct TokioClock;

impl Clock for TokioClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    }

    fn sleep(&self, d: Duration) -> impl Future<Output = ()> + Send + use<> {
        tokio::time::sleep(d)
    }
}

/// A real WebSocket (tokio-tungstenite). `pf-desktop` wires this in.
#[derive(Clone, Copy, Default)]
pub struct WsSocket;

impl Socket for WsSocket {
    fn connect(&self, url: String) -> impl Future<Output = Result<Conn, Error>> + Send + use<> {
        async move {
            let (ws, _) = tokio_tungstenite::connect_async(url)
                .await
                .map_err(|e| Error::Connect(e.to_string()))?;
            let (mut sink, mut stream) = ws.split();
            let (tx, mut out) = mpsc::unbounded_channel::<String>();
            let (inbox, rx) = mpsc::unbounded_channel();
            tokio::spawn(async move {
                while let Some(Ok(m)) = stream.next().await {
                    match m {
                        Message::Text(t) => {
                            if inbox.send(t.as_str().to_owned()).is_err() {
                                break;
                            }
                        }
                        Message::Close(_) => break,
                        _ => {}
                    }
                }
            });
            tokio::spawn(async move {
                while let Some(t) = out.recv().await {
                    if sink.send(Message::text(t)).await.is_err() {
                        return;
                    }
                }
                // the Store dropped its end: close politely
                let _ = sink.close().await;
            });
            Ok(Conn { tx, rx })
        }
    }
}
