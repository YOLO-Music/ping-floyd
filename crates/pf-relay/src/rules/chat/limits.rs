//! The rations: how often each thing may be asked, and the lockout.

use std::collections::HashMap;

const LIMIT_KEYS: usize = 5000;

/// Per-address (or per-member) limit: `n` per `ms`, then `error`.
#[derive(Debug, Clone, Copy)]
pub struct Limit {
    pub n: usize,
    pub ms: u64,
    pub error: &'static str,
}

pub(super) const fn lim(n: usize, ms: u64, error: &'static str) -> Limit {
    Limit { n, ms, error }
}
pub const LIM_MESSAGE: Limit = lim(10, 2000, "Slow down: too many messages at once.");
pub const LIM_RENAME: Limit = lim(1, 5000, "Wait a few seconds before changing your name again.");
pub const LIM_CHANGE: Limit = lim(10, 2000, "Slow down: too many changes at once.");
pub const LIM_STICKER_GET: Limit = lim(120, 60_000, ""); // sticker pictures out (#623); over it, dropped
pub const LIM_EMOJI: Limit = lim(5, 10_000, "Slow down: too many emoji changes at once.");
pub const LIM_STATE: Limit = lim(30, 10_000, "Slow down: too many changes at once.");
pub const LIM_OPEN: Limit = lim(10, 60_000, "too many");
pub const LIM_SIGNAL: Limit = lim(1000, 10_000, "too many");
pub const LIM_JOIN: Limit = lim(
    10,
    60_000,
    "Too many joins from your address. Wait a minute, then try again.",
);
pub const LIM_SOUNDS: Limit = lim(10, 60_000, "Slow down a little: too many sound searches this minute.");
pub const LIM_BOARD: Limit = lim(5, 10_000, "Slow down: too many soundboard changes at once.");
pub const LIM_SOUND: Limit = lim(1, 2000, "Wait a moment between sounds.");
pub const LIM_AVATAR: Limit = lim(1, 2000, "too many");
pub const LIM_PROFILE: Limit = lim(1, 2000, "too many");
pub const LIM_EE: Limit = lim(5, 10_000, "Slow down: too many changes at once.");
pub const LIM_LOOK: Limit = lim(5, 10_000, "Slow down: too many changes at once.");
pub const LIM_MAGIC: Limit = lim(10, 10_000, "Slow down: too many changes at once.");
pub const LIM_TYPING: Limit = lim(1, 2000, "too many");
pub const LIM_DRAG: Limit = lim(10, 1000, "too many");
pub const LIM_SEARCH: Limit = lim(10, 60_000, "Slow down a little: too many searches this minute.");
pub const LIM_TIME: Limit = lim(20, 10_000, "too many");
pub const LIM_TOGETHER: Limit = lim(10, 10_000, "Slow down: too many changes to playing together.");
pub const LIM_RING: Limit = lim(1, 30_000, "You just rang them: wait 30 seconds before ringing again.");
pub const LIM_RINGS: Limit = lim(5, 60_000, "Slow down: too many rings this minute.");
pub const LIM_EVENT: Limit = lim(10, 10_000, "Slow down: too many changes to scheduled jams.");
pub const LIM_BABYTALK: Limit = lim(5, 10_000, "Slow down: too many changes at once.");
pub const LIM_JAM_UPLOAD: Limit = lim(10, 60_000, "Slow down: too many uploads this minute.");

/// `limited(times, key, limit)`: counts one and returns the error, or `None`.
pub fn limited(times: &mut HashMap<String, Vec<u64>>, key: &str, l: Limit, now: u64) -> Option<&'static str> {
    let recent: Vec<u64> = times
        .get(key)
        .map(|t| t.iter().copied().filter(|&t| now.saturating_sub(t) < l.ms).collect())
        .unwrap_or_default();
    if recent.len() >= l.n {
        return Some(l.error);
    }
    let mut next = recent;
    next.push(now);
    times.insert(key.to_string(), next);
    if times.len() > LIMIT_KEYS {
        // shortcut: past LIMIT_KEYS live keys the stalest lose their count; fine while a room sees far fewer addresses.
        times.retain(|_, t| t.last().is_some_and(|&t| now.saturating_sub(t) < l.ms));
        if times.len() > LIMIT_KEYS {
            let mut ages: Vec<(u64, String)> = times
                .iter()
                .map(|(k, t)| (t.last().copied().unwrap_or(0), k.clone()))
                .collect();
            ages.sort();
            for (_, k) in ages.into_iter().take(times.len() - LIMIT_KEYS * 4 / 5) {
                times.remove(&k);
            }
        }
    }
    None
}

/// `lockoutKey`: the address, or for a global IPv6 address its /64.
pub fn lockout_key(ip: std::net::IpAddr) -> String {
    match ip {
        std::net::IpAddr::V4(v4) => v4.to_string(),
        std::net::IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None if v6.segments()[0] & 0xe000 == 0x2000 => {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
            None => v6.to_string(),
        },
    }
}
