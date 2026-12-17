#![allow(clippy::unwrap_used)]
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::*;

/// What the fake was asked and what it answers next.
#[derive(Default)]
struct Script {
    sources: Vec<SourceVm>,
    cameras: Vec<CameraDevice>,
    /// Answers for the next starts (share or camera), in order; `Ok` once it runs out.
    fail: VecDeque<CaptureError>,
    sound: Option<CaptureError>,
    /// Ends the running captures, by the order they started.
    ends: Vec<oneshot::Sender<()>>,
    /// Each start's camera id or source id.
    started: Vec<String>,
    /// A start waits for this before answering.
    gate: Option<oneshot::Receiver<()>>,
}

#[derive(Clone, Default)]
struct Fake {
    script: Arc<Mutex<Script>>,
    /// Captures running now, and the most ever at once.
    open: Arc<AtomicUsize>,
    most: Arc<AtomicUsize>,
}

/// Counts itself running until dropped.
struct Live(Arc<AtomicUsize>);

impl Drop for Live {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Fake {
    async fn start(&self, what: &str) -> Result<Started<Live>, CaptureError> {
        let gate = self.script.lock().unwrap().gate.take();
        if let Some(g) = gate {
            let _ = g.await;
        }
        let mut s = self.script.lock().unwrap();
        s.started.push(what.to_string());
        if let Some(e) = s.fail.pop_front() {
            return Err(e);
        }
        let n = self.open.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(n, Ordering::SeqCst);
        let (tx, ended) = oneshot::channel();
        s.ends.push(tx);
        Ok(Started {
            live: Live(self.open.clone()),
            ended,
        })
    }
}

impl Capture for Fake {
    type Live = Live;
    fn sources(&mut self) -> impl Future<Output = Result<Vec<SourceVm>, CaptureError>> + Send {
        std::future::ready(Ok(self.script.lock().unwrap().sources.clone()))
    }
    async fn start_share(
        &mut self,
        source: &SourceId,
        _: ShareOptions,
    ) -> Result<(Started<Live>, Option<CaptureError>), CaptureError> {
        let started = self.start(&source.0).await?;
        Ok((started, self.script.lock().unwrap().sound.clone()))
    }
    fn cameras(&mut self) -> impl Future<Output = Result<Vec<CameraDevice>, CaptureError>> + Send {
        std::future::ready(Ok(self.script.lock().unwrap().cameras.clone()))
    }
    async fn start_camera(&mut self, id: &CameraId, _: CameraRes) -> Result<Started<Live>, CaptureError> {
        self.start(&id.0).await
    }
}

fn source(id: &str, kind: SourceKind) -> SourceVm {
    SourceVm {
        id: SourceId(id.into()),
        kind,
        title: format!("{id} title"),
        app: String::new(),
        thumb: None,
    }
}

fn camera(id: &str) -> CameraDevice {
    CameraDevice {
        id: CameraId(id.into()),
        name: format!("{id} cam"),
    }
}

struct Harness {
    fake: Fake,
    core: ShareCore,
}

impl Harness {
    fn new() -> Self {
        let fake = Fake::default();
        {
            let mut s = fake.script.lock().unwrap();
            s.sources = vec![
                source("screen1", SourceKind::Screen),
                source("win1", SourceKind::Window),
            ];
            s.cameras = vec![camera("a"), camera("b")];
        }
        let (core, task) = spawn_share(fake.clone());
        tokio::spawn(task);
        Self { fake, core }
    }

    /// Sends `c` and waits until the task has handled it (and everything before it).
    async fn send(&mut self, c: ShareCommand) -> ShareVm {
        self.core.commands.send(c).unwrap();
        self.settle().await
    }

    async fn settle(&mut self) -> ShareVm {
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        self.core.vm.borrow_and_update().clone()
    }

