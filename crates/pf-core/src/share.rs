//! Screen share and camera (#1002): the share picker, the camera dialog and what's live, as one view model.
//!
//! The platform's [`Capture`] lists and opens screens, windows and cameras (pf-capture on desktop). The share task owns
//! the state and runs one command at a time: a camera never opens twice at once (a Logitech BRIO timed out), one that
//! hangs or sends nothing holds nothing else up (#1595), and a share still starting when voice ends is stopped as soon as it starts (CHANGELOG 0.5.7). Sending into the call is the calls'
//! (#994): they read what's live from the platform's handles, not from here.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot, watch};

use crate::MaybeSend;
use crate::platform::BoxFuture;

/// A screen or window's id, as the platform made it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SourceId(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Screen,
    Window,
}

/// A small preview of a source: BGRA8, rows tightly packed (`width * 4` bytes each).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thumb {
    pub width: u32,
    pub height: u32,
    pub bgra: Arc<[u8]>,
}

/// One card in the share picker.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceVm {
    pub id: SourceId,
    pub kind: SourceKind,
    /// The window's title, or the display's name.
    pub title: String,
    /// The owning app's name; empty for a screen.
    pub app: String,
    pub thumb: Option<Thumb>,
}

/// A camera's id, as the platform made it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CameraId(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraDevice {
    pub id: CameraId,
    pub name: String,
}

/// The share's size cap, today's choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShareRes {
    P720,
    #[default]
    P1080,
    P1440,
    /// The source's own size.
    Source,
}

/// The share's frame-rate cap, today's choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShareFps {
    F15,
    F30,
    #[default]
    F60,
}

/// The camera's size cap, today's choices (it is sent at up to 30 fps).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CameraRes {
    P480,
    #[default]
    P720,
    P1080,
}

impl ShareRes {
    pub const ALL: [Self; 4] = [Self::P720, Self::P1080, Self::P1440, Self::Source];
    pub fn label(self) -> &'static str {
        match self {
            Self::P720 => "720p",
            Self::P1080 => "1080p",
            Self::P1440 => "1440p",
            Self::Source => "Source",
        }
    }
}

impl ShareFps {
    pub const ALL: [Self; 3] = [Self::F15, Self::F30, Self::F60];
    pub fn label(self) -> &'static str {
        match self {
            Self::F15 => "15 fps",
            Self::F30 => "30 fps",
            Self::F60 => "60 fps",
        }
    }
}

impl CameraRes {
    pub const ALL: [Self; 3] = [Self::P480, Self::P720, Self::P1080];
    pub fn label(self) -> &'static str {
        match self {
            Self::P480 => "480p",
            Self::P720 => "720p",
            Self::P1080 => "1080p",
        }
    }
}

/// The picker's choices; kept for the next share in this run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShareOptions {
    pub res: ShareRes,
    pub fps: ShareFps,
    /// Include computer sound (on by default).
    pub sound: bool,
}

impl Default for ShareOptions {
    fn default() -> Self {
        Self {
            res: ShareRes::default(),
            fps: ShareFps::default(),
            sound: true,
        }
    }
}

/// Why a capture didn't start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureError {
    /// Not on this computer, and why (the backend's words: "screen sharing needs macOS 14").
    Unsupported(String),
    /// The OS refused (macOS privacy settings).
    PermissionDenied,
    /// The screen, window or camera is gone.
    NotFound,
    /// The camera is in use.
    Busy,
    /// The OS said something else.
    Failed(String),
}

/// A capture that started. `ended` resolves when it stops by itself (its window closed, the camera unplugged).
pub struct Started<L> {
    pub live: L,
    pub ended: oneshot::Receiver<()>,
    /// Marked changed by each picture of a camera (a share says nothing: a still screen sends none).
    pub pictures: watch::Receiver<()>,
}

