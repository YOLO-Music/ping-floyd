//! Draws `call_model`: the call view (a tile per person, the dock under them) and the sidebar's voice list.
//! Free functions over the model and one action callback, so the shell and `examples/call_demo.rs` draw the same thing.
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, AnyElement, App, AppContext, ClipboardItem, Context, Entity, Focusable, Instant,
    InteractiveElement, IntoElement, MouseButton, ObjectFit, ParentElement, Pixels, Point, RenderImage, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledImage, Window, canvas, div, img, px, rgb, rgba,
};

use crate::mixer::look::{LED_AMBER, LED_GREEN, LED_RED, tint as look_tint};
use crate::views::frame::row_icon;
use crate::widgets::a11y::reduced_motion;
use crate::widgets::motion::{self, Eased, T_3, T_OUT};
use crate::widgets::tokens::{FS_2XL, FS_MD, FS_SM, FS_UI, FS_XS, R_LG, R_MD, R_SM, R_XS, u};
use crate::widgets::{Enter, Motion as _};
use pf_core::jam::state::JamCmd;
use pf_core::people::ink_on;
use pf_core::{Command, PeopleVm};
use pf_proto::MemberId;

mod ring;
mod shell;
pub use ring::RingPop;
#[cfg(test)]
use shell::parse_click;

use super::Shell;
use super::call_model::cues::{BlipRules, Cue, RING_EVERY_MS, dock_cue, roster_cues};
use super::call_model::{
    CallAction, CallFeed, CallScreen, DockButton, Mic, TileVm, VoiceChannelVm, call_screen, fit_grid, my_channel,
    my_mic,
};
use super::call_model::{RING_MS, RingVm, Ringing, can_add_voice, channel_menu, ring_vm, voice_link};
use super::ears::{EarsPop, ears_vm};
use super::frame::{channel_row, heading};
use super::people::now_ms;
use crate::palette::pal;
use crate::widgets::a11y::focus_ring;
use crate::widgets::{MenuItem, TextInput};

/// Runs a voice UI action; the shell turns it into a `Command`.
pub type OnAction = Rc<dyn Fn(CallAction, &mut Window, &mut App)>;

// the call's own colours; the rest are the theme's (its contrast test covers those, ours is below)
pub(super) const GREEN: u32 = 0x00a6_e3a1;
const ON_TILE_MUTED: u32 = 0x00b5_bac1;
const RED: u32 = crate::palette::RED;
const ASPECT: f32 = 16.0 / 9.0;
const GAP: f32 = 8.0;

pub(super) use crate::widgets::tooltip::{DOCK_DELAY, tip, tip_above};

/// The space the tiles have, as last laid out (the grid fits itself to it).
pub type Measured = Rc<Cell<(f32, f32)>>;

/// `color` at 12% over `base`: a camera-less tile tinted by its person's colour.
fn tint(color: u32, base: u32) -> u32 {
    crate::palette::mix(base, color, 0.12)
}

/// A voice row's or a tile's picture, its status dot ringed in `ring`.
pub(in crate::views) fn avatar(t: &TileVm, size: f32, ring: u32, dot: bool) -> gpui::Div {
    let status = dot.then(|| super::people::status_dot(t.shown, size, ring));
    let face = div().relative().flex_none().size(u(size));
    // baby talk: a baby here too, as every picture is
    let (baby, _) = super::effects::avatar_pic(&t.name);
    let pink = baby.as_ref().map(|_| rgb(pal().baby_bg));
    if let Some(i) = baby.or_else(|| t.pic.as_deref().and_then(super::people::pic_image)) {
        let mut img = gpui::img(i).size_full().rounded_full();
        if let Some(c) = pink {
            img = img.bg(c);
        }
        return face.child(img).children(status);
    }
    face.rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(t.color))
        .text_color(rgb(ink_on(t.color)))
        // .avatar.mini in the sidebar, .avatar's own on a tile
        .text_size(if size <= 24. { FS_SM } else { FS_2XL })
        .font_weight(gpui::FontWeight::BOLD)
        .line_height(gpui::relative(1.))
        .child(t.initial.clone())
        .children(status)
}

/// 1–3 bars in green, amber or red, with the connection in their tooltip.
fn bars(id: SharedString, level: u8, text: &str) -> gpui::Stateful<gpui::Div> {
    let color = [LED_RED, LED_AMBER, LED_GREEN][usize::from(level.clamp(1, 3) - 1)];
    let mut b = div()
        .id(id)
        .role(Role::Image)
        .aria_label(text.to_string())
        .tooltip(tip(text.to_string()))
        .flex()
        .items_end()
        .gap_px()
        .ml(u(4.))
        .h(gpui::rems(10. / 16.));
    for (i, h) in [4.0, 7.0, 10.0].into_iter().enumerate() {
        let on = i < usize::from(level);
        b = b.child(div().w(gpui::rems(3. / 16.)).h(u(h)).rounded(u(2.)).bg(if on {
            rgb(color)
        } else {
            rgba(pal().line_2)
        }));
    }
    b
}

