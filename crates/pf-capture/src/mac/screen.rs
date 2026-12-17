//! ScreenCaptureKit: the screens and windows to share, their picture and their sound.

use std::ptr::{NonNull, null_mut};
use std::sync::Mutex;
use std::sync::mpsc::channel;
use std::time::Instant;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AllocAnyThread, DefinedClass, available, define_class, msg_send};
use objc2_core_audio_types::AudioBuffer;
use objc2_core_foundation::{CFRetained, CGRect};
use objc2_core_graphics::{
    CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess, kCGDisplayStreamYCbCrMatrix_ITU_R_601_4,
};
use objc2_core_media::{CMBlockBuffer, CMSampleBuffer, CMTime};
use objc2_core_video::{kCVPixelFormatType_32BGRA, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCRunningApplication, SCScreenshotManager, SCShareableContent, SCStream,
    SCStreamConfiguration, SCStreamDelegate, SCStreamOutput, SCStreamOutputType, SCWindow,
};

use super::{ANSWER_TIMEOUT, Sendable, os_error, our_process_tree, pixels, wait};
use crate::audio::audio_ring;
use crate::video::{FrameSink, frame_channel};
use crate::{
    APP_AUDIO_CHANNELS, APP_AUDIO_RATE_HZ, AudioStream, CaptureError, Fps, Res, Running, Source, SourceId, SourceKind,
    Thumbnail, VideoStream,
};

/// The picker's thumbnails fit in this box.
const THUMB_BOX: (f64, f64) = (320.0, 180.0);

pub(crate) fn list_sources() -> Result<Vec<Source>, CaptureError> {
    sources(|_| true)
}

/// The sources, with thumbnails only for those `thumb_for` picks (the tests picture only their own window).
pub(super) fn sources(thumb_for: impl Fn(&Source) -> bool) -> Result<Vec<Source>, CaptureError> {
    let content = content(true)?;
    let ours = our_process_tree();
    let mut found: Vec<(Source, Retained<SCContentFilter>)> = Vec::new();
    // SAFETY: reading properties of the valid objects `ScreenCaptureKit` gave us, and making filters from them.
    unsafe {
        for (i, display) in content.displays().iter().enumerate() {
            let title = format!("Screen {}", i + 1);
            found.push((
                source(SourceKind::Screen, display.displayID(), title, String::new()),
                screen_filter(&display),
            ));
        }
        for window in &content.windows() {
            let Some(app) = window.owningApplication() else {
                continue;
            };
            let title = window.title().map_or_else(String::new, |t| t.to_string());
            let size = window.frame().size;
            // our own windows, menu-bar items and panels, untitled helpers and slivers aren't offered
            if ours.contains(&app.processID())
                || window.windowLayer() != 0
                || title.is_empty()
                || size.width < 50.0
                || size.height < 50.0
            {
                continue;
            }
            let app = app.applicationName().to_string();
            let filter = SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window);
            found.push((source(SourceKind::Window, window.windowID(), title, app), filter));
        }
    }
    add_thumbnails(&mut found, thumb_for);
    Ok(found.into_iter().map(|(s, _)| s).collect())
}

fn source(kind: SourceKind, id: u32, title: String, app: String) -> Source {
    let prefix = if kind == SourceKind::Screen { "screen" } else { "window" };
    Source {
        id: SourceId(format!("{prefix}:{id}")),
        kind,
        title,
        app,
        thumbnail: None,
    }
}

