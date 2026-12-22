//! pf-core's `Capture` on pf-capture (#985), and a fake (`--fake-capture`) that draws test pictures, for tests and
//! for the UI where pf-capture has no backend yet. Each running capture feeds a small preview the views draw, and the
//! calls (`CallMedia`, #1002).
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use gpui::{ImageFrame, RenderImage};
use pf_capture::{Fps, PixelFormat, Res, VideoFrame};
use pf_core::{
    CameraDevice, CameraId, CameraRes, Capture, CaptureError, ShareFps, ShareOptions, ShareRes, SourceId, SourceKind,
    SourceVm, Started, Thumb,
};
use pf_rtc::{Frame, Pixels, VideoFeed};
use tokio::sync::{Mutex, OwnedMutexGuard, oneshot, watch};

use crate::media::{CallMedia, camera_caps, share_caps};

/// The newest preview picture, `None` before the first frame.
pub type Preview = Option<Arc<RenderImage>>;

/// The previews of your share and your camera.
pub struct Previews {
    /// Your share's.
    pub screen: watch::Receiver<Preview>,
    /// Your camera's, mirrored.
    pub camera: watch::Receiver<Preview>,
    /// Friends' shares and cameras, and Watch.
    pub media: CallMedia,
}

/// Screens, windows and cameras through pf-capture (#985), or the fake.
pub struct DesktopCapture {
    fake: bool,
    /// The last listing, to start a share from its id.
    sources: Vec<pf_capture::Source>,
    screen: watch::Sender<Preview>,
    camera: watch::Sender<Preview>,
    media: CallMedia,
    /// Held while a camera is open, opening or closing, by its id.
    cameras: HashMap<CameraId, Arc<Mutex<()>>>,
}

/// The capture and the previews its captures feed; `media` takes them into the calls.
pub fn desktop_capture(fake: bool, media: CallMedia) -> (DesktopCapture, Previews) {
    let (screen, screen_rx) = watch::channel(None);
    let (camera, camera_rx) = watch::channel(None);
    let capture = DesktopCapture {
        fake,
        sources: Vec::new(),
        screen,
        camera,
        media: media.clone(),
        cameras: HashMap::new(),
    };
    (
        capture,
        Previews {
            screen: screen_rx,
            camera: camera_rx,
            media,
        },
    )
}

/// A capture's way into the calls: shut until opened, so a camera's preview is yours alone (#1612).
#[derive(Clone, Default)]
struct Gate {
    feed: VideoFeed,
    open: Arc<AtomicBool>,
}

impl Gate {
    fn push(&self, frame: &Frame<'_>) {
        if self.open.load(Ordering::Acquire) {
            self.feed.push(frame);
        }
    }
}

/// A running capture: dropping it stops the capture, its preview and what the calls send of it.
pub struct Live {
    stop: Arc<AtomicBool>,
    running: Option<pf_capture::Running>,
    _camera: Option<OpenCamera>,
    /// The share's sound (its samples go to the calls).
    sound: Option<pf_capture::Running>,
    /// Takes it out of the calls.
    gone: Option<Box<dyn FnOnce() + Send>>,
    /// A camera not in the calls yet: its gate, and what it is sent at.
    unsent: Option<(Gate, (u64, u32))>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(gone) = self.gone.take() {
            gone();
        }
        let (running, sound) = (self.running.take(), self.sound.take());
        if running.is_none() && sound.is_none() {
            return; // the fake: nothing to stop
        }
        // the OS stop blocks (up to seconds): tell the core's 2 workers so the room keeps going
        let multi = tokio::runtime::Handle::try_current()
            .is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
        if multi {
            tokio::task::block_in_place(|| drop((running, sound)));
        }
    }
}

/// How long a new camera waits for another to close: phones and some webcams can't have two open, but one that's stuck
/// never closes (#1595).
const CLOSING: Duration = Duration::from_secs(2);

/// A camera open in the OS. Dropping it closes it on a thread of its own, which a stuck one may keep for good.
struct OpenCamera(Option<(Box<dyn Send>, OwnedMutexGuard<()>)>);