/// What screen share and camera (#1002) add to the call view.
#[derive(Default)]
pub struct Extras {
    /// The motion clock, when the shell has it (a smoke run can hold it).
    pub now: Option<Instant>,
    /// The shares: they fill the area and the tiles become a strip under them.
    pub stage: Option<AnyElement>,
    /// Each camera that's on, drawn in its person's tile (yours mirrored).
    pub cameras: BTreeMap<MemberId, Arc<RenderImage>>,
    /// Who is sharing their screen: LIVE on their tile.
    pub live: BTreeSet<MemberId>,
    /// Flip, on your own tile while your camera is on.
    pub flip: Option<AnyElement>,
    /// Today's phone layout: square tiles, and no title over them (the top bar has it).
    pub phone: bool,
    /// Text zoom, for the strip's fixed width (today's `--strip` zooms with the page).
    pub zoom: f32,
}

impl Extras {
    fn aspect(&self) -> f32 {
        if self.phone { 1. } else { ASPECT }
    }
}

/// The strip's tile width while a share fills the area.
const STRIP_W: f32 = 160.0; // today's 90 px strip at 16:9
const PHONE_STRIP_W: f32 = 80.0;

/// A red icon after a name (today's `.mic-badge`, `.muted-badge`), named for a screen reader.
fn mark(id: String, glyph: &'static str, label: &'static str) -> gpui::AnyElement {
    div()
        .id(SharedString::from(id))
        .role(Role::Image)
        .aria_label(label)
        .flex_none()
        .child(crate::widgets::icon(glyph, 14., rgb(pal().error)))
        .into_any_element()
}

/// The marks after a name: you, their mic, Mute for me, Connecting… (tiles only), their delay and bars.
fn marks(t: &TileVm, key: &str) -> Vec<gpui::AnyElement> {
    // a tile's chip is dark in a dark theme; a light theme's chip and the sidebar's rows are the theme's
    let tile = key != "row";
    // today's `.you-tag`, delay and Connecting…: --text-2 on a tile (its chip is dark in a dark theme), muted in a row
    let muted = match (tile, pal().light()) {
        (true, false) => ON_TILE_MUTED,
        (true, true) => pal().text_2,
        (false, _) => pal().muted,
    };
    let soft = |text: SharedString| {
        div()
            .flex_none()
            .font_weight(gpui::FontWeight::NORMAL)
            .text_color(rgb(muted))
            .child(text)
    };
    let mut out = Vec::new();
    if t.you && tile {
        out.push(soft("you".into()).into_any_element());
    }
    if let Some(m) = t.mic.label() {
        let glyph = if t.mic == Mic::Deafened {
            "headphone-off"
        } else {
            "mic-off"
        };
        out.push(mark(format!("{key}-mic-{}", t.id.0), glyph, m));
    }
    if t.muted_for_me {
        out.push(mark(format!("{key}-mfm-{}", t.id.0), "volume-x", "Muted for you"));
    }
    if t.connecting && tile {
        out.push(soft("Connecting…".into()).into_any_element());
    }
    // today's `.latency` sits in every voice row, empty until there is a delay, and its margins push the marks in
    if key == "row" && (t.delay.is_none() || t.bars.is_none() || t.tip.is_none()) {
        out.push(div().flex_none().w(u(14.)).into_any_element());
    }
    if let (Some(d), Some(level), Some(text)) = (&t.delay, t.bars, &t.tip)
        && key != "strip"
    {
        out.push(
            soft(d.clone().into())
                .id(SharedString::from(format!("{key}-ms-{}", t.id.0)))
                .tooltip(tip(text.clone()))
                .text_size(FS_XS)
                .when(!tile, |d| d.ml(u(6.)).mr_2())
                .into_any_element(),
        );
        out.push(bars(format!("{key}-bars-{}", t.id.0).into(), level, text).into_any_element());
    }
    out
}

