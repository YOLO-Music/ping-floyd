//! `wss://` must fail with an error, never a rustls `CryptoProvider` panic (it used to, on the first TLS connect).
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used)] // test helpers

use std::time::Duration;

use pf_core::{Socket, WsSocket};

#[tokio::test]
async fn wss_to_a_peer_that_is_not_tls_is_an_error_not_a_panic() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        // takes the TCP connection and hangs up in the middle of the TLS handshake
        while let Ok((sock, _)) = listener.accept().await {
            drop(sock);
        }
    });
    let r = tokio::time::timeout(
        Duration::from_secs(10),
        WsSocket.connect(format!("wss://127.0.0.1:{port}/room/x")),
    )
    .await;
    assert!(r.unwrap().is_err());
}
