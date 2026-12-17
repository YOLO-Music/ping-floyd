//! Video clips played in their chat card (#1304): Media Foundation's source reader, the OS's own decoders (no ffmpeg
//! or other (L)GPL code), its pictures read forward from a second as BGRA, and its sound whole as 48 kHz stereo float
//! for the engine's voices. pf-mac's `ClipReader` and `clip_sound` in the same shape: pf-desktop's
//! `platform::clip` wraps either. The files come from other people: every size MF reports is checked before anything
//! is allocated for it, and a bad file is an error (in the card's words), never a panic.
use std::path::Path;
use std::sync::OnceLock;

use windows::Win32::Foundation::{E_FAIL, ERROR_FILE_TOO_LARGE};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer2, IMFMediaBuffer, IMFMediaType, IMFSourceReader, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_NUM_CHANNELS,
    MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE,
    MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_SUBTYPE, MF_MT_VIDEO_ROTATION, MF_PD_DURATION, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_MEDIASOURCE, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MF_VERSION, MF2DBuffer_LockFlags_Read, MFAudioFormat_Float,
    MFCreateAttributes, MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Audio, MFMediaType_Video,
    MFSTARTUP_LITE, MFStartup, MFVideoArea, MFVideoFormat_RGB32,
};
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantToUInt64};
use windows::Win32::System::Variant::VT_I8;
use windows::core::{Error, GUID, HSTRING, Interface, Result};

/// The widest or tallest picture this opens (before scaling).
pub const MAX_SIDE: u32 = 4096;
/// The sound's rate: the engine's.
const RATE: u32 = 48_000;
const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
/// Reads that bring no sample (gaps, ticks) before a file counts as broken.
const EMPTY_READS: usize = 1000;

fn bad(why: &str) -> Error {
    Error::new(E_FAIL, why)
}

/// An open failure in the card's words.
fn say(e: &Error) -> String {
    if e.code() == ERROR_FILE_TOO_LARGE.to_hresult() {
        "Too big to play here: download it".into()
    } else {
        format!("This file doesn't play here: {}", e.message())
    }
}

/// Media Foundation for the process (reference-counted; never shut down), on the process's MTA.
fn mf() -> Result<()> {
    static STARTED: OnceLock<std::result::Result<(), Error>> = OnceLock::new();
    STARTED
        .get_or_init(|| {
            // SAFETY: no arguments; the cookie is never given back, so the MTA lives as long as the process.
            let _ = unsafe { CoIncrementMTAUsage() };
            // SAFETY: plain flags; MFStartup may be called from any COM thread.
            unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }
        })
        .clone()
}

/// One picture: when it shows (ms from the clip's start) and its BGRA pixels, rows packed, turned upright.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipFrame {
    /// When it shows, in ms from the clip's start.
    pub at_ms: u64,
    /// Its width in pixels, upright.
    pub width: u32,
    /// Its height in pixels, upright.
    pub height: u32,
    /// `width * height * 4` bytes, opaque.
    pub bgra: Vec<u8>,
}

/// A clip's pictures, forward from a second (`seek` moves it).
pub struct ClipReader {
    reader: IMFSourceReader,
    /// The decoded picture's size, before it turns.
    w: u32,
    h: u32,
    /// Bytes from one row to the next in a plain (not 2-D) buffer: negative when bottom-up.
    stride: i32,
    /// Degrees clockwise the picture turns to stand up (a phone held upright).
    rotation: u32,
    fps: f64,
    /// Pictures before this (ms) are skipped: a seek lands on the key frame before it.
    from_ms: u64,
    /// The picture as decoded, before it turns.
    scratch: Vec<u8>,
    /// The clip's length in seconds.
    pub length: f64,
}

// SAFETY: Media Foundation's objects are free-threaded and a synchronous source reader may be called from any thread
// of the MTA (`mf` keeps it); a `ClipReader` is moved to its decoding thread, never shared (it is not `Sync`).
unsafe impl Send for ClipReader {}

impl ClipReader {
    /// Reads `path`'s pictures from `from` seconds on, scaled to at most `max_side` px on their long side. Fails for a
    /// file MF can't read or a picture past [`MAX_SIDE`].
    pub fn open(path: &Path, from: f64, max_side: u32) -> std::result::Result<Self, String> {
        let mut me = Self::start(path, max_side).map_err(|e| say(&e))?;
        if from > 0.0 {
            me.seek(from)?;
        }
        Ok(me)
    }