/// Asks for every thumbnail at once, then waits for them all (or the timeout).
fn add_thumbnails(found: &mut [(Source, Retained<SCContentFilter>)], thumb_for: impl Fn(&Source) -> bool) {
    let (tx, rx) = channel();
    let mut asked = 0;
    for (i, (src, filter)) in found.iter().enumerate() {
        if !thumb_for(src) {
            continue;
        }
        let (w, h) = pixel_size(filter);
        let scale = (THUMB_BOX.0 / w).min(THUMB_BOX.1 / h).min(1.0);
        // SAFETY: a fresh configuration; plain property setters.
        let config = unsafe { SCStreamConfiguration::new() };
        // SAFETY: plain property setters on our own configuration.
        unsafe {
            config.setWidth((w * scale).round().max(2.0) as usize);
            config.setHeight((h * scale).round().max(2.0) as usize);
            config.setPixelFormat(kCVPixelFormatType_32BGRA);
            config.setShowsCursor(false);
        }
        let tx = tx.clone();
        let done = RcBlock::new(move |sample: *mut CMSampleBuffer, _: *mut NSError| {
            // SAFETY: the OS passes a valid sample buffer or null.
            let thumb = unsafe { sample.as_ref() }
                .and_then(|s| unsafe { s.image_buffer() })
                .and_then(|image| pixels::bgra(&image))
                .map(|(width, height, bgra)| Thumbnail { width, height, bgra });
            let _ = tx.send((i, thumb));
        });
        // SAFETY: valid filter, configuration and block; the block only sends on a channel.
        unsafe {
            SCScreenshotManager::captureSampleBufferWithFilter_configuration_completionHandler(
                filter,
                &config,
                Some(&done),
            );
        };
        asked += 1;
    }
    drop(tx);
    let deadline = Instant::now() + ANSWER_TIMEOUT;
    for _ in 0..asked {
        let Ok((i, thumb)) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) else {
            break;
        };
        found[i].0.thumbnail = thumb;
    }
}

pub(crate) fn start_video(source: &Source, res: Res, fps: Fps) -> Result<VideoStream, CaptureError> {
    let content = content(true)?;
    let filter = match find(&content, source)? {
        Found::Screen(display) => screen_filter(&display),
        // SAFETY: a filter from a valid window.
        Found::Window(window) => unsafe {
            SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window)
        },
    };
    let (w, h) = pixel_size(&filter);
    let (w, h) = res.fit(w as u32, h as u32);
    // SAFETY: a fresh configuration; plain property setters.
    let config = unsafe { SCStreamConfiguration::new() };
    // SAFETY: plain property setters on our own configuration.
    unsafe {
        config.setWidth(w as usize);
        config.setHeight(h as usize);
        config.setMinimumFrameInterval(CMTime::new(1, fps.per_second().cast_signed()));
        config.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
        config.setColorMatrix(kCGDisplayStreamYCbCrMatrix_ITU_R_601_4); // the API's NV12: BT.601, limited range
        config.setShowsCursor(true);
    }
    let (sink, frames) = frame_channel();
    let output = StreamOutput::new(Output::Video(Mutex::new(Some(sink))));
    let (running, _) = start(&filter, &config, output, &[SCStreamOutputType::Screen])?;
    Ok(VideoStream { frames, running })
}

pub(crate) fn start_app_audio(source: &Source) -> Result<AudioStream, CaptureError> {
    // every app, not only those with a window on screen
    let content = content(false)?;
    let (filter, screen) = match find(&content, source)? {
        // a window's app only, whichever display it's on: sound isn't per display
        Found::Window(window) => {
            // SAFETY: reading a property of the valid window ScreenCaptureKit gave us.
            let app = unsafe { window.owningApplication() }.ok_or(CaptureError::NotFound)?;
            // SAFETY: as above.
            let first = unsafe { content.displays().firstObject() }.ok_or(CaptureError::NotFound)?;
            (including(&first, &[app]), None)
        }
        Found::Screen(display) => {
            let (apps, pids) = others(&content);
            (including(&display, &apps), Some((display, pids)))
        }
    };
    // SAFETY: a fresh configuration; plain property setters.
    let config = unsafe { SCStreamConfiguration::new() };
    // SAFETY: plain property setters on our own configuration.
    unsafe {
        config.setCapturesAudio(true);
        config.setExcludesCurrentProcessAudio(true);
        config.setSampleRate(APP_AUDIO_RATE_HZ as isize);
        config.setChannelCount(APP_AUDIO_CHANNELS as isize);
        // the stream always makes pictures too: the smallest, once a second
        config.setWidth(2);
        config.setHeight(2);
        config.setMinimumFrameInterval(CMTime::new(1, 1));
    }
    let (ring_in, ring) = audio_ring();
    let output = StreamOutput::new(Output::Audio(Mutex::new(Some(ring_in))));
    // the picture output too, or ScreenCaptureKit logs every dropped picture
    let (running, stream) = start(
        &filter,
        &config,
        output,
        &[SCStreamOutputType::Audio, SCStreamOutputType::Screen],
    )?;
    let running = match screen {
        Some((display, pids)) => follow_apps(stream, &display, pids, running),
        None => running,
    };
    Ok(AudioStream { ring, running })
}