impl Drop for OpenCamera {
    fn drop(&mut self) {
        let Some((running, held)) = self.0.take() else { return };
        let close = move || {
            drop(running);
            drop(held);
        };
        if let Err(e) = std::thread::Builder::new().name("pf-camera-close".into()).spawn(close) {
            tracing::warn!("closing the camera: {e}");
        }
    }
}

/// Opens a camera with `start` on a thread of its own, once `mine` (its earlier opening) and, for up to `CLOSING`,
/// `others` are free. Dropped before it's done, the camera closes as soon as it has opened.
async fn open_camera(
    mine: Arc<Mutex<()>>,
    others: Vec<Arc<Mutex<()>>>,
    start: impl FnOnce() -> Result<(Receiver<VideoFrame>, Box<dyn Send>), pf_capture::CaptureError> + Send + 'static,
) -> Result<(Receiver<VideoFrame>, OpenCamera), CaptureError> {
    let closed = async {
        for o in &others {
            drop(o.lock().await);
        }
    };
    let _ = tokio::time::timeout(CLOSING, closed).await;
    let held = mine.lock_owned().await;
    let (tx, rx) = oneshot::channel();
    // not spawn_blocking: quitting waits for those, and this may hang
    std::thread::Builder::new()
        .name("pf-camera-open".into())
        .spawn(move || {
            let opened = start().map(|(frames, running)| (frames, OpenCamera(Some((running, held)))));
            let _ = tx.send(opened);
        })
        .map_err(|e| CaptureError::Failed(e.to_string()))?;
    rx.await
        .map_err(|_| CaptureError::Failed("its thread died".into()))?
        .map_err(error_of)
}

fn error_of(e: pf_capture::CaptureError) -> CaptureError {
    match e {
        pf_capture::CaptureError::Unsupported(why) => CaptureError::Unsupported(why.into()),
        pf_capture::CaptureError::PermissionDenied => CaptureError::PermissionDenied,
        pf_capture::CaptureError::NotFound => CaptureError::NotFound,
        pf_capture::CaptureError::CameraBusy => CaptureError::Busy,
        pf_capture::CaptureError::Os(s) => CaptureError::Failed(s),
    }
}

/// Runs a pf-capture call off the core's workers: the OS calls block.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, pf_capture::CaptureError> + Send + 'static,
) -> Result<T, CaptureError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| CaptureError::Failed(e.to_string()))?
        .map_err(error_of)
}

fn source_vm(s: &pf_capture::Source) -> SourceVm {
    SourceVm {
        id: SourceId(s.id.as_str().to_string()),
        kind: match s.kind {
            pf_capture::SourceKind::Screen => SourceKind::Screen,
            pf_capture::SourceKind::Window => SourceKind::Window,
        },
        title: s.title.clone(),
        app: s.app.clone(),
        thumb: s.thumbnail.as_ref().map(|t| Thumb {
            width: t.width,
            height: t.height,
            bgra: t.bgra.as_slice().into(),
        }),
    }
}

impl Capture for DesktopCapture {
    type Live = Live;

    async fn sources(&mut self) -> Result<Vec<SourceVm>, CaptureError> {
        if self.fake {
            return Ok(fake::sources());
        }
        let list = blocking(pf_capture::list_sources).await?;
        let out = list.iter().map(source_vm).collect();
        self.sources = list;
        Ok(out)
    }

