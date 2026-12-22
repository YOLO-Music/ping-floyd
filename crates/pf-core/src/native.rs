use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{Connector, connect_async_tls_with_config};

use crate::{Clock, Conn, Error, Socket};

/// The system clock and tokio's timers.
#[derive(Clone, Copy, Default)]
pub struct TokioClock;

/// How often a longer sleep looks at the wall clock.
const WAKE: Duration = Duration::from_secs(5);

impl Clock for TokioClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    }

    fn sleep(&self, d: Duration) -> impl Future<Output = ()> + Send + use<> {
        // tokio's clock stands still while a Mac sleeps: what fell due meanwhile is due at once on waking
        let end = SystemTime::now() + d;
        async move {
            let sleep = tokio::time::sleep(d);
            tokio::pin!(sleep);
            loop {
                tokio::select! {
                    () = &mut sleep => break,
                    () = tokio::time::sleep(WAKE), if d > WAKE => if SystemTime::now() >= end { break },
                }
            }
        }
    }
}

/// One TLS config for every `wss://`: aws-lc-rs named explicitly, so it never depends on which rustls provider
/// another crate happened to switch on (none or two on makes rustls panic).
fn tls() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
            // the default protocol versions always exist for this provider
            #[allow(clippy::expect_used)]
            let config = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("aws-lc-rs supports the default TLS versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
            Arc::new(config)
        })
        .clone()
}

/// A real WebSocket (tokio-tungstenite). `pf-desktop` wires this in.
#[derive(Clone, Copy, Default)]
pub struct WsSocket;

impl Socket for WsSocket {
    fn connect(&self, url: String) -> impl Future<Output = Result<Conn, Error>> + Send + use<> {
        async move {
            let (ws, _) = connect_async_tls_with_config(url, None, false, Some(Connector::Rustls(tls())))
                .await
                .map_err(|e| Error::Connect(e.to_string()))?;
            let (mut sink, mut stream) = ws.split();
            let (tx, mut out) = mpsc::unbounded_channel::<String>();
            let (inbox, rx) = mpsc::unbounded_channel();
            let reader = tokio::spawn(async move {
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
                        break;
                    }
                }
                // the Store dropped its end: close politely, but don't wait on a dead peer, and don't let the reader
                // (which holds the other half of the socket) outlive us
                let _ = tokio::time::timeout(Duration::from_secs(2), sink.close()).await;
                reader.abort();
            });
            Ok(Conn { tx, rx })
        }
    }
}

/// Real HTTP (ureq on a blocking thread). `pf-desktop` wires this in.
#[derive(Clone)]
pub struct UreqHttp(ureq::Agent);

impl Default for UreqHttp {
    fn default() -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .http_status_as_error(false) // a 4xx carries the server's {error}
            .build();
        Self(config.into())
    }
}

impl crate::Http for UreqHttp {
    fn fetch(
        &self,
        url: String,
        body: Option<String>,
    ) -> impl Future<Output = Result<crate::HttpAnswer, Error>> + Send + use<> {
        let agent = self.0.clone();
        let call = move || {
            let res = match body {
                Some(b) => agent.post(&url).content_type("text/plain;charset=UTF-8").send(b),
                None => agent.get(&url).call(),
            };
            let mut res = res.map_err(|e| Error::Http(e.to_string()))?;
            Ok(crate::HttpAnswer {
                status: res.status().as_u16(),
                body: res
                    .body_mut()
                    .read_to_string()
                    .map_err(|e| Error::Http(e.to_string()))?,
            })
        };
        async move {
            tokio::task::spawn_blocking(call)
                .await
                .map_err(|e| Error::Http(e.to_string()))?
        }
    }
}