    fn start(path: &Path, max_side: u32) -> Result<Self> {
        mf()?;
        let mut options = None;
        // SAFETY: valid out-pointers and GUID pointers to statics; every interface is live.
        let (reader, native) = unsafe {
            MFCreateAttributes(&raw mut options, 1)?;
            let options = options.ok_or_else(|| bad("MFCreateAttributes gave nothing"))?;
            // the video processor turns any decoder's YUV into RGB32, scaled
            options.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), &options)?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(VIDEO, true)?;
            let native = reader.GetNativeMediaType(VIDEO, 0)?;
            (reader, native)
        };
        let (w, h) = shown_size(&native).ok_or_else(|| bad("it has no picture size"))?;
        fits(w, h)?;
        let (w, h) = fit(w, h, max_side);
        // SAFETY: GUID pointers to statics.
        let (rotation, rate) = unsafe {
            (
                native.GetUINT32(&MF_MT_VIDEO_ROTATION).unwrap_or(0),
                native.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0),
            )
        };
        let fps = f64::from((rate >> 32) as u32) / f64::from((rate as u32).max(1));
        // SAFETY: a new media type, then a live reader; GUID pointers to statics.
        unsafe {
            let out = MFCreateMediaType()?;
            out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            out.SetUINT64(&MF_MT_FRAME_SIZE, (u64::from(w) << 32) | u64::from(h))?;
            reader.SetCurrentMediaType(VIDEO, None, &out)?;
        }
        let (w, h, stride) = current(&reader)?;
        // SAFETY: a live reader; a GUID pointer to a static. The value is a VT_UI8 (no memory to free).
        let ticks = unsafe {
            let pv = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)?;
            PropVariantToUInt64(&raw const pv)?
        };
        Ok(Self {
            reader,
            w,
            h,
            stride,
            rotation: match rotation % 360 {
                r @ (90 | 180 | 270) => r,
                _ => 0,
            },
            fps: if fps.is_finite() && (1.0..=240.0).contains(&fps) {
                fps
            } else {
                30.0
            },
            from_ms: 0,
            scratch: Vec::new(),
            length: ticks as f64 / 10_000_000.0,
        })
    }

    /// The picture's size as it stands (scaled, and turned if the file says so).
    pub fn size(&self) -> (u32, u32) {
        if self.rotation % 180 == 90 {
            (self.h, self.w)
        } else {
            (self.w, self.h)
        }
    }

    /// Frames a second, as the file says (30 when it says nothing sensible).
    pub fn fps(&self) -> f64 {
        self.fps
    }

    /// Reads on from `from` seconds.
    pub fn seek(&mut self, from: f64) -> std::result::Result<(), String> {
        let ms = (from.max(0.0) * 1000.0) as u64;
        let mut pv = PROPVARIANT::default();
        // SAFETY: a VT_I8 PROPVARIANT written field by field (plain integers); the reader copies it.
        unsafe {
            let v = &mut *pv.Anonymous.Anonymous;
            v.vt = VT_I8;
            v.Anonymous.hVal = i64::try_from(ms.saturating_mul(10_000)).unwrap_or(i64::MAX);
            self.reader.SetCurrentPosition(&GUID::zeroed(), &raw const pv)
        }
        .map_err(|e| say(&e))?;
        self.from_ms = ms;
        Ok(())
    }

    /// The next picture; `None` at the clip's end (or when the file can't be read on).
    pub fn next_frame(&mut self) -> Option<ClipFrame> {
        // a picture shows from its time until the next: the one under `from` is the first kept
        let half = (500.0 / self.fps) as u64;
        loop {
            let mut bgra = Vec::new();
            let at_ms = self.read(&mut bgra).ok()??;
            if at_ms + half < self.from_ms {
                continue;
            }
            let (width, height) = self.size();
            return Some(ClipFrame {
                at_ms,
                width,
                height,
                bgra,
            });
        }
    }

    /// The next picture into `out` and its time (ms); `None` at the end.
    fn read(&mut self, out: &mut Vec<u8>) -> Result<Option<u64>> {
        for _ in 0..EMPTY_READS {
            let (mut flags, mut at, mut sample) = (0u32, 0i64, None);
            // SAFETY: valid out-pointers; a synchronous reader.
            unsafe {
                self.reader.ReadSample(
                    VIDEO,
                    0,
                    None,
                    Some(&raw mut flags),
                    Some(&raw mut at),
                    Some(&raw mut sample),
                )?;
            }
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                return Err(bad("the video stream failed"));
            }
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                (self.w, self.h, self.stride) = current(&self.reader)?;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }
            let Some(sample) = sample else { continue };
            // SAFETY: a live sample from the reader.
            let buffer = unsafe { sample.ConvertToContiguousBuffer()? };
            copy_frame(&buffer, self.w, self.h, self.stride, &mut self.scratch)?;
            turn(&self.scratch, self.w as usize, self.h as usize, self.rotation, out);
            for px in out.as_chunks_mut::<4>().0 {
                px[3] = 255; // RGB32's fourth byte is padding
            }
            return Ok(Some(u64::try_from(at).unwrap_or(0) / 10_000));
        }
        Err(bad("the video stream gives no pictures"))
    }
}

