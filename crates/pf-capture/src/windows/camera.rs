//! Cameras through Media Foundation's source reader, which decodes and scales to NV12 for us.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Instant;

use ::windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer2, IMFActivate, IMFAttributes, IMFMediaBuffer, IMFMediaSource, IMFMediaType, IMFSourceReader,
    MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
    MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
    MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED, MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MF_VERSION,
    MF2DBuffer_LockFlags_Read, MFCreateAttributes, MFCreateDeviceSource, MFCreateMediaType,
    MFCreateSourceReaderFromMediaSource, MFEnumDeviceSources, MFMediaType_Video, MFSTARTUP_LITE, MFStartup,
    MFVideoFormat_NV12,
};
use ::windows::Win32::System::Com::CoTaskMemFree;
use ::windows::core::{HSTRING, Interface, PWSTR};

use super::{com, mta};
use crate::video::{FrameInfo, FrameSink, frame_channel};
use crate::{Camera, CameraId, CaptureError, Fps, PixelFormat, Res, Running, VideoStream};

const STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

/// Media Foundation, started once for the process (it's reference-counted; never shut down).
fn mf() -> Result<(), CaptureError> {
    static STARTED: OnceLock<Result<(), CaptureError>> = OnceLock::new();
    mta();
    // SAFETY: plain flags; MFStartup may be called from any COM thread.
    STARTED
        .get_or_init(|| Ok(unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }?))
        .clone()
}

pub(crate) fn cameras() -> Result<Vec<Camera>, CaptureError> {
    mf()?;
    let mut out = Vec::new();
    for activate in devices()? {
        let (Some(id), Some(name)) = (
            string(&activate, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK),
            string(&activate, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME),
        ) else {
            continue;
        };
        out.push(Camera { id: CameraId(id), name });
    }
    Ok(out)
}

fn video_capture_attributes(size: u32) -> Result<IMFAttributes, CaptureError> {
    let mut attributes = None;
    // SAFETY: valid out-pointer; GUID pointers to statics.
    unsafe {
        MFCreateAttributes(&raw mut attributes, size)?;
        let attributes = attributes.ok_or(CaptureError::Os("MFCreateAttributes gave nothing".into()))?;
        attributes.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )?;
        Ok(attributes)
    }
}

fn devices() -> Result<Vec<IMFActivate>, CaptureError> {
    let attributes = video_capture_attributes(1)?;
    let (mut list, mut count) = (std::ptr::null_mut(), 0u32);
    // SAFETY: on success `list` is a CoTaskMem array of `count` owned activates: moved out, then the array freed.
    unsafe {
        MFEnumDeviceSources(&attributes, &raw mut list, &raw mut count)?;
        let devices = (0..count as usize).filter_map(|i| list.add(i).read()).collect();
        CoTaskMemFree(Some(list.cast_const().cast()));
        Ok(devices)
    }
}

fn string(activate: &IMFActivate, key: &::windows::core::GUID) -> Option<String> {
    let (mut text, mut len) = (PWSTR::null(), 0u32);
    // SAFETY: on success `text` is a CoTaskMem string we free after copying it.
    unsafe {
        activate.GetAllocatedString(key, &raw mut text, &raw mut len).ok()?;
        let s = text.to_string().ok();
        CoTaskMemFree(Some(text.0.cast_const().cast()));
        s
    }
}

pub(crate) fn start_camera(id: &CameraId, res: Res, fps: Fps) -> Result<VideoStream, CaptureError> {
    mf()?;
    let (sink, frames) = frame_channel();
    let stop = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let (link, flag) = (id.0.clone(), stop.clone());
    let thread = thread::Builder::new()
        .name("pf-capture camera".into())
        .spawn(move || run(&link, res, fps, sink, &flag, &ready_tx))
        .map_err(|e| CaptureError::Os(e.to_string()))?;
    let device = match ready_rx.recv() {
        Ok(Ok(device)) => device,
        Ok(Err(e)) => return Err(e),
        Err(_) => return Err(CaptureError::Os("the camera thread died".into())),
    };
    let running = Running::new(move || {
        stop.store(true, Ordering::Relaxed);
        device.shutdown(); // so this join can't hang and the camera slot always frees
        let _ = thread.join();
    });
    Ok(VideoStream { frames, running })
}

/// The camera's media source, for the stopping thread to shut down.
struct Device(IMFMediaSource);

// SAFETY: Media Foundation's media sources are free-threaded; Shutdown may be called from any thread.
unsafe impl Send for Device {}

impl Device {
    /// Ends the camera: a `ReadSample` waiting on a stalled one (USB suspend, a closed lid) fails with `MF_E_SHUTDOWN`.
    fn shutdown(&self) {
        // SAFETY: a live source; shutting down twice only returns an error.
        let _ = unsafe { self.0.Shutdown() };
    }
}

