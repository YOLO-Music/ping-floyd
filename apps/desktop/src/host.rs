//! Hosting a room server on this computer (#1179): pf-relay runs inside the app, on the core's runtime. The Host
//! button's rules live in the relay (a password, the lockout, `chat.db`); this starts and stops it and says which
//! addresses to share.
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;

use pf_relay::{Options, Relay};
use tokio::runtime::Handle;

/// The hosted room, if any. The chat is kept in `<dir>/chat.db`, so it survives stopping and starting.
pub struct Host {
    rt: Handle,
    dir: PathBuf,
    /// A test copy (`--mute-audio`) listens on this computer only.
    loopback_only: bool,
    relay: Option<Relay>,
}

impl Host {
    /// `dir` keeps the hosted room's chat; `loopback_only` is a test copy.
    #[must_use]
    pub fn new(rt: Handle, dir: PathBuf, loopback_only: bool) -> Self {
        Self {
            rt,
            dir,
            loopback_only,
            relay: None,
        }
    }

    /// The port it listens on while it runs.
    #[must_use]
    pub fn port(&self) -> Option<u16> {
        self.relay.as_ref().map(|r| r.addr.port())
    }

    /// Whether it listens on this computer only.
    #[must_use]
    pub fn loopback_only(&self) -> bool {
        self.loopback_only
    }

    /// Starts hosting on `port` (0 picks a free one) and returns the port. The words are the app's own.
    pub fn start(&mut self, password: &str, port: u16) -> Result<u16, String> {
        if self.relay.is_some() {
            return Err("Already hosting.".into());
        }
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("Could not make the server's folder: {e}"))?;
        let opts = Options {
            port,
            host: self.loopback_only.then_some(IpAddr::V4(Ipv4Addr::LOCALHOST)),
            password: password.to_string(),
            data_file: self.dir.join("chat.json"),
        };
        // the relay's tasks run on the core's runtime; the UI thread waits for the bind, which is quick
        let relay = self.rt.block_on(Relay::start(opts)).map_err(|e| match e {
            pf_relay::StartError::Listen(e) => format!("Could not host on port {port}: {e}"),
            e => e.to_string(),
        })?;
        let bound = relay.addr.port();
        self.relay = Some(relay);
        Ok(bound)
    }

    /// Stops hosting; the chat is on disk when this returns.
    pub fn stop(&mut self) {
        if let Some(r) = self.relay.take()
            && Handle::try_current().is_err()
        {
            // a slow disk must not freeze the window for long
            let _ = self
                .rt
                .block_on(async { tokio::time::timeout(std::time::Duration::from_secs(5), r.close()).await });
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop();
    }
}

/// `ip:port` for each address friends could use: this computer's IPv4 addresses on its networks (the LAN's and
/// Tailscale's), never loopback or link-local. IPv6 is left out: friends type an IPv4 address.
#[must_use]
pub fn share_addresses(ips: impl IntoIterator<Item = IpAddr>, port: u16) -> Vec<String> {
    let mut out: Vec<String> = ips
        .into_iter()
        .filter_map(|ip| match ip {
            IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_link_local() && !v4.is_unspecified() => Some(v4),
            _ => None,
        })
        .map(|ip| format!("{ip}:{port}"))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Every address this computer has.
#[must_use]
pub fn local_ips() -> Vec<IpAddr> {
    sysinfo::Networks::new_with_refreshed_list()
        .values()
        .flat_map(|n| n.ip_networks().iter().map(|i| i.addr))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    }

    fn host(rt: &tokio::runtime::Runtime, name: &str) -> Host {
        let dir = std::env::temp_dir().join(format!("pf-host-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Host::new(rt.handle().clone(), dir, true)
    }

    #[test]
    fn addresses_are_the_lan_ones_with_the_port() {
        let ips = [
            "127.0.0.1",
            "169.254.1.2",
            "192.168.1.5",
            "100.101.102.103",
            "192.168.1.5",
            "::1",
            "fe80::1",
            "0.0.0.0",
        ]
        .map(|s| s.parse::<IpAddr>().unwrap());
        assert_eq!(share_addresses(ips, 7777), ["100.101.102.103:7777", "192.168.1.5:7777"]);
    }

    #[test]
    fn a_blank_password_is_refused_and_a_test_copy_hosts_on_loopback_only() {
        let rt = rt();
        let mut h = host(&rt, "start");
        assert_eq!(h.start("", 0).unwrap_err(), "Set a room password to host.");
        assert_eq!(h.port(), None);
        let port = h.start("pw", 0).unwrap();
        assert_eq!(h.port(), Some(port));
        assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_ok());
        assert!(h.start("pw", 0).is_err()); // not twice
        h.stop();
        assert_eq!(h.port(), None);
        // the port is free again, and the chat folder is kept
        assert!(h.start("pw", port).is_ok());
    }

    #[test]
    fn an_unusable_chat_db_refuses_to_host() {
        let rt = rt();
        let mut h = host(&rt, "bad");
        std::fs::create_dir_all(h.dir.join("chat.db")).unwrap(); // a folder where the database should be
        assert!(h.start("pw", 0).is_err());
        assert_eq!(h.port(), None);
        assert!(h.dir.join("chat.db").is_dir()); // left as it was
    }
}
