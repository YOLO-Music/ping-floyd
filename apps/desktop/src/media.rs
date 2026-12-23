//! Our share and camera into the calls and friends' out of them (#1002): the glue between the capture, pf-rtc's
//! video and the views. The capture says what it sends (`Sending`) and pushes frames into the feeds; the calls read
//! it whenever it changes; friends' pictures and who watches our share come back as `Remote` for the views.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gpui::{ImageFrame, RenderImage};
use pf_core::Command;
use pf_proto::{MemberId, Signal};
use pf_rtc::{Input, Output, Picture, Source, VideoFeed, VideoKind, VideoSend};
use tokio::sync::{mpsc, watch};

/// What we send besides our voice: each video's bitrate and frame rate, and whether the share has its sound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sending {
    /// Our share's bitrate and frame rate.
    pub screen: Option<(u64, u32)>,
    /// Our camera's.
    pub camera: Option<(u64, u32)>,
    /// The share's sound goes with it.
    pub sound: bool,
}

/// Friends' video and who watches ours, for the views.
#[derive(Clone, Default)]
pub struct Remote {
    /// Each friend's share and camera in the call now, by the video it came as (a newer one replaces it).
    pub live: BTreeMap<(MemberId, VideoKind), u64>,
    /// The newest picture of each (none yet, or none while we don't watch their share).
    pub pictures: BTreeMap<(MemberId, VideoKind), Arc<RenderImage>>,
    /// Friends' shares we watch.
    pub watched: BTreeSet<MemberId>,
    /// Friends watching our share.
    pub watching: BTreeSet<MemberId>,
}

/// The share's sound, swapped per share; the call thread reads it 10 ms at a time.
type SoundSlot = Arc<Mutex<Option<Box<dyn Source>>>>;

struct Tap(SoundSlot);

