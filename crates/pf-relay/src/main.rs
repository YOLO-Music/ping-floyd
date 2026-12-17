//! `pf-relay`: starts a room host. The parity harness (`server/parity.test.js`) and test copies run it.
//!
//! `pf-relay --port <n> [--host <ip>] --password <pw> --data <chat.json>`: prints one line, `listening <port>`, once it
//! accepts sockets, and quits (flushing the chat) when stdin closes.
use std::io::Write;

use pf_relay::{Options, Relay};
use tokio::io::AsyncReadExt;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let opts = Options {
        port: arg(&args, "--port").and_then(|p| p.parse().ok()).unwrap_or(7777),
        host: arg(&args, "--host").and_then(|h| h.parse().ok()),
        password: arg(&args, "--password").unwrap_or_default(),
        data_file: arg(&args, "--data").map_or_else(|| "chat.json".into(), Into::into),
    };
    let relay = match Relay::start(opts).await {
        Ok(r) => r,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "pf-relay: {e}");
            std::process::exit(1);
        }
    };
    let _ = writeln!(std::io::stdout(), "listening {}", relay.addr.port());
    let mut stdin = tokio::io::stdin();
    let mut sink = [0u8; 256];
    while matches!(stdin.read(&mut sink).await, Ok(n) if n > 0) {}
    relay.close().await;
}
