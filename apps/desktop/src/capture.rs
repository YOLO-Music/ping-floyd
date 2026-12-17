//! pf-core's `Capture` on pf-capture (#985), and a fake (`--fake-capture`) that draws test pictures, for tests and
//! for the UI where pf-capture has no backend yet. Each running capture feeds a small preview the views draw.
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
use tokio::sync::{oneshot, watch};

/// The newest preview picture, `None` before the first frame.
pub type Preview = Option<Arc<RenderImage>>;

/// The previews of your share and your camera.
pub struct Previews {
    /// Your share's.
    pub screen: watch::Receiver<Preview>,
    /// Your camera's, mirrored.
    pub camera: watch::Receiver<Preview>,
}

/// Screens, windows and cameras through pf-capture (#985), or the fake.
pub struct DesktopCapture {
    fake: bool,
    /// The last listing, to start a share from its id.
    sources: Vec<pf_capture::Source>,
    screen: watch::Sender<Preview>,
    camera: watch::Sender<Preview>,
}

/// The capture and the previews its captures feed.
pub fn desktop_capture(fake: bool) -> (DesktopCapture, Previews) {
    let (screen, screen_rx) = watch::channel(None);
    let (camera, camera_rx) = watch::channel(None);
    let capture = DesktopCapture {
        fake,
        sources: Vec::new(),
        screen,
        camera,
    };
    (
        capture,
        Previews {
            screen: screen_rx,
            camera: camera_rx,
        },
    )
}

/// A running capture: dropping it stops the capture and its preview.
pub struct Live {
    stop: Arc<AtomicBool>,
    running: Option<pf_capture::Running>,
    // shortcut: the share's sound is captured but not sent until the calls take it (#994).
    sound: Option<pf_capture::AudioStream>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let (running, sound) = (self.running.take(), self.sound.take());
        if running.is_none() && sound.is_none() {
            return; // the fake: nothing to stop
        }
        // the OS stop blocks (up to seconds): tell the core's 2 workers so the room keeps going. Not spawn_blocking:
        // the camera must be closed before the next one opens.
        let multi = tokio::runtime::Handle::try_current()
            .is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
        if multi {
            tokio::task::block_in_place(|| drop((running, sound)));
        }
    }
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
        if self.fake {
            return Ok((fake::start(self.screen.clone(), fake::seed(&id.0), false)?, None));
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
        let ended = pump(video.frames, self.screen.clone(), stop.clone(), false)?;
        let live = Live {
            stop,
            running: Some(video.running),
            sound,
        };
        Ok((Started { live, ended }, sound_error))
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

    async fn start_camera(&mut self, id: &CameraId, res: CameraRes) -> Result<Started<Live>, CaptureError> {
        self.camera.send_replace(None);
        // your own camera is mirrored for you only, never for friends
        if self.fake {
            return fake::start(self.camera.clone(), fake::seed(&id.0) + 3, true);
        }
        let res = match res {
            CameraRes::P480 => Res::P480,
            CameraRes::P720 => Res::P720,
            CameraRes::P1080 => Res::P1080,
        };
        let id = pf_capture::CameraId::from_saved(id.0.clone());
        let video = blocking(move || pf_capture::start_camera(&id, res, Fps::F30)).await?;
        let stop = Arc::new(AtomicBool::new(false));
        let ended = pump(video.frames, self.camera.clone(), stop.clone(), true)?;
        Ok(Started {
            live: Live {
                stop,
                running: Some(video.running),
                sound: None,
            },
            ended,
        })
    }
}

/// The preview's frame rate cap (~30 fps): the UI redraws on each.
const PREVIEW_GAP: Duration = Duration::from_millis(33);

/// Turns a capture's frames into previews on a thread of its own, until stopped or the capture ends (`ended`).
// shortcut: the frames end here; the calls (#994) take them from this thread when the share goes into the call.
fn pump(
    frames: Receiver<VideoFrame>,
    out: watch::Sender<Preview>,
    stop: Arc<AtomicBool>,
    mirror: bool,
) -> Result<oneshot::Receiver<()>, CaptureError> {
    let (ended_tx, ended) = oneshot::channel::<()>();
    std::thread::Builder::new()
        .name("pf-preview".into())
        .spawn(move || {
            let _ended = ended_tx; // dropped when the thread ends
            let mut shown: Option<Instant> = None;
            while !stop.load(Ordering::Acquire) {
                match frames.recv_timeout(Duration::from_millis(200)) {
                    Ok(f) if shown.is_none_or(|t| t.elapsed() >= PREVIEW_GAP) => {
                        let nv12 = f.format == PixelFormat::Nv12;
                        if let Some(img) = preview_of(f.width, f.height, f.stride, &f.pixels, nv12, mirror)
                            && !stop.load(Ordering::Acquire)
                        {
                            out.send_replace(Some(img));
                            shown = Some(Instant::now());
                        }
                    }
                    Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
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
        Arc, AtomicBool, CameraDevice, CameraId, CaptureError, Duration, Live, Ordering, Preview, SourceId, SourceKind,
        SourceVm, Started, Thumb, oneshot, preview_of, watch,
    };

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
        ["FaceTime HD Camera (fake)", "USB Camera (fake)"]
            .into_iter()
            .enumerate()
            .map(|(i, name)| CameraDevice {
                id: CameraId(format!("fake-cam-{i}")),
                name: name.into(),
            })
            .collect()
    }

    /// Draws a moving picture at 15 fps until stopped.
    pub(super) fn start(out: watch::Sender<Preview>, seed: usize, mirror: bool) -> Result<Started<Live>, CaptureError> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ended_tx, ended) = oneshot::channel::<()>();
        let s = stop.clone();
        std::thread::Builder::new()
            .name("pf-fake-capture".into())
            .spawn(move || {
                let _ended = ended_tx; // a fake never ends by itself: dropped only once stopped
                let (w, h) = (640, 360);
                let mut t = 0;
                while !s.load(Ordering::Acquire) {
                    let img = preview_of(w, h, w * 4, &picture(w, h, seed, t), false, mirror);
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
                sound: None,
            },
            ended,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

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
        let ended = pump(rx, watch::channel(None).0, Arc::default(), false).unwrap();
        drop(tx); // the window closed: the capture ends by itself
        assert!(ended.await.is_err());

        let (_tx, rx) = std::sync::mpsc::sync_channel::<VideoFrame>(1);
        let stop = Arc::new(AtomicBool::new(false));
        let ended = pump(rx, watch::channel(None).0, stop.clone(), false).unwrap();
        stop.store(true, Ordering::Release);
        assert!(
            tokio::time::timeout(Duration::from_secs(2), ended).await.is_ok(),
            "stopped within its 200 ms poll"
        );
    }

    #[tokio::test]
    async fn the_fake_draws_until_stopped() {
        let (mut fake, mut previews) = desktop_capture(true);
        let sources = fake.sources().await.unwrap();
        assert_eq!(sources[0].kind, SourceKind::Screen);
        let (started, _) = fake.start_share(&sources[2].id, ShareOptions::default()).await.unwrap();
        assert!(previews.screen.wait_for(Option::is_some).await.is_ok(), "a picture");
        let mut ended = started.ended;
        drop(started.live);
        assert!((&mut ended).await.is_err(), "stopping ends its thread");
    }
}