/// A friend's tile or row opens their quick popover, by click or by keyboard.
fn opens_ears(el: gpui::Stateful<gpui::Div>, t: &TileVm, on: &OnAction) -> gpui::Stateful<gpui::Div> {
    if t.you {
        return el;
    }
    let (id, a) = (t.id.clone(), on.clone());
    let (m, k, mid, kid) = (on.clone(), on.clone(), t.id.clone(), t.id.clone());
    // where it is, for the popover that opens beside it
    let at = Rc::new(Cell::new(gpui::Bounds::default()));
    let seen = at.clone();
    let measure = gpui::canvas(move |b, _, _| seen.set(b), |_, (), _, _| {});
    // GPUI clicks a focused element on Enter and Space itself
    focus_ring(el.child(measure.absolute().inset_0()))
        .on_mouse_down(MouseButton::Right, move |_, w, cx| {
            m(CallAction::PersonMenu(mid.clone()), w, cx);
        })
        .on_key_down(move |e, w, cx| {
            if crate::widgets::a11y::is_menu_key(e) {
                k(CallAction::PersonMenu(kid.clone()), w, cx);
                cx.stop_propagation();
            }
        })
        .role(Role::Button)
        .aria_label(format!("{}: volume, mute", t.name))
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .on_click(move |_, w, cx| {
            crate::views::ears::ANCHOR.set(at.get());
            a(CallAction::OpenEars(id.clone()), w, cx);
        })
}

/// The speaking ring over a tile: in over 80 ms, out over 200.
fn ring(t: &TileVm) -> impl IntoElement {
    let dur = Duration::from_millis(if t.speaking { 80 } else { 200 });
    let on = if t.speaking { 1. } else { 0. };
    motion::tween(("ring", t.id.0), on, dur, |v| {
        let alpha = (v * 255.).round() as u32;
        div()
            .absolute()
            .inset_0()
            .rounded(R_MD)
            .border_3()
            .border_color(rgba((pal().green << 8) | alpha))
            .into_any_element()
    })
}

/// Today's `.connecting { opacity: .55 }` fades the tile or row as one; GPUI fades each shape by itself (an initial
/// showed through its circle), so what is under it is laid back over at .45: the same pixels.
fn veil(under: u32) -> gpui::Div {
    div().absolute().inset_0().bg(rgba((under << 8) | 0x73))
}

/// `strip`: under a share, small: no delay, a smaller name.
fn tile(t: &TileVm, w: f32, strip: bool, extras: &mut Extras, on: &OnAction, stay: Stay) -> Eased {
    let h = w / extras.aspect();
    let base = tint(t.color, pal().panel);
    let face = match extras.cameras.get(&t.id) {
        // a camera fills its tile (cover), as today
        Some(c) => img(c.clone())
            .absolute()
            .inset_0()
            .size_full()
            .object_fit(ObjectFit::Cover)
            .into_any_element(),
        // today's 30 % of the tile, 40 to 72 CSS px: `w` is already zoomed, `avatar` zooms again
        None => avatar(t, (w / extras.zoom * 0.3).clamp(40.0, 72.0), base, true).into_any_element(),
    };
    let live = extras.live.contains(&t.id).then(|| {
        div()
            .absolute()
            .top(px(8.))
            .left(px(8.))
            .px_1()
            .rounded(R_XS)
            .bg(rgb(RED))
            .text_color(rgb(0x00ff_ffff))
            .text_size(FS_XS)
            .font_weight(gpui::FontWeight::BOLD)
            .child("LIVE")
    });
    let flip = if t.you { extras.flip.take() } else { None };
    let caption = div()
        .absolute()
        .left(u(if strip { 4. } else { 6. }))
        .bottom(u(if strip { 4. } else { 6. }))
        .max_w(px(if strip { w - 8. } else { (w - 52.).max(60.) }))
        .flex()
        .items_center()
        .gap_1()
        .px(u(if strip { 5. } else { 8. }))
        .py(u(if strip { 1. } else { 2. }))
        .rounded(R_SM)
        .overflow_hidden()
        // today: a dark chip, a light one in a light theme
        .bg(rgba(if pal().light() { 0xffff_ffeb } else { 0x0000_00a6 }))
        .text_color(rgb(if pal().light() { pal().text } else { 0x00ff_ffff }))
        .text_size(if strip { FS_XS } else { FS_SM })
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(
            super::people::styled_name(&t.name, t.profile.as_ref())
                .min_w(px(0.))
                .truncate(),
        )
        .children(marks(t, if strip { "strip" } else { "tile" }));
    let el = div()
        .id(("tile", t.id.0))
        .relative()
        .flex_none()
        .w(px(w))
        .h(px(h))
        .rounded(R_MD)
        .overflow_hidden()
        .bg(rgb(base))
        .flex()
        .items_center()
        .justify_center()
        .child(face)
        .children(live)
        .children(flip.map(|f| div().absolute().top(px(6.)).right(px(6.)).child(f)))
        .child(caption)
        // today's `.ptile::before`: a 4% white wash over everything, video too
        .children((!t.you).then(|| {
            div()
                .id(("wash", t.id.0))
                .absolute()
                .inset_0()
                .rounded(R_MD)
                .hover_ease(|s| s.bg(rgba(0xffff_ff0a)))
        }))
        .child(ring(t))
        .children(t.connecting.then(|| veil(pal().well).rounded(R_MD)));
    let el = opens_ears(el, t, on).leaving(stay == Stay::Leaving);
    if stay == Stay::New {
        el.enter(Enter::Arrive, T_3)
    } else {
        el
    }
}

