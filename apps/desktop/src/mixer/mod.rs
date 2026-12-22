//! The mixer in its own window (#957): strips side by side in a lane that scrolls sideways, To call (the master)
//! on the right, meters at 30 Hz. It draws `pf-core`'s `MixerVm` and sends `MixerCommand`s; it decides nothing.
pub(crate) use crate::widgets::lamp::{lamp, lamp_look};
mod daw;
pub mod engine;
mod friends;
mod fx_install;
pub(crate) mod knob;
pub(crate) mod look;
pub(crate) mod meter;
mod pick;
pub mod racks;
mod saved;
mod scenes;
mod song;
pub(crate) use song::plays_for_picker;
mod strip;

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::Focusable as _;
use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext as _, Bounds, ClickEvent, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    Role, SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, WindowBounds, WindowHandle,
    WindowOptions, div, point, px, rgb, size,
};
use pf_core::{AddGuess, MixerCommand, MixerVm, SlotAt, StripId};
use pf_proto::MemberId;
use tokio::sync::{mpsc, watch};

use self::engine::Engine;
use self::meter::Meter;
pub use self::saved::FileStorage;
use crate::palette::{AMBER, GREEN, RED, pal};
use crate::views::ears::Track;
use crate::views::{
    ChannelNext, ChannelPrev, FocusNext, FocusPrev, OpenSettings, OpenShortcuts, OpenSwitcher, Shell, UnreadNext,
    UnreadPrev, ZoomIn, ZoomOut, ZoomReset,
};
use crate::widgets::a11y::{Announcer, FocusRule, disclosure, focus_ring};
use crate::widgets::icon;
use crate::widgets::picker::{Picked, Picker};
use crate::widgets::strip::readout_color;
use crate::widgets::{TextInput, fader, row_face};

/// The meters' rate (ADR-026).
const FRAME: Duration = Duration::from_millis(33);
/// Today's converter clip: the raw input at −0.1 dBFS or more, before the trim.
const CLIP_RAW: f32 = 0.988_553;
/// How long a strip's Trim slot says Clipping after the last one, and how often a screen reader hears it at most.
const CLIP_HOLD: Duration = Duration::from_secs(5);
/// The trimmed input peaking past this turns the Trim slot amber (today's).
const HOT_DB: f64 = -6.0;
/// What the trim's popover says while the interface clips (today's).
pub(crate) const CLIP_SAY: &str = "Your interface's input is clipping before the app: turn its gain knob down (or the mic level in your computer's sound settings).";

/// What opening the mixer needs: the mixer task's ends and the app's engine.
#[derive(Clone)]
pub struct MixerWiring {
    /// To the mixer's task.
    pub commands: mpsc::UnboundedSender<MixerCommand>,
    /// Its view model.
    pub vm: watch::Receiver<MixerVm>,
    /// The app's one engine.
    pub engine: Arc<Engine>,
    /// `--mute-audio`: the null device, and no plug-in scan.
    pub mute_audio: bool,
    /// Where the window's size and place are kept.
    pub saved: FileStorage,
    /// The room, for the Friends view.
    pub friends: FriendsLink,
}

pub use friends::{FriendsLink, carry_mute};

/// What the last redraw showed ([`MixerWindow::drawn`]).
#[derive(Default, PartialEq)]
pub(crate) struct Drawn {
    levels: Vec<i32>,
    warned: (usize, Vec<u32>),
    friends: usize,
    drops: u64,
    loss: Option<String>,
    backing: pf_engine::Backing,
}

/// What's open under a strip or a slot (one at a time, like a popover).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Open {
    /// The strip's settings: name, colour, trim, the gate.
    Settings(StripId),
    /// A filled slot's actions, for the keyboard and the ⋯.
    Actions(SlotAt),
    /// The plug-in picker for a slot.
    Picker(SlotAt),
}

/// A strip being dragged by its grip.
#[derive(Clone)]
pub(crate) struct DragStrip(pub StripId, pub SharedString, pub usize, pub u32);
/// A slot being dragged (Alt/Option at the drop copies it).
#[derive(Clone)]
pub(crate) struct DragSlot(pub SlotAt, pub SharedString);

/// What follows the pointer while dragging.
pub(crate) struct Ghost(pub(crate) SharedString, pub(crate) u32);

impl Render for Ghost {
    /// A strip lifted off the lane: its name plate in its colour, a deep shadow.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(crate::widgets::strip::WIDTH))
            .h(px(look::LAMP_H + 8.))
            .px_2()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .bg(rgb(look::mix(pal().panel, self.1, 0.35)))
            .border_1()
            .border_color(look::tint(self.1, 0.8))
            .shadow(vec![look::shadow(10., 24., 0.5, false)])
            .text_color(rgb(pal().text))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(self.0.clone())
    }
}

/// The mixer window's one view.
#[allow(clippy::struct_excessive_bools)] // independent switches of one window
pub struct MixerWindow {
    commands: mpsc::UnboundedSender<MixerCommand>,
    pub(crate) vm: MixerVm,
    engine: Arc<Engine>,
    pub(crate) meters: Vec<Meter>,
    pub(crate) inputs: Vec<f64>,
    /// When each strip's input last clipped (before its trim), and when that was last said.
    clips: std::collections::HashMap<StripId, Instant>,
    clip_said: Option<Instant>,
    /// When each strip's trimmed input last ran hot.
    hot: std::collections::HashMap<StripId, Instant>,
    /// The gain each strip's Auto level applies now, dB.
    pub(crate) auto_db: Vec<f32>,
    pub(crate) master: Meter,
    /// Protect's gain reduction this frame, dB (≤ 0).
    reduction: f32,
    drawn: Drawn,
    pub(crate) open: Option<Open>,
    pub(crate) adding: bool,
    /// Add app's chooser, while open: the running apps (empty while looking), or why there are none.
    apps: Option<Result<Vec<String>, String>>,
    pub(crate) name: Option<(StripId, Entity<TextInput>)>,
    /// The strip with plug-ins whose removal waits for a yes.
    pub(crate) removing: Option<StripId>,
    asked_focus: gpui::FocusHandle,
    /// Rescan is running.
    scanning: bool,
    /// Get free effects: what it's doing or how it ended, on the picker's button.
    fx_status: Option<String>,
    fx_busy: bool,
    /// The DAW found running (its name, where its output is set), for a DAW strip's steps.
    pub(crate) daw_app: Option<(&'static str, &'static str)>,
    /// The Friends view is shown (else Inputs).
    pub(crate) friends_view: bool,
    pub(crate) friends: friends::Friends,
    /// Each friend's voice and instrument meter.
    pub(crate) friend_meters: BTreeMap<(MemberId, Track), Meter>,
    pub(crate) link: FriendsLink,
    pub(crate) saved: FileStorage,
    /// The Scenes panel, when open.
    scenes: Option<scenes::Scenes>,
    /// Save a strip preset with its fader, pan, name and colour.
    pub(crate) looks: bool,
    /// The Low latency strip whose Reset was pressed once.
    pub(crate) resetting: Option<StripId>,
    device_said: Option<String>,
    /// What was last said for screen readers (a strip move, a clip).
    moved: Option<String>,
    /// The same words for the OS to speak.
    voice: Announcer,
    /// Popovers take the focus when they open and give it back when they close; Add input's chooser and the Scenes
    /// panel each have their own, as either can be open beside a popover.
    pub(crate) focus: FocusRule,
    pub(crate) adding_focus: FocusRule,
    scenes_focus: FocusRule,
    /// Where the focus rests when it is on no control, so the keys still reach the window.
    root: gpui::FocusHandle,
    /// What was open at the last draw.
    pub(crate) shown: Shown,
    /// Where the button of the open mic list or settings is, so only a press on it is kept from reaching it.
    pub(crate) opener_at: Rc<std::cell::Cell<Bounds<gpui::Pixels>>>,
    /// Each strip's device button and list (#1450), and the output's.
    pickers: std::collections::HashMap<StripId, gpui::Entity<Picker>>,
    out_picker: gpui::Entity<Picker>,
    /// When the engine last opened a device: what it drops while starting is not counted.
    opened: Instant,
    /// Add input's button: it isn't drawn while its chooser is, so its handle is kept here.
    add_focus: gpui::FocusHandle,
    /// How far the lane scrolls each frame while a dragged strip is at its edge.
    edge: f32,
    /// Dropouts the engine counted since the window opened, the engine's last raw count, and how many were
    /// acknowledged (a tap on the warning).
    drops: (u64, u64, u64),
    /// "What is Low latency?" is open.
    help_low: bool,
    /// The shell, so push-to-talk works while this window has the focus.
    pub(crate) ptt: Option<WeakEntity<crate::views::Shell>>,
    /// The call's packet-loss hint, read from the main window each frame.
    loss: Option<String>,
    /// The lane's scroll, so a drag at its edge can move it.
    lane: gpui::ScrollHandle,
    mute_audio: bool,
    /// The Song strip: the backing track.
    song: song::Song,
}

