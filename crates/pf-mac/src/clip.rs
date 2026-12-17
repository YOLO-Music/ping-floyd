//! Video clips in chat (#1304): `AVFoundation`'s own decoders (`AVAssetReader`) read a file's pictures as BGRA, one at a
//! time from a given second on, and its sound whole at 48 kHz stereo. Nothing from ffmpeg or other (L)GPL code.
use std::path::Path;
use std::ptr::NonNull;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_av_foundation::{
    AVAsset, AVAssetReader, AVAssetReaderAudioMixOutput, AVAssetReaderOutput, AVAssetReaderTrackOutput, AVAssetTrack,
    AVMediaTypeAudio, AVMediaTypeVideo, AVURLAsset,
};
use objc2_core_media::{CMTime, CMTimeRange, kCMTimePositiveInfinity};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
    CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSString, NSURL};

/// One picture: when it shows (ms from the clip's start) and its BGRA pixels, rows packed, turned upright.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipFrame {
    /// When it shows, in ms from the clip's start.
    pub at_ms: u64,
    /// Its size in pixels, upright.
    pub width: u32,
    /// See `width`.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub bgra: Vec<u8>,
}

/// A clip's pictures from a second on (a seek opens a new one: a reader only goes forward).
pub struct ClipReader {
    reader: Retained<AVAssetReader>,
    out: Retained<AVAssetReaderTrackOutput>,
    turn: Turn,
    /// The clip's length in seconds.
    pub length: f64,
}

// SAFETY: an AVAssetReader and its outputs may be used from any one thread at a time; a `ClipReader` is moved to its
// decoding thread, never shared (it is not `Sync`).
unsafe impl Send for ClipReader {}

impl ClipReader {
    /// Reads `path`'s pictures from `from` seconds on, scaled to at most `max_side` px on their long side.
    pub fn open(path: &Path, from: f64, max_side: u32) -> Result<Self, String> {
        let (asset, length) = asset(path)?;
        let track = tracks(&asset, true).firstObject().ok_or("This file has no picture")?;
        // SAFETY: plain property reads on a track of a live asset.
        let (size, t) = unsafe { (track.naturalSize(), track.preferredTransform()) };
        let (w, h) = fit(size.width, size.height, max_side);
        // the CoreVideo keys' values (kCVPixelBufferPixelFormatTypeKey, …Width…, …Height…)
        let settings = dict(&[
            ("PixelFormatType", NSNumber::new_u32(kCVPixelFormatType_32BGRA)),
            ("Width", NSNumber::new_u32(w)),
            ("Height", NSNumber::new_u32(h)),
        ]);
        // SAFETY: a video track of this asset, with settings of the documented keys and types.
        let out = unsafe {
            AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(&track, Some(&settings))
        };
        // SAFETY: as documented: set before reading starts; we only read the pixels before the next sample
        unsafe { out.setAlwaysCopiesSampleData(false) };
        let reader = start(&asset, &out, from)?;
        Ok(Self {
            reader,
            out,
            turn: Turn::of(t.a, t.b, t.c, t.d),
            length,
        })
    }

    /// The next picture; `None` at the clip's end (or when the file can't be read on).
    pub fn next_frame(&mut self) -> Option<ClipFrame> {
        loop {
            // each step in its own pool: AVFoundation's autoreleased objects never pile up on this plain thread
            if let Some(f) = objc2::rc::autoreleasepool(|_| self.step()) {
                return f;
            }
        }
    }

    /// One sample: `Some(None)` at the end, `Some(frame)`, or `None` for a sample with no picture.
    #[allow(clippy::option_option)] // the end, a picture, or a sample without one
    fn step(&mut self) -> Option<Option<ClipFrame>> {
        // SAFETY: the reader was started with this output; samples come back retained.
        let Some(sample) = (unsafe { self.out.copyNextSampleBuffer() }) else {
            return Some(None);
        };
        // SAFETY: a valid sample buffer we hold.
        let (image, time) = unsafe { (sample.image_buffer()?, sample.presentation_time_stamp()) };
        let (w, h, px) = bgra(&image)?;
        let at_ms = if time.timescale > 0 {
            (i128::from(time.value) * 1000 / i128::from(time.timescale)).max(0) as u64
        } else {
            0
        };
        let (width, height, bgra) = self.turn.apply(w, h, px);
        Some(Some(ClipFrame {
            at_ms,
            width,
            height,
            bgra,
        }))
    }
}

impl Drop for ClipReader {
    fn drop(&mut self) {
        // SAFETY: stops a reader we own; fine in any state.
        unsafe { self.reader.cancelReading() };
    }
}

