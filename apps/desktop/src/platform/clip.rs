//! Video clips in chat (#1304): one safe, OS-neutral decoder over the OS's own (`AVFoundation` in pf-mac, Media
//! Foundation in pf-win), never ffmpeg or other (L)GPL code. A decoder reads pictures forward from a second; a seek
//! opens a new one. The sound comes whole, for the voices (`pf_engine::Kind::File`).
use std::path::Path;

/// One picture: when it shows (ms from the clip's start) and its BGRA pixels, rows packed, upright.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// When it shows, in ms from the clip's start.
    pub at_ms: u64,
    /// Its width in pixels, upright.
    pub width: u32,
    /// Its height in pixels, upright.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub bgra: Vec<u8>,
}

/// A clip's pictures, forward from where it was opened.
pub trait ClipDecoder: Send {
    /// The clip's length in seconds.
    fn length(&self) -> f64;
    /// The next picture; `None` at the end.
    fn next_frame(&mut self) -> Option<Frame>;
}

/// Opens `path`'s pictures from `from` seconds on, scaled to at most `max_side` px on the long side. The error is the
/// card's words.
pub fn open_clip(path: &Path, from: f64, max_side: u32) -> Result<Box<dyn ClipDecoder>, String> {
    #[cfg(target_os = "macos")]
    return Ok(Box::new(pf_mac::ClipReader::open(path, from, max_side)?));
    #[cfg(windows)]
    return Ok(Box::new(pf_win::ClipReader::open(path, from, max_side)?));
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (path, from, max_side);
        Err("Video doesn't play here yet: download it".into())
    }
}

/// The clip's sound at 48 kHz stereo (left, right), whole, for the voices; `Ok(None)` when it has none. Past
/// `max_secs` an error.
pub fn clip_sound(path: &Path, max_secs: u32) -> Result<Option<[Vec<f32>; 2]>, String> {
    #[cfg(target_os = "macos")]
    return pf_mac::clip_sound(path, max_secs);
    #[cfg(windows)]
    return pf_win::clip_sound(path, max_secs);
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (path, max_secs);
        Err("Video doesn't play here yet: download it".into())
    }
}

#[cfg(target_os = "macos")]
impl ClipDecoder for pf_mac::ClipReader {
    fn length(&self) -> f64 {
        self.length
    }

    fn next_frame(&mut self) -> Option<Frame> {
        pf_mac::ClipReader::next_frame(self).map(|f| Frame {
            at_ms: f.at_ms,
            width: f.width,
            height: f.height,
            bgra: f.bgra,
        })
    }
}

#[cfg(windows)]
impl ClipDecoder for pf_win::ClipReader {
    fn length(&self) -> f64 {
        self.length
    }

    fn next_frame(&mut self) -> Option<Frame> {
        pf_win::ClipReader::next_frame(self).map(|f| Frame {
            at_ms: f.at_ms,
            width: f.width,
            height: f.height,
            bgra: f.bgra,
        })
    }
}