impl Source for Tap {
    fn read_frame(&mut self, out: &mut [f32; pf_rtc::CHANNELS * pf_rtc::FRAME]) -> bool {
        lock(&self.0).as_mut().is_some_and(|s| s.read_frame(out))
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A camera stopped waits this long for the next one before it leaves the call: switching cameras keeps the same
/// track, so friends keep the tile (today's `replaceTrack`).
const CAMERA_GRACE: Duration = Duration::from_millis(2500);

/// One per app: the capture and the calls each hold a clone.
#[derive(Clone)]
pub struct CallMedia {
    pub(crate) screen: VideoFeed,
    pub(crate) camera: VideoFeed,
    sound: SoundSlot,
    sending: watch::Sender<Sending>,
    remote: watch::Sender<Remote>,
    /// Numbers each video that arrives.
    next: Arc<AtomicU64>,
    /// The newest camera of ours (`camera_started`).
    newest_camera: Arc<AtomicU64>,
    commands: mpsc::UnboundedSender<Command>,
}

impl CallMedia {
    /// `commands`: where a Watch signal goes (the room).
    #[must_use]
    pub fn new(commands: mpsc::UnboundedSender<Command>) -> Self {
        Self {
            screen: VideoFeed::default(),
            camera: VideoFeed::default(),
            sound: SoundSlot::default(),
            sending: watch::channel(Sending::default()).0,
            remote: watch::channel(Remote::default()).0,
            next: Arc::new(AtomicU64::new(1)),
            newest_camera: Arc::default(),
            commands,
        }
    }

    /// Our share went live: its rate, frame rate and sound.
    pub(crate) fn share_started(&self, (bitrate, fps): (u64, u32), sound: Option<Box<dyn Source>>) {
        let has_sound = sound.is_some();
        *lock(&self.sound) = sound;
        self.sending.send_modify(|s| {
            s.screen = Some((bitrate, fps));
            s.sound = has_sound;
        });
    }

    /// The share's real size is known: its rate follows (a share that stopped meanwhile stays stopped).
    pub(crate) fn share_resized(&self, bitrate: u64) {
        self.sending.send_modify(|s| {
            if let Some(screen) = &mut s.screen {
                screen.0 = bitrate;
            }
        });
    }

    pub(crate) fn share_stopped(&self) {
        *lock(&self.sound) = None;
        self.sending.send_modify(|s| {
            (s.screen, s.sound) = (None, false);
        });
        self.remote
            .send_if_modified(|r| !std::mem::take(&mut r.watching).is_empty());
    }

    /// A camera opened: returns its number for `camera_stopped`.
    pub(crate) fn camera_started(&self, caps: (u64, u32)) -> u64 {
        let n = self.newest_camera.fetch_add(1, Ordering::Relaxed) + 1;
        self.sending.send_modify(|s| s.camera = Some(caps));
        n
    }

    /// Camera `n` closed: it leaves the call unless another camera opens soon.
    pub(crate) fn camera_stopped(&self, n: u64) {
        let me = self.clone();
        let stop = move || {
            if me.newest_camera.load(Ordering::Relaxed) == n {
                me.sending.send_modify(|s| s.camera = None);
            }
        };
        if std::thread::Builder::new()
            .name("pf-camera-grace".into())
            .spawn(move || {
                std::thread::sleep(CAMERA_GRACE);
                stop();
            })
            .is_err()
        {
            self.sending.send_modify(|s| s.camera = None);
        }
    }

    /// What the calls send, whenever it changes.
    #[must_use]
    pub fn sending(&self) -> watch::Receiver<Sending> {
        self.sending.subscribe()
    }

    /// Friends' video, for the views.
    #[must_use]
    pub fn remote(&self) -> watch::Receiver<Remote> {
        self.remote.subscribe()
    }

    /// Everything the calls need to send what we send now (repeats change nothing in them).
    #[must_use]
    pub fn inputs(&self) -> Vec<Input> {
        let s = *self.sending.borrow();
        let video = |kind, caps: Option<(u64, u32)>, feed: &VideoFeed| Input::Video {
            kind,
            send: caps.map(|(bitrate, fps)| VideoSend {
                feed: feed.clone(),
                bitrate,
                fps,
            }),
        };
        vec![
            video(VideoKind::Screen, s.screen, &self.screen),
            Input::ShareSound(s.sound.then(|| Box::new(Tap(self.sound.clone())) as Box<dyn Source>)),
            video(VideoKind::Camera, s.camera, &self.camera),
        ]
    }

    /// Takes the calls' video outputs (`None`), passes the rest on. Runs on the calls' runtime.
    pub fn take(&self, o: Output) -> Option<Output> {
        match o {
            Output::Video { from, kind, frames } => {
                let n = self.next.fetch_add(1, Ordering::Relaxed);
                self.remote.send_modify(|r| {
                    r.live.insert((from.clone(), kind), n);
                    r.pictures.remove(&(from.clone(), kind));
                    if kind == VideoKind::Screen {
                        r.watched.remove(&from);
                    }
                });
                if kind == VideoKind::Screen {
                    // today's: a share isn't sent to us until we press Watch
                    self.signal(&from, false);
                }
                tokio::spawn(self.clone().pictures(from, kind, n, frames));
                None
            }
            Output::Watching { from, watching } => {
                self.remote.send_if_modified(|r| {
                    if watching {
                        r.watching.insert(from)
                    } else {
                        r.watching.remove(&from)
                    }
                });
                None
            }
            o => Some(o),
        }
    }

    /// Starts or stops watching a friend's share.
    pub fn watch(&self, from: &MemberId, on: bool) {
        self.signal(from, on);
        self.remote.send_modify(|r| {
            if on {
                r.watched.insert(from.clone());
            } else {
                r.watched.remove(from);
                r.pictures.remove(&(from.clone(), VideoKind::Screen));
            }
        });
    }

    /// Smoke only: `from`'s share as if its video had come, so the stage's controls work with no media peer.
    #[cfg(feature = "smoke")]
    pub(crate) fn test_share(&self, from: MemberId, picture: Arc<RenderImage>, watch: bool) {
        self.remote.send_modify(|r| {
            let key = (from.clone(), VideoKind::Screen);
            r.live.insert(key.clone(), 1);
            if watch {
                r.pictures.insert(key, picture);
                r.watched.insert(from);
            }
        });
    }

    fn signal(&self, to: &MemberId, watch: bool) {
        let _ = self.commands.send(Command::Signal {
            to: to.clone(),
            data: Signal::Watch { watch },
        });
    }

    /// One friend's video into `remote` until it ends.
    async fn pictures(self, from: MemberId, kind: VideoKind, n: u64, mut frames: mpsc::Receiver<Picture>) {
        let key = (from, kind);
        while let Some(p) = frames.recv().await {
            let Some(img) = image(p) else { continue };
            self.remote.send_if_modified(|r| {
                let ours = r.live.get(&key) == Some(&n);
                let shown = kind == VideoKind::Camera || r.watched.contains(&key.0);
                if ours && shown {
                    r.pictures.insert(key.clone(), img);
                }
                ours && shown
            });
        }
        self.remote.send_if_modified(|r| {
            let ours = r.live.get(&key) == Some(&n);
            if ours {
                r.live.remove(&key);
                r.pictures.remove(&key);
                if kind == VideoKind::Screen {
                    r.watched.remove(&key.0);
                }
            }
            ours
        });
    }
}

fn image(p: Picture) -> Option<Arc<RenderImage>> {
    let frame = ImageFrame::from_bgra(p.width, p.height, p.bgra, Duration::ZERO).ok()?;
    Some(Arc::new(RenderImage::from_frames([frame])))
}

/// A share's bitrate for its resolution cap and frame rate (today's `tune`).
#[must_use]
pub fn share_caps(res: pf_core::ShareRes, fps: pf_core::ShareFps) -> (u64, u32) {
    let (w, h) = match res {
        pf_core::ShareRes::P720 => (1280, 720),
        pf_core::ShareRes::P1080 => (1920, 1080),
        // Source starts as 1440p; `share_resized` corrects it from the first frame
        pf_core::ShareRes::P1440 | pf_core::ShareRes::Source => (2560, 1440),
    };
    let fps = match fps {
        pf_core::ShareFps::F15 => 15,
        pf_core::ShareFps::F30 => 30,
        pf_core::ShareFps::F60 => 60,
    };
    (pf_rtc::share_bitrate(w, h, fps), fps)
}

/// A camera's bitrate at 30 fps.
#[must_use]
pub fn camera_caps(res: pf_core::CameraRes) -> (u64, u32) {
    let (w, h) = match res {
        pf_core::CameraRes::P480 => (640, 480),
        pf_core::CameraRes::P720 => (1280, 720),
        pf_core::CameraRes::P1080 => (1920, 1080),
    };
    (pf_rtc::camera_bitrate(w, h, 30), 30)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn media() -> (CallMedia, mpsc::UnboundedReceiver<Command>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (CallMedia::new(tx), rx)
    }

    #[test]
    fn the_inputs_follow_what_is_sent() {
        let (m, _rx) = media();
        let shapes = |m: &CallMedia| {
            m.inputs()
                .iter()
                .map(|i| match i {
                    Input::Video { kind, send } => format!("{kind:?}:{:?}", send.as_ref().map(|s| (s.bitrate, s.fps))),
                    Input::ShareSound(s) => format!("sound:{}", s.is_some()),
                    _ => "other".into(),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(shapes(&m), ["Screen:None", "sound:false", "Camera:None"]);
        m.share_started((2_000_000, 30), Some(Box::new(rtrb_free())));
        assert_eq!(shapes(&m), ["Screen:Some((2000000, 30))", "sound:true", "Camera:None"]);
        m.share_resized(9_000_000);
        assert_eq!(shapes(&m), ["Screen:Some((9000000, 30))", "sound:true", "Camera:None"]);
        m.share_stopped();
        m.share_resized(1);
        assert_eq!(shapes(&m), ["Screen:None", "sound:false", "Camera:None"]);
    }

    /// A sound source that's always dry.
    fn rtrb_free() -> impl Source {
        struct Dry;
        impl Source for Dry {
            fn read_frame(&mut self, _: &mut [f32; pf_rtc::CHANNELS * pf_rtc::FRAME]) -> bool {
                false
            }
        }
        Dry
    }

    #[test]
    fn a_camera_switch_keeps_the_camera_in_the_call() {
        let (m, _rx) = media();
        let a = m.camera_started((1_000_000, 30));
        m.camera_stopped(a);
        let b = m.camera_started((2_000_000, 30));
        std::thread::sleep(CAMERA_GRACE + Duration::from_millis(300));
        assert_eq!(
            m.sending.borrow().camera,
            Some((2_000_000, 30)),
            "the old camera's stop came too late"
        );
        m.camera_stopped(b);
        std::thread::sleep(CAMERA_GRACE + Duration::from_millis(300));
        assert_eq!(m.sending.borrow().camera, None);
    }

    #[tokio::test]
    async fn a_share_waits_for_watch_and_ends_with_its_video() {
        let (m, mut rx) = media();
        let mut remote = m.remote();
        let (tx, frames) = mpsc::channel(1);
        let from = MemberId(7);
        assert!(
            m.take(Output::Video {
                from: from.clone(),
                kind: VideoKind::Screen,
                frames
            })
            .is_none()
        );
        let Some(Command::Signal {
            data: Signal::Watch { watch: false },
            ..
        }) = rx.recv().await
        else {
            panic!("no watch: false")
        };
        let picture = || Picture {
            width: 2,
            height: 2,
            bgra: vec![255; 16],
        };
        tx.send(picture()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(remote.borrow_and_update().pictures.is_empty(), "not shown before Watch");
        m.watch(&from, true);
        tx.send(picture()).await.unwrap();
        remote.wait_for(|r| !r.pictures.is_empty()).await.unwrap();
        drop(tx);
        remote
            .wait_for(|r| r.live.is_empty() && r.pictures.is_empty() && r.watched.is_empty())
            .await
            .unwrap();
        assert!(m.take(Output::Watching { from, watching: true }).is_none());
        assert_eq!(m.remote.borrow().watching.len(), 1);
        m.share_stopped();
        assert!(m.remote.borrow().watching.is_empty());
    }

    /// Ours goes off while a friend's, which came on after it, is still on (it went on being sent: they kept our last
    /// picture).
    #[tokio::test]
    async fn our_camera_stops_though_a_friends_came_on_after_it() {
        let (m, _rx) = media();
        let mut sending = m.sending();
        let n = m.camera_started((2_000_000, 30));
        let (_tx, frames) = mpsc::channel(1);
        let (from, kind) = (MemberId(2), VideoKind::Camera);
        assert!(m.take(Output::Video { from, kind, frames }).is_none());
        m.camera_stopped(n);
        let off = sending.wait_for(|s| s.camera.is_none());
        tokio::time::timeout(CAMERA_GRACE * 2, off).await.unwrap().unwrap();
    }
}