    async fn start_share(
        &mut self,
        id: &SourceId,
        opts: ShareOptions,
    ) -> Result<(Started<Live>, Option<CaptureError>), CaptureError> {
        self.screen.send_replace(None);
        let caps = share_caps(opts.res, opts.fps);
        // Go live is the yes: a share is sent from its first frame
        let gate = Gate {
            feed: self.media.screen.clone(),
            open: Arc::new(AtomicBool::new(true)),
        };
        if self.fake {
            let mut started = fake::start(self.screen.clone(), gate, fake::seed(&id.0), false, false)?;
            self.media.share_started(caps, None);
            let media = self.media.clone();
            started.live.gone = Some(Box::new(move || media.share_stopped()));
            return Ok((started, None));
        }
        let source = self
            .sources
            .iter()
            .find(|s| s.id.as_str() == id.0)
            .cloned()
            .ok_or(CaptureError::NotFound)?;
        let res = match opts.res {
            ShareRes::P720 => Res::P720,
            ShareRes::P1080 => Res::P1080,
            ShareRes::P1440 => Res::P1440,
            ShareRes::Source => Res::Source,
        };
        let fps = match opts.fps {
            ShareFps::F15 => Fps::F15,
            ShareFps::F30 => Fps::F30,
            ShareFps::F60 => Fps::F60,
        };
        let src = source.clone();
        let video = blocking(move || pf_capture::start_video(&src, res, fps)).await?;
        let (sound, sound_error) = if opts.sound {
            match blocking(move || pf_capture::start_app_audio(&source)).await {
                Ok(a) => (Some(a), None),
                Err(e) => (None, Some(e)),
            }
        } else {
            (None, None)
        };
        let stop = Arc::new(AtomicBool::new(false));
        let ended = pump(
            video.frames,
            self.screen.clone(),
            gate,
            stop.clone(),
            false,
            // Source: the rate follows the real captured size once the first frame shows it
            (opts.res == ShareRes::Source).then(|| {
                let (media, fps) = (self.media.clone(), caps.1);
                Box::new(move |w, h| media.share_resized(pf_rtc::share_bitrate(w, h, fps)))
                    as Box<dyn FnOnce(u32, u32) + Send>
            }),
            None,
        )?;
        let (sound, ring) = sound.map(|a| (a.running, a.ring)).unzip();
        self.media
            .share_started(caps, ring.map(|r| Box::new(r) as Box<dyn pf_rtc::Source>));
        let media = self.media.clone();
        let live = Live {
            stop,
            running: Some(video.running),
            _camera: None,
            sound,
            gone: Some(Box::new(move || media.share_stopped())),
            unsent: None,
        };
        let pictures = watch::channel(()).1;
        Ok((Started { live, ended, pictures }, sound_error))
    }

    async fn cameras(&mut self) -> Result<Vec<CameraDevice>, CaptureError> {
        if self.fake {
            return Ok(fake::cameras());
        }
        let list = blocking(pf_capture::cameras).await?;
        Ok(list
            .into_iter()
            .map(|c| CameraDevice {
                id: CameraId(c.id.as_str().to_string()),
                name: c.name,
            })
            .collect())
    }

    fn send_camera(&mut self, live: &mut Live) {
        let Some((gate, caps)) = live.unsent.take() else {
            return;
        };
        let (media, n) = (self.media.clone(), self.media.camera_started(caps));
        live.gone = Some(Box::new(move || media.camera_stopped(n)));
        gate.open.store(true, Ordering::Release);
    }

    fn start_camera(
        &mut self,
        id: &CameraId,
        res: CameraRes,
    ) -> impl Future<Output = Result<Started<Live>, CaptureError>> + Send + use<> {
        self.camera.send_replace(None);
        let caps = camera_caps(res);
        let (id, fake, preview) = (id.clone(), self.fake, self.camera.clone());
        let gate = Gate {
            feed: self.media.camera.clone(),
            open: Arc::default(),
        };
        let mine = self.cameras.entry(id.clone()).or_default().clone();
        let others = (self.cameras.iter().filter(|(o, _)| **o != id))
            .map(|(_, o)| o.clone())
            .collect();
        async move {
            // your own camera is mirrored for you only, never for friends
            if fake {
                let mut started = fake::start(preview, gate.clone(), fake::seed(&id.0) + 3, true, id.0 == fake::STUCK)?;
                started.live.unsent = Some((gate, caps));
                return Ok(started);
            }
            let res = match res {
                CameraRes::P480 => Res::P480,
                CameraRes::P720 => Res::P720,
                CameraRes::P1080 => Res::P1080,
            };
            let id = pf_capture::CameraId::from_saved(id.0);
            let start = move || {
                let v = pf_capture::start_camera(&id, res, Fps::F30)?;
                Ok((v.frames, Box::new(v.running) as Box<dyn Send>))
            };
            let (frames, camera) = open_camera(mine, others, start).await?;
            let stop = Arc::new(AtomicBool::new(false));
            let (each, pictures) = watch::channel(());
            let ended = pump(frames, preview, gate.clone(), stop.clone(), true, None, Some(each))?;
            Ok(Started {
                live: Live {
                    stop,
                    running: None,
                    _camera: Some(camera),
                    sound: None,
                    gone: None,
                    unsent: Some((gate, caps)),
                },
                ended,
                pictures,
            })
        }
    }
}