/// The apps listed now that aren't ours (this process and its children), and their pids.
///
/// A screen's sound includes these rather than excluding ours: `ScreenCaptureKit` only lists apps with a window,
/// so the engine's windowless helper (which plays friends' voices) could not be excluded, and friends would hear
/// themselves. shortcut: a windowless sound source of someone else's (a command-line player) isn't heard either.
fn others(content: &SCShareableContent) -> (Vec<Retained<SCRunningApplication>>, Vec<libc::pid_t>) {
    let ours = our_process_tree();
    // SAFETY: reading properties of the valid apps ScreenCaptureKit gave us.
    let apps: Vec<_> = unsafe { content.applications() }
        .iter()
        .filter(|a| !ours.contains(&unsafe { a.processID() }))
        .collect();
    // SAFETY: as above.
    let pids = apps.iter().map(|a| unsafe { a.processID() }).collect();
    (apps, pids)
}

/// A filter that hears `apps` only.
fn including(display: &SCDisplay, apps: &[Retained<SCRunningApplication>]) -> Retained<SCContentFilter> {
    // SAFETY: a filter from a valid display and apps, excepting no windows.
    unsafe {
        SCContentFilter::initWithDisplay_includingApplications_exceptingWindows(
            SCContentFilter::alloc(),
            display,
            &NSArray::from_retained_slice(apps),
            &NSArray::new(),
        )
    }
}

/// How often a screen's sound looks for apps opened (or closed) since it started.
const FOLLOW_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

/// Keeps a screen's sound on every app but ours as apps open and close; stops with `running`.
fn follow_apps(
    stream: Retained<SCStream>,
    display: &SCDisplay,
    mut pids: Vec<libc::pid_t>,
    running: Running,
) -> Running {
    // SAFETY: reading a property of a valid display.
    let display_id = unsafe { display.displayID() };
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let stream = Sendable(stream);
    let follower = std::thread::spawn(move || {
        while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = stopped.recv_timeout(FOLLOW_EVERY) {
            let Ok(content) = content(false) else { continue };
            // SAFETY: reading the valid content ScreenCaptureKit gave us.
            let Some(display) = (unsafe { content.displays() })
                .iter()
                .find(|d| unsafe { d.displayID() } == display_id)
            else {
                continue;
            };
            let (apps, now) = others(&content);
            if now != pids {
                pids = now;
                // SAFETY: updating our own running stream with a valid filter; no handler.
                unsafe {
                    stream
                        .get()
                        .updateContentFilter_completionHandler(&including(&display, &apps), None);
                };
            }
        }
    });
    running.then(move || {
        drop(stop);
        let _ = follower.join();
    })
}

/// The shareable content: with `on_screen_only`, the windows the picker offers; without, every app too (windowless
/// ones included). The first call asks for screen recording permission (TCC).
fn content(on_screen_only: bool) -> Result<Retained<SCShareableContent>, CaptureError> {
    if !available!(macos = 14.0) {
        return Err(CaptureError::Unsupported("screen sharing needs macOS 14"));
    }
    // the first ask shows the prompt and answers false at once; the user allows it, then restarts the app
    if !CGPreflightScreenCaptureAccess() && !CGRequestScreenCaptureAccess() {
        return Err(CaptureError::PermissionDenied);
    }
    let answer = wait(|tx| {
        let done = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
            // SAFETY: the OS passes a valid content or error; either may be null.
            let answer = match unsafe { Retained::retain(content) } {
                Some(c) => Ok(c),
                // SAFETY: as above.
                None => Err(unsafe { error.as_ref() }.map_or(CaptureError::Os("no content".into()), screen_error)),
            };
            let _ = tx.try_send(Sendable(answer));
        });
        // SAFETY: a valid block that only sends on a channel.
        unsafe {
            SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
                true,
                on_screen_only,
                &done,
            );
        }
    })?;
    answer.0
}

fn screen_error(e: &NSError) -> CaptureError {
    if CGPreflightScreenCaptureAccess() {
        os_error(e)
    } else {
        CaptureError::PermissionDenied
    }
}

enum Found {
    Screen(Retained<SCDisplay>),
    Window(Retained<SCWindow>),
}