/// Screens, windows and cameras, from the platform (ADR-021). Tests use a fake.
pub trait Capture: MaybeSend + 'static {
    /// Keeps a capture running; dropping it stops it.
    type Live: MaybeSend + 'static;
    /// The screens and windows that can be shared, screens first.
    fn sources(&mut self) -> impl Future<Output = Result<Vec<SourceVm>, CaptureError>> + MaybeSend;
    /// Shares `source`, with its sound when `opts.sound`. The sound failing alone doesn't stop the share: it comes back
    /// as the second value.
    fn start_share(
        &mut self,
        source: &SourceId,
        opts: ShareOptions,
    ) -> impl Future<Output = Result<(Started<Self::Live>, Option<CaptureError>), CaptureError>> + MaybeSend;
    /// The cameras plugged in.
    fn cameras(&mut self) -> impl Future<Output = Result<Vec<CameraDevice>, CaptureError>> + MaybeSend;
    /// Opens a camera, once the one before has closed; the task never asks while it keeps another. Dropping the future
    /// gives the camera up, also one that hangs while it opens. It feeds your own preview only: the calls get nothing of
    /// it until `send_camera`.
    fn start_camera(
        &mut self,
        id: &CameraId,
        res: CameraRes,
    ) -> impl Future<Output = Result<Started<Self::Live>, CaptureError>> + MaybeSend + use<Self>;
    /// Puts an open camera into the calls, for friends to see (#1612).
    fn send_camera(&mut self, camera: &mut Self::Live);
}

/// An OS permission whose notice carries an "Open settings" button (macOS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Allow {
    Camera,
    Screen,
}

/// The share picker (Share screen).
#[derive(Debug, Clone, PartialEq)]
pub struct PickerVm {
    /// `None` while the list loads.
    pub sources: Option<Vec<SourceVm>>,
    pub selected: Option<SourceId>,
    pub options: ShareOptions,
    /// Go live was pressed and the share is starting.
    pub starting: bool,
    pub can_go_live: bool,
    pub error: Option<String>,
    /// `error` is a missing permission: offer the button that opens its settings.
    pub allow: Option<Allow>,
}

/// The camera dialog (Camera). Its preview is the camera Turn on sends, so the camera opens once. Until Turn on the
/// picture is yours alone.
#[derive(Debug, Clone, PartialEq)]
pub struct CameraDialogVm {
    pub cameras: Vec<CameraDevice>,
    pub selected: Option<CameraId>,
    pub res: CameraRes,
    /// The preview's camera is open; until its first frame the UI says "Starting camera…".
    pub open: bool,
    /// It has sent no picture for 10 s (`error` says so); a late one clears it.
    pub stuck: bool,
    pub can_turn_on: bool,
    /// Shown with Try again (`OpenCamera`), unless `allow` has its own button.
    pub error: Option<String>,
    /// As on the picker.
    pub allow: Option<Allow>,
}

/// Your share while it's live.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveShareVm {
    pub title: String,
    /// Its sound is going too.
    pub sound: bool,
    /// In its own window.
    pub popped: bool,
}

/// Your camera while it's live.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveCameraVm {
    pub camera: CameraDevice,
    /// There is another camera to switch to.
    pub can_flip: bool,
}

/// Screen share and camera, as the call's controls draw them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ShareVm {
    pub revision: u64,
    pub picker: Option<PickerVm>,
    pub camera_dialog: Option<CameraDialogVm>,
    pub screen: Option<LiveShareVm>,
    pub camera: Option<LiveCameraVm>,
    /// Something to tell once (a toast); cleared by the next command.
    pub notice: Option<String>,
}

/// What the UI asks of screen share and camera.
#[derive(Debug, Clone, PartialEq)]
pub enum ShareCommand {
    /// Share screen: open the picker and list what can be shared.
    OpenPicker,
    PickSource(SourceId),
    SetShareRes(ShareRes),
    SetShareFps(ShareFps),
    SetShareSound(bool),
    GoLive,
    ClosePicker,
    StopShare,
    /// Your share in its own window, or back.
    PopOut(bool),
    /// Camera: open the dialog and its preview; in the dialog, look for the cameras again and open the picked one.
    OpenCamera,
    PickCamera(CameraId),
    SetCameraRes(CameraRes),
    TurnOnCamera,
    CloseCamera,
    StopCamera,
    /// Switch to the next camera, keeping it live; a failed switch goes back to the one before.
    FlipCamera,
    /// We're out of voice: stop the share and the camera, and close their dialogs.
    LeftVoice,
}

/// The share task's handle: commands in, the view model out.
pub struct ShareCore {
    pub commands: mpsc::UnboundedSender<ShareCommand>,
    pub vm: watch::Receiver<ShareVm>,
}

/// Makes the share task. Spawn the future on the runtime; it ends when `ShareCore.commands` is dropped.
pub fn spawn_share<C: Capture>(capture: C) -> (ShareCore, impl Future<Output = ()> + MaybeSend) {
    let (commands, rx) = mpsc::unbounded_channel();
    let (out, vm) = watch::channel(ShareVm::default());
    let task = Task {
        capture,
        out,
        vm: ShareVm::default(),
        screen: None,
        cam: None,
        opening: None,
        quiet: 0,
        options: ShareOptions::default(),
        last_camera: None,
        camera_res: CameraRes::default(),
    };
    (ShareCore { commands, vm }, task.run(rx))
}

