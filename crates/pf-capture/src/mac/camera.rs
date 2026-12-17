//! `AVFoundation` cameras.

use std::ptr::NonNull;
use std::sync::Mutex;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceInput,
    AVCaptureDeviceWasDisconnectedNotification, AVCaptureOutput, AVCaptureSession, AVCaptureSessionPreset640x480,
    AVCaptureSessionPreset1280x720, AVCaptureSessionPreset1920x1080, AVCaptureSessionPresetHigh,
    AVCaptureSessionRuntimeErrorNotification, AVCaptureVideoDataOutput, AVCaptureVideoDataOutputSampleBufferDelegate,
    AVMediaTypeVideo,
};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange};
use objc2_foundation::{
    NSDictionary, NSNotification, NSNotificationCenter, NSNotificationName, NSNumber, NSObject, NSObjectProtocol,
    NSString,
};

use super::{Sendable, os_error, pixels};
use crate::video::{FrameSink, frame_channel};
use crate::{Camera, CameraId, CaptureError, Fps, Res, Running, VideoStream};

pub(crate) fn cameras() -> Result<Vec<Camera>, CaptureError> {
    Ok(devices()?
        .iter()
        // SAFETY: reading properties of valid devices.
        .map(|d| unsafe {
            Camera {
                id: CameraId(d.uniqueID().to_string()),
                name: d.localizedName().to_string(),
            }
        })
        .collect())
}

fn devices() -> Result<Retained<objc2_foundation::NSArray<AVCaptureDevice>>, CaptureError> {
    // SAFETY: a framework constant.
    let video = unsafe { AVMediaTypeVideo }.ok_or(CaptureError::Unsupported("no video media type"))?;
    // every camera (built-in, USB, Continuity) on every macOS; the discovery session's types differ by version
    #[allow(deprecated)]
    // SAFETY: a valid media type.
    Ok(unsafe { AVCaptureDevice::devicesWithMediaType(video) })
}

pub(crate) fn start_camera(id: &CameraId, res: Res, fps: Fps) -> Result<VideoStream, CaptureError> {
    ask_camera()?;
    let device = devices()?
        .iter()
        // SAFETY: reading a property of a valid device.
        .find(|d| unsafe { d.uniqueID() }.to_string() == id.as_str())
        .ok_or(CaptureError::NotFound)?;
    let (sink, frames) = frame_channel();
    let output = CameraOutput::new(Mutex::new(Some(sink)));
    // SAFETY: configuring a fresh session with a valid device, output and serial queue, as `AVFoundation`
    // documents (between begin and commit).
    let (session, queue) = unsafe {
        let session = AVCaptureSession::new();
        session.beginConfiguration();
        let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device).map_err(|e| os_error(&e))?;
        if !session.canAddInput(&input) {
            return Err(CaptureError::Os("the camera can't be added".into()));
        }
        session.addInput(&input);
        let preset = match res {
            Res::P480 => AVCaptureSessionPreset640x480,
            Res::P720 => AVCaptureSessionPreset1280x720,
            Res::P1080 => AVCaptureSessionPreset1920x1080,
            Res::P1440 | Res::Source => AVCaptureSessionPresetHigh,
        };
        session.setSessionPreset(if session.canSetSessionPreset(preset) {
            preset
        } else {
            AVCaptureSessionPresetHigh
        });
        let data = AVCaptureVideoDataOutput::new();
        let key: &NSString = kCVPixelBufferPixelFormatTypeKey.as_ref();
        let nv12 = NSNumber::new_u32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
        let settings = NSDictionary::<NSString, AnyObject>::from_slices(&[key], &[nv12.as_ref()]);
        data.setVideoSettings(Some(&settings));
        data.setAlwaysDiscardsLateVideoFrames(true);
        let queue = DispatchQueue::new("app.pingfloyd.camera", None);
        data.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*output)), Some(&queue));
        if !session.canAddOutput(&data) {
            return Err(CaptureError::Os("the camera's output can't be added".into()));
        }
        session.addOutput(&data);
        session.commitConfiguration();
        session.startRunning(); // blocks until it runs
        if !session.isRunning() {
            return Err(CaptureError::Os(
                "the camera didn't start (another app may have it)".into(),
            ));
        }
        cap_fps(&device, fps); // after the start, or the preset resets it
        (session, queue)
    };
    // an unplugged camera, or a session error (another app took it), ends the stream: the reader sees the end
    // SAFETY: framework constants.
    let (unplugged, failed) = unsafe {
        (
            AVCaptureDeviceWasDisconnectedNotification,
            AVCaptureSessionRuntimeErrorNotification,
        )
    };
    let observers = [end_on(unplugged, &device, &output), end_on(failed, &session, &output)];
    let held = Sendable((session, output, queue, observers));
    let running = Running::new(move || {
        let (session, _output, _queue, observers) = held.get();
        // SAFETY: stopping a running session and removing our own observers.
        unsafe {
            session.stopRunning(); // blocks until stopped: no callback comes after
            for o in observers {
                NSNotificationCenter::defaultCenter().removeObserver(o.as_ref());
            }
        }
    });
    Ok(VideoStream { frames, running })
}