/// Where a tile is in its stay. Only a new one fades in (today's `.ptile.arrive`): a share starting or stopping moves the
/// tiles between the grid and the strip, and the call would go dark each time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stay {
    New,
    Here,
    Leaving,
}

/// Who is in the call and since when; those who just left, kept in their places while they fade (today's
/// `.ptile.leaving`).
#[derive(Default)]
pub struct Left {
    channel: String,
    now: Vec<(TileVm, Instant)>,
    gone: Vec<(usize, TileVm, Instant)>,
}

impl Left {
    /// Takes this frame's tiles; gives back what to draw, each with where it is in its stay.
    fn merge(&mut self, channel: &str, tiles: &[TileVm], at: Instant) -> Vec<(TileVm, Stay)> {
        if self.channel != channel {
            *self = Self {
                channel: channel.to_owned(),
                ..Self::default()
            };
        }
        let here = |id: &MemberId| tiles.iter().any(|t| t.id == *id);
        self.gone
            .retain(|(_, t, since)| at.duration_since(*since) < T_OUT && !here(&t.id));
        for (i, (t, _)) in self.now.iter().enumerate() {
            if !here(&t.id) {
                self.gone.push((i, t.clone(), at));
            }
        }
        let since = |id: &MemberId| (self.now.iter().find(|(t, _)| t.id == *id)).map_or(at, |(_, since)| *since);
        self.now = tiles.iter().map(|t| (t.clone(), since(&t.id))).collect();
        let stay = |since: &Instant| {
            if at.duration_since(*since) < T_3 {
                Stay::New
            } else {
                Stay::Here
            }
        };
        let mut out: Vec<_> = self.now.iter().map(|(t, at)| (t.clone(), stay(at))).collect();
        for (i, t, _) in &self.gone {
            out.insert((*i).min(out.len()), (t.clone(), Stay::Leaving));
        }
        out
    }
}

/// Deafen's small arrow: the outputs, for a quick switch.
pub(super) fn output_arrow() -> gpui::Stateful<gpui::Div> {
    focus_ring(div().id("deafen-outputs"))
        .role(Role::Button)
        .aria_label("Choose the output device")
        .tooltip(tip("Output device"))
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .flex_none()
        .rounded(gpui::rems(4. / 16.))
        .child(crate::widgets::icon("chevron-down", 12., rgb(pal().muted)))
}

fn dock_button(b: &DockButton, on: &OnAction) -> Eased {
    let lit = b.pressed == Some(true);
    let glyph = match b.id {
        "mute" if lit => "mic-off",
        "mute" => "mic",
        "deafen" if lit => "headphone-off",
        "deafen" => "headphones",
        "leave-voice" => "phone-off",
        "dock-soundboard" => "audio-lines",
        "dock-share" if lit => "screen-share-off",
        "dock-share" => "screen-share",
        "dock-camera" if lit => "video-off",
        "dock-camera" => "video",
        "dock-mixer" => "sliders-vertical",
        "dock-more" => "ellipsis",
        _ => "x",
    };
    // red: leaving; a red tint: muted; the accent: live (sharing, camera, the click)
    let p = pal();
    let (fill, over, ink) = match b.id {
        "leave-voice" => (p.red, crate::palette::brightness(p.red, 1.1), p.on_accent),
        "mute" | "deafen" if lit => (
            crate::palette::mix(p.raised, p.red, 0.28),
            crate::palette::mix(p.raised, p.red, 0.38),
            p.on_accent,
        ),
        _ if lit => (p.accent, crate::palette::brightness(p.accent, 1.1), p.on_accent),
        _ => (p.raised, p.raised_hover, p.text),
    };
    let (action, a) = (b.action.clone(), on.clone());
    let mut el = focus_ring(div().id(b.id).rounded_full())
        .role(Role::Button)
        .aria_label(b.label)
        .tooltip(tip_above(b.label))
        .tooltip_show_delay(DOCK_DELAY)
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .size(u(44.))
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(fill))
        .hover_ease(move |s| s.bg(rgb(over)))
        .press_scale(0.94)
        .on_click(move |e, w, cx| {
            let action = match action {
                CallAction::More(_) => CallAction::More(e.position()),
                ref a => a.clone(),
            };
            a(action, w, cx);
        })
        .child(crate::widgets::icon(glyph, 20., rgb(ink)));
    if let Some(p) = b.pressed {
        el = el.aria_toggled(p.into());
    }
    if b.apart {
        el = el.ml(u(8.));
    }
    el
}

/// Today's `.voice-bar .call-btn` on a phone: a 48 px raised circle, no gap set apart.
fn bar_button(b: &DockButton, on: &OnAction) -> Eased {
    dock_button(b, on).size(u(48.)).ml_0()
}