enum Step<L> {
    Command(Option<ShareCommand>),
    ScreenEnded,
    CameraEnded,
    CameraOpened(Result<Started<L>, CaptureError>),
    /// A second with a camera open or opening.
    Tick,
}

/// Waits for a running capture to end by itself; never, when there's none.
async fn ended<L>(r: &mut Option<Started<L>>) {
    match r {
        Some(r) => {
            let _ = (&mut r.ended).await;
        }
        None => std::future::pending().await,
    }
}

/// Waits for the camera being opened; never, when there's none.
async fn opened<L>(o: &mut Option<Opening<L>>) -> Result<Started<L>, CaptureError> {
    match o {
        Some(o) => (&mut o.camera).await,
        None => std::future::pending().await,
    }
}

/// A camera that opens but sends no picture for this many seconds is stuck (some webcams are until they're plugged in
/// again; a BRIO takes a few seconds to start).
const STUCK: u32 = 10;
const STUCK_WORDS: &str = "Your camera isn't sending a picture. Unplug it, plug it back in, then try again.";
const LIVE_STUCK_WORDS: &str =
    "Your camera stopped sending a picture, so it's off. Unplug it, plug it back in, then turn it on again.";

/// A camera on its way.
struct Opening<L> {
    camera: BoxFuture<Result<Started<L>, CaptureError>>,
    what: What,
}

/// What an opening camera is for.
enum What {
    /// The dialog's preview.
    Preview,
    /// The one to switch the live camera to.
    Flip(LiveCameraVm),
    /// The live camera again, after a switch that failed: the notice then, and why it failed.
    Back { notice: String, why: String },
}

struct Task<C: Capture> {
    capture: C,
    out: watch::Sender<ShareVm>,
    vm: ShareVm,
    screen: Option<Started<C::Live>>,
    /// The one open camera: the dialog's preview, or the live camera.
    cam: Option<Started<C::Live>>,
    /// `cam` is `None` meanwhile.
    opening: Option<Opening<C::Live>>,
    /// Seconds since the camera was asked for or sent its last picture.
    quiet: u32,
    options: ShareOptions,
    // shortcut: kept for this run only; save them with the settings (#997) so a launch remembers the camera.
    last_camera: Option<CameraId>,
    camera_res: CameraRes,
}

