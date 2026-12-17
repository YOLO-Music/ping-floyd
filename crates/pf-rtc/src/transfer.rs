//! Files in chat: the rules of a peer-to-peer transfer both platforms share (chat.md "Files in chat", today's
//! files.ts). The sender sends `{name, size, type}`, then the bytes in 16 KiB pieces; the receiver checks the name
//! against the chat's 📎 line and the size against what arrives. In a call the sender paces itself like LEDBAT, on
//! pings the receiver echoes. Plain functions: the desktop's `Files` and the web's data channel use them alike.
#![allow(missing_docs)] // fields named as files.ts names them; each type and variant says what it is

use pf_proto::un_bidi;
use serde::{Deserialize, Serialize};

/// The most a receiver takes (files.ts `FILE_MAX`): 1 GiB.
pub const FILE_MAX: u64 = 1 << 30;
/// One data-channel message: the size every browser's data channel takes.
pub const CHUNK: usize = 16 * 1024;
/// Transfers served at once; past it an ask gets `busy` (each is a peer connection).
pub const SERVE_MAX: usize = 8;
/// The sender stops queueing while this much waits in the channel.
pub const BUFFERED_MAX: u64 = 8 << 20;
/// A receiver from before pings (0.2.18) gets this fixed rate in a call, in bytes per second.
pub const RATE_WITHOUT_PINGS: f64 = 300.0 * 1024.0;
/// How often the sender pings in a call, in ms.
pub const PING_EVERY_MS: u64 = 250;

/// A sender that serves ranges (to an asker whose ask said `ranged`) says this after the name line, and then sends bytes
/// only for what is asked, one `range:<start>-<end>` text at a time (bytes `start..end`). A sender from before it sends the
/// whole file there instead, so an asker that sees bytes first is downloading the file whole.
pub const RANGED: &str = "ranged";
/// The most one range request may ask for.
pub const RANGE_MAX: u64 = 16 << 20;

/// What the sender says first: the file's name, size and type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    pub name: String,
    pub size: u64,
    #[serde(rename = "type", default)]
    pub kind: String,
}

/// The sender's first message, if it names the file the chat shows (`shown`, the 📎 line's name) and fits
/// [`FILE_MAX`]: a modified sender could post `photo.jpg` and send `photo.jpg.exe`. No line, no download.
#[must_use]
pub fn meta_ok(text: &str, shown: &str) -> Option<Meta> {
    let meta: Meta = serde_json::from_str(text).ok()?;
    (!shown.is_empty() && meta.size <= FILE_MAX && un_bidi(&meta.name) == shown).then_some(meta)
}

/// The asker's request for bytes `start..end` of the file.
#[must_use]
pub fn range_text(start: u64, end: u64) -> String {
    format!("range:{start}-{end}")
}

/// What a `range:<start>-<end>` text asks of a file of `size` bytes: `None` when it isn't one, is empty, runs past the
/// end or is over [`RANGE_MAX`].
#[must_use]
pub fn range_ok(text: &str, size: u64) -> Option<(u64, u64)> {
    let (a, b) = text.strip_prefix("range:")?.split_once('-')?;
    let (start, end) = (a.parse::<u64>().ok()?, b.parse::<u64>().ok()?);
    (start < end && end <= size && end - start <= RANGE_MAX).then_some((start, end))
}

/// Whether `size` bytes fit the size the chat's card shows (`fileSize`: `300 KB`, `3.2 MB`, `1.50 GB`), give or take
/// its rounding: a sender can't post a 3 KB file and send 1 GB. A size the card can't show isn't trusted.
#[must_use]
pub fn fits_shown(size: u64, shown: &str) -> bool {
    let Some((n, unit)) = shown.split_once(' ') else {
        return false;
    };
    let (Ok(n), Some(unit)) = (
        n.parse::<f64>(),
        [("KB", 1e3), ("MB", 1e6), ("GB", 1e9)].iter().find(|u| u.0 == unit),
    ) else {
        return false;
    };
    size as f64 <= (n + 0.1) * unit.1
}

/// The in-call pace (files.ts `PACE`, `nextRate`): bytes per second, from 64 KB/s between 16 KB/s and 4 MB/s.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pace {
    rate: f64,
    /// The quickest ping back so far, in ms.
    base: f64,
}

impl Pace {
    pub const START: f64 = 64.0 * 1024.0;
    pub const MIN: f64 = 16.0 * 1024.0;
    pub const MAX: f64 = (4 << 20) as f64;
    /// A ping back this many ms later than the quickest means a queue is building (the one voice waits in).
    pub const QUEUED_MS: f64 = 25.0;

    #[must_use]
    pub fn new() -> Self {
        Self {
            rate: Self::START,
            base: f64::INFINITY,
        }
    }

    /// A ping came back after `rtt_ms`: slow down ×0.7 when it's queued behind something, else speed up ×1.25.
    pub fn ping(&mut self, rtt_ms: f64) {
        if rtt_ms.is_nan() || rtt_ms < 0.0 {
            return; // NaN or a clock gone back
        }
        self.base = self.base.min(rtt_ms);
        self.rate = if rtt_ms - self.base > Self::QUEUED_MS {
            (self.rate * 0.7).max(Self::MIN)
        } else {
            (self.rate * 1.25).min(Self::MAX)
        };
    }

    /// Bytes per second now.
    #[must_use]
    pub fn rate(&self) -> f64 {
        self.rate
    }
}

impl Default for Pace {
    fn default() -> Self {
        Self::new()
    }
}