/// Today's `.call-chip` for the running click: its tempo, the icon pulsing on the beat; a click stops it for
/// everyone. `small` (the phone's bar): the icon only, a button's size.
pub(in crate::views) fn click_chip(bpm: u32, small: bool, on: &OnAction) -> gpui::Stateful<gpui::Div> {
    let on = on.clone();
    let label = format!("Click for everyone, {bpm} BPM: stop it");
    let beat = Duration::from_secs_f32(60. / bpm.max(20) as f32);
    let icon = |size: f32| crate::widgets::icon("timer", size, rgb(pal().positive));
    let pulse = if reduced_motion() {
        icon(15.).into_any_element()
    } else {
        let beat = Animation::new(beat).repeat().with_easing(gpui::ease_out_quint());
        let at = move |i: gpui::Svg, t: f32| i.size(u(15. * (1.25 - 0.25 * t)));
        icon(15.).with_animation("beat", beat, at).into_any_element()
    };
    let el = focus_ring(div().id("dock-click"))
        .role(Role::Button)
        .aria_label(label)
        .tooltip(tip_above("Click for everyone is on: stop it for everyone"))
        .tooltip_show_delay(DOCK_DELAY)
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .gap(u(5.))
        .h(u(32.))
        .mx(u(3.))
        .rounded_full()
        .border_1()
        .border_color(rgb(LED_GREEN))
        .bg(look_tint(LED_GREEN, 0.14))
        .hover(|s| s.bg(look_tint(LED_GREEN, 0.24)))
        .text_size(FS_SM)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(pal().text))
        .on_click(move |_, w, cx| on(CallAction::Click(false), w, cx))
        // the icon keeps its box while it swells
        .child(div().size(u(19.)).flex().items_center().justify_center().child(pulse));
    if small {
        el.size(u(48.)).mx_0()
    } else {
        el.px(u(10.)).child(bpm.to_string())
    }
}

/// The dock: the call's controls, Deafen with its output arrow and right-click.
pub(in crate::views) fn call_dock(s: &CallScreen, small: bool, on: &OnAction) -> Eased {
    let dock = div()
        .id("call-dock")
        .role(Role::Toolbar)
        .aria_label("Call controls")
        .flex()
        .items_center()
        .flex_none();
    // today's phone bar is one flat row, edge to edge; a computer's dock floats
    let dock = if small {
        dock.w_full().justify_between().gap(u(4.))
    } else {
        (dock.gap(u(6.)).p(u(6.)).mb_2().rounded(R_LG))
            .bg(rgb(pal().deep))
            .shadow(crate::widgets::tokens::elev_2())
    };
    dock.children(s.dock.iter().flat_map(|b| {
        let button = |b| if small { bar_button(b, on) } else { dock_button(b, on) };
        // today's chip sits after Soundboard
        if b.id == "dock-mixer"
            && let Some(bpm) = s.click
        {
            let chip = click_chip(bpm, small, on).into_any_element();
            return vec![chip, button(b).into_any_element()];
        }
        let button = button(b);
        // no output arrow in the phone's bar
        if b.id != "deafen" || small {
            return vec![button.into_any_element()];
        }
        let (right, arrow) = (on.clone(), on.clone());
        let button = button.on_mouse_down(gpui::MouseButton::Right, move |e, w, cx| {
            w.prevent_default(); // else the button takes the focus back from the menu
            right(CallAction::OutputMenu(e.position), w, cx);
        });
        let arrow = output_arrow()
            .ml(gpui::rems(-6. / 16.))
            // from the keyboard the position is the arrow's own
            .on_click(move |e, w, cx| arrow(CallAction::OutputMenu(e.position()), w, cx));
        vec![button.into_any_element(), arrow.into_any_element()]
    }))
    .enter(Enter::Settle, T_3) // today's pf-dock: on --ease
}

/// Today's `#voice-bar` on a phone: the controls' row on the panel, under a line.
pub(in crate::views) fn phone_bar() -> gpui::Div {
    div()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .gap_2()
        .px_3()
        .py_2()
        .border_t_1()
        .border_color(rgb(pal().deep))
        .bg(rgb(pal().panel_2))
}