/// The preview's frame rate cap (~30 fps): the UI redraws on each.
const PREVIEW_GAP: Duration = Duration::from_millis(33);

/// Sends a capture's every frame to the calls (once its gate is open) and turns some into previews, on a thread of its own, until stopped or
/// the capture ends (`ended`). `seen` hears of each frame.
fn pump(
    frames: Receiver<VideoFrame>,
    out: watch::Sender<Preview>,
    feed: Gate,
    stop: Arc<AtomicBool>,
    mirror: bool,
    first: Option<Box<dyn FnOnce(u32, u32) + Send>>,
    seen: Option<watch::Sender<()>>,
) -> Result<oneshot::Receiver<()>, CaptureError> {
    let (ended_tx, ended) = oneshot::channel::<()>();
    std::thread::Builder::new()
        .name("pf-preview".into())
        .spawn(move || {
            let _ended = ended_tx; // dropped when the thread ends
            let mut shown: Option<Instant> = None;
            let mut first = first;
            while !stop.load(Ordering::Acquire) {
                let f = match frames.recv_timeout(Duration::from_millis(200)) {
                    Ok(f) => f,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                if let Some(first) = first.take() {
                    first(f.width, f.height);
                }
                if let Some(seen) = &seen {
                    seen.send_replace(());
                }
                let nv12 = f.format == PixelFormat::Nv12;
                let (stride, data) = (f.stride, &f.pixels[..]);
                feed.push(&Frame {
                    width: f.width,
                    height: f.height,
                    pixels: if nv12 {
                        Pixels::Nv12 { stride, data }
                    } else {
                        Pixels::Bgra { stride, data }
                    },
                });
                if shown.is_none_or(|t| t.elapsed() >= PREVIEW_GAP)
                    && let Some(img) = preview_of(f.width, f.height, f.stride, &f.pixels, nv12, mirror)
                    && !stop.load(Ordering::Acquire)
                {
                    out.send_replace(Some(img));
                    shown = Some(Instant::now());
                }
            }
        })
        .map_err(|e| CaptureError::Failed(e.to_string()))?;
    Ok(ended)
}

/// The preview's widest: the stage never draws it bigger.
const PREVIEW_WIDTH: u32 = 640;

/// A frame as a small BGRA picture (see `preview_bgra`).
fn preview_of(width: u32, height: u32, stride: u32, px: &[u8], nv12: bool, mirror: bool) -> Option<Arc<RenderImage>> {
    let (w, h, bgra) = preview_bgra(width, height, stride, px, nv12, mirror)?;
    let frame = ImageFrame::from_bgra(w, h, bgra, Duration::ZERO).ok()?;
    Some(Arc::new(RenderImage::from_frames([frame])))
}

/// A BGRA or NV12 (BT.601 limited range, pf-capture's) frame as a small opaque BGRA picture: every `step`th pixel,
/// mirrored for your own camera. `None` for a frame whose sizes don't match its bytes.
fn preview_bgra(
    width: u32,
    height: u32,
    stride: u32,
    px: &[u8],
    nv12: bool,
    mirror: bool,
) -> Option<(u32, u32, Vec<u8>)> {
    let step = width.div_ceil(PREVIEW_WIDTH).max(1) as usize;
    let (w, h) = ((width as usize) / step, (height as usize) / step);
    let (width, height, stride) = (width as usize, height as usize, stride as usize);
    // NV12's chroma pairs round an odd width up
    let (row, needed) = if nv12 {
        (width.next_multiple_of(2), stride * height + stride * height.div_ceil(2))
    } else {
        (width * 4, stride * height)
    };
    if w == 0 || h == 0 || stride < row || px.len() < needed {
        return None;
    }
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let sy = y * step;
        for x in 0..w {
            let sx = if mirror { (w - 1 - x) * step } else { x * step };
            if nv12 {
                let uv = stride * height + (sy / 2) * stride + (sx & !1);
                out.extend_from_slice(&bt601(px[sy * stride + sx], px[uv], px[uv + 1]));
            } else {
                let i = sy * stride + sx * 4;
                out.extend_from_slice(&[px[i], px[i + 1], px[i + 2], 255]);
            }
        }
    }
    Some((w as u32, h as u32, out))
}