/// How long one piece takes at `rate` bytes per second, in ms.
#[must_use]
pub fn piece_ms(rate: f64) -> f64 {
    CHUNK as f64 / rate * 1000.0
}

/// A description with its gathered candidates in it: a one-off transfer sends whole offers and answers, no
/// trickling (today's `gathered`). The transfer has one section (the data channel's), so they go at its end.
#[must_use]
pub fn with_candidates(sdp: &str, candidates: &[String]) -> String {
    let mut out = sdp.trim_end().to_owned();
    for c in candidates {
        out.push_str("\r\na=");
        out.push_str(c.strip_prefix("a=").unwrap_or(c));
    }
    out.push_str("\r\n");
    out
}

/// The status line's words for a download that stopped (files.ts).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// No answer or no connection.
    Connect,
    /// The sender broke a rule (the name, the size) or said `failed`.
    Wrong,
    /// The sender has no copy any more (`gone`).
    Gone,
    /// The sender serves [`SERVE_MAX`] already (`busy`).
    Busy,
    /// The channel closed midway.
    Lost,
    /// Over what this download takes (a player's cap).
    TooBig,
    /// The file couldn't be written.
    Disk,
}

impl Failure {
    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Self::Connect => "Couldn't connect",
            Self::Wrong => "Download went wrong",
            Self::Gone => "No longer shared",
            Self::Busy => "They're sending other files",
            Self::Lost => "Connection lost",
            Self::TooBig => "Too big to play here: download it",
            Self::Disk => "Couldn't save it",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_never_bigger_than_its_card_says() {
        assert!(
            fits_shown(300_000, "300 KB") && fits_shown(3_260_000, "3.2 MB") && fits_shown(1_500_000_000, "1.50 GB")
        );
        assert!(!fits_shown(1_000_000_000, "3 KB") && !fits_shown(5_000_000, "3.2 MB"));
        assert!(!fits_shown(10, "") && !fits_shown(10, "3 TB") && !fits_shown(10, "x KB"));
    }

    #[test]
    fn a_range_is_inside_the_file_and_not_huge() {
        assert_eq!(range_ok(&range_text(10, 20), 100), Some((10, 20)));
        assert_eq!(range_ok("range:0-100", 100), Some((0, 100)));
        for bad in [
            "range:5-5",
            "range:6-5",
            "range:0-101",
            "range:-1-5",
            "range:a-b",
            "range:1",
            "ready",
            "range:0-16777217",
        ] {
            assert_eq!(range_ok(bad, 100), None, "{bad}");
        }
        assert_eq!(range_ok("range:0-16777216", 1 << 30), Some((0, RANGE_MAX)));
        assert_eq!(range_ok("range:0-16777217", 1 << 30), None);
    }

    #[test]
    fn the_name_must_be_the_one_the_chat_shows() {
        let m = meta_ok(r#"{"name":"photo.jpg","size":3,"type":"image/jpeg"}"#, "photo.jpg");
        assert_eq!(m.map(|m| (m.size, m.kind)), Some((3, "image/jpeg".into())));
        assert!(meta_ok(r#"{"name":"photo.jpg.exe","size":3}"#, "photo.jpg").is_none());
        // the overrides are dropped on both sides: what shows is what's checked
        assert!(meta_ok("{\"name\":\"photo\u{202e}gpj.exe\",\"size\":3}", "photogpj.exe").is_some());
        assert!(
            meta_ok(r#"{"name":"","size":3}"#, "").is_none(),
            "no 📎 line: no download"
        );
        assert!(meta_ok(r#"{"name":"a","size":-1}"#, "a").is_none());
        assert!(meta_ok(r#"{"name":"a","size":1073741825}"#, "a").is_none());
        assert!(meta_ok(r#"{"name":"a","size":1073741824}"#, "a").is_some());
        assert!(meta_ok("not json", "a").is_none());
    }

    #[test]
    fn pings_speed_up_until_a_queue_builds_then_back_off_within_bounds() {
        let mut p = Pace::new();
        assert!((p.rate() - Pace::START).abs() < 1e-9);
        p.ping(40.0); // the base
        assert!((p.rate() - Pace::START * 1.25).abs() < 1e-9);
        p.ping(65.0); // 25 ms over: not yet queued
        assert!((p.rate() - Pace::START * 1.25 * 1.25).abs() < 1e-9);
        let was = p.rate();
        p.ping(66.0); // over 25 ms: a queue is building
        assert!((p.rate() - was * 0.7).abs() < 1e-9);
        for _ in 0..100 {
            p.ping(500.0);
        }
        assert!((p.rate() - Pace::MIN).abs() < 1e-9);
        for _ in 0..100 {
            p.ping(40.0);
        }
        assert!((p.rate() - Pace::MAX).abs() < 1e-9);
        p.ping(f64::NAN);
        p.ping(-1.0);
        assert!((p.rate() - Pace::MAX).abs() < 1e-9, "bad pings change nothing");
        // at the start a piece waits 250 ms; at the floor a second
        assert!((piece_ms(Pace::START) - 250.0).abs() < 1e-9);
        assert!((piece_ms(Pace::MIN) - 1000.0).abs() < 1e-9);
    }

    #[test]
    fn candidates_go_at_the_end_of_the_description() {
        let sdp = "v=0\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\n";
        let got = with_candidates(
            sdp,
            &[
                "candidate:1 1 udp 1 127.0.0.1 5000 typ host".into(),
                "a=candidate:2".into(),
            ],
        );
        assert_eq!(
            got,
            "v=0\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\na=candidate:1 1 udp 1 127.0.0.1 5000 typ host\r\na=candidate:2\r\n"
        );
    }
}