/// The display or window a source names, if it's still there.
fn find(content: &SCShareableContent, source: &Source) -> Result<Found, CaptureError> {
    let id = source
        .id
        .as_str()
        .split_once(':')
        .and_then(|(_, n)| n.parse::<u32>().ok())
        .ok_or(CaptureError::NotFound)?;
    // SAFETY: reading properties of the valid objects ScreenCaptureKit gave us.
    unsafe {
        match source.kind {
            SourceKind::Screen => content
                .displays()
                .iter()
                .find(|d| d.displayID() == id)
                .map(Found::Screen),
            SourceKind::Window => content.windows().iter().find(|w| w.windowID() == id).map(Found::Window),
        }
    }
    .ok_or(CaptureError::NotFound)
}

fn screen_filter(display: &SCDisplay) -> Retained<SCContentFilter> {
    // SAFETY: a filter from a valid display, excluding nothing.
    unsafe { SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), display, &NSArray::new()) }
}

/// What a filter shows, in pixels.
fn pixel_size(filter: &SCContentFilter) -> (f64, f64) {
    // SAFETY: a valid filter (macOS 14, checked in `content`).
    let (rect, scale): (CGRect, f32) = unsafe { (filter.contentRect(), filter.pointPixelScale()) };
    let scale = f64::from(scale.max(1.0));
    ((rect.size.width * scale).max(2.0), (rect.size.height * scale).max(2.0))
}

/// Starts a stream that sends `kinds` to `output`; stopping waits for ScreenCaptureKit to finish.
fn start(
    filter: &SCContentFilter,
    config: &SCStreamConfiguration,
    output: Retained<StreamOutput>,
    kinds: &[SCStreamOutputType],
) -> Result<(Running, Retained<SCStream>), CaptureError> {
    let queue = DispatchQueue::new("app.pingfloyd.capture", None);
    // SAFETY: valid filter, configuration and delegate; the output and queue are kept alive with the stream.
    let stream = unsafe {
        let delegate = ProtocolObject::from_ref(&*output);
        SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), filter, config, Some(delegate))
    };
    for &kind in kinds {
        // SAFETY: as above; the queue is serial, so the output's callbacks never overlap.
        unsafe {
            stream.addStreamOutput_type_sampleHandlerQueue_error(ProtocolObject::from_ref(&*output), kind, Some(&queue))
        }
        .map_err(|e| os_error(&e))?;
    }
    let error = wait(|tx| {
        let done = RcBlock::new(move |e: *mut NSError| {
            // SAFETY: the OS passes a valid error or null.
            let _ = tx.try_send(unsafe { e.as_ref() }.map(screen_error));
        });
        // SAFETY: a valid block that only sends on a channel.
        unsafe { stream.startCaptureWithCompletionHandler(Some(&done)) };
    })
    .inspect_err(|_| {
        // a start that answers late must not keep recording with no one to stop it
        // SAFETY: stopping our own stream; no handler.
        unsafe { stream.stopCaptureWithCompletionHandler(None) };
    })?;
    if let Some(e) = error {
        return Err(e);
    }
    let held = Sendable((stream.clone(), output, queue));
    let running = Running::new(move || {
        let (stream, _output, _queue) = held.get();
        // the output must outlive the stream's last callback: wait for the stop
        let _ = wait(|tx| {
            let done = RcBlock::new(move |_: *mut NSError| {
                let _ = tx.try_send(());
            });
            // SAFETY: a valid block that only sends on a channel.
            unsafe { stream.stopCaptureWithCompletionHandler(Some(&done)) };
        });
    });
    Ok((running, stream))
}