/// The call view: the channel and status, the tiles fitted into what `measured` says is left, the dock under them.
/// While someone shares (`x.stage`), the share fills the area and the tiles become a strip under it, as today.
pub fn call_area(s: &CallScreen, mut x: Extras, measured: &Measured, left: &mut Left, on: &OnAction) -> gpui::Div {
    let dock = call_dock(s, x.phone, on);
    let dock = if x.phone {
        phone_bar().child(dock).into_any_element()
    } else {
        dock.into_any_element()
    };
    // today's `#call-title`, over the well
    let head = div()
        .w_full()
        .flex_none()
        .flex()
        .items_center()
        .gap_2()
        .px_4()
        .h(u(46.))
        .bg(rgb(pal().bg))
        .child(crate::widgets::icon("volume-2", 20., rgb(pal().muted)))
        .text_color(rgb(pal().header()))
        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(s.channel.clone()));
    let area = div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .bg(rgb(pal().well))
        .text_color(rgb(pal().text))
        .children((!x.phone).then_some(head));
    let tiles = left.merge(&s.channel, &s.tiles, x.now.unwrap_or_else(Instant::now));
    if let Some(stage) = x.stage.take() {
        let mut strip = div()
            .id("call-strip")
            .role(Role::Group)
            .aria_label("People in the call")
            .flex_none()
            .w_full() // today's `justify-content: start`: the tiles from the left
            .flex()
            .gap_2()
            .overflow_x_scroll();
        for (t, stay) in &tiles {
            let w = x.zoom * if x.phone { PHONE_STRIP_W } else { STRIP_W };
            strip = strip.child(tile(t, w, true, &mut x, on, *stay));
        }
        return area
            .child(div().w_full().flex_1().min_h(px(0.)).flex().child(stage))
            .child(crate::widgets::scroll("call-strip-bar", strip))
            .child(dock);
    }
    let (width, height) = measured.get();
    let (cols, w) = fit_grid(tiles.len().max(1), width - 2. * GAP, height, x.aspect(), GAP);
    // the grid's own width, so the tiles wrap after `cols` of them
    let grid_w = cols as f32 * w + (cols - 1) as f32 * GAP;
    // a short last row starts at the left, as today's grid
    // `px`, not `gap_2`: the fit counts GAP, and a zoomed rem gap wrapped every row early (one tile under another)
    let mut grid = div().w(px(grid_w)).flex().flex_wrap().gap(px(GAP));
    for (t, stay) in &tiles {
        grid = grid.child(tile(t, w, false, &mut x, on, *stay)); // today's grid re-lays out at once
    }
    let m = measured.clone();
    // a resize re-fits the tiles on the next frame (today's ResizeObserver)
    let measure = canvas(
        move |b, w, cx| {
            let size = (f32::from(b.size.width), f32::from(b.size.height));
            // a refresh asked for mid-draw is dropped, so ask for it once this draw is done (not at the next frame: a
            // covered window has none, and the tiles stayed at their smallest)
            if m.replace(size) != size {
                w.defer(cx, |w, _| w.refresh());
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_full();
    let mut middle = div()
        .relative()
        .w_full()
        .flex_1()
        .min_h(px(0.))
        .child(measure)
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .child(grid);
    // no tiles until the roster has us: the grid is measured already when they come
    if tiles.is_empty() {
        middle = middle.child(div().text_color(rgb(pal().muted)).child("Joining…"));
    }
    // today's `.call::after`: under the grid's whole area, just over the dock
    let waiting = s.alone.then(|| {
        let words = div().self_center().text_size(FS_MD).text_color(rgb(pal().muted));
        words.child("Waiting for friends to join…")
    });
    area.child(middle).children(waiting).child(dock)
}

/// Who is in a voice channel (or a song's jam voice), a row each under it.
pub(super) fn voice_people(c: &VoiceChannelVm, live: &BTreeSet<MemberId>, on: &OnAction) -> Vec<Eased> {
    (c.people.iter())
        .map(|p| {
            let speaking = p.speaking.then(|| {
                div()
                    .absolute()
                    .top(u(-2.))
                    .left(u(-2.))
                    .size(u(28.))
                    .rounded_full()
                    .border_2()
                    .border_color(rgb(pal().green))
            });
            let row = div()
                .id(("voice-row", p.id.0))
                .flex_none()
                // today's `li` is the sidebar's whole width: the list's 8 px margin is taken back for its wash
                .mx(u(-8.))
                .pl(u(26.))
                .pr_2()
                .py(u(3.))
                .when(crate::views::frame::touch(), |d| d.min_h(u(44.)))
                .rounded(R_XS)
                .flex()
                .items_center()
                .gap_2()
                .overflow_hidden()
                .text_size(FS_UI)
                .text_color(rgb(if p.speaking { pal().text } else { pal().muted }))
                .relative()
                // today: presence, name style and marks only in the call we are in; other channels are plain rows
                .child(avatar(p, 24.0, pal().panel, c.here).children(speaking))
                .child(
                    if c.here {
                        super::people::styled_name(&p.name, p.profile.as_ref())
                    } else {
                        div().child(p.name.clone())
                    }
                    .min_w(px(0.))
                    // today's `.row-btn` (friends only) takes the row, so their marks sit at its end
                    .when(c.here && !p.you, gpui::Styled::flex_1)
                    .truncate(),
                )
                .children(c.here.then(|| marks(p, "row")).into_iter().flatten())
                .children((c.here && live.contains(&p.id)).then(|| live_pill(p, &c.name, on)))
                .children(p.connecting.then(|| veil(pal().panel).rounded(R_XS)));
            // today's other channels are plain rows: no hover, nothing to open
            if !c.here {
                return row.eased();
            }
            let row = opens_ears(row, p, on).eased();
            if p.you {
                row
            } else {
                row.hover(|s| s.bg(rgba(pal().wash_1))).eased()
            }
        })
        .collect()
}

/// Today's `.live-pill`: they're sharing their screen; a click shows the call.
fn live_pill(t: &TileVm, channel: &str, on: &OnAction) -> gpui::Stateful<gpui::Div> {
    let (on, channel) = (on.clone(), channel.to_owned());
    let label = format!("Watch {}'s screen", t.name);
    focus_ring(div().id(("voice-live", t.id.0)))
        .role(Role::Button)
        .aria_label(label.clone())
        .tooltip(tip(label))
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .flex_none()
        .ml_auto()
        .px(u(6.))
        .rounded(R_XS)
        .bg(rgb(RED))
        .text_color(rgb(pal().on_accent))
        .text_size(FS_XS)
        .font_weight(gpui::FontWeight::BOLD)
        .line_height(u(18.))
        .child("LIVE")
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, w, cx| {
            cx.stop_propagation();
            on(CallAction::JoinVoice(channel.clone()), w, cx);
        })
}

/// What the row of a channel another device of ours is in offers.
fn join_here() -> gpui::Div {
    let words = div().ml_auto().whitespace_nowrap().text_sm();
    words.text_color(rgb(pal().text)).child("Join here")
}

/// The sidebar's voice channels: each joins on click, ours highlighted, with who is in each under it. Right-click or
/// Shift+F10 opens a channel's menu; `can_add` shows the admins' "+"; `renaming` is a channel's name and the field in
/// its place.
pub fn voice_list(
    list: &[VoiceChannelVm],
    can_add: bool,
    showing: bool,
    on: &OnAction,
    mut renaming: Option<(String, gpui::AnyElement)>,
    live: &BTreeSet<MemberId>,
) -> gpui::Div {
    let mut head = heading("Voice channels").justify_between();
    if can_add {
        let a = on.clone();
        head = head.child(
            crate::widgets::button::face_btn("add-voice", "Add a voice channel", false)
                .tooltip(tip("Add a voice channel"))
                .size(u(22.))
                .my(u(-4.))
                .mr(u(-4.))
                .rounded(R_XS)
                .on_click(move |_, w, cx| a(CallAction::AskVoiceName, w, cx))
                .child(crate::widgets::icon("plus", 16., rgb(pal().muted))),
        );
    }
    let mut out = div().flex().flex_col().gap(u(1.)).pb(u(1.)).child(head);
    for c in list {
        if renaming.as_ref().is_some_and(|r| r.0 == c.name)
            && let Some((_, field)) = renaming.take()
        {
            out = out.child(
                div()
                    .flex()
                    .items_center()
                    .gap(gpui::rems(6. / 16.))
                    .px_2()
                    .py(gpui::rems(6. / 16.))
                    .child(crate::widgets::icon("volume-2", 18., rgb(pal().muted)))
                    .child(field),
            );
            out = out.children(voice_people(c, live, on));
            continue;
        }
        let (name, a) = (c.name.clone(), on.clone());
        let (menu_name, m, k) = (c.name.clone(), on.clone(), on.clone());
        let key_name = menu_name.clone();
        let label = if c.here {
            format!("{}, you're here", c.name)
        } else if c.elsewhere {
            format!("Join here: {}, you're in voice on another device", c.name)
        } else {
            format!("Join voice: {}", c.name)
        };
        let id = SharedString::from(format!("voice-channel-{}", c.name));
        out = out.child(
            focus_ring(channel_row(id, c.here && showing))
                .role(Role::Button)
                .aria_label(label)
                .focusable()
                .tab_stop(true)
                .text_color(rgb(if c.here { pal().text } else { pal().channel_name() }))
                .on_click(move |_, w, cx| a(CallAction::TapVoice(name.clone()), w, cx))
                .on_mouse_down(MouseButton::Right, move |_, w, cx| {
                    m(CallAction::ChannelMenu(menu_name.clone()), w, cx);
                })
                .on_key_down(move |e, w, cx| {
                    let s = &e.keystroke;
                    if (s.key == "f10" && s.modifiers.shift) || s.key == "menu" {
                        k(CallAction::ChannelMenu(key_name.clone()), w, cx);
                        cx.stop_propagation();
                    }
                })
                .child(row_icon(
                    "volume-2",
                    18.,
                    if c.here { pal().green } else { pal().muted },
                ))
                .child(
                    div()
                        .min_w(px(0.))
                        .truncate()
                        .child(pf_core::people::voice_title(&c.name)),
                )
                .children(c.elsewhere.then(join_here)),
        );
        out = out.children(voice_people(c, live, on));
    }
    out
}

/// The voice UI's own state in the shell: the calls' feed and whether the main column shows the call or the chat.
#[derive(Default)]
pub(super) struct VoiceUi {
    /// Speaking and the links come from the calls (`CallView`); the rest waits on the engine's feeds.
    pub(super) feed: CallFeed,
    /// In voice, a text channel picked: the chat instead of the call (like Discord).
    pub(super) show_chat: bool,
    /// Why the microphone can't be used, once said in this call.
    pub(super) mic_said: Option<String>,
    measured: Measured,
    /// The tiles of the last draw, so one that leaves can fade.
    left: std::cell::RefCell<Left>,
    /// The friend whose quick popover is open, and where it was clicked.
    ears_open: Option<(MemberId, Point<Pixels>)>,
    pop: Option<Entity<EarsPop>>,
    /// A ring that came in, until it stops (`Shell::rang` sets it and redraws until `RING_MS`).
    pub(super) ringing: Option<Ringing>,
    ring_pop: Option<Entity<RingPop>>,
    /// The Add voice channel dialog's name field.
    voice_name: Option<Entity<TextInput>>,
    /// The Click prompt's tempo and beats fields, and what it says is wrong.
    click_fields: Option<(Entity<TextInput>, Entity<TextInput>)>,
    click_error: Option<&'static str>,
    /// Where cues and the chat's sounds go (the engine's voices); `None` plays nothing (tests, and
    /// without an engine).
    pub(super) cue_out: Option<crate::call::Cues>,
}

impl VoiceUi {
    /// Another room is on screen: a popover or a ring of the last one's people goes.
    pub(super) fn forget_people(&mut self) {
        (self.ears_open, self.ringing) = (None, None);
    }

    pub(super) fn cue(&mut self, cue: Option<Cue>) {
        if let (Some(c), Some(out)) = (cue, &self.cue_out) {
            out.play(
                pf_engine::Kind::Cue,
                &[super::call_model::cues::sound(c, super::sounds::RATE)],
            );
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_click_prompt_takes_a_tempo_and_a_meter() {
        assert_eq!(parse_click(" 96 ", "3"), Ok((96.0, 3)));
        assert!(parse_click("10", "4").is_err() && parse_click("120", "13").is_err());
        assert!(parse_click("fast", "4").is_err() && parse_click("120", "").is_err());
    }

    use super::*;
    use crate::palette::contrast;

    #[test]
    fn letters_and_status_read_on_their_colours() {
        for c in [
            0x0058_65f2,
            0x003b_a55c,
            0x00e6_7e22,
            0x00ed_4245,
            0x00eb_459e,
            0x009b_59b6,
            0x001a_bc9c,
            0x00f0_b232,
        ] {
            assert!(contrast(ink_on(c), c) >= 3.0, "{c:06x}: {}", contrast(ink_on(c), c));
        }
        for fg in [pal().text, pal().muted] {
            assert!(contrast(fg, pal().well) >= 4.5, "{fg:06x} on the well");
        }
    }

    #[test]
    fn a_tint_is_twelve_percent_of_the_colour() {
        assert_eq!(tint(GREEN, GREEN), GREEN);
        // white over 0x181825: 12% of the way, 0x34, and 0x3f for the blue
        assert_eq!(tint(0x00ff_ffff, 0x0018_1825), 0x0034_343f);
    }

    #[test]
    fn a_tile_that_leaves_stays_in_its_place_while_it_fades() {
        use pf_proto::Voice;
        let people = crate::views::call_model::tests::roster();
        let all = call_screen(&people, &CallFeed::default()).unwrap().tiles;
        assert!(
            all.len() > 1
                && all
                    .iter()
                    .all(|t| people.members.iter().any(|p| p.voice != Voice::Out && p.id == t.id))
        );
        let (mut left, at) = (Left::default(), gpui::Instant::now());
        left.merge("lounge", &all, at);
        let after = left.merge("lounge", &all[1..], at);
        assert_eq!(
            after.iter().map(|t| (t.0.id.clone(), t.1)).next(),
            Some((all[0].id.clone(), Stay::Leaving))
        );
        assert_eq!(after.len(), all.len());
        assert_eq!(left.merge("lounge", &all[1..], at + T_OUT).len(), all.len() - 1);
        // only a new tile fades in: the others are there already when a share moves them
        let later = left.merge("lounge", &all, at + T_3);
        assert_eq!(later[0].1, Stay::New);
        assert!(later[1..].iter().all(|t| t.1 == Stay::Here));
        // another channel starts clean
        assert_eq!(left.merge("studio", &[], at).len(), 0);
    }
}
