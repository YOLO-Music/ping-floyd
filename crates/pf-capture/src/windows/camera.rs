//! Cameras through Media Foundation's source reader, which decodes and scales to NV12 for us.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Instant;

use ::windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFActivate, IMFAttributes, IMFMediaType, IMFSourceReader, MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE,
    MF_MT_SUBTYPE, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_YUV_MATRIX, MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MF_VERSION,
    MFCreateAttributes, MFCreateDeviceSource, MFCreateMediaType, MFCreateSourceReaderFromMediaSource,
    MFEnumDeviceSources, MFMediaType_Video, MFNominalRange_0_255, MFSTARTUP_LITE, MFStartup, MFVideoFormat_NV12,
    MFVideoTransferMatrix_BT601, MFVideoTransferMatrix_BT709,
};
use ::windows::Win32::System::Com::CoTaskMemFree;
use ::windows::core::{HSTRING, Interface, PWSTR};

use super::com;
use crate::video::{FrameInfo, FrameSink, frame_channel};
use crate::{
    Camera, CameraId, CaptureError, ColorSpace, Fps, PixelFormat, Res, Running, VideoStream, YuvMatrix, YuvRange,
};

const STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

/// Media Foundation, started once for the process (it's reference-counted; never shut down).
fn mf() -> Result<(), CaptureError> {
    static STARTED: OnceLock<Result<(), CaptureError>> = OnceLock::new();
    com();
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
    match ready_rx.recv() {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(e),
        Err(_) => return Err(CaptureError::Os("the camera thread died".into())),
    }
    let running = Running::new(move || {
        stop.store(true, Ordering::Relaxed);
        let _ = thread.join(); // within a frame: ReadSample returns at the camera's next frame
    });
    Ok(VideoStream { frames, running })
}

fn run(
    link: &str,
    res: Res,
    fps: Fps,
    mut sink: FrameSink,
    stop: &AtomicBool,
    ready: &SyncSender<Result<(), CaptureError>>,
) {
    com();
    let (reader, w, h, color) = match open(link, res, fps) {
        Ok(opened) => opened,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let _ = ready.send(Ok(()));
    let gap = std::time::Duration::from_micros(900_000 / u64::from(fps.per_second()));
    let mut last: Option<Instant> = None;
    while !stop.load(Ordering::Relaxed) {
        let (mut flags, mut sample) = (0u32, None);
        // SAFETY: valid out-pointers; a synchronous reader.
        if unsafe { reader.ReadSample(STREAM, 0, None, Some(&raw mut flags), None, Some(&raw mut sample)) }.is_err()
            || flags & (MF_SOURCE_READERF_ERROR.0 | MF_SOURCE_READERF_ENDOFSTREAM.0) as u32 != 0
        {
            break; // unplugged or taken by another app
        }
        // shortcut: stamped on arrival, not with MF's sample time, until A/V sync needs the device's own clock.
        let at = Instant::now();
        let (Some(sample), false) = (sample, last.is_some_and(|l| at.saturating_duration_since(l) < gap)) else {
            continue;
        };
        last = Some(at);
        // SAFETY: the sample is ours; the buffer is unlocked before it drops.
        unsafe {
            let Ok(buffer) = sample.ConvertToContiguousBuffer() else {
                continue;
            };
            let Ok(planes) = buffer.cast::<IMF2DBuffer>() else {
                continue;
            };
            let (mut scan0, mut pitch) = (std::ptr::null_mut(), 0i32);
            if planes.Lock2D(&raw mut scan0, &raw mut pitch).is_err() {
                continue;
            }
            let (ow, oh, pitch) = (w as usize, h as usize, pitch.unsigned_abs() as usize);
            // NV12 in a 2D buffer: oh rows of Y then oh/2 rows of UV, `pitch` bytes apart
            let bytes = std::slice::from_raw_parts(scan0.cast_const(), pitch * (oh + oh / 2));
            let info = FrameInfo {
                format: PixelFormat::Nv12,
                width: w,
                height: h,
                stride: w,
                color,
                at,
            };
            sink.send(info, ow * (oh + oh / 2), |buf| {
                for (row, dst) in buf.chunks_exact_mut(ow).enumerate() {
                    dst.copy_from_slice(&bytes[row * pitch..row * pitch + ow]);
                }
            });
            let _ = planes.Unlock2D();
        }
    }
}

/// Opens the camera in its native mode closest to `res`/`fps`, reading NV12 at `res.fit` of that mode.
fn open(link: &str, res: Res, fps: Fps) -> Result<(IMFSourceReader, u32, u32, ColorSpace), CaptureError> {
    let attributes = video_capture_attributes(2)?;
    // SAFETY: the attribute key and value outlive the calls; every interface is live.
    unsafe {
        attributes.SetString(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
            &HSTRING::from(link),
        )?;
        let source = MFCreateDeviceSource(&attributes).map_err(|_| CaptureError::NotFound)?;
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
        let current = reader.GetCurrentMediaType(STREAM)?;
        let color = color_of(
            current.GetUINT32(&MF_MT_YUV_MATRIX).ok(),
            current.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE).ok(),
            h,
        );
        Ok((reader, w, h, color))
    }
}

/// The colour a camera's NV12 says it has (`MF_MT_YUV_MATRIX`, `MF_MT_VIDEO_NOMINAL_RANGE`); when it says nothing,
/// the usual: BT.709 from 720 lines up (HD), BT.601 below, limited range.
fn color_of(matrix: Option<u32>, range: Option<u32>, height: u32) -> ColorSpace {
    let as_i32 = |v: Option<u32>| v.and_then(|v| i32::try_from(v).ok());
    let matrix = match as_i32(matrix) {
        Some(m) if m == MFVideoTransferMatrix_BT709.0 => YuvMatrix::Bt709,
        Some(m) if m == MFVideoTransferMatrix_BT601.0 => YuvMatrix::Bt601,
        _ if height >= 720 => YuvMatrix::Bt709,
        _ => YuvMatrix::Bt601,
    };
    let range = if as_i32(range) == Some(MFNominalRange_0_255.0) {
        YuvRange::Full
    } else {
        YuvRange::Limited
    };
    ColorSpace { matrix, range }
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

    #[test]
    fn a_camera_colour_is_what_it_says_else_by_its_height() {
        let (bt709, bt601) = (
            MFVideoTransferMatrix_BT709.0 as u32,
            MFVideoTransferMatrix_BT601.0 as u32,
        );
        let full = MFNominalRange_0_255.0 as u32;
        let c = |m, r, h| color_of(m, r, h);
        assert_eq!(c(Some(bt601), None, 1080), ColorSpace::BT601_LIMITED);
        assert_eq!(
            c(Some(bt709), Some(full), 480),
            ColorSpace {
                matrix: YuvMatrix::Bt709,
                range: YuvRange::Full
            }
        );
        assert_eq!(c(None, None, 720).matrix, YuvMatrix::Bt709);
        assert_eq!(c(None, None, 480), ColorSpace::BT601_LIMITED);
    }
}
