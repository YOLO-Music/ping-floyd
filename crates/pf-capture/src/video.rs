//! Video frames from a share or a camera, handed to pf-rtc's video source.

use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::time::Instant;

use crate::{CaptureError, Running, Source, platform};

/// The size cap, as today's pickers offer it (share: 720/1080/1440/Source, camera: 480/720/1080).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Res {
    /// 480p.
    P480,
    /// 720p.
    P720,
    /// 1080p.
    P1080,
    /// 1440p.
    P1440,
    /// The source's own size.
    Source,
}

impl Res {
    /// The largest height, or `None` for the source's own size.
    pub fn max_height(self) -> Option<u32> {
        match self {
            Self::P480 => Some(480),
            Self::P720 => Some(720),
            Self::P1080 => Some(1080),
            Self::P1440 => Some(1440),
            Self::Source => None,
        }
    }

    /// The largest width: 16:9 of the height, as today's share constraints.
    pub fn max_width(self) -> Option<u32> {
        self.max_height().map(|h| h * 16 / 9)
    }

    /// `(width, height)` scaled down to fit this cap, keeping the aspect; never scaled up. Even sizes (NV12).
    pub fn fit(self, width: u32, height: u32) -> (u32, u32) {
        let (Some(mw), Some(mh)) = (self.max_width(), self.max_height()) else {
            return (width & !1, height & !1);
        };
        if width <= mw && height <= mh {
            return (width & !1, height & !1);
        }
        let scale = (f64::from(mw) / f64::from(width)).min(f64::from(mh) / f64::from(height));
        let w = (f64::from(width) * scale).round() as u32;
        let h = (f64::from(height) * scale).round() as u32;
        (w.max(2) & !1, h.max(2) & !1)
    }
}

/// The frame-rate cap, as today's share picker offers it (cameras stay at 30 or less).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fps {
    /// 15 frames a second.
    F15,
    /// 30 frames a second.
    F30,
    /// 60 frames a second.
    F60,
}

impl Fps {
    /// Frames a second.
    pub fn per_second(self) -> u32 {
        match self {
            Self::F15 => 15,
            Self::F30 => 30,
            Self::F60 => 60,
        }
    }
}

/// How a frame's pixels are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PixelFormat {
    /// One plane, 4 bytes a pixel, B G R A.
    Bgra,
    /// A Y plane (`stride * height`), then an interleaved UV plane (`stride * height / 2`), same stride; its colours
    /// are as the frame's `color` says.
    Nv12,
}

/// An NV12 frame's YUV matrix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum YuvMatrix {
    /// BT.601 (SD video, and what receivers assume for an untagged frame).
    Bt601,
    /// BT.709 (HD cameras).
    Bt709,
}

/// An NV12 frame's value range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum YuvRange {
    /// Y 16–235, UV 16–240.
    Limited,
    /// 0–255 (e.g. MJPEG cameras).
    Full,
}

/// An NV12 frame's colour: hand it to the encoder with the frame, so the receiver shows the right colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ColorSpace {
    /// The matrix.
    pub matrix: YuvMatrix,
    /// The range.
    pub range: YuvRange,
}

impl ColorSpace {
    /// BT.601 limited: screens and windows (the converter makes them so).
    pub const BT601_LIMITED: Self = Self {
        matrix: YuvMatrix::Bt601,
        range: YuvRange::Limited,
    };
}

/// A frame's pixels: a pooled buffer that goes back to its stream's pool when dropped.
pub struct Pixels {
    buf: Vec<u8>,
    home: SyncSender<Vec<u8>>,
}

impl std::ops::Deref for Pixels {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.buf
    }
}

impl Drop for Pixels {
    fn drop(&mut self) {
        // the pool is gone once the stream stopped: then the buffer is just freed
        let _ = self.home.try_send(std::mem::take(&mut self.buf));
    }
}

impl std::fmt::Debug for Pixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pixels({} bytes)", self.buf.len())
    }
}

/// One captured frame.
#[derive(Debug)]
pub struct VideoFrame {
    /// BGRA or NV12.
    pub format: PixelFormat,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Bytes per row (of each plane).
    pub stride: u32,
    /// The colour of an NV12 frame (`Bgra` frames are sRGB, and this is `BT601_LIMITED`).
    pub color: ColorSpace,
    /// When the OS captured it, on the same clock as `Instant::now()`.
    pub at: Instant,
    /// The pixels, laid out as `format` says.
    pub pixels: Pixels,
}