impl<C: Capture> Task<C> {
    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<ShareCommand>) {
        // counted, not read off a clock: a computer that slept didn't wait for its camera
        let mut second = tokio::time::interval(Duration::from_secs(1));
        second.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let on = self.cam.is_some() || self.opening.is_some();
            let step = tokio::select! {
                c = rx.recv() => Step::Command(c),
                () = ended(&mut self.screen) => Step::ScreenEnded,
                () = ended(&mut self.cam) => Step::CameraEnded,
                o = opened(&mut self.opening) => Step::CameraOpened(o),
                _ = second.tick(), if on => Step::Tick,
            };
            if matches!(step, Step::Tick) {
                if self.tick() {
                    self.publish();
                }
                continue;
            }
            self.vm.notice = None; // told once
            match step {
                Step::Command(None) => break,
                Step::Command(Some(c)) => self.apply(c).await,
                Step::ScreenEnded => {
                    self.screen = None;
                    self.vm.screen = None;
                }
                Step::CameraEnded => self.camera_ended(),
                Step::CameraOpened(o) => self.camera_opened(o),
                Step::Tick => {}
            }
            self.publish();
        }
    }

    fn publish(&mut self) {
        self.vm.revision += 1;
        self.out.send_replace(self.vm.clone());
    }

    async fn apply(&mut self, c: ShareCommand) {
        match c {
            ShareCommand::OpenPicker => self.open_picker().await,
            ShareCommand::PickSource(id) => {
                if let Some(p) = &mut self.vm.picker
                    && p.sources.iter().flatten().any(|s| s.id == id)
                {
                    p.selected = Some(id);
                    p.can_go_live = !p.starting;
                }
            }
            ShareCommand::SetShareRes(res) => self.set_options(|o| o.res = res),
            ShareCommand::SetShareFps(fps) => self.set_options(|o| o.fps = fps),
            ShareCommand::SetShareSound(sound) => self.set_options(|o| o.sound = sound),
            ShareCommand::GoLive => self.go_live().await,
            ShareCommand::ClosePicker => self.vm.picker = None,
            ShareCommand::StopShare => {
                self.screen = None;
                self.vm.screen = None;
            }
            ShareCommand::PopOut(popped) => {
                if let Some(s) = &mut self.vm.screen {
                    s.popped = popped;
                }
            }
            ShareCommand::OpenCamera => self.open_camera().await,
            ShareCommand::PickCamera(id) => {
                if let Some(d) = &mut self.vm.camera_dialog
                    && d.selected.as_ref() != Some(&id)
                    && d.cameras.iter().any(|c| c.id == id)
                {
                    d.selected = Some(id);
                    self.open_preview();
                }
            }
            ShareCommand::SetCameraRes(res) => {
                if let Some(d) = &mut self.vm.camera_dialog
                    && d.res != res
                {
                    d.res = res;
                    self.camera_res = res;
                    self.open_preview();
                }
            }
            ShareCommand::TurnOnCamera => self.turn_on_camera(),
            ShareCommand::CloseCamera => {
                if self.vm.camera_dialog.take().is_some() && self.vm.camera.is_none() {
                    self.close_camera();
                }
            }
            ShareCommand::StopCamera => {
                self.close_camera();
                self.vm.camera = None;
            }
            ShareCommand::FlipCamera => self.flip_camera().await,
            ShareCommand::LeftVoice => {
                self.screen = None;
                self.close_camera();
                self.vm.picker = None;
                self.vm.screen = None;
                self.vm.camera_dialog = None;
                self.vm.camera = None;
            }
        }
    }

    fn set_options(&mut self, f: impl FnOnce(&mut ShareOptions)) {
        if let Some(p) = &mut self.vm.picker {
            f(&mut p.options);
            self.options = p.options;
        }
    }

    async fn open_picker(&mut self) {
        if self.vm.screen.is_some() {
            return; // the button is Stop sharing then
        }
        self.vm.picker = Some(PickerVm {
            sources: None,
            selected: None,
            options: self.options,
            starting: false,
            can_go_live: false,
            error: None,
            allow: None,
        });
        self.publish();
        let listed = self.capture.sources().await;
        let Some(p) = &mut self.vm.picker else { return };
        match listed {
            Ok(sources) => {
                if sources.is_empty() {
                    // macOS answers a refused permission with nothing to share
                    (p.error, p.allow) = if cfg!(target_os = "macos") {
                        screen_notice(&CaptureError::PermissionDenied, "")
                    } else {
                        (Some("No screens or windows to share.".into()), None)
                    };
                }
                p.sources = Some(sources);
            }
            Err(e) => {
                p.sources = Some(Vec::new());
                (p.error, p.allow) = match e {
                    CaptureError::Unsupported(why) => (
                        Some(format!("Screen share isn't available on this computer: {why}.")),
                        None,
                    ),
                    e => screen_notice(&e, "Could not list screens"),
                };
            }
        }
    }

    async fn go_live(&mut self) {
        let Some(p) = &mut self.vm.picker else { return };
        let (Some(id), false) = (p.selected.clone(), p.starting) else {
            return;
        };
        p.starting = true; // a second press would start a second share that Stop never ends
        p.can_go_live = false;
        p.error = None;
        p.allow = None;
        let opts = p.options;
        let title = p
            .sources
            .iter()
            .flatten()
            .find(|s| s.id == id)
            .map_or_else(String::new, |s| s.title.clone());
        self.publish();
        match self.capture.start_share(&id, opts).await {
            Ok((started, sound_error)) => {
                self.screen = Some(started);
                self.vm.picker = None;
                self.vm.screen = Some(LiveShareVm {
                    title,
                    sound: opts.sound && sound_error.is_none(),
                    popped: false,
                });
                self.vm.notice = sound_error.filter(|_| opts.sound).map(|e| match e {
                    CaptureError::PermissionDenied => "macOS didn't let Ping Floyd Next record your computer's sound. \
                                                       Allow it in System Settings → Privacy & Security → Screen & \
                                                       System Audio Recording, then share again."
                        .into(),
                    e => format!(
                        "Your computer's sound isn't shared ({}): only the screen is live.",
                        error_text(&e)
                    ),
                });
            }
            Err(e) => {
                if let Some(p) = &mut self.vm.picker {
                    p.starting = false;
                    p.can_go_live = true;
                    (p.error, p.allow) = screen_notice(&e, "Could not start sharing");
                }
            }
        }
    }

    async fn open_camera(&mut self) {
        if self.vm.camera.is_some() {
            return; // the button is Stop camera then
        }
        self.close_camera();
        let picked = self.vm.camera_dialog.take().and_then(|d| d.selected);
        self.vm.camera_dialog = Some(CameraDialogVm {
            cameras: Vec::new(),
            selected: None,
            res: self.camera_res,
            open: false,
            stuck: false,
            can_turn_on: false,
            error: None,
            allow: None,
        });
        self.publish();
        let listed = self.capture.cameras().await;
        let Some(d) = &mut self.vm.camera_dialog else { return };
        match listed {
            Ok(cameras) if cameras.is_empty() => (d.error, d.allow) = camera_notice(&CaptureError::NotFound),
            Ok(cameras) => {
                let last = [&picked, &self.last_camera]
                    .into_iter()
                    .flatten()
                    .find(|l| cameras.iter().any(|c| c.id == **l));
                d.selected = last.or(cameras.first().map(|c| &c.id)).cloned();
                d.cameras = cameras;
                self.open_preview();
            }
            Err(e) => (d.error, d.allow) = camera_notice(&e),
        }
    }

    /// Lets the camera go, open or still opening.
    fn close_camera(&mut self) {
        self.cam = None;
        self.opening = None;
    }

    /// Opens a camera, closing the one before first: phones and some webcams can't open a second.
    fn start(&mut self, id: &CameraId, res: CameraRes, what: What) {
        self.close_camera();
        self.quiet = 0;
        let camera = Box::pin(self.capture.start_camera(id, res));
        self.opening = Some(Opening { camera, what });
    }

    /// Opens the dialog's selected camera.
    fn open_preview(&mut self) {
        let Some(d) = &mut self.vm.camera_dialog else { return };
        let Some(id) = d.selected.clone() else { return };
        d.open = false;
        d.stuck = false;
        d.can_turn_on = false;
        d.error = None;
        d.allow = None;
        let res = d.res;
        self.start(&id, res, What::Preview);
    }

    fn camera_opened(&mut self, opened: Result<Started<C::Live>, CaptureError>) {
        let Some(Opening { what, .. }) = self.opening.take() else {
            return;
        };
        match (what, opened) {
            (What::Preview, Ok(started)) => {
                let Some(d) = &mut self.vm.camera_dialog else { return };
                self.cam = Some(started);
                d.open = true;
                d.can_turn_on = !d.stuck;
            }
            (What::Preview, Err(e)) => {
                let Some(d) = &mut self.vm.camera_dialog else { return };
                d.stuck = false;
                (d.error, d.allow) = camera_notice(&e);
            }
            (What::Flip(next), Ok(started)) => {
                self.cam = Some(started);
                self.send_camera();
                self.last_camera = Some(next.camera.id.clone());
                self.vm.camera = Some(next);
            }
            (What::Flip(next), Err(e)) => {
                let Some(now) = self.vm.camera.as_ref().map(|c| c.camera.id.clone()) else {
                    return;
                };
                let why = camera_error(&e);
                let notice = format!("Couldn't switch to {}: {why}", next.camera.name);
                self.start(&now, self.camera_res, What::Back { notice, why });
            }
            (What::Back { notice, .. }, Ok(started)) => {
                self.cam = Some(started);
                self.send_camera();
                self.vm.notice = Some(notice);
            }
            (What::Back { why, .. }, Err(_)) => {
                self.vm.camera = None;
                self.vm.notice = Some(why);
            }
        }
    }

    /// A second of the camera; true if there's something to tell.
    fn tick(&mut self) -> bool {
        let pictures = self.cam.as_mut().map(|c| &mut c.pictures);
        if let Some(p) = pictures.filter(|p| p.has_changed().unwrap_or(false)) {
            p.mark_unchanged();
            self.quiet = 0;
            let Some(d) = self.vm.camera_dialog.as_mut().filter(|d| d.stuck) else {
                return false;
            };
            d.stuck = false;
            d.can_turn_on = true;
            d.error = None;
            return true;
        }
        self.quiet += 1;
        if self.quiet != STUCK {
            return false;
        }
        if let Some(d) = &mut self.vm.camera_dialog {
            // it stays open: a slow one may still come
            d.stuck = true;
            d.can_turn_on = false;
            d.error = Some(STUCK_WORDS.into());
        } else {
            // off, so friends don't keep its last picture
            self.close_camera();
            self.vm.camera = None;
            self.vm.notice = Some(LIVE_STUCK_WORDS.into());
        }
        true
    }

    fn turn_on_camera(&mut self) {
        let Some(d) = &self.vm.camera_dialog else { return };
        let Some(camera) = d.cameras.iter().find(|c| Some(&c.id) == d.selected.as_ref()) else {
            return;
        };
        if !d.can_turn_on || self.cam.is_none() {
            return;
        }
        self.last_camera = Some(camera.id.clone());
        self.vm.camera = Some(LiveCameraVm {
            camera: camera.clone(),
            can_flip: d.cameras.len() > 1,
        });
        self.vm.camera_dialog = None;
        self.send_camera();
    }

    /// Friends see the open camera from here on. Only a live one: the dialog's preview never gets here (#1612).
    fn send_camera(&mut self) {
        if let Some(c) = &mut self.cam {
            self.capture.send_camera(&mut c.live);
        }
    }

    async fn flip_camera(&mut self) {
        let Some(live) = &self.vm.camera else { return };
        if self.opening.is_some() {
            return; // still switching
        }
        let now = live.camera.id.clone();
        let Ok(cameras) = self.capture.cameras().await else {
            return;
        };
        let at = cameras.iter().position(|c| c.id == now);
        let Some(next) = at
            .map_or(cameras.first(), |i| cameras.get((i + 1) % cameras.len()))
            .cloned()
        else {
            return;
        };
        if next.id == now {
            return;
        }
        let id = next.id.clone();
        let next = LiveCameraVm {
            camera: next,
            can_flip: cameras.len() > 1,
        };
        self.start(&id, self.camera_res, What::Flip(next));
    }

    fn camera_ended(&mut self) {
        self.cam = None;
        if let Some(d) = &mut self.vm.camera_dialog {
            d.open = false;
            d.stuck = false;
            d.can_turn_on = false;
            d.error = Some("The camera stopped. Is it still plugged in?".into());
            d.allow = None;
        }
        if self.vm.camera.take().is_some() {
            self.vm.notice = Some("Your camera stopped.".into());
        }
    }
}