    fn open(&self) -> usize {
        self.fake.open.load(Ordering::SeqCst)
    }
}

#[tokio::test]
async fn the_picker_lists_sources_and_go_live_waits_for_a_pick() {
    let mut h = Harness::new();
    let vm = h.send(ShareCommand::OpenPicker).await;
    let p = vm.picker.unwrap();
    assert_eq!(p.sources.unwrap().len(), 2);
    assert_eq!(p.options, ShareOptions::default());
    assert!(p.options.sound, "Include computer sound is on by default");
    assert_eq!((p.options.res, p.options.fps), (ShareRes::P1080, ShareFps::F60));
    assert!(!p.can_go_live);

    h.send(ShareCommand::GoLive).await;
    assert_eq!(h.open(), 0, "nothing picked: Go live does nothing");
    h.send(ShareCommand::PickSource(SourceId("nope".into()))).await;
    let vm = h.send(ShareCommand::PickSource(SourceId("win1".into()))).await;
    assert!(vm.picker.unwrap().can_go_live);
    h.send(ShareCommand::SetShareRes(ShareRes::P720)).await;
    let vm = h.send(ShareCommand::GoLive).await;
    assert!(vm.picker.is_none());
    assert_eq!(
        vm.screen,
        Some(LiveShareVm {
            title: "win1 title".into(),
            sound: true,
            popped: false
        })
    );
    assert_eq!(h.open(), 1);

    let vm = h.send(ShareCommand::OpenPicker).await;
    assert!(vm.picker.is_none(), "while live the button is Stop sharing");
    let vm = h.send(ShareCommand::StopShare).await;
    assert!(vm.screen.is_none());
    assert_eq!(h.open(), 0);
    let vm = h.send(ShareCommand::OpenPicker).await;
    assert_eq!(vm.picker.unwrap().options.res, ShareRes::P720, "the choices are kept");
}

#[tokio::test]
async fn a_failed_start_keeps_the_picker_with_why() {
    let mut h = Harness::new();
    h.fake.script.lock().unwrap().fail.push_back(CaptureError::NotFound);
    h.send(ShareCommand::OpenPicker).await;
    h.send(ShareCommand::PickSource(SourceId("win1".into()))).await;
    let vm = h.send(ShareCommand::GoLive).await;
    let p = vm.picker.unwrap();
    assert_eq!(p.error.as_deref(), Some("Could not start sharing: it's gone."));
    assert!(p.can_go_live && !p.starting);
    assert!(vm.screen.is_none());
}

#[tokio::test]
async fn an_unsupported_backend_says_why() {
    let mut h = Harness::new();
    let why = CaptureError::Unsupported("screen share needs a GPU driver with a video processor".into());
    h.fake.script.lock().unwrap().fail.push_back(why);
    h.send(ShareCommand::OpenPicker).await;
    h.send(ShareCommand::PickSource(SourceId("win1".into()))).await;
    let vm = h.send(ShareCommand::GoLive).await;
    assert_eq!(
        vm.picker.unwrap().error.as_deref(),
        Some(
            "Could not start sharing: not available on this computer: screen share needs a GPU driver with a video processor."
        )
    );
}

#[tokio::test]
async fn an_unsupported_or_empty_list_says_so() {
    let mut h = Harness::new();
    h.fake.script.lock().unwrap().sources.clear();
    let vm = h.send(ShareCommand::OpenPicker).await;
    assert!(
        vm.picker
            .unwrap()
            .error
            .unwrap()
            .starts_with(if cfg!(target_os = "macos") {
                "Screen sharing is off"
            } else {
                "No screens or windows to share."
            })
    );
}

#[tokio::test]
async fn refused_sound_goes_live_without_it_and_says_where_to_allow_it() {
    let mut h = Harness::new();
    h.fake.script.lock().unwrap().sound = Some(CaptureError::PermissionDenied);
    h.send(ShareCommand::OpenPicker).await;
    h.send(ShareCommand::PickSource(SourceId("screen1".into()))).await;
    let vm = h.send(ShareCommand::GoLive).await;
    assert!(!vm.screen.unwrap().sound);
    assert!(vm.notice.unwrap().contains("Screen & System Audio Recording"));
    let vm = h.send(ShareCommand::PopOut(true)).await;
    assert!(vm.notice.is_none(), "a notice is told once");
}

#[tokio::test]
async fn pop_out_only_while_live_and_the_share_ending_puts_it_back() {
    let mut h = Harness::new();
    let vm = h.send(ShareCommand::PopOut(true)).await;
    assert!(vm.screen.is_none());
    h.send(ShareCommand::OpenPicker).await;
    h.send(ShareCommand::PickSource(SourceId("win1".into()))).await;
    h.send(ShareCommand::GoLive).await;
    let vm = h.send(ShareCommand::PopOut(true)).await;
    assert!(vm.screen.unwrap().popped);
    let vm = h.send(ShareCommand::PopOut(false)).await;
    assert!(!vm.screen.unwrap().popped);
    h.send(ShareCommand::PopOut(true)).await;

    // the shared window closed: the share ends by itself
    drop(h.fake.script.lock().unwrap().ends.pop());
    let vm = h.settle().await;
    assert!(vm.screen.is_none());
    h.send(ShareCommand::OpenPicker).await;
    h.send(ShareCommand::PickSource(SourceId("win1".into()))).await;
    let vm = h.send(ShareCommand::GoLive).await;
    assert!(!vm.screen.unwrap().popped, "a new share starts docked");
}

#[tokio::test]
async fn a_share_still_starting_when_voice_ends_is_stopped() {
    let mut h = Harness::new();
    h.send(ShareCommand::OpenPicker).await;
    h.send(ShareCommand::PickSource(SourceId("win1".into()))).await;
    let (release, gate) = oneshot::channel();
    h.fake.script.lock().unwrap().gate = Some(gate);
    let vm = h.send(ShareCommand::GoLive).await;
    assert!(vm.picker.unwrap().starting);
    let vm = h.send(ShareCommand::GoLive).await;
    assert!(vm.picker.unwrap().starting, "still the first start");
    h.core.commands.send(ShareCommand::LeftVoice).unwrap();
    release.send(()).unwrap();
    let vm = h.settle().await;
    assert!(vm.screen.is_none() && vm.picker.is_none());
    assert_eq!(h.open(), 0, "the late share was stopped");
    assert_eq!(h.fake.script.lock().unwrap().started, ["win1"], "one start, not two");
}

#[tokio::test]
async fn the_camera_dialog_previews_one_camera_at_a_time_and_turn_on_sends_it() {
    let mut h = Harness::new();
    let vm = h.send(ShareCommand::OpenCamera).await;
    let d = vm.camera_dialog.unwrap();
    assert_eq!(d.cameras.len(), 2);
    assert_eq!(d.selected, Some(CameraId("a".into())));
    assert_eq!(d.res, CameraRes::P720);
    assert!(d.open && d.can_turn_on);

    h.send(ShareCommand::PickCamera(CameraId("b".into()))).await;
    h.send(ShareCommand::SetCameraRes(CameraRes::P1080)).await;
    h.send(ShareCommand::PickCamera(CameraId("a".into()))).await;
    let vm = h.send(ShareCommand::PickCamera(CameraId("b".into()))).await;
    assert_eq!(h.fake.most.load(Ordering::SeqCst), 1, "never two cameras open at once");
    assert_eq!(h.open(), 1);
    assert_eq!(vm.camera_dialog.unwrap().res, CameraRes::P1080);

    let vm = h.send(ShareCommand::TurnOnCamera).await;
    assert!(vm.camera_dialog.is_none());
    assert_eq!(vm.camera.unwrap().camera.id, CameraId("b".into()));
    assert_eq!(h.open(), 1, "the preview's camera is the one sent");
    assert_eq!(
        h.fake.script.lock().unwrap().started.len(),
        5,
        "turning on opens nothing more"
    );

    // screen share alongside
    h.send(ShareCommand::OpenPicker).await;
    h.send(ShareCommand::PickSource(SourceId("win1".into()))).await;
    let vm = h.send(ShareCommand::GoLive).await;
    assert!(vm.screen.is_some() && vm.camera.is_some());

    let vm = h.send(ShareCommand::StopCamera).await;
    assert!(vm.camera.is_none() && vm.screen.is_some());
    let vm = h.send(ShareCommand::OpenCamera).await;
    let d = vm.camera_dialog.unwrap();
    assert_eq!(d.selected, Some(CameraId("b".into())), "the last camera again");
    assert_eq!(d.res, CameraRes::P1080);
    let vm = h.send(ShareCommand::CloseCamera).await;
    assert!(vm.camera_dialog.is_none());
    assert_eq!(h.open(), 1, "only the share: closing the dialog closed its camera");
}

#[tokio::test]
async fn camera_problems_in_todays_words() {
    let mut h = Harness::new();
    h.fake.script.lock().unwrap().fail.push_back(CaptureError::Busy);
    let d = h.send(ShareCommand::OpenCamera).await.camera_dialog.unwrap();
    assert_eq!(
        d.error.as_deref(),
        Some("The camera is busy in another app, or turned off.")
    );
    assert!(!d.can_turn_on);
    let vm = h.send(ShareCommand::TurnOnCamera).await;
    assert!(vm.camera.is_none());
    h.send(ShareCommand::CloseCamera).await;

    h.fake.script.lock().unwrap().cameras.clear();
    let d = h.send(ShareCommand::OpenCamera).await.camera_dialog.unwrap();
    assert_eq!(d.error.as_deref(), Some("No camera found."));
}

#[tokio::test]
async fn flip_switches_cameras_and_a_failed_switch_goes_back() {
    let mut h = Harness::new();
    h.send(ShareCommand::OpenCamera).await;
    let vm = h.send(ShareCommand::TurnOnCamera).await;
    assert!(vm.camera.unwrap().can_flip);
    let vm = h.send(ShareCommand::FlipCamera).await;
    assert_eq!(vm.camera.unwrap().camera.id, CameraId("b".into()));
    assert_eq!(h.open(), 1);

    h.fake.script.lock().unwrap().fail.push_back(CaptureError::Busy);
    let vm = h.send(ShareCommand::FlipCamera).await;
    assert_eq!(
        vm.camera.unwrap().camera.id,
        CameraId("b".into()),
        "back on the camera before"
    );
    assert!(vm.notice.unwrap().starts_with("Couldn't switch to a cam"));
    assert_eq!(h.open(), 1);
    assert_eq!(h.fake.most.load(Ordering::SeqCst), 1);
    assert_eq!(h.fake.script.lock().unwrap().started, ["a", "b", "a", "b"]);

    // unplugged
    drop(h.fake.script.lock().unwrap().ends.pop());
    let vm = h.settle().await;
    assert!(vm.camera.is_none());
    assert_eq!(vm.notice.as_deref(), Some("Your camera stopped."));

    // a share ending later doesn't tell it again
    h.send(ShareCommand::OpenPicker).await;
    h.send(ShareCommand::PickSource(SourceId("win1".into()))).await;
    h.send(ShareCommand::GoLive).await;
    drop(h.fake.script.lock().unwrap().ends.pop());
    let vm = h.settle().await;
    assert!(vm.screen.is_none());
    assert_eq!(vm.notice, None);
}

#[tokio::test]
async fn leaving_voice_stops_the_share_and_the_camera() {
    let mut h = Harness::new();
    h.send(ShareCommand::OpenCamera).await;
    h.send(ShareCommand::TurnOnCamera).await;
    h.send(ShareCommand::OpenPicker).await;
    h.send(ShareCommand::PickSource(SourceId("screen1".into()))).await;
    h.send(ShareCommand::GoLive).await;
    h.send(ShareCommand::OpenCamera).await;
    assert_eq!(h.open(), 2);
    let vm = h.send(ShareCommand::LeftVoice).await;
    assert_eq!(
        vm,
        ShareVm {
            revision: vm.revision,
            ..ShareVm::default()
        }
    );
    assert_eq!(h.open(), 0);
}

#[tokio::test]
async fn a_refused_screen_permission_offers_its_settings_once() {
    let mut h = Harness::new();
    h.fake
        .script
        .lock()
        .unwrap()
        .fail
        .push_back(CaptureError::PermissionDenied);
    h.send(ShareCommand::OpenPicker).await;
    h.send(ShareCommand::PickSource(SourceId("win1".into()))).await;
    let vm = h.send(ShareCommand::GoLive).await;
    let p = vm.picker.expect("the picker stays open with the reason");
    assert_eq!(p.allow, Some(Allow::Screen));
    assert!(
        p.error
            .unwrap()
            .starts_with("Screen sharing is off for Ping Floyd Next.")
    );
    assert!(p.can_go_live && !p.starting);
    // the next attempt asks again, and is told again only if it fails again
    let vm = h.send(ShareCommand::GoLive).await;
    assert!(vm.screen.is_some() && vm.picker.is_none());
}

#[tokio::test]
async fn a_refused_camera_permission_offers_its_settings() {
    let mut h = Harness::new();
    h.fake
        .script
        .lock()
        .unwrap()
        .fail
        .push_back(CaptureError::PermissionDenied);
    let vm = h.send(ShareCommand::OpenCamera).await;
    let d = vm.camera_dialog.unwrap();
    assert_eq!(d.allow, Some(Allow::Camera));
    assert!(d.error.unwrap().starts_with("Camera"));
}