/// The clip's sound, whole, at 48 kHz stereo (left, right); `Ok(None)` when it has none. Longer than `max_secs`: an
/// error, as soon as the decoder gets past it.
pub fn clip_sound(path: &Path, max_secs: u32) -> std::result::Result<Option<[Vec<f32>; 2]>, String> {
    sound(path, max_secs).map_err(|e| {
        if e.code() == ERROR_FILE_TOO_LARGE.to_hresult() {
            "Too long to play here: download it".into()
        } else {
            "This file's sound can't be read".into()
        }
    })
}

fn sound(path: &Path, max_secs: u32) -> Result<Option<[Vec<f32>; 2]>> {
    mf()?;
    // SAFETY: GUID pointers to statics; every interface is live.
    let reader = unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        if reader.SetStreamSelection(AUDIO, true).is_err() {
            return Ok(None); // no sound
        }
        let out = MFCreateMediaType()?;
        out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        out.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
        out.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
        out.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        out.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32)?;
        reader.SetCurrentMediaType(AUDIO, None, &out)?;
        reader
    };
    let most = max_secs as usize * RATE as usize;
    let (mut left, mut right) = (Vec::new(), Vec::new());
    let mut empty = 0;
    loop {
        let (mut flags, mut sample) = (0u32, None);
        // SAFETY: valid out-pointers; a synchronous reader.
        unsafe { reader.ReadSample(AUDIO, 0, None, Some(&raw mut flags), None, Some(&raw mut sample))? };
        if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
            return Err(bad("the sound stream failed"));
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            break;
        }
        let Some(sample) = sample else {
            empty += 1;
            if empty > EMPTY_READS {
                return Err(bad("the sound stream gives nothing"));
            }
            continue;
        };
        // SAFETY: a live sample; the buffer is unlocked after the copy, which reads only `len` bytes from `data`.
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut len) = (std::ptr::null_mut(), 0u32);
            buffer.Lock(&raw mut data, None, Some(&raw mut len))?;
            let bytes = std::slice::from_raw_parts(data.cast_const(), len as usize);
            if left.len() + bytes.len() / 8 > most {
                let _ = buffer.Unlock();
                return Err(Error::new(ERROR_FILE_TOO_LARGE.to_hresult(), "too long"));
            }
            for frame in bytes.as_chunks::<8>().0 {
                left.push(f32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]));
                right.push(f32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]));
            }
            let _ = buffer.Unlock();
        }
    }
    Ok((!left.is_empty()).then_some([left, right]))
}

/// The picture's size as shown: its display aperture (a decoder pads 1080 to 1088), else its frame size.
fn shown_size(media: &IMFMediaType) -> Option<(u32, u32)> {
    let mut area = [0u8; size_of::<MFVideoArea>()];
    // SAFETY: GetBlob writes at most `area.len()` bytes; MFVideoArea is plain integers, read unaligned.
    let aperture = unsafe {
        let mut n = 0u32;
        media
            .GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut area, Some(&raw mut n))
            .ok()
            .filter(|()| n as usize == area.len())
            .map(|()| std::ptr::read_unaligned(area.as_ptr().cast::<MFVideoArea>()))
    };
    if let Some(a) = aperture
        && let (Ok(w), Ok(h)) = (u32::try_from(a.Area.cx), u32::try_from(a.Area.cy))
        && w > 0
        && h > 0
    {
        return Some((w, h));
    }
    // SAFETY: a GUID pointer to a static.
    let size = unsafe { media.GetUINT64(&MF_MT_FRAME_SIZE).ok()? };
    Some(((size >> 32) as u32, size as u32))
}

/// Within [`MAX_SIDE`] and not empty.
fn fits(w: u32, h: u32) -> Result<()> {
    if (1..=MAX_SIDE).contains(&w) && (1..=MAX_SIDE).contains(&h) {
        Ok(())
    } else {
        Err(Error::new(ERROR_FILE_TOO_LARGE.to_hresult(), "too big"))
    }
}

/// `w`×`h` scaled to at most `max` on its long side (never up, never under 1).
fn fit(w: u32, h: u32, max: u32) -> (u32, u32) {
    let long = w.max(h);
    if long <= max || long == 0 {
        return (w, h);
    }
    let scale = |n: u32| ((u64::from(n) * u64::from(max) / u64::from(long)) as u32).max(1);
    (scale(w), scale(h))
}