/// The clip's sound, whole, at 48 kHz stereo (left, right); `Ok(None)` when it has none. Longer than `max_secs`: an
/// error, as the audio player says.
pub fn clip_sound(path: &Path, max_secs: u32) -> Result<Option<[Vec<f32>; 2]>, String> {
    let (asset, _) = asset(path)?;
    let audio = tracks(&asset, false);
    if audio.count() == 0 {
        return Ok(None);
    }
    // the AVFAudio keys' values (AVFormatIDKey, …), and kAudioFormatLinearPCM ('lpcm')
    let settings = dict(&[
        ("AVFormatIDKey", NSNumber::new_u32(u32::from_be_bytes(*b"lpcm"))),
        ("AVSampleRateKey", NSNumber::new_f64(48_000.0)),
        ("AVNumberOfChannelsKey", NSNumber::new_u32(2)),
        ("AVLinearPCMBitDepthKey", NSNumber::new_u32(32)),
        ("AVLinearPCMIsFloatKey", NSNumber::new_bool(true)),
        ("AVLinearPCMIsNonInterleaved", NSNumber::new_bool(false)),
        ("AVLinearPCMIsBigEndianKey", NSNumber::new_bool(false)),
    ]);
    // SAFETY: the asset's own audio tracks, with settings of the documented keys and types.
    let out = unsafe {
        AVAssetReaderAudioMixOutput::assetReaderAudioMixOutputWithAudioTracks_audioSettings(&audio, Some(&settings))
    };
    let reader = start(&asset, &out, 0.0)?;
    let max = max_secs as usize * 48_000;
    let (mut l, mut r) = (Vec::new(), Vec::new());
    let mut bytes = Vec::new();
    // SAFETY: the reader was started with this output; samples come back retained (each pull in its own pool, so
    // nothing autoreleased piles up on this plain thread).
    while let Some(sample) = objc2::rc::autoreleasepool(|_| unsafe { out.copyNextSampleBuffer() }) {
        // SAFETY: a valid sample buffer we hold.
        let Some(block) = (unsafe { sample.data_buffer() }) else {
            continue;
        };
        // SAFETY: a valid block buffer; `bytes` holds `len` bytes for the copy.
        let len = unsafe { block.data_length() };
        bytes.resize(len, 0);
        let Some(dst) = NonNull::new(bytes.as_mut_ptr().cast()) else {
            continue;
        };
        // SAFETY: `dst` points at `len` writable bytes.
        if unsafe { block.copy_data_bytes(0, len, dst) } != 0 {
            // SAFETY: stops our reader (fine in any state)
            unsafe { reader.cancelReading() };
            return Err("This file's sound can't be read".into());
        }
        for f in bytes.as_chunks::<8>().0 {
            l.push(f32::from_le_bytes([f[0], f[1], f[2], f[3]]));
            r.push(f32::from_le_bytes([f[4], f[5], f[6], f[7]]));
        }
        if l.len() > max {
            // SAFETY: as above
            unsafe { reader.cancelReading() };
            return Err("Too long to play here: download it".into());
        }
    }
    // SAFETY: a status read on our reader.
    if unsafe { reader.status() } == objc2_av_foundation::AVAssetReaderStatus::Failed {
        return Err(reader_error(&reader));
    }
    Ok(Some([l, r]))
}

/// The file as an asset, and its length in seconds.
fn asset(path: &Path) -> Result<(Retained<AVAsset>, f64), String> {
    let path = path.to_str().ok_or("This file's name can't be read")?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    // SAFETY: a file URL and no options.
    let asset: Retained<AVAsset> = unsafe { AVURLAsset::URLAssetWithURL_options(&url, None) }.into_super();
    // SAFETY: a property read (synchronous; the file is local).
    let d: CMTime = unsafe { asset.duration() };
    let secs = if d.timescale > 0 {
        d.value as f64 / f64::from(d.timescale)
    } else {
        0.0
    };
    Ok((asset, secs))
}

/// The asset's enabled video tracks (`video`) or audio ones: a switched-off alternate (another language, commentary,
/// a spatial-audio companion) is neither shown nor mixed in.
fn tracks(asset: &AVAsset, video: bool) -> Retained<NSArray<AVAssetTrack>> {
    // SAFETY: the statics are AVFoundation's media types, always set.
    let Some(kind) = (unsafe { if video { AVMediaTypeVideo } else { AVMediaTypeAudio } }) else {
        return NSArray::new();
    };
    // SAFETY: a synchronous track list of a local file (the async form needs a run loop this thread lacks), then a
    // property read on each.
    #[allow(deprecated)]
    let all = unsafe { asset.tracksWithMediaType(kind) };
    // SAFETY: a property read on each of the asset's tracks.
    let on: Vec<Retained<AVAssetTrack>> = all.iter().filter(|t| unsafe { t.isEnabled() }).collect();
    NSArray::from_retained_slice(&on)
}