/// A running share or camera: frames arrive on `frames` until `running` is dropped.
#[derive(Debug)]
pub struct VideoStream {
    /// The newest frames; a slow reader misses frames rather than queueing them.
    pub frames: Receiver<VideoFrame>,
    /// Drop it to stop.
    pub running: Running,
}

/// Starts sharing `source` at most at `res` and `fps`.
pub fn start_video(source: &Source, res: Res, fps: Fps) -> Result<VideoStream, CaptureError> {
    platform::start_video(source, res, fps)
}

/// Frames in flight per stream: one being read, one queued, one being filled.
const POOL: usize = 3;

/// A frame's description, without its pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FrameInfo {
    pub format: PixelFormat,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub color: ColorSpace,
    pub at: Instant,
}

/// The capture side of a `VideoStream`: copies frames into pooled buffers, allocating only while the pool fills.
pub(crate) struct FrameSink {
    tx: SyncSender<VideoFrame>,
    spare: Receiver<Vec<u8>>,
    home: SyncSender<Vec<u8>>,
    made: usize,
}

/// A frame sink and the receiver for `VideoStream::frames`.
pub(crate) fn frame_channel() -> (FrameSink, Receiver<VideoFrame>) {
    let (tx, rx) = mpsc::sync_channel(1);
    let (home, spare) = mpsc::sync_channel(POOL);
    (
        FrameSink {
            tx,
            spare,
            home,
            made: 0,
        },
        rx,
    )
}

impl FrameSink {
    /// Sends one frame of `len` bytes that `fill` writes. Skips it while the reader is behind.
    /// Returns false once the reader is gone, so the capture can stop.
    pub(crate) fn send(&mut self, info: FrameInfo, len: usize, fill: impl FnOnce(&mut [u8])) -> bool {
        let mut buf = match self.spare.try_recv() {
            Ok(buf) => buf,
            Err(_) if self.made < POOL => {
                self.made += 1;
                Vec::new()
            }
            Err(_) => return true, // every buffer is with the reader
        };
        buf.resize(len, 0); // allocates only when the size changes
        fill(&mut buf);
        let frame = VideoFrame {
            format: info.format,
            width: info.width,
            height: info.height,
            stride: info.stride,
            color: info.color,
            at: info.at,
            pixels: Pixels {
                buf,
                home: self.home.clone(),
            },
        };
        !matches!(self.tx.try_send(frame), Err(TrySendError::Disconnected(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> FrameInfo {
        FrameInfo {
            format: PixelFormat::Bgra,
            width: 2,
            height: 1,
            stride: 8,
            color: ColorSpace::BT601_LIMITED,
            at: Instant::now(),
        }
    }

    #[test]
    fn fit_keeps_aspect_and_never_upscales() {
        assert_eq!(Res::P1080.fit(3840, 2160), (1920, 1080));
        assert_eq!(Res::P720.fit(1280, 720), (1280, 720));
        assert_eq!(Res::P720.fit(800, 600), (800, 600));
        assert_eq!(Res::P720.fit(2560, 1600), (1152, 720));
        assert_eq!(Res::Source.fit(1365, 767), (1364, 766));
        assert_eq!(Res::P1440.max_width(), Some(2560));
    }

    #[test]
    fn sink_pools_buffers_and_skips_when_reader_is_behind() {
        let (mut sink, rx) = frame_channel();
        assert!(sink.send(info(), 8, |b| b.fill(1)));
        assert!(sink.send(info(), 8, |b| b.fill(2))); // queue full: dropped, buffer back in the pool
        let first = rx.try_recv().unwrap();
        assert_eq!(&first.pixels[..], &[1; 8]);
        assert!(rx.try_recv().is_err());
        drop(first);
        for n in 0..10 {
            assert!(sink.send(info(), 8, |b| b.fill(n)));
            assert_eq!(rx.try_recv().unwrap().pixels[0], n);
        }
        assert!(sink.made <= POOL);
        drop(rx);
        assert!(!sink.send(info(), 8, |_| {}));
    }

    #[test]
    fn a_warm_sink_never_allocates() {
        let (mut sink, rx) = frame_channel();
        for _ in 0..POOL {
            assert!(sink.send(info(), 64, |b| b.fill(7)));
            drop(rx.try_recv());
        }
        assert_no_alloc::assert_no_alloc(|| {
            for _ in 0..10 {
                assert!(sink.send(info(), 64, |b| b.fill(9)));
                drop(rx.try_recv());
            }
        });
    }
}