/// Ends `output`'s stream when `object` posts `name`. Remove the returned observer when the stream stops.
fn end_on(
    name: &NSNotificationName,
    object: &NSObject,
    output: &Retained<CameraOutput>,
) -> Retained<ProtocolObject<dyn NSObjectProtocol>> {
    let output = output.clone();
    let end = RcBlock::new(move |_: NonNull<NSNotification>| drop(output.ivars().lock().map(|mut s| s.take())));
    // SAFETY: a valid name, object and block (the center copies it), observing only `object`.
    unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(name),
            Some(object),
            None,
            &end,
        )
    }
}

/// Asks for the camera on first use (the prompt shows `NSCameraUsageDescription`) and waits for the answer.
fn ask_camera() -> Result<(), CaptureError> {
    // SAFETY: a framework constant.
    let video = unsafe { AVMediaTypeVideo }.ok_or(CaptureError::Unsupported("no video media type"))?;
    // SAFETY: a valid media type.
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(video) } {
        AVAuthorizationStatus::Authorized => Ok(()),
        AVAuthorizationStatus::NotDetermined => {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let answer = RcBlock::new(move |granted: Bool| {
                let _ = tx.try_send(granted.as_bool());
            });
            // SAFETY: a valid media type and a block that only sends on a channel.
            unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(video, &answer) };
            // no timeout: the user is reading the prompt
            if rx.recv().unwrap_or(false) {
                Ok(())
            } else {
                Err(CaptureError::PermissionDenied)
            }
        }
        _ => Err(CaptureError::PermissionDenied),
    }
}

/// Caps the camera at `fps` (cameras stay at 30 or less) when its format can run that slow; otherwise its own.
fn cap_fps(device: &AVCaptureDevice, fps: Fps) {
    let want = f64::from(fps.per_second().min(30));
    // SAFETY: reading the active format of a valid device; the frame duration is set while locked and is one of
    // the format's supported rates (setting another throws).
    unsafe {
        let fits = device
            .activeFormat()
            .videoSupportedFrameRateRanges()
            .iter()
            .any(|r| r.minFrameRate() <= want && want <= r.maxFrameRate());
        if fits && device.lockForConfiguration().is_ok() {
            // the longest frame first, so the shortest never exceeds it (that throws)
            device.setActiveVideoMaxFrameDuration(CMTime::new(1, want as i32));
            device.setActiveVideoMinFrameDuration(CMTime::new(1, want as i32));
            device.unlockForConfiguration();
        }
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this class has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "PfCaptureCameraOutput"]
    #[ivars = Mutex<Option<FrameSink>>]
    struct CameraOutput;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for CameraOutput {}

    // SAFETY: the method matches the protocol's signature.
    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for CameraOutput {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn did_output(&self, _output: &AVCaptureOutput, sample: &CMSampleBuffer, _connection: &AVCaptureConnection) {
            if let Ok(mut sink) = self.ivars().lock()
                && let Some(s) = sink.as_mut()
                && !pixels::send_sample(s, sample)
            {
                *sink = None; // the reader is gone
            }
        }
    }
);

impl CameraOutput {
    fn new(sink: Mutex<Option<FrameSink>>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(sink);
        // SAFETY: NSObject's `init` on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// Opens the first camera only if this process may already use it (never asks), reads one frame and drops it.
    #[test]
    #[ignore = "needs a camera and Camera permission (run on a Mac: cargo test -p pf-capture -- --ignored)"]
    fn a_camera_opens_and_sends_a_frame() {
        let cameras = cameras().unwrap();
        eprintln!("{} camera(s)", cameras.len());
        let Some(first) = cameras.first() else { return };
        // SAFETY: a framework constant and a valid media type.
        let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(AVMediaTypeVideo.unwrap()) };
        if status != AVAuthorizationStatus::Authorized {
            eprintln!("camera refused: this process has no Camera permission (not asked)");
            return;
        }
        let stream = crate::start_camera(&first.id, Res::P480, Fps::F15).unwrap();
        assert_eq!(
            crate::start_camera(&first.id, Res::P480, Fps::F15).err(),
            Some(CaptureError::CameraBusy)
        );
        let frame = stream.frames.recv_timeout(Duration::from_secs(5)).expect("a frame");
        assert_eq!(frame.format, crate::PixelFormat::Nv12);
        drop(frame); // no camera frame is kept
        drop(stream);
        assert_eq!(
            crate::start_camera(&CameraId("gone".into()), Res::P480, Fps::F15).err(),
            Some(CaptureError::NotFound)
        );
    }
}