/// A reader over `asset` with `out` alone, from `from` seconds on, started.
fn start(asset: &AVAsset, out: &AVAssetReaderOutput, from: f64) -> Result<Retained<AVAssetReader>, String> {
    // SAFETY: a reader over a live asset; errors come back as NSError.
    let reader = unsafe { AVAssetReader::assetReaderWithAsset_error(asset) }.map_err(|e| describe(&e))?;
    // SAFETY: set before reading starts, on outputs of this asset's tracks.
    unsafe {
        if from > 0.0 {
            reader.setTimeRange(CMTimeRange {
                start: CMTime::with_seconds(from, 600),
                duration: kCMTimePositiveInfinity,
            });
        }
        if !reader.canAddOutput(out) {
            return Err("This file doesn't play here".into());
        }
        reader.addOutput(out);
        if !reader.startReading() {
            return Err(reader_error(&reader));
        }
    }
    Ok(reader)
}

fn reader_error(reader: &AVAssetReader) -> String {
    // SAFETY: a property read on our reader.
    unsafe { reader.error() }.map_or_else(|| "This file doesn't play here".into(), |e| describe(&e))
}

fn describe(e: &NSError) -> String {
    format!("This file doesn't play here: {}", e.localizedDescription())
}

fn dict(pairs: &[(&str, Retained<NSNumber>)]) -> Retained<NSDictionary<NSString, AnyObject>> {
    let keys: Vec<Retained<NSString>> = pairs.iter().map(|(k, _)| NSString::from_str(k)).collect();
    let keys: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
    let values: Vec<&AnyObject> = pairs.iter().map(|(_, v)| -> &AnyObject { v.as_ref() }).collect();
    NSDictionary::from_slices(&keys, &values)
}

/// A picture's size to fit `max` px on its long side (never larger), in even pixels.
fn fit(w: f64, h: f64, max: u32) -> (u32, u32) {
    let s = (f64::from(max) / w.max(h).max(1.0)).min(1.0);
    let even = |v: f64| ((v * s / 2.0).round() as u32 * 2).max(2);
    (even(w), even(h))
}

/// A picture's BGRA pixels, rows packed; `None` when it isn't BGRA.
fn bgra(image: &CVPixelBuffer) -> Option<(usize, usize, Vec<u8>)> {
    // SAFETY: `image` is a valid pixel buffer; unlocked below on every path.
    if unsafe { CVPixelBufferLockBaseAddress(image, CVPixelBufferLockFlags::ReadOnly) } != 0 {
        return None;
    }
    let (w, h) = (CVPixelBufferGetWidth(image), CVPixelBufferGetHeight(image));
    let (base, stride) = (CVPixelBufferGetBaseAddress(image), CVPixelBufferGetBytesPerRow(image));
    let row = w * 4;
    let out = (CVPixelBufferGetPixelFormatType(image) == kCVPixelFormatType_32BGRA && !base.is_null() && stride >= row)
        .then(|| {
            let base = base.cast::<u8>().cast_const();
            let mut out = Vec::with_capacity(row * h);
            for y in 0..h {
                // SAFETY: the buffer is locked; row `y` starts `y * stride` bytes in and holds `row` bytes.
                out.extend_from_slice(unsafe { std::slice::from_raw_parts(base.add(y * stride), row) });
            }
            (w, h, out)
        });
    // SAFETY: locked read-only above.
    unsafe { CVPixelBufferUnlockBaseAddress(image, CVPixelBufferLockFlags::ReadOnly) };
    out
}

/// How a clip is turned to stand upright (a phone's portrait clip is stored on its side).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    None,
    Right,
    Half,
    Left,
}

impl Turn {
    /// From the track's preferred transform (quarter turns only; anything else shows as stored).
    fn of(a: f64, b: f64, c: f64, d: f64) -> Self {
        match (a.round() as i32, b.round() as i32, c.round() as i32, d.round() as i32) {
            (0, 1, -1, 0) => Self::Right,
            (-1, 0, 0, -1) => Self::Half,
            (0, -1, 1, 0) => Self::Left,
            _ => Self::None,
        }
    }

    fn apply(self, w: usize, h: usize, px: Vec<u8>) -> (u32, u32, Vec<u8>) {
        let at = |x: usize, y: usize| (y * w + x) * 4;
        let (nw, nh) = if matches!(self, Self::Right | Self::Left) {
            (h, w)
        } else {
            (w, h)
        };
        if self == Self::None {
            return (w as u32, h as u32, px);
        }
        let mut out = vec![0; px.len()];
        for y in 0..nh {
            for x in 0..nw {
                // where the upright pixel (x, y) is in the stored picture
                let (sx, sy) = match self {
                    Self::Right => (y, h - 1 - x),
                    Self::Left => (w - 1 - y, x),
                    _ => (w - 1 - x, h - 1 - y),
                };
                let (d, s) = ((y * nw + x) * 4, at(sx, sy));
                out[d..d + 4].copy_from_slice(&px[s..s + 4]);
            }
        }
        (nw as u32, nh as u32, out)
    }
}

#[cfg(test)]
#[path = "clip_tests.rs"]
mod tests;