fn error_text(e: &CaptureError) -> String {
    match e {
        CaptureError::Unsupported(why) => format!("not available on this computer: {why}"),
        CaptureError::PermissionDenied => "permission denied".into(),
        CaptureError::NotFound => "it's gone".into(),
        CaptureError::Busy => "it's busy".into(),
        CaptureError::Failed(s) => s.clone(),
    }
}

/// A screen share that couldn't list or start: the words, and the settings button when macOS refused. `what` leads a
/// plain failure ("Could not start sharing: it's gone.").
fn screen_notice(e: &CaptureError, what: &str) -> (Option<String>, Option<Allow>) {
    if matches!(e, CaptureError::PermissionDenied) {
        let words = if cfg!(target_os = "macos") {
            "Screen sharing is off for Ping Floyd Next. Turn it on in System Settings › Privacy & Security › Screen & \
             System Audio Recording, then reopen the app."
        } else {
            "Screen sharing is off for Ping Floyd Next. Allow it in your system's privacy settings."
        };
        return (Some(words.into()), Some(Allow::Screen));
    }
    (Some(format!("{what}: {}.", error_text(e))), None)
}

/// A camera that wouldn't open: the words, and the settings button when it's the permission.
fn camera_notice(e: &CaptureError) -> (Option<String>, Option<Allow>) {
    (
        Some(camera_error(e)),
        matches!(e, CaptureError::PermissionDenied).then_some(Allow::Camera),
    )
}

/// Today's camera messages (camera.ts `cameraError`).
fn camera_error(e: &CaptureError) -> String {
    match e {
        CaptureError::PermissionDenied => if cfg!(target_os = "macos") {
            "Camera is off for Ping Floyd Next in macOS. Turn it on in System Settings › Privacy & Security › Camera."
        } else {
            "Camera access is off. Allow Ping Floyd Next in your system's privacy settings for the camera."
        }
        .into(),
        CaptureError::NotFound => "No camera found.".into(),
        CaptureError::Busy => "The camera is busy in another app, or turned off.".into(),
        CaptureError::Unsupported(why) => format!("Camera isn't available on this computer: {why}."),
        CaptureError::Failed(s) => format!("Could not open the camera: {s}"),
    }
}

#[cfg(test)]
#[path = "share_tests.rs"]
mod tests;