/// Where a stream's samples go. Dropped (`None`) when the stream stops, which the reader sees as the end.
enum Output {
    Video(Mutex<Option<FrameSink>>),
    Audio(Mutex<Option<rtrb::Producer<f32>>>),
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this class has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "PfCaptureStreamOutput"]
    #[ivars = Output]
    struct StreamOutput;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for StreamOutput {}

    // SAFETY: the method matches the protocol's signature.
    unsafe impl SCStreamOutput for StreamOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            match (self.ivars(), kind) {
                (Output::Video(sink), SCStreamOutputType::Screen) => {
                    if let Ok(mut sink) = sink.lock()
                        && let Some(s) = sink.as_mut()
                        && !pixels::send_sample(s, sample)
                    {
                        *sink = None; // the reader is gone
                    }
                }
                (Output::Audio(ring), SCStreamOutputType::Audio) => {
                    if let Ok(mut ring) = ring.lock()
                        && let Some(ring) = ring.as_mut()
                    {
                        push_sample(ring, sample);
                    }
                }
                _ => {}
            }
        }
    }

    // SAFETY: the method matches the protocol's signature.
    unsafe impl SCStreamDelegate for StreamOutput {
        #[unsafe(method(stream:didStopWithError:))]
        fn did_stop(&self, _stream: &SCStream, _error: &NSError) {
            // the window closed, the display went away or permission was taken: the reader sees the end
            match self.ivars() {
                Output::Video(sink) => drop(sink.lock().map(|mut s| s.take())),
                Output::Audio(ring) => drop(ring.lock().map(|mut r| r.take())),
            }
        }
    }
);