/// What's open: a popover, Add input's chooser, the Scenes panel.
pub(crate) type Shown = (Option<Open>, bool, bool);

/// The app's main window, for what is pressed or set here but lives there.
pub(crate) fn main_window(cx: &App) -> Option<WindowHandle<Shell>> {
    cx.windows().into_iter().find_map(|w| w.downcast::<Shell>())
}

/// An app shortcut pressed in this window runs in the main one, brought forward first when it opens something there.
pub(crate) fn to_main<A: gpui::Action + Clone>(raise: bool) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    move |a, _, cx| {
        if let Some(main) = main_window(cx) {
            let a = a.clone();
            let _ = main.update(cx, |_, window, cx| {
                if raise {
                    window.activate_window();
                }
                window.dispatch_action(Box::new(a), cx);
            });
        }
    }
}

/// A fader this tall still has 0, −12, −24 and −∞ clear of each other on the longest scale (+18).
const SHORTEST: f32 = 80.0;
/// How long a stream takes to start: a driver open usually misses a deadline, with nothing wrong.
const STARTING: std::time::Duration = std::time::Duration::from_millis(1500);
/// The longest: past it a tall window shows more slots.
const TALLEST: f32 = 2.0 * fader::FADER_H;
/// The key the window's last size and place are saved under.
const PLACE: &str = "mixerWindow";
/// The strips' rows need this much height with the faders at their shortest: a shorter window scrolls up and down.
const ROWS_MIN: f32 = 440.0;
/// The same for compact strips: their surface is short (640x440 shows it whole).
const ROWS_COMPACT: f32 = 270.0;

/// The window's last place: on which screen (its uuid), where on it, its size when not maximized, and maximized.
#[derive(serde::Serialize, serde::Deserialize)]
struct Place {
    display: String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    maximized: bool,
}

/// Where the window opens: its last size and place on the same screen, kept on that screen (smaller if it has to
/// be); centred on the main screen at that size when that screen is gone; else centred at 940 × 750.
fn place(saved: &FileStorage, cx: &App) -> (WindowBounds, Option<gpui::DisplayId>) {
    use pf_core::Storage as _;
    let first = size(px(940.), px(750.));
    let last = saved
        .get(PLACE)
        .and_then(|t| serde_json::from_str::<Place>(&t).ok())
        .filter(|p| [p.x, p.y, p.w, p.h].iter().all(|v| v.is_finite()) && p.w >= 300.0 && p.h >= 200.0);
    let Some(last) = last else {
        return (WindowBounds::Windowed(Bounds::centered(None, first, cx)), None);
    };
    let screen = cx
        .displays()
        .into_iter()
        .find(|d| d.uuid().is_ok_and(|u| u.to_string() == last.display));
    let (bounds, display) = match screen {
        Some(screen) => {
            // a screen's bounds start at 0, 0: the window's place is on its own screen
            let room = screen.bounds().size;
            let fit = size(px(last.w).min(room.width), px(last.h).min(room.height));
            let at = point(
                px(last.x).clamp(px(0.), room.width - fit.width),
                px(last.y).clamp(px(0.), room.height - fit.height),
            );
            (Bounds::new(at, fit), Some(screen.id()))
        }
        None => (Bounds::centered(None, size(px(last.w), px(last.h)), cx), None),
    };
    let bounds = if last.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    (bounds, display)
}

/// Opens the mixer's window: its own, drag it anywhere, resize it, back at its last size and place (parity "The
/// mixer opens in its own window").
pub fn open(w: MixerWiring, cx: &mut App) -> gpui::Task<anyhow::Result<WindowHandle<MixerWindow>>> {
    // the window holds the device open: choosing an input or Low latency opens it, closing the window closes it
    let _ = w.commands.send(MixerCommand::Shown);
    if !w.engine.list_devices() {
        let _ = w.commands.send(MixerCommand::Devices(Vec::new())); // no engine: nothing to run on
    }
    let (bounds, display_id) = place(&w.saved, cx);
    let opts = WindowOptions {
        window_bounds: Some(bounds),
        display_id,
        titlebar: Some(crate::widgets::title_bar::options("Mixer")),
        ..Default::default()
    };
    let commands = w.commands.clone();
    let opened = cx.open_window(opts, move |window, cx| cx.new(|cx| MixerWindow::new(w, window, cx)));
    cx.spawn(async move |_| {
        // no window, so nothing to close later: let the device go now
        opened.await.inspect_err(|_| {
            let _ = commands.send(MixerCommand::Closed);
        })
    })
}

