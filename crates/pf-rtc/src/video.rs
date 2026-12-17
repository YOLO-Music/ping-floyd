//! Video in calls (#1002): a screen share and a camera, each its own track. The capture side pushes frames into a
//! [`VideoFeed`]; a friend's video comes out as [`Picture`]s, ready to draw.

use std::sync::{Arc, Mutex, PoisonError};

/// What a video track carries. Receivers tell them apart by the camera's `label` (unlabelled video is a screen).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VideoKind {
    /// A screen or window share (with its sound, if any, in the same stream).
    Screen,
    /// A camera.
    Camera,
}

/// A frame's pixels, as pf-capture hands them over.
#[derive(Clone, Copy, Debug)]
pub enum Pixels<'a> {
    /// A Y plane (`stride * height`), then the interleaved UV plane (`stride * height.div_ceil(2)`); BT.601 limited.
    Nv12 {
        /// Bytes a row, both planes.
        stride: u32,
        /// Both planes.
        data: &'a [u8],
    },
    /// B G R A, 4 bytes a pixel.
    Bgra {
        /// Bytes a row.
        stride: u32,
        /// The rows.
        data: &'a [u8],
    },
}

/// One captured frame to send.
#[derive(Clone, Copy, Debug)]
pub struct Frame<'a> {
    /// In pixels.
    pub width: u32,
    /// In pixels.
    pub height: u32,
    /// Laid out as it says.
    pub pixels: Pixels<'a>,
}

type Push = Box<dyn FnMut(&Frame<'_>) + Send>;

/// Where a capture's frames go into the calls. Made once and shared: the capture pushes, the calls attach a track's
/// source while they send it. Frames pushed with nothing attached are dropped.
#[derive(Clone, Default)]
pub struct VideoFeed(Arc<Mutex<Option<Push>>>);

impl VideoFeed {
    /// Hands one frame to the call's video source (it copies it), if one is attached.
    pub fn push(&self, frame: &Frame<'_>) {
        if let Some(push) = self.0.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            push(frame);
        }
    }

    /// Attaches (or with `None`, detaches) the call's side.
    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
    pub(crate) fn attach(&self, push: Option<Push>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = push;
    }
}

impl std::fmt::Debug for VideoFeed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VideoFeed")
    }
}

/// What to send: the frames, and the sender's caps.
#[derive(Clone, Debug)]
pub struct VideoSend {
    /// Where the capture pushes its frames.
    pub feed: VideoFeed,
    /// The sender's most bits a second.
    pub bitrate: u64,
    /// The sender's most frames a second.
    pub fps: u32,
}

/// A friend's frame to draw: B G R A, rows packed (`width * 4` bytes).
#[derive(Clone, Debug)]
pub struct Picture {
    /// In pixels.
    pub width: u32,
    /// In pixels.
    pub height: u32,
    /// The pixels.
    pub bgra: Vec<u8>,
}

/// Today's share bitrate (~0.06 bits a pixel a frame: 720p30 ≈ 1.7 Mbps, 1080p60 ≈ 7.5, 1440p60 ≈ 13), 1–15 Mbps.
#[must_use]
pub fn share_bitrate(width: u32, height: u32, fps: u32) -> u64 {
    let bits = f64::from(width) * f64::from(height) * f64::from(fps) * 0.06;
    (bits as u64).clamp(1_000_000, 15_000_000)
}

/// Today's camera bitrate (~0.05 bits a pixel a frame), at most 3 Mbps.
#[must_use]
pub fn camera_bitrate(width: u32, height: u32, fps: u32) -> u64 {
    let bits = f64::from(width) * f64::from(height) * f64::from(fps) * 0.05;
    (bits as u64).clamp(300_000, 3_000_000)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn bitrates_are_todays() {
        assert_eq!(share_bitrate(1280, 720, 30), 1_658_880);
        assert_eq!(share_bitrate(1920, 1080, 60), 7_464_960);
        assert_eq!(share_bitrate(3840, 2160, 60), 15_000_000);
        assert_eq!(share_bitrate(320, 200, 15), 1_000_000);
        assert_eq!(camera_bitrate(1920, 1080, 30), 3_000_000);
        assert_eq!(camera_bitrate(1280, 720, 30), 1_382_400);
    }

    #[test]
    fn a_feed_drops_frames_until_attached() {
        let feed = VideoFeed::default();
        let frame = Frame {
            width: 2,
            height: 2,
            pixels: Pixels::Nv12 {
                stride: 2,
                data: &[0; 6],
            },
        };
        feed.push(&frame);
        let seen = Arc::new(Mutex::new(0));
        let s = Arc::clone(&seen);
        feed.attach(Some(Box::new(move |f| *s.lock().unwrap() += f.width)));
        feed.clone().push(&frame);
        feed.attach(None);
        feed.push(&frame);
        assert_eq!(*seen.lock().unwrap(), 2);
    }
}