/// The reader's output now: its size (checked) and a plain buffer's row stride.
fn current(reader: &IMFSourceReader) -> Result<(u32, u32, i32)> {
    // SAFETY: a live reader; GUID pointers to statics.
    let (size, stride) = unsafe {
        let media = reader.GetCurrentMediaType(VIDEO)?;
        (
            media.GetUINT64(&MF_MT_FRAME_SIZE)?,
            media.GetUINT32(&MF_MT_DEFAULT_STRIDE).ok(),
        )
    };
    let (w, h) = ((size >> 32) as u32, size as u32);
    fits(w, h)?;
    // the stride is a signed number stored in a UINT32 (cast back); none: rows tight, top down
    let stride = stride.map_or(w.saturating_mul(4).cast_signed(), u32::cast_signed);
    Ok((w, h, stride))
}

/// One BGRA frame of `w`×`h` from `buffer` into `out`, tight and top down.
fn copy_frame(buffer: &IMFMediaBuffer, w: u32, h: u32, stride: i32, out: &mut Vec<u8>) -> Result<()> {
    let (row, h) = (w as usize * 4, h as usize);
    // SAFETY: each lock is undone after the copy; `copy_rows` reads only inside the locked `len` bytes.
    let copied = unsafe {
        if let Ok(planes) = buffer.cast::<IMF2DBuffer2>() {
            let (mut scan0, mut pitch, mut start, mut len) = (std::ptr::null_mut(), 0i32, std::ptr::null_mut(), 0u32);
            planes.Lock2DSize(
                MF2DBuffer_LockFlags_Read,
                &raw mut scan0,
                &raw mut pitch,
                &raw mut start,
                &raw mut len,
            )?;
            let bytes = std::slice::from_raw_parts(start.cast_const(), len as usize);
            let first = (scan0 as isize).wrapping_sub(start as isize);
            let ok = copy_rows(bytes, first, pitch as isize, row, h, out);
            let _ = planes.Unlock2D();
            ok
        } else {
            let (mut data, mut len) = (std::ptr::null_mut(), 0u32);
            buffer.Lock(&raw mut data, None, Some(&raw mut len))?;
            let bytes = std::slice::from_raw_parts(data.cast_const(), len as usize);
            // bottom-up: the top row is the last in memory
            let first = if stride < 0 {
                (h.cast_signed() - 1) * -(stride as isize)
            } else {
                0
            };
            let ok = copy_rows(bytes, first, stride as isize, row, h, out);
            let _ = buffer.Unlock();
            ok
        }
    };
    if copied {
        Ok(())
    } else {
        Err(bad("a frame is smaller than its size"))
    }
}

/// `h` rows of `row` bytes from `src`, the first at `first` and each `pitch` on, into `out`; false (and nothing read
/// past `src`) when one isn't inside it.
fn copy_rows(src: &[u8], first: isize, pitch: isize, row: usize, h: usize, out: &mut Vec<u8>) -> bool {
    out.clear();
    if pitch.unsigned_abs() < row {
        return false;
    }
    for r in 0..h {
        let at = r.cast_signed().checked_mul(pitch).and_then(|o| o.checked_add(first));
        let Some(bytes) = at
            .and_then(|a| usize::try_from(a).ok())
            .and_then(|a| src.get(a..a.checked_add(row)?))
        else {
            return false;
        };
        out.extend_from_slice(bytes);
    }
    true
}

/// `src` (`w`×`h` BGRA) turned `deg` clockwise into `out`.
// shortcut: MF_MT_VIDEO_ROTATION read as clockwise (as players show a phone's upright clip); check a phone's clip
// on hardware (#959).
fn turn(src: &[u8], w: usize, h: usize, deg: u32, out: &mut Vec<u8>) {
    out.clear();
    if deg == 0 {
        out.extend_from_slice(src);
        return;
    }
    out.resize(src.len(), 0);
    for y in 0..h {
        for x in 0..w {
            // where (x, y) lands, in the turned picture's own rows
            let to = match deg {
                90 => x * h + (h - 1 - y),
                180 => (h - 1 - y) * w + (w - 1 - x),
                _ => (w - 1 - x) * h + y,
            };
            let from = (y * w + x) * 4;
            if let (Some(d), Some(s)) = (out.get_mut(to * 4..to * 4 + 4), src.get(from..from + 4)) {
                d.copy_from_slice(s);
            }
        }
    }
}

#[cfg(test)]
#[path = "video_tests.rs"]
mod tests;
