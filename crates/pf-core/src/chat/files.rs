//! Files in chat, the message side (chat.md "Files in chat", today's files.ts): the message a shared file goes out
//! as (`📎 name (size)` then `[file:<id>]`), its size as the card shows it, and a picture's preview size. The
//! transfer itself is the platform's (pf-rtc's data channel on desktop); the room relays its signals (`Core::files`).

use pf_proto::{FileSignal, IceServer, MemberId, un_bidi};

/// What the files transfer needs from the session.
#[derive(Debug, Clone, PartialEq)]
pub enum FileEvent {
    /// The room's TURN/STUN servers (`welcome.iceServers`), at every welcome.
    Ice(Vec<IceServer>),
    /// A friend's file signal, as the room relayed it.
    Signal { from: MemberId, file: FileSignal },
}

/// A size as the 📎 line and the card say it (files.ts `fileSize`).
#[must_use]
pub fn file_size(n: u64) -> String {
    let n = n as f64;
    if n < 1e6 {
        format!("{} KB", (n / 1e3).ceil())
    } else if n < 1e9 {
        format!("{:.1} MB", n / 1e6)
    } else {
        format!("{:.2} GB", n / 1e9)
    }
}

/// The chat message a shared file goes out as: its 📎 line (older apps, search, pins and replies show it) and its tag.
#[must_use]
pub fn message(name: &str, size: u64, id: &str) -> String {
    format!("📎 {} ({})\n[file:{id}]", un_bidi(name), file_size(size))
}

/// A new file id, a v4 UUID as `crypto.randomUUID` makes.
#[must_use]
pub fn new_id() -> String {
    let mut b = [0u8; 16];
    // shortcut: an OS without randomness gets a zero id; the room still takes it, and a second file then clashes
    let _ = getrandom::fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = b.iter().fold(String::new(), |mut h, x| {
        use std::fmt::Write as _;
        let _ = write!(h, "{x:02x}");
        h
    });
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// An audio file in chat gets the player (riff.ts `AUDIO_FILE`).
#[must_use]
pub fn is_audio(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    matches!(
        ext.as_deref(),
        Some("mp3" | "wav" | "ogg" | "oga" | "opus" | "flac" | "m4a" | "aac" | "aif" | "aiff" | "webm")
    )
}

/// The room keeps a preview data URL up to this many characters (shared/rules.ts `PIC_MAX`).
pub const PREVIEW_MAX: usize = 100_000;
/// A GIF under this many bytes goes as itself, so it animates (as base64 it stays under [`PREVIEW_MAX`]).
pub const GIF_AS_IS: usize = 74_980;
/// A picture's preview: a JPEG of up to 800 px, tried at these (longest side, quality) until it fits [`PREVIEW_MAX`].
pub const PREVIEW_STEPS: [(u32, u8); 4] = [(800, 75), (800, 55), (600, 55), (400, 50)];

/// A picture's size drawn with its longest side at most `max`, never upscaled, never 0.
#[must_use]
pub fn fit(w: u32, h: u32, max: u32) -> (u32, u32) {
    let k = (f64::from(max) / f64::from(w.max(h).max(1))).min(1.0);
    let side = |n: u32| ((f64::from(n) * k).round() as u32).max(1);
    (side(w), side(h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_names_the_file_as_files_ts_does() {
        assert_eq!(file_size(0), "0 KB");
        assert_eq!(file_size(1), "1 KB");
        assert_eq!(file_size(999_999), "1000 KB");
        assert_eq!(file_size(3_260_000), "3.3 MB");
        assert_eq!(file_size(1_500_000_000), "1.50 GB");
        assert_eq!(
            message("photo\u{202e}gpj.exe", 2048, "ab12cd34"),
            "📎 photogpj.exe (3 KB)\n[file:ab12cd34]"
        );
        let id = new_id();
        assert_eq!((id.len(), &id[14..15]), (36, "4"));
        assert_ne!(id, new_id());
        assert!(is_audio("Take 1.WAV") && is_audio("a.aif") && !is_audio("a.mp4") && !is_audio("wav"));
    }

    #[test]
    fn a_preview_is_at_most_800_px_and_never_upscaled() {
        assert_eq!(fit(4000, 3000, 800), (800, 600));
        assert_eq!(fit(3000, 4000, 800), (600, 800));
        assert_eq!(fit(640, 480, 800), (640, 480));
        assert_eq!(fit(10_000, 1, 800), (800, 1));
        assert_eq!(fit(0, 0, 800), (1, 1));
        assert!(PREVIEW_STEPS.iter().all(|(max, _)| *max <= 800));
    }
}