impl StreamOutput {
    fn new(output: Output) -> Retained<Self> {
        let this = Self::alloc().set_ivars(output);
        // SAFETY: NSObject's `init` on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

/// An `AudioBufferList` with room for two buffers (ScreenCaptureKit gives stereo as two planes).
#[repr(C)]
struct StereoList {
    count: u32,
    buffers: [AudioBuffer; 2],
}

/// Pushes a sample's float sound into the ring as interleaved stereo.
fn push_sample(ring: &mut rtrb::Producer<f32>, sample: &CMSampleBuffer) {
    let empty = AudioBuffer {
        mNumberChannels: 0,
        mDataByteSize: 0,
        mData: null_mut(),
    };
    let mut list = StereoList {
        count: 0,
        buffers: [empty; 2],
    };
    let mut block: *mut CMBlockBuffer = null_mut();
    // SAFETY: `list` has room for the two buffers its size says; `block` receives a retained block buffer.
    let status = unsafe {
        sample.audio_buffer_list_with_retained_block_buffer(
            null_mut(),
            (&raw mut list).cast(),
            size_of::<StereoList>(),
            None,
            None,
            0,
            &raw mut block,
        )
    };
    // SAFETY: on success `block` is a +1 block buffer we now own; it keeps the sound's memory alive until dropped.
    let Some(_block) = NonNull::new(block).map(|b| unsafe { CFRetained::<CMBlockBuffer>::from_raw(b) }) else {
        return;
    };
    if status != 0 {
        return;
    }
    let floats = |b: &AudioBuffer| {
        if b.mData.is_null() {
            return &[][..];
        }
        // SAFETY: ScreenCaptureKit's sound is 32-bit float; `mData` holds `mDataByteSize` bytes while `_block` lives.
        unsafe { std::slice::from_raw_parts(b.mData.cast::<f32>(), b.mDataByteSize as usize / 4) }
    };
    match &list.buffers[..(list.count as usize).min(2)] {
        [l, r] => push_stereo(ring, floats(l), floats(r), 1),
        [both] if both.mNumberChannels == 2 => {
            push_stereo(ring, floats(both), floats(both).get(1..).unwrap_or_default(), 2)
        }
        [mono] => push_stereo(ring, floats(mono), floats(mono), 1),
        _ => 0,
    };
}

/// Pushes left and right (each every `step`th sample) as interleaved stereo; what doesn't fit is dropped. Returns
/// the frames written.
fn push_stereo(ring: &mut rtrb::Producer<f32>, left: &[f32], right: &[f32], step: usize) -> usize {
    let frames = left
        .len()
        .div_ceil(step)
        .min(right.len().div_ceil(step))
        .min(ring.slots() / 2);
    let Ok(mut chunk) = ring.write_chunk_uninit(frames * 2) else {
        return 0;
    };
    let (a, b) = chunk.as_mut_slices();
    for (i, slot) in a.iter_mut().chain(b.iter_mut()).enumerate() {
        let side = if i % 2 == 0 { left } else { right };
        slot.write(side[i / 2 * step]);
    }
    // SAFETY: every slot of the chunk was written just above.
    unsafe { chunk.commit_all() };
    frames
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain(rx: &mut rtrb::Consumer<f32>) -> Vec<f32> {
        let n = rx.slots();
        rx.read_chunk(n).unwrap().into_iter().collect()
    }

    #[test]
    fn planar_interleaved_and_mono_all_come_out_interleaved() {
        let (mut tx, mut rx) = rtrb::RingBuffer::new(16);
        assert_eq!(push_stereo(&mut tx, &[1.0, 2.0], &[-1.0, -2.0], 1), 2);
        assert_eq!(drain(&mut rx), [1.0, -1.0, 2.0, -2.0]);
        let both = [1.0, -1.0, 2.0, -2.0];
        assert_eq!(push_stereo(&mut tx, &both, &both[1..], 2), 2);
        assert_eq!(drain(&mut rx), both);
        assert_eq!(push_stereo(&mut tx, &[0.5], &[0.5], 1), 1);
        assert_eq!(drain(&mut rx), [0.5, 0.5]);
    }

    /// Captures only a dialog this test opens: no one else's window is pictured, and nothing is kept.
    #[test]
    #[ignore = "needs Screen Recording permission and a display (run on a Mac: cargo test -p pf-capture -- --ignored)"]
    fn our_own_window_its_picture_and_sound() {
        use std::time::Duration;

        if !CGPreflightScreenCaptureAccess() {
            eprintln!("screen capture refused: this process has no Screen Recording permission (not asked)");
            return;
        }
        let title = "pf-capture test window";
        // detached (reparented away from us), or it would count as our own process and not be offered
        // a plain window (a dialog is a modal panel, which isn't offered), closed by the kill below or after 30 s
        let script = format!(
            "ObjC.import('Cocoa'); var app = $.NSApplication.sharedApplication; \
             var w = $.NSWindow.alloc.initWithContentRectStyleMaskBackingDefer($.NSMakeRect(80, 80, 480, 270), 15, 2, false); \
             w.title = '{title}'; w.makeKeyAndOrderFront(null); \
             $.NSTimer.scheduledTimerWithTimeIntervalRepeatsBlock(30, false, () => $.exit(0)); app.run;"
        );
        let out = std::process::Command::new("sh")
            .args([
                "-c",
                "osascript -l JavaScript -e \"$0\" >/dev/null 2>&1 & echo $!",
                &script,
            ])
            .output()
            .unwrap();
        let dialog: libc::pid_t = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
        let ours = |s: &Source| s.title == title;
        let mut found = None;
        for _ in 0..50 {
            found = sources(ours).unwrap().into_iter().find(ours);
            if found.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let result = std::panic::catch_unwind(|| {
            let window = found.expect("the test dialog is listed");
            assert_eq!(window.kind, SourceKind::Window);
            let thumb = window.thumbnail.as_ref().expect("a thumbnail");
            assert!(thumb.width <= 320 && thumb.height <= 180);
            assert_eq!(thumb.bgra.len(), (thumb.width * thumb.height * 4) as usize);

            let video = start_video(&window, Res::P720, Fps::F15).unwrap();
            let frame = video.frames.recv_timeout(Duration::from_secs(5)).expect("a frame");
            assert_eq!(frame.format, crate::PixelFormat::Nv12);
            assert_eq!((frame.width % 2, frame.height % 2), (0, 0));
            assert_eq!(frame.pixels.len(), (frame.stride * frame.height * 3 / 2) as usize);
            assert!(frame.at <= Instant::now());
            drop(frame); // nothing kept
            drop(video);

            // a screen's sound hears every listed app but ours, the test window's included
            let (_, pids) = others(&content(false).unwrap());
            let ours = our_process_tree();
            assert!(pids.iter().all(|p| !ours.contains(p)) && pids.contains(&dialog));

            let sound = start_app_audio(&window).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            assert!(!sound.ring.is_abandoned()); // still running (the window makes no sound)
        });
        // SAFETY: signals only the dialog this test started.
        unsafe { libc::kill(dialog, libc::SIGTERM) };
        result.unwrap();
    }

    #[test]
    fn a_full_ring_drops_the_rest() {
        let (mut tx, mut rx) = rtrb::RingBuffer::new(4);
        assert_eq!(push_stereo(&mut tx, &[1.0, 2.0, 3.0], &[1.0, 2.0, 3.0], 1), 2);
        assert_eq!(drain(&mut rx), [1.0, 1.0, 2.0, 2.0]);
    }
}