/// One limited-range BT.601 pixel as BGRA.
#[allow(clippy::many_single_char_names)] // the formula's own names
fn bt601(y: u8, u: u8, v: u8) -> [u8; 4] {
    let c = (i32::from(y) - 16) * 298;
    let (d, e) = (i32::from(u) - 128, i32::from(v) - 128);
    let to8 = |n: i32| ((n + 128) >> 8).clamp(0, 255) as u8;
    [to8(c + 516 * d), to8(c - 100 * d - 208 * e), to8(c + 409 * e), 255]
}

/// Made-up screens, windows and cameras that draw moving test pictures.
mod fake {
    use super::{
        Arc, AtomicBool, CameraDevice, CameraId, CaptureError, Duration, Frame, Gate, Live, Ordering, Pixels, Preview,
        SourceId, SourceKind, SourceVm, Started, Thumb, oneshot, preview_of, watch,
    };

    /// The camera that opens and sends nothing (#1595).
    pub(super) const STUCK: &str = "fake-cam-2";

    /// A colour per id.
    pub(super) fn seed(id: &str) -> usize {
        id.bytes().map(usize::from).sum()
    }

    #[allow(clippy::many_single_char_names)]
    fn picture(w: u32, h: u32, seed: usize, t: u32) -> Vec<u8> {
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        let hue = (seed * 53 % 255) as u8;
        for y in 0..h {
            for x in 0..w {
                let bar = ((x + t * 4) / 40).is_multiple_of(2);
                let (b, g, r) = if bar {
                    (hue, 0x60, 255 - hue)
                } else {
                    (0x30, (y * 255 / h) as u8, 0x30)
                };
                px.extend_from_slice(&[b, g, r, 255]);
            }
        }
        px
    }

    pub(super) fn sources() -> Vec<SourceVm> {
        let list = [
            (SourceKind::Screen, "Built-in Display", ""),
            (SourceKind::Screen, "Studio Display", ""),
            (SourceKind::Window, "Song.logicx", "Logic Pro"),
            (SourceKind::Window, "Tabs: Comfortably Numb", "Safari"),
        ];
        list.into_iter()
            .enumerate()
            .map(|(i, (kind, title, app))| SourceVm {
                id: SourceId(format!("fake-{i}")),
                kind,
                title: title.into(),
                app: app.into(),
                thumb: Some(Thumb {
                    width: 160,
                    height: 90,
                    bgra: picture(160, 90, i * 7 + 1, 0).into(),
                }),
            })
            .collect()
    }

    pub(super) fn cameras() -> Vec<CameraDevice> {
        ["FaceTime HD Camera (fake)", "USB Camera (fake)", "Stuck Camera (fake)"]
            .into_iter()
            .enumerate()
            .map(|(i, name)| CameraDevice {
                id: CameraId(format!("fake-cam-{i}")),
                name: name.into(),
            })
            .collect()
    }