impl MixerWindow {
    #[allow(clippy::too_many_lines)] // the window's wiring, one step after another
    fn new(w: MixerWiring, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut vm = w.vm;
        let first = vm.borrow_and_update().clone();
        // what is already wrong when the window opens is said too
        let mut device_said = None;
        let already = news(&MixerVm::default(), &first, &mut device_said);
        cx.spawn(async move |this, cx| {
            while vm.changed().await.is_ok() {
                let v = vm.borrow_and_update().clone();
                if this.update(cx, |m, cx| m.set_vm(v, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(FRAME).await;
                if this.update(cx, MixerWindow::tick).is_err() {
                    break;
                }
            }
        })
        .detach();
        // its size and place, for the next open (FileStorage writes once a drag settles)
        let saved = w.saved.clone();
        cx.observe_window_bounds(window, move |_, window, cx| {
            use pf_core::Storage as _;
            let wb = window.window_bounds();
            let b = wb.get_bounds(); // maximized or full screen: the size it goes back to
            let Some(display) = window.display(cx).and_then(|d| d.uuid().ok()) else {
                return;
            };
            let p = Place {
                display: display.to_string(),
                x: b.origin.x.into(),
                y: b.origin.y.into(),
                w: b.size.width.into(),
                h: b.size.height.into(),
                maximized: matches!(wb, WindowBounds::Maximized(_)),
            };
            if let Ok(text) = serde_json::to_string(&p) {
                saved.set(PLACE, &text);
            }
        })
        .detach();
        // closing the window stops what it alone shows: Hear and Solo
        let closed = w.commands.clone();
        cx.on_release(move |_, _| {
            let _ = closed.send(MixerCommand::Closed);
        })
        .detach();
        // a held push-to-talk key lets go when this window loses the focus (its key-up would never come)
        // (and a drag the OS took the mouse from stops scrolling the lane)
        cx.observe_window_activation(window, |m, w, cx| {
            if w.is_window_active() {
                return;
            }
            m.edge = 0.0;
            if let Some(s) = m.ptt.as_ref().and_then(WeakEntity::upgrade) {
                s.update(cx, crate::views::Shell::ptt_release);
            }
        })
        .detach();
        Self::follow_friends(&w.friends, cx);
        Self::find_daw(cx);
        let n = first.strips.len();
        let mut m = Self {
            commands: w.commands,
            vm: first,
            engine: w.engine,
            meters: vec![Meter::default(); n],
            inputs: vec![meter::SILENT_DB; n],
            clips: std::collections::HashMap::new(),
            clip_said: None,
            hot: std::collections::HashMap::new(),
            auto_db: vec![0.0; n],
            master: Meter::default(),
            reduction: 0.0,
            drawn: Drawn::default(),
            open: None,
            adding: false,
            apps: None,
            name: None,
            removing: None,
            asked_focus: cx.focus_handle(),
            scanning: false,
            fx_status: None,
            fx_busy: false,
            daw_app: None,
            friends_view: pf_core::Storage::get(&w.saved, friends::VIEW).as_deref() == Some("friends"),
            friends: friends::Friends::default(),
            friend_meters: BTreeMap::new(),
            link: w.friends.clone(),
            saved: w.saved.clone(),
            scenes: None,
            looks: false,
            moved: None,
            voice: Announcer::default(),
            focus: FocusRule::new(cx),
            adding_focus: FocusRule::new(cx),
            scenes_focus: FocusRule::new(cx),
            root: cx.focus_handle(),
            device_said,
            resetting: None,
            shown: Shown::default(),
            opener_at: Rc::default(),
            add_focus: cx.focus_handle().tab_stop(true),
            pickers: std::collections::HashMap::new(),
            out_picker: {
                let (to, from) = (cx.weak_entity(), cx.weak_entity());
                pick::output_picker(
                    Rc::new(move |c, cx: &mut App| {
                        to.update(cx, |m, _| m.send(c)).ok();
                    }),
                    move |cx| from.upgrade().map(|m| m.read(cx).vm.clone()),
                    cx,
                )
            },
            opened: Instant::now(),
            edge: 0.0,
            drops: (0, 0, 0),
            help_low: false,
            ptt: None,
            loss: None,
            lane: gpui::ScrollHandle::new(),
            mute_audio: w.mute_audio,
            song: song::Song::default(),
        };
        m.keep_pickers(cx);
        if !already.is_empty() {
            m.say(already.join(" "), cx);
        }
        m.song_open();
        m.scan(false, cx); // the first scan: the TONE3000 link waits for it
        m
    }

    /// Add app's chooser: the apps with a window, by name, looked for off the UI thread (a test copy lists none).
    fn find_apps(&mut self, cx: &mut Context<Self>) {
        self.apps = Some(Ok(Vec::new()));
        let mute = self.mute_audio;
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    if mute {
                        return Err("No apps in a test copy".to_owned());
                    }
                    let list = pf_capture::list_sources().map_err(|e| format!("Apps can't be listed ({e})"))?;
                    let mut apps: Vec<String> = (list.into_iter())
                        .filter(|s| s.kind == pf_capture::SourceKind::Window && !s.app.is_empty())
                        .map(|s| s.app)
                        .filter(|a| a != "Ping Floyd")
                        .collect();
                    apps.sort_by_key(|a| a.to_lowercase());
                    apps.dedup_by_key(|a| a.to_lowercase()); // the engine finds an app by name, case aside
                    if apps.is_empty() {
                        return Err("No app with a window is open: start one, then try again".to_owned());
                    }
                    Ok(apps)
                })
                .await;
            this.update(cx, |m, cx| {
                if m.apps.is_some() {
                    m.apps = Some(found);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Looks for a running DAW off the UI thread, for a DAW strip's steps.
    fn find_daw(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async { daw::running() }).await;
            this.update(cx, |m, cx| {
                m.daw_app = found;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Rescan: the engine's devices again, and every plug-in bundle again (a plug-in installed since shows).
    fn rescan(&mut self, cx: &mut Context<Self>) {
        if self.scanning {
            return;
        }
        if !self.engine.list_devices() {
            self.send(MixerCommand::Devices(Vec::new()));
        }
        self.scan(true, cx);
    }

    /// The plug-in scan off the UI thread; `scanning` holds until its list is in.
    fn scan(&mut self, again: bool, cx: &mut Context<Self>) {
        if self.mute_audio {
            return; // a test copy scans nothing
        }
        self.scanning = true;
        cx.notify();
        let engine = self.engine.clone();
        // a plain thread, as the first scan: it waits on child processes for up to 20 s a bundle
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(engine.scan(again));
        });
        cx.spawn(async move |this, cx| {
            let list = rx.await.unwrap_or_default();
            this.update(cx, |m, cx| {
                m.send(MixerCommand::Plugins(list));
                m.scanning = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Get free effects: downloads the pinned plug-ins off the UI thread, then rescans.
    fn get_free_effects(&mut self, cx: &mut Context<Self>) {
        if self.fx_busy {
            return;
        }
        let Some(folders) = fx_install::Folders::user().filter(|_| !self.mute_audio) else {
            // a test copy downloads nothing, as it scans nothing
            self.fx_status = Some("Can't install here".into());
            cx.notify();
            return;
        };
        self.fx_busy = true;
        self.fx_status = Some("Starting…".into());
        cx.notify();
        let (tx, mut rx) = mpsc::unbounded_channel::<Result<String, fx_install::Outcome>>();
        std::thread::spawn(move || {
            let outcome = fx_install::install(&fx_install::pinned(), &folders, &fx_install::agent(), &mut |t| {
                let _ = tx.send(Ok(t));
            });
            let _ = tx.send(Err(outcome));
        });
        cx.spawn(async move |this, cx| {
            while let Some(m) = rx.recv().await {
                let done = m.is_err();
                this.update(cx, |w, cx| {
                    match m {
                        Ok(text) => w.fx_status = Some(text),
                        Err(o) => {
                            w.fx_busy = false;
                            w.fx_status = Some(fx_install::summary(&o));
                            w.rescan(cx);
                        }
                    }
                    cx.notify();
                })
                .ok();
                if done {
                    return;
                }
            }
            // the thread ended without a result (it panicked): don't leave the button dead
            this.update(cx, |w, cx| {
                w.fx_busy = false;
                w.fx_status = Some("Couldn't install".into());
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_vm(&mut self, vm: MixerVm, cx: &mut Context<Self>) {
        // a meter follows its strip, so a move or a removal keeps each readout with its own strip
        let old: Vec<StripId> = self.vm.strips.iter().map(|s| s.id).collect();
        self.meters = vm
            .strips
            .iter()
            .map(|s| {
                old.iter()
                    .position(|o| *o == s.id)
                    .and_then(|i| self.meters.get(i).cloned())
                    .unwrap_or_default()
            })
            .collect();
        self.inputs.resize(vm.strips.len(), meter::SILENT_DB);
        if let Some(
            Open::Settings(id) | Open::Actions(SlotAt { strip: id, .. }) | Open::Picker(SlotAt { strip: id, .. }),
        ) = self.open
            && !vm.strips.iter().any(|s| s.id == id)
        {
            self.open = None;
        }
        let news = news(&self.vm, &vm, &mut self.device_said);
        if !news.is_empty() {
            self.say(news.join(" "), cx);
        }
        self.adding &= !vm.taking;
        let running = |vm: &MixerVm| vm.strips.iter().find_map(|s| s.device.as_ref().map(|d| d.text.clone()));
        if running(&vm) != running(&self.vm) {
            self.opened = Instant::now();
        }
        self.vm = vm;
        self.keep_pickers(cx);
        cx.notify();
    }

    fn keep_pickers(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<_> = self.vm.strips.iter().map(|s| s.id).collect();
        self.pickers.retain(|id, _| ids.contains(id));
        for id in ids {
            let this = cx.weak_entity();
            self.pickers.entry(id).or_insert_with(|| {
                cx.new(|cx| {
                    Picker::new(
                        move |picked, _, cx| {
                            this.update(cx, |m, _| m.strip_picked(id, picked)).ok();
                        },
                        cx,
                    )
                })
            });
        }
    }

    fn strip_picked(&mut self, strip: StripId, picked: Picked) {
        match picked {
            // re-picking the strip's own device would put its input back to In 1 + 2
            Picked::Row(id) => {
                if !(self.vm.strips.iter()).any(|s| s.id == strip && s.source_id.as_deref() == Some(id.as_str())) {
                    self.send(MixerCommand::StripDevice { strip, id });
                }
            }
            Picked::Chip(k) => {
                let chip = (self.vm.strips.iter().find(|s| s.id == strip)).and_then(|s| s.channels.get(k));
                if let Some(channel) = chip.map(|c| c.channel) {
                    self.send(MixerCommand::Channel { strip, channel });
                }
            }
        }
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let levels = self.engine.levels(self.meters.len());
        let calm = cx.reduce_motion();
        look::set_calm(calm);
        for (m, p) in self.meters.iter_mut().zip(&levels.strips) {
            m.feed(*p, now, calm);
        }
        // the friends' come in dB
        let friends = self.link.levels.borrow().clone();
        self.friend_meters.retain(|k, _| friends.contains_key(k));
        for (k, db) in friends {
            self.friend_meters
                .entry(k)
                .or_default()
                .feed(10_f32.powf(db / 20.0), now, calm);
        }
        self.inputs = levels.inputs.iter().map(|p| meter::dbfs(*p)).collect();
        // by strip, so a move or a removal never hands the warning to another; an app strip has no interface
        let mut first = None;
        self.clips.retain(|_, t| now.duration_since(*t) < CLIP_HOLD);
        self.hot.retain(|_, t| now.duration_since(*t) < CLIP_HOLD);
        for (s, p) in self.vm.strips.iter().zip(&levels.inputs) {
            if s.record_dry.is_some() && runs_hot(meter::dbfs(*p), s.trim_db) {
                self.hot.insert(s.id, now);
            }
            if *p >= CLIP_RAW && s.record_dry.is_some() {
                self.clips.insert(s.id, now);
                first = first.or(Some(s.number));
            }
        }
        if let Some(n) = first
            && self.clip_said.is_none_or(|t| now - t >= CLIP_HOLD)
        {
            self.clip_said = Some(now);
            self.say(
                format!("Input {n} is clipping: turn your interface's gain knob down."),
                cx,
            );
        }
        self.auto_db = levels.auto_db;
        let sent = if self.friends.call.muted || self.friends.call.deafened {
            0.0
        } else {
            levels.call
        };
        self.master.feed(sent, now, calm);
        self.reduction = levels.protect_db;
        self.song_tick(now, calm);
        self.loss = (self.ptt.as_ref().and_then(WeakEntity::upgrade)).and_then(|s| s.read(cx).loss_hint());
        let raw = self.engine.dropouts();
        // a reopened stream counts from 0 again: what it has now is all new
        self.drops.0 += if raw >= self.drops.1 { raw - self.drops.1 } else { raw };
        self.drops.1 = raw;
        if self.opened.elapsed() < STARTING {
            self.drops.2 = self.drops.0;
        }
        // a dragged strip resting at the lane's edge keeps it scrolling
        if !cx.has_active_drag() {
            self.edge = 0.0;
        } else if self.edge != 0.0 {
            let (at, max) = (self.lane.offset(), self.lane.max_offset());
            self.lane
                .set_offset(gpui::point((at.x + px(self.edge)).clamp(-max.x, px(0.)), at.y));
        }
        let drawn = self.drawn(now);
        if self.drawn != drawn || self.edge != 0.0 {
            self.drawn = drawn;
            cx.notify();
        }
    }

    /// What the meters and warnings show now, in steps a pixel or a readout can tell apart: the window redraws only
    /// when it changes (friends leave it open while they play, and plug-ins want the CPU).
    #[allow(clippy::cast_possible_truncation)] // dB, clamped at the bottom
    fn drawn(&self, now: Instant) -> Drawn {
        let step = |db: f64, per: f64| (db.max(-60.0) * per).round() as i32;
        let mut levels = Vec::new();
        for m in (self.meters.iter())
            .chain([&self.master, &self.song.meter])
            .chain(self.friend_meters.values())
        {
            let clip = i32::from(m.clipping(now));
            levels.extend([step(m.now_db, 4.0), step(m.held_db, 4.0), step(m.max_db, 10.0), clip]);
        }
        // the gate's live level shows only in a strip's settings
        if matches!(self.open, Some(Open::Settings(_))) {
            levels.extend(self.inputs.iter().map(|d| step(*d, 4.0)));
        }
        levels.extend(self.auto_db.iter().map(|d| step(f64::from(*d), 10.0)));
        levels.push(step(f64::from(self.reduction), 4.0));
        let mut warned: Vec<_> = self.clips.keys().chain(self.hot.keys()).map(|id| id.0).collect();
        warned.sort_unstable();
        Drawn {
            levels,
            warned: (self.clips.len(), warned),
            friends: self.friend_meters.len(),
            drops: self.drops.0,
            loss: self.loss.clone(),
            backing: pf_engine::Backing {
                peak: 0.0,
                ..self.song.now
            },
        }
    }

    pub(crate) fn send(&self, c: MixerCommand) {
        let _ = self.commands.send(c); // the mixer task ends only at quit
    }

    /// Move a strip to place `to` (a drag, ← →, or its menu), and say so.
    pub(crate) fn move_strip(&mut self, id: StripId, to: usize, cx: &mut Context<Self>) {
        let Some(s) = self.vm.strips.iter().find(|s| s.id == id).filter(|_| !self.vm.taking) else {
            return;
        };
        let to = to.min(self.vm.strips.len().saturating_sub(1));
        if self.vm.strips.get(to).is_some_and(|t| t.id == id) {
            return; // dropped where it was
        }
        let text = format!("{} moved to place {} of {}.", s.name, to + 1, self.vm.strips.len());
        self.send(MixerCommand::Move { strip: id, to });
        self.say(text, cx);
    }

    /// Strip `id`'s input clipped before its trim within the hold: its Trim slot says Clipping.
    pub(crate) fn clipping(&self, id: StripId, now: Instant) -> bool {
        self.clips.get(&id).is_some_and(|t| now.duration_since(*t) < CLIP_HOLD)
    }

    /// Strip `id`'s trimmed input ran hot within the hold: its Trim slot is amber.
    pub(crate) fn hot(&self, id: StripId, now: Instant) -> bool {
        self.hot.get(&id).is_some_and(|t| now.duration_since(*t) < CLIP_HOLD)
    }

    /// A status line for a screen reader to catch once: it goes after a few seconds (unless a newer one replaced it).
    fn say(&mut self, text: String, cx: &mut Context<Self>) {
        self.voice.say(&text);
        self.moved = Some(text);
        let said = self.moved.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(4)).await;
            this.update(cx, |m, cx| {
                if m.moved == said {
                    m.moved = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn toggle(&mut self, open: Open, cx: &mut Context<Self>) {
        self.open = (self.open != Some(open)).then_some(open);
        self.name = None;
        self.resetting = None;
        cx.notify();
    }
}

/// Whether an input peaking at `input_db` runs hot once trimmed.
fn runs_hot(input_db: f64, trim_db: f32) -> bool {
    input_db + f64::from(trim_db) > HOT_DB
}

/// The errors and warnings `new` shows that `old` didn't. The device's problem moves with the lead strip and clears
/// for each retry, so `device` keeps the last one said until the device runs without one.
fn news(old: &MixerVm, new: &MixerVm, device: &mut Option<String>) -> Vec<String> {
    let mut out = Vec::new();
    for (was, now) in [
        (&old.engine_problem, &new.engine_problem),
        (&old.output_problem, &new.output_problem),
    ] {
        if now != was {
            out.extend(now.clone());
        }
    }
    let lead = new.strips.iter().find_map(|s| Some((s.number, s.device.as_ref()?)));
    if let Some((n, d)) = lead {
        match &d.problem {
            Some(p) if device.as_ref() != Some(p) => {
                out.push(format!("Input {n}: {p}"));
                *device = Some(p.clone());
            }
            None if d.text.starts_with("Running") => *device = None,
            _ => {}
        }
    }
    for s in &new.strips {
        let was = old.strips.iter().find(|o| o.id == s.id);
        if let Some(note) = &s.note
            && was.and_then(|o| o.note.as_ref()) != Some(note)
        {
            out.push(format!("Input {}: {note}", s.number));
        }
        // a plug-in that crashed or couldn't load
        for (k, p) in s
            .slots
            .iter()
            .enumerate()
            .filter_map(|(k, x)| Some((k, x.problem.as_ref()?)))
        {
            if was.and_then(|o| o.slots.get(k)?.problem.as_ref()) != Some(p) {
                out.push(format!("Input {} slot {}: {p}", s.number, k + 1));
            }
        }
    }
    out
}

/// A click handler that sends `c`.
pub(crate) fn sends(
    this: &WeakEntity<MixerWindow>,
    c: MixerCommand,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let this = this.clone();
    move |_, _, cx| {
        this.update(cx, |m, _| m.send(c.clone())).ok();
    }
}

pub(crate) use pick::{output as output_content, output_picker};

/// Where a picker sends its pick: the mixer's window or the shell.
pub(crate) type SendTo = Rc<dyn Fn(MixerCommand, &mut App)>;

/// `e` with its click, or shown off while a take runs (core refuses then too).
pub(crate) fn take_locked<E>(e: E, taking: bool, click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> E
where
    E: StatefulInteractiveElement + Styled,
{
    if taking {
        e.opacity(0.4).aria_disabled(true)
    } else {
        e.on_click(click)
    }
}

/// A small labelled button.
pub(crate) fn chip(id: impl Into<gpui::ElementId>, label: String, text: String) -> gpui::Stateful<gpui::Div> {
    picked_chip(id, label, text, false)
}

/// A `chip` that can be the picked one.
pub(crate) fn picked_chip(
    id: impl Into<gpui::ElementId>,
    label: String,
    text: String,
    on: bool,
) -> gpui::Stateful<gpui::Div> {
    face(chip_of(id, label), on).child(text)
}

/// A chip with the Lucide `x` (remove, delete).
pub(crate) fn x_chip(id: impl Into<gpui::ElementId>, label: String) -> gpui::Stateful<gpui::Div> {
    face(chip_of(id, label), false)
        .px_1()
        .child(icon("x", 12., rgb(pal().muted)))
}

fn chip_of(id: impl Into<gpui::ElementId>, label: String) -> gpui::Stateful<gpui::Div> {
    let named = label.clone();
    div()
        .id(id)
        .debug_selector(move || named) // tests find it by its name
        .role(Role::Button)
        .aria_label(label)
        .focusable()
        .tab_stop(true)
}

/// A `chip` with an icon before its words (none: an icon-only chip).
pub(crate) fn icon_chip(
    id: impl Into<gpui::ElementId>,
    label: String,
    name: &'static str,
    text: &'static str,
) -> gpui::Stateful<gpui::Div> {
    let chip = face(chip_of(id, label), false)
        .gap_1()
        .justify_center()
        .child(icon(name, 12., rgb(pal().text)));
    if text.is_empty() { chip.px_1() } else { chip.child(text) }
}

/// A small control of the console (a toolbar button or one choice of a row): the lamp's face, 22 px; `on` is picked.
pub(crate) fn face<E>(e: E, on: bool) -> E
where
    E: FluentBuilder + gpui::StatefulInteractiveElement + gpui::Styled,
{
    lamp_look(e, on, pal().accent)
        .flex_none()
        .h(gpui::rems(22. / 16.))
        .px_2()
        .when(!on, |e| e.text_color(rgb(pal().text)))
}

/// A row of a list inside a panel: a menu row, as a button.
pub(crate) fn menu_row(id: impl Into<gpui::ElementId>, label: String, text: String) -> gpui::Stateful<gpui::Div> {
    menu_face(id, label).child(div().flex_1().min_w(px(0.)).truncate().child(text))
}

/// A `menu_row` with nothing in it yet.
pub(crate) fn menu_face(id: impl Into<gpui::ElementId>, label: String) -> gpui::Stateful<gpui::Div> {
    let named = label.clone();
    let row = div()
        .id(id)
        .debug_selector(move || named) // tests find it by its name
        .role(Role::Button)
        .aria_label(label)
        .focusable()
        .tab_stop(true);
    focus_ring(row_face(row))
}

/// `#rrggbb` as a colour; anything else is the console's gray.
pub(crate) fn hex(c: &str) -> u32 {
    c.strip_prefix('#')
        .and_then(|h| u32::from_str_radix(h, 16).ok())
        .unwrap_or(pal().row)
}

impl Render for MixerWindow {
    #[allow(clippy::too_many_lines)] // the window's element tree
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(said) = self.voice.take_unsaid() {
            crate::platform::announce(window, &said);
        }
        // the main window's zoom applies here too
        if let Some(zoom) = main_window(cx).and_then(|h| h.read(cx).ok().map(Shell::zoom_pct)) {
            #[allow(clippy::cast_precision_loss)] // a percentage
            window.set_rem_size(px(16. * zoom as f32 / 100.));
        }
        // on open, or when what had the focus is no longer drawn (a removed strip)
        if !self.root.contains_focused(window, cx) {
            window.focus(&self.root, cx);
        }
        let shown = (self.open, self.adding, self.scenes.is_some());
        if shown != self.shown {
            let old = std::mem::replace(&mut self.shown, shown);
            if shown.2 != old.2 {
                let field = self.scenes.as_ref().map(|s| s.field.focus_handle(cx));
                self.scenes_focus.follow(shown.2, field.as_ref(), window, cx);
            }
            if shown.1 != old.1 {
                self.adding_focus.follow(shown.1, None, window, cx);
            }
            if shown.0 != old.0 {
                // the settings start in the name field, the others on the popover itself (Tab goes on inside it)
                let field = (self.name.as_ref())
                    .filter(|_| matches!(shown.0, Some(Open::Settings(_))))
                    .map(|(_, f)| f.focus_handle(cx));
                self.focus.follow(shown.0.is_some(), field.as_ref(), window, cx);
            }
        }
        let this = cx.weak_entity();
        let strips: Vec<_> = (0..self.vm.strips.len())
            .map(|i| self.render_strip(i, &this, window, cx))
            .collect();
        let song = self.render_song(window, cx);
        let t = this.clone();
        let add = if self.adding {
            strip::frame("add-chooser", pal().accent)
                .role(Role::Dialog)
                .aria_label("Add input")
                .w(gpui::rems(180. / 16.))
                .child(strip::head_name(div().px_2()).flex_none().child("What is it for?"))
                .children(
                    [
                        (AddGuess::Voice, "add-voice", "Add a voice input", "Voice"),
                        (
                            AddGuess::Instrument,
                            "add-instrument",
                            "Add an instrument input, Low latency",
                            "Instrument / Low latency",
                        ),
                        (
                            AddGuess::Daw,
                            "add-daw",
                            "Add your DAW's output, as music",
                            "DAW / Music",
                        ),
                    ]
                    .map(|(kind, id, label, text)| {
                        let c = menu_row(id, label.into(), text.into());
                        // the likely choice has the focus: Enter adds it
                        let c = if self.vm.add_guess == kind {
                            c.track_focus(&self.adding_focus.first)
                        } else {
                            c
                        };
                        match kind {
                            AddGuess::Voice => c.on_click(add_input(&this, false)),
                            AddGuess::Instrument => c.on_click(add_input(&this, true)),
                            AddGuess::Daw => c.on_click(cx.listener(|m, _, _, cx| {
                                m.send(MixerCommand::AddDaw);
                                m.adding = false;
                                Self::find_daw(cx);
                            })),
                        }
                    }),
                )
                .child(
                    menu_row("add-vocal", "Add a mic you sing into".into(), "Vocal".into()).on_click(cx.listener(
                        |m, _, _, cx| {
                            m.send(MixerCommand::AddVocal);
                            m.adding = false;
                            cx.notify();
                        },
                    )),
                )
                // hidden while looking or listing; after a failed look, tap again to retry
                .when(self.vm.can_add_app && !matches!(self.apps, Some(Ok(_))), |d| {
                    d.child(
                        menu_row("add-app", "Add an app's sound".into(), "App".into())
                            .on_click(cx.listener(|m, _, _, cx| m.find_apps(cx))),
                    )
                })
                .children(self.render_apps(cx))
        } else {
            div().id("add-closed").child(
                icon_chip("add", "Add input".into(), "plus", "Add input")
                    .track_focus(&self.add_focus)
                    .aria_disabled(!self.vm.can_add || self.vm.taking)
                    .when(self.vm.taking, |d| d.opacity(0.4))
                    .on_click(move |_, _, cx| {
                        t.update(cx, |m, cx| {
                            m.adding = m.vm.can_add && !m.vm.taking;
                            m.apps = None;
                            cx.notify();
                        })
                        .ok();
                    }),
            )
        };
        let mixer = div()
            .id("mixer")
            .role(Role::Group)
            .aria_label("Mixer")
            .track_focus(&self.root)
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .bg(rgb(pal().bg))
            .text_color(rgb(pal().text))
            .text_size(gpui::rems(12. / 16.))
            .on_key_down(cx.listener(|m, e: &gpui::KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" && cx.stop_active_drag(window) {
                    return; // the strip goes back where it was
                }
                if e.keystroke.key == "escape"
                    && (m.open.is_some() || m.adding || m.scenes.is_some() || m.removing.is_some())
                {
                    m.removing = None;
                    m.open = None;
                    m.scenes = None;
                    m.adding = false;
                    m.apps = None;
                    m.name = None;
                    cx.notify();
                }
            }))
            .child(self.render_header(cx))
            .children(self.render_scenes(cx));
        let mixer = if self.friends_view {
            mixer.child(self.render_friends(window, cx))
        } else {
            let compact = strip::compact(window);
            let lane = lane(compact)
                .track_scroll(&self.lane)
                .on_drag_move(cx.listener(|m, e: &gpui::DragMoveEvent<DragStrip>, _, _| {
                    let (at, b) = (e.event.position, e.bounds);
                    m.edge = if !b.contains(&at) {
                        0.0
                    } else if at.x < b.left() + px(48.) {
                        12.0
                    } else if at.x > b.right() - px(48.) {
                        -12.0
                    } else {
                        0.0
                    };
                }))
                .overflow_x_scroll()
                .children(strips)
                .children(song)
                .child(add);
            mixer.child(console(
                self.grows(),
                compact,
                crate::widgets::scroll_tracked("lane-bar", &self.lane, lane),
                self.render_master(
                    self.fader_height(window),
                    compact,
                    // To call's help: gone before it would be cut off (a small or zoomed window)
                    f32::from(window.viewport_size().height) / strip::zoom(window) >= 640.,
                    cx,
                ),
            ))
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(pal().bg))
            // the app's shortcuts work here too: Tab and Shift+Tab move here, the rest act on the main window
            .on_action(cx.listener(|_, _: &FocusNext, w, cx| w.focus_next(cx)))
            .on_action(cx.listener(|_, _: &FocusPrev, w, cx| w.focus_prev(cx)))
            .on_action(to_main::<ZoomIn>(false))
            .on_action(to_main::<ZoomOut>(false))
            .on_action(to_main::<ZoomReset>(false))
            .on_action(to_main::<ChannelPrev>(false))
            .on_action(to_main::<ChannelNext>(false))
            .on_action(to_main::<UnreadPrev>(false))
            .on_action(to_main::<UnreadNext>(false))
            .on_action(to_main::<OpenSwitcher>(true))
            .on_action(to_main::<OpenShortcuts>(true))
            .on_action(to_main::<OpenSettings>(true))
            // push-to-talk, as in the main window; a plain key is ignored while a name is being typed
            .capture_key_down(cx.listener(|m, e, _, cx| {
                let typing = m.name.is_some() || m.scenes.is_some();
                if let Some(s) = m.ptt.as_ref().and_then(WeakEntity::upgrade) {
                    s.update(cx, |s, _| s.ptt_down(e, typing));
                }
            }))
            .capture_key_up(cx.listener(|m, e, _, cx| {
                if let Some(s) = m.ptt.as_ref().and_then(WeakEntity::upgrade) {
                    s.update(cx, |s, cx| s.ptt_up(e, cx));
                }
            }))
            .child(crate::widgets::title_bar::title_bar("Mixer", window))
            .child(mixer)
            .relative()
            .children(self.ask_removing(cx))
    }
}

impl MixerWindow {
    /// How many plug-ins strip `id` holds.
    pub(crate) fn plug_ins(&self, id: StripId) -> usize {
        let strip = self.vm.strips.iter().find(|s| s.id == id);
        strip.map_or(0, |s| s.slots.iter().filter(|s| s.name.is_some()).count())
    }

    /// "Remove input 2 and its 3 plug-ins?", while that waits for a yes.
    fn ask_removing(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let id = self.removing?;
        let n = self.vm.strips.iter().find(|s| s.id == id)?.number;
        let count = self.plug_ins(id);
        let them = if count == 1 {
            "its plug-in".to_owned()
        } else {
            format!("its {count} plug-ins")
        };
        let answer = move |m: &mut Self, yes: bool, cx: &mut Context<Self>| {
            m.removing = None;
            if yes {
                m.send(MixerCommand::Remove(id));
            }
            cx.notify();
        };
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(format!("Input {n} goes, with {them} and their settings."))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        crate::widgets::button::quiet("remove-no", "Keep it")
                            .debug_selector(|| "remove-no".into())
                            .on_click(cx.listener(move |m, _, _, cx| answer(m, false, cx))),
                    )
                    .child(
                        crate::widgets::button::button("remove-yes", "Remove input")
                            .debug_selector(|| "remove-yes".into())
                            .on_click(cx.listener(move |m, _, _, cx| answer(m, true, cx))),
                    ),
            )
            .into_any_element();
        let this = cx.weak_entity();
        let close = move |_: &mut Window, cx: &mut App| {
            this.update(cx, |m, cx| answer(m, false, cx)).ok();
        };
        let title = format!("Remove input {n}?").into();
        Some(crate::widgets::modal::modal(title, body, &self.asked_focus, close))
    }

    /// The header: Inputs and Friends, Scenes and Rescan; under them, what's wrong, each on a line of its own.
    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let row = div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .pt_2()
            .child(self.render_tabs(cx))
            .children(self.moved.clone().map(|t| {
                div()
                    .id("moved")
                    .role(Role::Status)
                    .text_color(rgb(pal().muted))
                    // a long one must not push Scenes and Rescan off the window
                    .min_w(px(0.))
                    .truncate()
                    .child(t)
            }))
            .children((self.drops.0 > self.drops.2).then(|| {
                let n = self.drops.0 - self.drops.2;
                let s = if n == 1 { "" } else { "s" };
                chip(
                    "dropouts",
                    format!(
                        "{n} audio dropout{s}: the device missed its deadline (a larger buffer may help). Tap to clear"
                    ),
                    format!("{n} dropout{s}"),
                )
                .text_color(rgb(look::ink(AMBER)))
                .on_click(cx.listener(|m, _, _, cx| {
                    m.drops.2 = m.drops.0;
                    cx.notify();
                }))
            }))
            .child(div().flex_1())
            .child(disclosure(
                picked_chip("scenes", "Scenes".into(), "Scenes".into(), self.scenes.is_some()),
                self.scenes.is_some(),
                {
                    let this = this.clone();
                    move |_, cx| {
                        this.update(cx, MixerWindow::toggle_scenes).ok();
                    }
                },
            ))
            .child(
                chip(
                    "rescan",
                    "Rescan devices and plug-ins".into(),
                    if self.scanning { "Scanning…" } else { "Rescan" }.into(),
                )
                .aria_disabled(self.scanning)
                .on_click(cx.listener(|m, _, _, cx| m.rescan(cx))),
            );
        // friends and Hear fell back to the strips' device (the Friends view says it by its Output)
        let fell_back = self.vm.output_problem.clone().filter(|_| !self.friends_view);
        let said = (self.vm.devices_text.clone().map(|t| (t, pal().muted)).into_iter())
            .chain(fell_back.map(|t| (t, look::ink(AMBER))))
            .enumerate()
            .map(|(i, (text, color))| problem_line(("header-said", i), text, color).px_2());
        div()
            .flex()
            .flex_col()
            .child(row)
            .children(
                self.vm
                    .engine_problem
                    .clone()
                    .map(|p| engine_problem(p, self.engine.client().is_some(), &this).px_2()),
            )
            .children(said)
    }
}

/// A line that wraps, two at most, with the whole of it in its tooltip: a driver's error can be very long.
fn problem_line(id: impl Into<gpui::ElementId>, text: String, color: u32) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(|| "problem-line".into())
        .role(Role::Status)
        .aria_label(text.clone())
        .min_w(px(0.))
        .w_full()
        .line_clamp(2)
        .text_color(rgb(color))
        .child(text.clone())
        .tooltip(crate::widgets::tooltip::tip(text))
}

/// The engine can't run: why, and Retry (an open starts a stopped engine again).
fn engine_problem(p: String, retry: bool, this: &WeakEntity<MixerWindow>) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(
            problem_line("engine-problem", p, look::ink(RED))
                .flex_1()
                .role(Role::Alert),
        )
        // no client at all: only the app's next launch starts one, as the line says
        .when(retry, |d| {
            d.child(
                chip("engine-retry", "Retry starting the audio engine".into(), "Retry".into())
                    .on_click(sends(this, MixerCommand::Retry)),
            )
        })
}

impl MixerWindow {
    /// Add app's chooser: one chip per running app.
    fn render_apps(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let apps = self.apps.as_ref()?;
        let list = div().flex().flex_col().gap_1().child("Which app?");
        Some(match apps {
            Ok(a) if a.is_empty() => list.child(div().text_color(rgb(pal().muted)).child("Looking for apps…")),
            Ok(a) => list.children(a.iter().enumerate().map(|(i, name)| {
                let pick = name.clone();
                menu_row(("app", i), format!("Add {name}'s sound"), name.clone()).on_click(cx.listener(
                    move |m, _, _, cx| {
                        m.send(MixerCommand::AddApp(pick.clone()));
                        m.adding = false;
                        m.apps = None;
                        cx.notify();
                    },
                ))
            })),
            Err(why) => list.child(div().text_color(rgb(pal().muted)).child(why.clone())),
        })
    }
}

fn add_input(
    this: &WeakEntity<MixerWindow>,
    low_latency: bool,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let this = this.clone();
    move |_, _, cx| {
        this.update(cx, |m, cx| {
            // shortcut: the engine's default input; choosing a device input lands with device settings
            m.send(MixerCommand::AddInput {
                id: String::new(),
                label: String::new(),
                low_latency,
            });
            m.adding = false;
            cx.notify();
        })
        .ok();
    }
}

impl MixerWindow {
    /// A slot's menu or picker is open in a strip, which grows with it. (Settings and the mic list lie over the
    /// console.)
    pub(super) fn grows(&self) -> bool {
        matches!(self.open, Some(Open::Actions(_) | Open::Picker(_)))
    }

    /// The top of the strips' scale: +6 dB, or +18 with a Low latency strip.
    fn scale_top(&self) -> f64 {
        self.vm.strips.first().map_or(6.0, |s| f64::from(s.fader_max_db))
    }

    /// Every fader's height in this window, so strips with more rows don't get shorter faders than their neighbours.
    fn fader_height(&self, window: &Window) -> f32 {
        // with a slot's menu open the console grows past the window and scrolls instead
        if self.grows() {
            return fader::FADER_H;
        }
        // the window less everything else a strip shows. Never so short that the scale loses a number that matters.
        let rest = self.fit(window).1;
        (f32::from(window.viewport_size().height) - rest * strip::zoom(window)).clamp(SHORTEST, TALLEST)
    }

    /// The empty slots each rack shows past its own, in a window taller than the longest fader takes.
    fn spare_slots(&self, window: &Window) -> usize {
        let (shown, rest) = self.fit(window);
        let z = strip::zoom(window);
        let spare = f32::from(window.viewport_size().height) - rest * z - TALLEST;
        // the rack is the third row ([`strip::fit_rows`])
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // whole slots of a window's height
        let slots = (spare / (strip::SLOT_H * z)).max(0.) as usize;
        if shown < 3 { 0 } else { slots }
    }

    #[allow(clippy::too_many_lines)] // one strip's element tree
    fn render_master(
        &self,
        height: f32,
        compact: bool,
        help: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let this = &cx.weak_entity();
        let m = &self.vm.master;
        let now = Instant::now();
        let (peak, tone) = self.master.readout();
        // the strips' scale with To call's own +6 as its top, so every 0 is level
        let top = self.scale_top();
        let content = pick::output(&self.vm);
        self.out_picker.update(cx, |p, _| p.set(content));
        pinned("master", "To call", (pal().accent, look::LED_LISTEN))
            .child(
                div()
                    .flex_none()
                    .text_size(gpui::rems(10. / 16.))
                    .text_color(rgb(pal().muted))
                    .child("You hear on"),
            )
            .child(div().flex_none().child(self.out_picker.clone()))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_color(rgb(pal().muted))
                            .text_size(gpui::rems(11. / 16.))
                            .when(!help, gpui::Styled::hidden) // the notes fold away with the strips' rows
                            .child(m.protect_text.clone()),
                    )
                    // a quiet warning, as the dropouts chip
                    .children(self.loss.clone().map(|hint| {
                        chip("packet-loss", hint.clone(), hint)
                            .role(Role::Status)
                            .text_color(rgb(look::ink(AMBER)))
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .when(!help, gpui::Styled::hidden)
                            .child(track_chip("Voice track", m.voice_strips))
                            .child(track_chip("Instrument track", m.instrument_strips)),
                    )
                    .child(
                        div()
                            .text_color(rgb(pal().muted))
                            .text_size(gpui::rems(11. / 16.))
                            .when(!help, gpui::Styled::hidden)
                            .child(m.fader_note.clone()),
                    ),
            )
            .child(
                div()
                    .h(gpui::rems(look::READOUT_H / 16.))
                    .flex_none()
                    .text_color(rgb(readout_color(tone)))
                    .child(peak),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .debug_selector(|| "fader-master".into())
                    .gap(px(look::FADER_GAP))
                    .h(px(height))
                    .child(fader::scale(fader::Travel { top, limit: 6.0 }))
                    .child(look::meter(
                        "master-meter",
                        "To call level".into(),
                        self.master.now_db,
                        self.master.held_db,
                        self.master.clipping(now),
                        top,
                        look::METER_W,
                        height,
                    ))
                    // Protect's gain reduction, hanging from the top: its full height is 24 dB
                    .child(
                        div()
                            .id("protect-reduction")
                            .role(Role::Meter)
                            .aria_label("Protect gain reduction")
                            .aria_numeric_value(f64::from(self.reduction))
                            .w(px(6.))
                            .h_full()
                            .rounded(px(3.))
                            .overflow_hidden()
                            .bg(rgb(look::well_color()))
                            .child(
                                div()
                                    .w_full()
                                    .h(gpui::relative((-self.reduction / 24.0).clamp(0.0, 1.0)))
                                    .bg(rgb(AMBER)),
                            ),
                    ),
            )
            .child(
                pinned_foot(compact)
                    .child({
                        let muted = self.friends.call.muted || self.friends.call.deafened;
                        lamp("call-mute", "Mute to call".into(), "Mute", muted, look::LED_AMBER)
                            .flex_none()
                            .on_click(cx.listener(|m, _, _, _| m.toggle_call_mute()))
                    })
                    .child(
                        lamp(
                            "protect",
                            "Protect from clipping".into(),
                            "Protect",
                            m.protect,
                            look::LED_GREEN,
                        )
                        .flex_none()
                        .when(compact, |d| d.h(px(look::TAG_H))) // two full lamps spill past a compact foot
                        .on_click(sends(this, MixerCommand::Protect(!m.protect))),
                    ),
            )
    }
}

/// The strip pinned at the right ("To call", "You hear"): its frame, colour bar and title.
fn pinned(id: &'static str, title: &'static str, bar: (u32, u32)) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(title)
        .debug_selector(move || title.into())
        .w(gpui::rems(crate::widgets::strip::WIDTH / 16.))
        .flex_none()
        .m_2() // the lane's padding, so it lines up with the strips
        .flex()
        .flex_col()
        .gap_1()
        .px_2()
        .pt_2()
        .pb_1() // the strips' bottom padding, so the foot rows line up
        .rounded(px(10.))
        .bg(gpui::linear_gradient(
            180.,
            gpui::linear_color_stop(rgb(pal().panel), 0.),
            gpui::linear_color_stop(rgb(look::mix(pal().panel, 0x00_0000, 0.08)), 1.),
        ))
        .border_1()
        .border_color(rgb(look::line()))
        .shadow(vec![look::shadow(
            4.,
            12.,
            if look::light() { 0.2 } else { 0.35 },
            false,
        )])
        .child(
            crate::widgets::strip::top_bar(gpui::linear_gradient(
                90.,
                gpui::linear_color_stop(rgb(bar.0), 0.),
                gpui::linear_color_stop(rgb(bar.1), 1.),
            ))
            .mt(px(-8.))
            .mx(px(-8.))
            .mb(px(4.)),
        )
        .child(
            div()
                .text_size(gpui::rems(13. / 16.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(title),
        )
}

/// A pinned strip's lamps, at the strips' lamp rows.
fn pinned_foot(compact: bool) -> gpui::Div {
    div()
        .h(gpui::rems(if compact { look::FOOT_C } else { look::FOOT_H } / 16.))
        .flex_none()
        .pt(gpui::rems((look::READOUT_H + if compact { 4. } else { 8. }) / 16.))
        .flex()
        .flex_col()
        .gap_1()
}

/// The lane of strips: every one as tall as the tallest, so tops and rows line up.
fn lane(compact: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id("lane")
        .flex_1()
        .min_w(px(0.))
        .flex()
        .items_stretch()
        .gap(px(if compact { 4. } else { 6. }))
        .p_2()
}

/// The console under the header: the lane and the pinned strip, as tall as the window (the faders shrinking to fit),
/// never below what the strips need (then it scrolls). `open`: with a slot's menu or picker, it grows past the window
/// instead.
fn console(
    open: bool,
    compact: bool,
    lane: crate::widgets::Scrollbar,
    pinned: gpui::Stateful<gpui::Div>,
) -> crate::widgets::Scrollbar {
    let rows = div()
        .id("rows")
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .child(
            div()
                .when(!open, |d| d.h_full().flex_none())
                .when(open, |d| d.flex_grow(1.).flex_shrink_0())
                .min_h(px(if compact { ROWS_COMPACT } else { ROWS_MIN }))
                .flex()
                .child(lane)
                .child(pinned),
        );
    crate::widgets::scroll("rows-bar", rows)
}

fn track_chip(name: &'static str, strips: usize) -> impl IntoElement {
    div()
        .px_1()
        .rounded(px(6.))
        .text_size(gpui::rems(11. / 16.))
        .bg(rgb(if strips > 0 { pal().row } else { pal().bg }))
        .text_color(rgb(if strips > 0 { pal().text } else { pal().muted }))
        .child(format!("{name} · {strips}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_numbers_read_on_every_strip_colour() {
        for (name, c) in pf_core::COLORS {
            let c = hex(c);
            let ratio = crate::palette::contrast(pf_core::people::ink_on(c), c);
            assert!(ratio >= 4.5, "{name}: {ratio}");
        }
    }

    #[test]
    fn a_strip_shows_as_many_rows_as_fit_in_order() {
        let shown = |height: f32, slots| strip::fit_rows(height, height < 600.0, slots).0;
        // mic, noise and gate, effects, pan, channels, Low latency, track, what it says
        for (height, rows) in [(300., 0), (354., 1), (394., 2), (430., 3), (468., 4), (520., 6)] {
            assert_eq!(shown(height, 1), rows, "{height}");
        }
        // no jump to everything at 600: the fader keeps its height
        assert_eq!(shown(600., 1), 4);
        assert_eq!(shown(680., 1), 7);
        assert_eq!(shown(750., 1), 7);
        for height in [342_u16, 520, 600, 640, 680, 750] {
            let h = f32::from(height);
            let left = h - strip::fit_rows(h, h < 600.0, 1).1;
            assert!(left >= 100.0, "{h}: a {left} px fader");
        }
    }

    #[test]
    fn a_trimmed_input_runs_hot_past_minus_six() {
        assert!(!runs_hot(-6.0, 0.0));
        assert!(runs_hot(-5.9, 0.0));
        assert!(runs_hot(-12.0, 6.5));
        assert!(!runs_hot(-3.0, -12.0));
    }

    #[test]
    fn a_warning_is_news_once_when_it_appears() {
        let quiet = pf_core::Mixer::load(&pf_core::testing::MemStorage::default()).vm();
        let mut bad = quiet.clone();
        bad.engine_problem = Some("No engine.".into());
        bad.strips[0].note = Some("Its app is closed".into());
        assert_eq!(
            news(&quiet, &bad, &mut None),
            ["No engine.", "Input 1: Its app is closed"]
        );
        assert_eq!(news(&bad, &bad, &mut None), [] as [String; 0]);
        assert_eq!(news(&bad, &quiet, &mut None), [] as [String; 0]);
    }
}