fn run(
    link: &str,
    res: Res,
    fps: Fps,
    mut sink: FrameSink,
    stop: &AtomicBool,
    ready: &SyncSender<Result<Device, CaptureError>>,
) {
    com();
    let (reader, source, mut w, mut h) = match open(link, res, fps) {
        Ok(opened) => opened,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    // shortcut: a camera turned off in Windows' privacy settings may only fail at the first ReadSample (after
    // `ready`), which ends the stream; check on hardware (#959) and report it before `ready` if so.
    let _ = ready.send(Ok(Device(source)));
    let gap = std::time::Duration::from_micros(900_000 / u64::from(fps.per_second()));
    let mut last: Option<Instant> = None;
    while !stop.load(Ordering::Relaxed) {
        let (mut flags, mut sample) = (0u32, None);
        // SAFETY: valid out-pointers; a synchronous reader.
        if unsafe { reader.ReadSample(STREAM, 0, None, Some(&raw mut flags), None, Some(&raw mut sample)) }.is_err()
            || flags & (MF_SOURCE_READERF_ERROR.0 | MF_SOURCE_READERF_ENDOFSTREAM.0) as u32 != 0
        {
            break; // unplugged, taken by another app, or shut down by stop
        }
        if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
            (w, h) = current_size(&reader).unwrap_or((w, h));
        }
        // shortcut: stamped on arrival, not with MF's sample time, until A/V sync needs the device's own clock.
        let at = Instant::now();
        let (Some(sample), false) = (sample, last.is_some_and(|l| at.saturating_duration_since(l) < gap)) else {
            continue;
        };
        last = Some(at);
        // SAFETY: a live sample from the reader.
        let Ok(buffer) = (unsafe { sample.ConvertToContiguousBuffer() }) else {
            continue;
        };
        let info = FrameInfo {
            format: PixelFormat::Nv12,
            width: w,
            height: h,
            stride: w,
            at,
        };
        send_nv12(&buffer, info, &mut sink);
    }
}

/// Copies a camera buffer's NV12 picture into the sink, tight; skips a frame whose buffer is too small for it, or
/// bottom-up.
fn send_nv12(buffer: &IMFMediaBuffer, info: FrameInfo, sink: &mut FrameSink) {
    let (w, h) = (info.width as usize, info.height as usize);
    // SAFETY: each buffer is unlocked after the copy; `fits` checked the bytes read are inside the locked buffer.
    unsafe {
        if let Ok(planes) = buffer.cast::<IMF2DBuffer2>() {
            let (mut scan0, mut pitch, mut start, mut len) = (std::ptr::null_mut(), 0i32, std::ptr::null_mut(), 0u32);
            if planes
                .Lock2DSize(
                    MF2DBuffer_LockFlags_Read,
                    &raw mut scan0,
                    &raw mut pitch,
                    &raw mut start,
                    &raw mut len,
                )
                .is_err()
            {
                return;
            }
            let room = (start as usize + len as usize).saturating_sub(scan0 as usize);
            if let Some(pitch) = fits(pitch, room, w, h) {
                copy_rows(scan0, pitch, info, sink);
            }
            let _ = planes.Unlock2D();
        } else {
            // a plain buffer is contiguous: rows exactly `w` apart
            let (mut data, mut len) = (std::ptr::null_mut(), 0u32);
            if buffer.Lock(&raw mut data, None, Some(&raw mut len)).is_err() {
                return;
            }
            if let Some(pitch) = fits(i32::try_from(w).unwrap_or(0), len as usize, w, h) {
                copy_rows(data, pitch, info, sink);
            }
            let _ = buffer.Unlock();
        }
    }
}

/// The row pitch to read NV12 of `w`×`h` with, if `room` bytes from its first row hold it all (`h` + `h`/2 rows).
fn fits(pitch: i32, room: usize, w: usize, h: usize) -> Option<usize> {
    let pitch = usize::try_from(pitch).ok().filter(|&p| p >= w && w > 0)?;
    let rows = h + h / 2;
    (rows > 0 && (rows - 1) * pitch + w <= room).then_some(pitch)
}

/// SAFETY: `scan0` is readable for (`height` × 3/2 − 1) × `pitch` + `width` bytes, as `fits` checks.
unsafe fn copy_rows(scan0: *const u8, pitch: usize, info: FrameInfo, sink: &mut FrameSink) {
    let (w, h) = (info.width as usize, info.height as usize);
    let rows = h + h / 2;
    // SAFETY: as the function's contract says.
    let bytes = unsafe { std::slice::from_raw_parts(scan0, (rows - 1) * pitch + w) };
    sink.send(info, w * rows, |buf| {
        for (row, dst) in buf.chunks_exact_mut(w).enumerate() {
            dst.copy_from_slice(&bytes[row * pitch..row * pitch + w]);
        }
    });
}

