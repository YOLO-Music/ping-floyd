//! The mixer in its own window (#957): strips side by side in a lane that scrolls sideways, To call (the master)
//! on the right, meters at 30 Hz. It draws `pf-core`'s `MixerVm` and sends `MixerCommand`s; it decides nothing.
pub mod engine;
mod meter;
mod saved;
mod strip;

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, Bounds, ClickEvent, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    Role, SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, WindowBounds, WindowHandle,
    WindowOptions, div, px, rgb, size,
};
use pf_core::{MixerCommand, MixerVm, SlotAt, StripId};
use tokio::sync::{mpsc, watch};

use self::engine::Engine;
use self::meter::{Meter, Readout};
pub use self::saved::FileStorage;
use crate::palette::pal;
use crate::widgets::{TextInput, fader};

const LIT: u32 = 0x00a6_e3a1;
const AMBER: u32 = 0x00f9_e2af;
const RED: u32 = 0x00f3_8ba8;
const BLUE: u32 = 0x0089_b4fa;
/// The meters' rate (ADR-026).
const FRAME: Duration = Duration::from_millis(33);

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
pub(crate) struct DragStrip(pub StripId, pub SharedString);
/// A slot being dragged (Alt/Option at the drop copies it).
#[derive(Clone)]
pub(crate) struct DragSlot(pub SlotAt, pub SharedString);

/// What follows the pointer while dragging.
pub(crate) struct Ghost(SharedString);

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .bg(rgb(BLUE))
            .text_color(rgb(pal().bg))
            .child(self.0.clone())
    }
}

/// The mixer window's one view.
pub struct MixerWindow {
    commands: mpsc::UnboundedSender<MixerCommand>,
    pub(crate) vm: MixerVm,
    engine: Arc<Engine>,
    pub(crate) meters: Vec<Meter>,
    pub(crate) inputs: Vec<f64>,
    pub(crate) master: Meter,
    /// Protect's gain reduction this frame, dB (≤ 0).
    reduction: f32,
    pub(crate) open: Option<Open>,
    pub(crate) adding: bool,
    pub(crate) name: Option<(StripId, Entity<TextInput>)>,
}

/// Opens the mixer's window: its own, drag it anywhere, resize it (parity "The mixer opens in its own window").
// shortcut: it opens centred at 940 × 670 each time; remembering its size and place is the window-state follow-up.
pub fn open(w: MixerWiring, cx: &mut App) -> gpui::Task<anyhow::Result<WindowHandle<MixerWindow>>> {
    // the window holds the device open: choosing an input or Low latency opens it, closing the window closes it
    let _ = w.commands.send(MixerCommand::Shown);
    if !w.mute_audio {
        let (engine, commands) = (w.engine.clone(), w.commands.clone());
        std::thread::spawn(move || {
            let _ = commands.send(MixerCommand::Plugins(engine.scan()));
        });
    }
    let bounds = Bounds::centered(None, size(px(940.), px(670.)), cx);
    let opts = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(crate::widgets::title_bar::options("Mixer")),
        ..Default::default()
    };
    cx.open_window(opts, move |_, cx| cx.new(|cx| MixerWindow::new(w, cx)))
}

impl MixerWindow {
    fn new(w: MixerWiring, cx: &mut Context<Self>) -> Self {
        let mut vm = w.vm;
        let first = vm.borrow_and_update().clone();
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
        // closing the window stops what it alone shows: Hear and Solo
        let closed = w.commands.clone();
        cx.on_release(move |_, _| {
            let _ = closed.send(MixerCommand::Closed);
        })
        .detach();
        let n = first.strips.len();
        Self {
            commands: w.commands,
            vm: first,
            engine: w.engine,
            meters: vec![Meter::default(); n],
            inputs: vec![meter::SILENT_DB; n],
            master: Meter::default(),
            reduction: 0.0,
            open: None,
            adding: false,
            name: None,
        }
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
        self.vm = vm;
        cx.notify();
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let levels = self.engine.levels(self.meters.len());
        for (m, p) in self.meters.iter_mut().zip(&levels.strips) {
            m.feed(*p, now);
        }
        self.inputs = levels.inputs.iter().map(|p| meter::dbfs(*p)).collect();
        self.master.feed(levels.call, now);
        self.reduction = levels.protect_db;
        cx.notify();
    }

    pub(crate) fn send(&self, c: MixerCommand) {
        let _ = self.commands.send(c); // the mixer task ends only at quit
    }

    pub(crate) fn toggle(&mut self, open: Open, cx: &mut Context<Self>) {
        self.open = (self.open != Some(open)).then_some(open);
        self.name = None;
        cx.notify();
    }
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

/// A lamp: a switch a screen reader reads as on or off, lit in `color` when on.
pub(crate) fn lamp(
    id: impl Into<gpui::ElementId>,
    label: String,
    text: &'static str,
    on: bool,
    color: u32,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::Switch)
        .aria_label(label)
        .aria_toggled(if on {
            accesskit::Toggled::True
        } else {
            accesskit::Toggled::False
        })
        .focusable()
        .tab_stop(true)
        .flex_1()
        .h(gpui::rems(22. / 16.))
        .flex()
        .items_center()
        .justify_center()
        .text_size(gpui::rems(11. / 16.))
        .bg(rgb(if on { color } else { pal().bg }))
        .text_color(rgb(if on { pal().bg } else { pal().muted }))
        .child(text)
}