    /// Draws a moving picture at 15 fps until stopped, into the preview and the calls (unmirrored).
    pub(super) fn start(
        out: watch::Sender<Preview>,
        feed: Gate,
        seed: usize,
        mirror: bool,
        stuck: bool,
    ) -> Result<Started<Live>, CaptureError> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ended_tx, ended) = oneshot::channel::<()>();
        let (each, pictures) = watch::channel(());
        let s = stop.clone();
        std::thread::Builder::new()
            .name("pf-fake-capture".into())
            .spawn(move || {
                let _ended = ended_tx; // a fake never ends by itself: dropped only once stopped
                let (w, h) = (640, 360);
                let mut t = 0;
                while !s.load(Ordering::Acquire) {
                    if stuck {
                        std::thread::sleep(Duration::from_millis(66));
                        continue;
                    }
                    each.send_replace(());
                    let px = picture(w, h, seed, t);
                    feed.push(&Frame {
                        width: w,
                        height: h,
                        pixels: Pixels::Bgra {
                            stride: w * 4,
                            data: &px,
                        },
                    });
                    let img = preview_of(w, h, w * 4, &px, false, mirror);
                    if img.is_some() && !s.load(Ordering::Acquire) {
                        out.send_replace(img);
                    }
                    t += 1;
                    std::thread::sleep(Duration::from_millis(66));
                }
            })
            .map_err(|e| CaptureError::Failed(e.to_string()))?;
        Ok(Started {
            live: Live {
                stop,
                running: None,
                _camera: None,
                sound: None,
                gone: None,
                unsent: None,
            },
            ended,
            pictures,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[cfg(any(windows, target_os = "macos"))]
    use pf_proto::{ClientMsg, MemberId, ServerMsg};
    #[cfg(any(windows, target_os = "macos"))]
    use pf_rtc::{Calls, Input, Output, VideoKind};

    #[test]
    fn previews_scale_down_mirror_and_convert_nv12() {
        // 4x2 BGRA, pixels numbered 0..8 in their blue byte
        let px: Vec<u8> = (0..8u8).flat_map(|i| [i, 0, 0, 0]).collect();
        let (w, h, out) = preview_bgra(4, 2, 16, &px, false, false).unwrap();
        assert_eq!((w, h), (4, 2));
        assert_eq!(
            out.chunks(4).map(|p| p[0]).collect::<Vec<_>>(),
            [0, 1, 2, 3, 4, 5, 6, 7]
        );
        assert!(out.chunks(4).all(|p| p[3] == 255), "opaque");
        let (_, _, out) = preview_bgra(4, 2, 16, &px, false, true).unwrap();
        assert_eq!(
            out.chunks(4).map(|p| p[0]).collect::<Vec<_>>(),
            [3, 2, 1, 0, 7, 6, 5, 4]
        );

        let wide = vec![0u8; 1920 * 4 * 1080];
        let (w, h, _) = preview_bgra(1920, 1080, 1920 * 4, &wide, false, false).unwrap();
        assert_eq!((w, h), (640, 360));

        // NV12: white and black luma, neutral chroma
        let nv12 = [235, 16, 235, 16, 128, 128, 128, 128];
        let (_, _, out) = preview_bgra(2, 2, 2, &nv12, true, false).unwrap();
        assert_eq!(&out[..8], &[255, 255, 255, 255, 0, 0, 0, 255]);

        assert!(preview_bgra(4, 2, 16, &px[..20], false, false).is_none(), "short frame");
        assert!(
            preview_bgra(4, 2, 8, &px, false, false).is_none(),
            "stride under the width"
        );
        assert!(preview_bgra(0, 2, 2, &nv12, true, false).is_none());
        assert!(
            preview_bgra(3, 2, 3, &[0; 9], true, false).is_none(),
            "odd NV12 width needs an even stride"
        );
    }

    #[tokio::test]
    async fn a_preview_thread_ends_with_its_capture_or_when_stopped() {
        let (tx, rx) = std::sync::mpsc::sync_channel::<VideoFrame>(1);
        let ended = pump(
            rx,
            watch::channel(None).0,
            Gate::default(),
            Arc::default(),
            false,
            None,
            None,
        )
        .unwrap();
        drop(tx); // the window closed: the capture ends by itself
        assert!(ended.await.is_err());

        let (_tx, rx) = std::sync::mpsc::sync_channel::<VideoFrame>(1);
        let stop = Arc::new(AtomicBool::new(false));
        let ended = pump(
            rx,
            watch::channel(None).0,
            Gate::default(),
            stop.clone(),
            false,
            None,
            None,
        )
        .unwrap();
        stop.store(true, Ordering::Release);
        assert!(
            tokio::time::timeout(Duration::from_secs(2), ended).await.is_ok(),
            "stopped within its 200 ms poll"
        );
    }

    /// Says when it closes; one that's stuck then waits for `unstick`.
    struct Cam(
        std::sync::mpsc::Sender<&'static str>,
        Option<std::sync::mpsc::Receiver<()>>,
    );

    impl Drop for Cam {
        fn drop(&mut self) {
            if let Some(unstick) = &self.1 {
                let _ = unstick.recv();
            }
            let _ = self.0.send("closed");
        }
    }

    #[tokio::test]
    async fn a_camera_that_wont_close_holds_up_only_itself() {
        let (said, says) = std::sync::mpsc::channel();
        let (unstick, stuck) = std::sync::mpsc::channel();
        let (a, b) = (Arc::new(Mutex::new(())), Arc::new(Mutex::new(())));
        let open = |cam: Cam, mine: &Arc<Mutex<()>>, other: &Arc<Mutex<()>>| {
            open_camera(mine.clone(), vec![other.clone()], move || {
                let _ = cam.0.send("opened");
                Ok((std::sync::mpsc::sync_channel(1).1, Box::new(cam) as Box<dyn Send>))
            })
        };
        let first = open(Cam(said.clone(), Some(stuck)), &a, &b).await.unwrap();
        assert_eq!(says.try_recv(), Ok("opened"));
        let t = Instant::now();
        drop(first);
        assert!(t.elapsed() < Duration::from_secs(1), "letting it go doesn't wait");
        // another opens all the same; the stuck one itself waits until it has closed
        let second = open(Cam(said.clone(), None), &b, &a).await.unwrap();
        assert_eq!(says.try_recv(), Ok("opened"));
        drop(second);
        assert_eq!(says.recv_timeout(Duration::from_secs(5)), Ok("closed"));
        let again = open(Cam(said.clone(), None), &a, &b);
        tokio::pin!(again);
        assert!(
            tokio::time::timeout(Duration::from_millis(300), &mut again)
                .await
                .is_err()
        );
        unstick.send(()).unwrap();
        assert!(again.await.is_ok());
        assert_eq!(says.try_iter().collect::<Vec<_>>()[..2], ["closed", "opened"]);
    }

    #[tokio::test]
    async fn a_camera_given_up_while_it_opens_closes_once_it_has_opened() {
        let (said, says) = std::sync::mpsc::channel();
        let (go, hang) = std::sync::mpsc::channel::<()>();
        let opening = open_camera(Arc::default(), Vec::new(), move || {
            let _ = hang.recv();
            Ok((
                std::sync::mpsc::sync_channel(1).1,
                Box::new(Cam(said, None)) as Box<dyn Send>,
            ))
        });
        assert!(tokio::time::timeout(Duration::from_millis(200), opening).await.is_err());
        go.send(()).unwrap();
        assert_eq!(says.recv_timeout(Duration::from_secs(5)), Ok("closed"));
    }

    /// One copy's calls, with what a `Bridge` does for the camera: what it sends goes in, what it gets goes to
    /// `media`, and its signals go to `friend` as the room would relay them.
    #[cfg(any(windows, target_os = "macos"))]
    fn relay(
        me: u32,
        calls: Arc<Calls>,
        friend: Arc<Calls>,
        media: CallMedia,
        mut out: tokio::sync::mpsc::UnboundedReceiver<Output>,
        connected: watch::Sender<bool>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut sending = media.sending();
            loop {
                tokio::select! {
                    o = out.recv() => match o {
                        None => break,
                        Some(o) => match media.take(o) {
                            Some(Output::Send(ClientMsg::Signal { data, .. })) => {
                                let from = MemberId(me);
                                let _ = friend.send(Input::Server(ServerMsg::Signal { from, data }));
                            }
                            Some(Output::Connected(_)) => drop(connected.send(true)),
                            _ => {}
                        },
                    },
                    Ok(()) = sending.changed() => {
                        for i in media.inputs() {
                            let _ = calls.send(i);
                        }
                    }
                }
            }
        })
    }

    /// Silence: the calls want a voice.
    #[cfg(any(windows, target_os = "macos"))]
    struct Dry;

    #[cfg(any(windows, target_os = "macos"))]
    impl pf_rtc::Source for Dry {
        fn read_frame(&mut self, _: &mut [f32; pf_rtc::CHANNELS * pf_rtc::FRAME]) -> bool {
            false
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn calls(me: u32) -> (Arc<Calls>, tokio::sync::mpsc::UnboundedReceiver<Output>) {
        let (calls, out) = Calls::start(pf_rtc::Config {
            me: MemberId(me),
            ice_servers: Vec::new(),
            voice: Box::new(Dry),
            reference: None,
            received: Box::new(|_, _| Box::new(pf_rtc::ring().0)),
            mode: pf_rtc::Mode::Music,
            field_trials: pf_rtc::FIELD_TRIALS.into(),
            loopback: true,
        })
        .unwrap();
        (Arc::new(calls), out)
    }

    /// Two copies' calls in this process: what a friend gets of your camera (#1612).
    #[cfg(any(windows, target_os = "macos"))]
    #[tokio::test(flavor = "multi_thread")]
    async fn friends_get_nothing_of_a_camera_until_it_is_sent() {
        let media = || CallMedia::new(tokio::sync::mpsc::unbounded_channel().0);
        let (mine, theirs) = (media(), media());
        let (mut fake, mut previews) = desktop_capture(true, mine.clone());
        let id = |n: u8| CameraId(format!("fake-cam-{n}"));
        let mut camera = fake.start_camera(&id(0), CameraRes::P480).await.unwrap();
        previews.camera.wait_for(Option::is_some).await.unwrap(); // your own preview

        // the friend joins while the preview is open
        let ((a, a_out), (b, b_out)) = (calls(1), calls(2));
        let (connected, mut up) = watch::channel(false);
        let relays = [
            relay(1, a.clone(), b.clone(), mine.clone(), a_out, connected),
            relay(2, b.clone(), a.clone(), theirs.clone(), b_out, watch::channel(false).0),
        ];
        for i in mine.inputs() {
            a.send(i).unwrap();
        }
        a.send(Input::Members(vec![MemberId(2)])).unwrap();
        b.send(Input::Members(vec![MemberId(1)])).unwrap();
        let soon = Duration::from_secs(20);
        tokio::time::timeout(soon, up.wait_for(|c| *c)).await.unwrap().unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
        let mut got = theirs.remote();
        assert!(got.borrow().live.is_empty(), "a preview reached the friend");

        fake.send_camera(&mut camera.live);
        let key = (MemberId(1), VideoKind::Camera);
        let shown = got.wait_for(|r| r.pictures.contains_key(&key));
        drop(tokio::time::timeout(soon, shown).await.unwrap().unwrap());

        // off, and straight into the dialog again: the track waits a moment for a switch, and no preview goes down it
        drop(camera);
        let _preview = fake.start_camera(&id(1), CameraRes::P480).await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        let last = got.borrow().pictures.get(&key).cloned().unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(mine.sending().borrow().camera.is_some(), "the track is still up");
        let now = got.borrow().pictures.get(&key).cloned().unwrap();
        assert!(Arc::ptr_eq(&last, &now), "the preview's frames reached the friend");
        let gone = got.wait_for(|r| r.live.is_empty());
        drop(tokio::time::timeout(soon, gone).await.unwrap().unwrap());

        for r in relays {
            r.abort();
            let _ = r.await;
        }
        for c in [a, b] {
            Arc::into_inner(c).unwrap().close().await;
        }
    }

    #[tokio::test]
    async fn the_fake_draws_until_stopped() {
        let (mut fake, mut previews) = desktop_capture(true, CallMedia::new(tokio::sync::mpsc::unbounded_channel().0));
        let sources = fake.sources().await.unwrap();
        assert_eq!(sources[0].kind, SourceKind::Screen);
        let (started, _) = fake.start_share(&sources[2].id, ShareOptions::default()).await.unwrap();
        assert!(previews.screen.wait_for(Option::is_some).await.is_ok(), "a picture");
        let mut ended = started.ended;
        drop(started.live);
        assert!((&mut ended).await.is_err(), "stopping ends its thread");
    }
}