/// The reader's output size now (after a media type change).
fn current_size(reader: &IMFSourceReader) -> Option<(u32, u32)> {
    // SAFETY: a live reader; a GUID pointer to a static.
    let size = unsafe {
        reader
            .GetCurrentMediaType(STREAM)
            .ok()?
            .GetUINT64(&MF_MT_FRAME_SIZE)
            .ok()?
    };
    Some(((size >> 32) as u32, size as u32))
}

/// Opens the camera in its native mode closest to `res`/`fps`, reading NV12 at `res.fit` of that mode.
fn open(link: &str, res: Res, fps: Fps) -> Result<(IMFSourceReader, IMFMediaSource, u32, u32), CaptureError> {
    let attributes = video_capture_attributes(2)?;
    // SAFETY: the attribute key and value outlive the calls; every interface is live.
    unsafe {
        attributes.SetString(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
            &HSTRING::from(link),
        )?;
        let source = MFCreateDeviceSource(&attributes).map_err(|e| match CaptureError::from(e) {
            denied @ CaptureError::PermissionDenied => denied, // camera access is off in Windows' privacy settings
            _ => CaptureError::NotFound,
        })?;
        let mut options = None;
        MFCreateAttributes(&raw mut options, 1)?;
        let options = options.ok_or(CaptureError::Os("MFCreateAttributes gave nothing".into()))?;
        options.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        let reader = MFCreateSourceReaderFromMediaSource(&source, &options)?;
        let mut best: Option<(IMFMediaType, (u32, u32, u32))> = None;
        for index in 0.. {
            let Ok(native) = reader.GetNativeMediaType(STREAM, index) else {
                break;
            };
            let mode = mode_of(&native);
            if best.as_ref().is_none_or(|(_, b)| better(mode, *b, res, fps)) {
                best = Some((native, mode));
            }
        }
        let (native, (w, h, _)) = best.ok_or(CaptureError::NotFound)?;
        reader.SetCurrentMediaType(STREAM, None, &native)?;
        let (w, h) = res.fit(w, h);
        let output = MFCreateMediaType()?;
        output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        output.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        output.SetUINT64(&MF_MT_FRAME_SIZE, (u64::from(w) << 32) | u64::from(h))?;
        reader.SetCurrentMediaType(STREAM, None, &output)?;
        Ok((reader, source, w, h))
    }
}

/// A native type's (width, height, frames a second).
fn mode_of(media: &IMFMediaType) -> (u32, u32, u32) {
    // SAFETY: GUID pointers to statics.
    let (size, rate) = unsafe {
        (
            media.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0),
            media.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0),
        )
    };
    let fps = (rate >> 32) as u32 / (rate as u32).max(1);
    ((size >> 32) as u32, size as u32, fps)
}

/// Whether camera mode `a` suits `res`/`fps` better than `b`: within the size cap first, then the largest,
/// then at least the frame rate, then the closest rate.
fn better(a: (u32, u32, u32), b: (u32, u32, u32), res: Res, fps: Fps) -> bool {
    let cap = res.max_height().unwrap_or(u32::MAX);
    let want = fps.per_second();
    let score = |(_, h, f): (u32, u32, u32)| {
        (
            h <= cap,
            if h <= cap { i64::from(h) } else { -i64::from(h) },
            f >= want,
            -(i64::from(f) - i64::from(want)).abs(),
        )
    };
    score(a) > score(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_never_reads_past_the_buffer() {
        assert_eq!(fits(640, 640 * 720, 640, 480), Some(640));
        assert_eq!(fits(704, 704 * 719 + 640, 640, 480), Some(704)); // padded rows; the last needs only its width
        assert_eq!(fits(704, 704 * 719 + 639, 640, 480), None); // a byte short
        assert_eq!(fits(-640, usize::MAX, 640, 480), None); // bottom-up
        assert_eq!(fits(320, usize::MAX, 640, 480), None); // a pitch under the width
        assert_eq!(fits(640, usize::MAX, 0, 480), None);
    }

    #[test]
    fn picks_the_largest_mode_under_the_cap_at_the_rate() {
        let modes = [
            (1920, 1080, 30),
            (1280, 720, 60),
            (1280, 720, 30),
            (640, 480, 30),
            (3840, 2160, 30),
        ];
        let pick = |res, fps| {
            modes
                .into_iter()
                .reduce(|b, a| if better(a, b, res, fps) { a } else { b })
        };
        assert_eq!(pick(Res::P720, Fps::F30), Some((1280, 720, 30)));
        assert_eq!(pick(Res::P1080, Fps::F30), Some((1920, 1080, 30)));
        assert_eq!(pick(Res::P720, Fps::F60), Some((1280, 720, 60)));
        assert_eq!(pick(Res::P480, Fps::F15), Some((640, 480, 30)));
        let big = [(3840, 2160, 30), (2560, 1440, 30)];
        assert_eq!(
            big.into_iter()
                .reduce(|b, a| if better(a, b, Res::P720, Fps::F30) { a } else { b }),
            Some((2560, 1440, 30))
        );
    }
}