/// A small labelled button.
pub(crate) fn chip(id: impl Into<gpui::ElementId>, label: String, text: String) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .focusable()
        .tab_stop(true)
        .px_2()
        .h(gpui::rems(22. / 16.))
        .flex()
        .items_center()
        .text_size(gpui::rems(11. / 16.))
        .bg(rgb(pal().row))
        .child(text)
}

pub(crate) fn readout_color(r: Readout) -> u32 {
    match r {
        Readout::Plain => pal().muted,
        Readout::Amber => AMBER,
        Readout::Red => RED,
    }
}

/// `#rrggbb` as a colour; anything else is the console's gray.
pub(crate) fn hex(c: &str) -> u32 {
    c.strip_prefix('#')
        .and_then(|h| u32::from_str_radix(h, 16).ok())
        .unwrap_or(pal().row)
}

impl Render for MixerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let strips: Vec<_> = (0..self.vm.strips.len())
            .map(|i| self.render_strip(i, &this, window, cx))
            .collect();
        let t = this.clone();
        let add = if self.adding {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .w(gpui::rems(140. / 16.))
                .p_2()
                .bg(rgb(pal().panel))
                .child("What is it for?")
                .child(chip("add-voice", "Add a voice input".into(), "Voice".into()).on_click(add_input(&this, false)))
                .child(
                    chip(
                        "add-instrument",
                        "Add an instrument input, Low latency".into(),
                        "Instrument / Low latency".into(),
                    )
                    .on_click(add_input(&this, true)),
                )
        } else {
            div().child(
                chip("add", "Add input".into(), "＋ Add input".into())
                    .aria_disabled(!self.vm.can_add)
                    .on_click(move |_, _, cx| {
                        t.update(cx, |m, cx| {
                            m.adding = m.vm.can_add;
                            cx.notify();
                        })
                        .ok();
                    }),
            )
        };
        let mixer = div()
            .id("mixer")
            .flex_1()
            .min_h(px(0.))
            .flex()
            .bg(rgb(pal().bg))
            .text_color(rgb(pal().text))
            .text_size(gpui::rems(12. / 16.))
            .on_key_down(cx.listener(|m, e: &gpui::KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && (m.open.is_some() || m.adding) {
                    m.open = None;
                    m.adding = false;
                    m.name = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id("lane")
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_x_scroll()
                    .flex()
                    .gap_2()
                    .p_2()
                    .children(strips)
                    .child(add),
            )
            .child(self.render_master(&this));
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(pal().bg))
            .child(crate::widgets::title_bar::title_bar("Mixer", window))
            .child(mixer)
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
    fn render_master(&self, this: &WeakEntity<MixerWindow>) -> impl IntoElement {
        let m = &self.vm.master;
        let now = Instant::now();
        let (peak, tone) = self.master.readout();
        let frac = fader::fraction(self.master.now_db, 6.0) as f32;
        div()
            .id("master")
            .role(Role::Group)
            .aria_label("To call")
            .w(gpui::rems(150. / 16.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .bg(rgb(pal().panel))
            .child(div().text_size(gpui::rems(13. / 16.)).child("To call"))
            .child(div().text_color(rgb(readout_color(tone))).child(peak))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .h(gpui::rems(240. / 16.))
                    .child(
                        div()
                            .id("master-meter")
                            .role(Role::Meter)
                            .aria_label("To call level")
                            .aria_numeric_value(self.master.now_db.max(fader::FLOOR_DB))
                            .aria_min_numeric_value(fader::FLOOR_DB)
                            .aria_max_numeric_value(6.0)
                            .w(gpui::rems(12. / 16.))
                            .h_full()
                            .relative()
                            .bg(rgb(pal().bg))
                            .child(
                                div()
                                    .absolute()
                                    .bottom_0()
                                    .left_0()
                                    .right_0()
                                    .h(gpui::relative(frac))
                                    .bg(rgb(LIT)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .right_0()
                                    .h(gpui::rems(4. / 16.))
                                    .bg(rgb(if self.master.clipping(now) { RED } else { pal().bg })),
                            ),
                    )
                    // Protect's gain reduction, hanging from the top: its full height is 24 dB
                    .child(
                        div()
                            .id("protect-reduction")
                            .role(Role::Meter)
                            .aria_label("Protect gain reduction")
                            .aria_numeric_value(f64::from(self.reduction))
                            .w(gpui::rems(4. / 16.))
                            .h_full()
                            .bg(rgb(pal().bg))
                            .child(
                                div()
                                    .w_full()
                                    .h(gpui::relative((-self.reduction / 24.0).clamp(0.0, 1.0)))
                                    .bg(rgb(AMBER)),
                            ),
                    ),
            )
            .child(
                lamp("protect", "Protect from clipping".into(), "Protect", m.protect, AMBER)
                    .flex_none()
                    .on_click(sends(this, MixerCommand::Protect(!m.protect))),
            )
            .child(
                div()
                    .text_color(rgb(pal().muted))
                    .text_size(gpui::rems(11. / 16.))
                    .child(m.protect_text.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(track_chip("Voice track", m.voice_strips))
                    .child(track_chip("Instrument track", m.instrument_strips)),
            )
            .child(
                div()
                    .text_color(rgb(pal().muted))
                    .text_size(gpui::rems(11. / 16.))
                    .child(m.fader_note.clone()),
            )
    }
}

fn track_chip(name: &'static str, strips: usize) -> impl IntoElement {
    div()
        .px_1()
        .text_size(gpui::rems(11. / 16.))
        .bg(rgb(if strips > 0 { pal().row } else { pal().bg }))
        .text_color(rgb(if strips > 0 { pal().text } else { pal().muted }))
        .child(format!("{name} · {strips}"))
}
