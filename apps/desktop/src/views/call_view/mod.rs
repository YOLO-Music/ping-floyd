//! Draws `call_model`: the call view (a tile per person, the dock under them) and the sidebar's voice list.
//! Free functions over the model and one action callback, so the shell and `examples/call_demo.rs` draw the same thing.
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, Focusable, Instant, InteractiveElement, IntoElement,
    MouseButton, ObjectFit, ParentElement, Pixels, Point, RenderImage, Role, SharedString, StatefulInteractiveElement,
    Styled, StyledImage, Window, canvas, div, img, px, rgb, rgba,
};

use crate::widgets::motion::{self, Eased, T_3, T_OUT, glide};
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

pub(super) const TILE: u32 = 0x0018_1825; // shortcut: a fixed dark tile under the person's tint, as the shares' black; theme it with the call area
// the call's own colours; the rest are the theme's (its contrast test covers those, ours is below)
pub(super) const GREEN: u32 = 0x00a6_e3a1;
const AMBER: u32 = 0x00f9_e2af;
const ON_TILE_MUTED: u32 = 0x00b5_bac1;
const RED: u32 = crate::palette::RED;
const ASPECT: f32 = 16.0 / 9.0;
const GAP: f32 = 8.0;

pub(super) use crate::widgets::tooltip::tip;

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
fn bars(id: SharedString, level: u8, text: &str, colors: [u32; 3]) -> gpui::Stateful<gpui::Div> {
    let color = colors[usize::from(level.clamp(1, 3) - 1)];
    let mut b = div()
        .id(id)
        .role(Role::Image)
        .aria_label(text.to_string())
        .tooltip(tip(text.to_string()))
        .flex()
        .items_end()
        .gap_px()
        .h(gpui::rems(10. / 16.));
    for (i, h) in [4.0, 7.0, 10.0].into_iter().enumerate() {
        let on = i < usize::from(level);
        b = b.child(
            div()
                .w(gpui::rems(3. / 16.))
                .h(px(h))
                .bg(rgb(if on { color } else { pal().row })),
        );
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
}

impl Extras {
    fn aspect(&self) -> f32 {
        if self.phone { 1. } else { ASPECT }
    }
}

/// The strip's tile width while a share fills the area.
const STRIP_W: f32 = 176.0;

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
    let tile = key == "tile";
    let (colors, muted) = if tile && !pal().light() {
        ([RED, AMBER, GREEN], ON_TILE_MUTED)
    } else {
        ([pal().error, pal().caution, pal().positive], pal().muted)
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
    if let (Some(d), Some(level), Some(text)) = (&t.delay, t.bars, &t.tip) {
        out.push(
            soft(d.clone().into())
                .id(SharedString::from(format!("{key}-ms-{}", t.id.0)))
                .tooltip(tip(text.clone()))
                .text_size(FS_XS)
                .into_any_element(),
        );
        out.push(bars(format!("{key}-bars-{}", t.id.0).into(), level, text, colors).into_any_element());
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
    // GPUI clicks a focused element on Enter and Space itself
    focus_ring(el)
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
        .on_click(move |_, w, cx| a(CallAction::OpenEars(id.clone()), w, cx))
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

fn tile(t: &TileVm, w: f32, extras: &mut Extras, on: &OnAction, leaving: bool) -> Eased {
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
        None => avatar(t, (w * 0.3).clamp(40.0, 72.0), base, true).into_any_element(),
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
        .left(u(6.))
        .bottom(u(6.))
        .max_w(px((w - 52.).max(60.)))
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .py(u(2.))
        .rounded(R_SM)
        .overflow_hidden()
        // today: a dark chip, a light one in a light theme
        .bg(rgba(if pal().light() { 0xffff_ffeb } else { 0x0000_00a6 }))
        .text_color(rgb(if pal().light() { pal().text } else { 0x00ff_ffff }))
        .text_size(FS_SM)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(
            super::people::styled_name(&t.name, t.profile.as_ref())
                .min_w(px(0.))
                .truncate(),
        )
        .children(marks(t, "tile"));
    let el = div()
        .id(("tile", t.id.0))
        .relative()
        .flex_none()
        .w(px(w))
        .h(px(h))
        .rounded(R_MD)
        .overflow_hidden()
        .bg(rgb(base))
        .opacity(if t.connecting { 0.55 } else { 1.0 })
        .flex()
        .items_center()
        .justify_center()
        .child(face)
        .children(live)
        .children(flip.map(|f| div().absolute().top(px(6.)).right(px(6.)).child(f)))
        .child(caption)
        .child(ring(t));
    let el = opens_ears(el, t, on).enter(Enter::FADE, T_3).leaving(leaving);
    if t.you {
        el
    } else {
        el.hover_ease(move |s| s.bg(rgb(crate::palette::mix(base, 0x00ff_ffff, 0.04))))
    }
}

/// Tiles that just left the call, kept in their places while they fade (today's `.ptile.leaving`).
#[derive(Default)]
pub struct Left {
    channel: String,
    now: Vec<TileVm>,
    gone: Vec<(usize, TileVm, Instant)>,
}

impl Left {
    /// Takes this frame's tiles; gives back what to draw, each with whether it is on its way out.
    fn merge(&mut self, channel: &str, tiles: &[TileVm], at: Instant) -> Vec<(TileVm, bool)> {
        if self.channel != channel {
            *self = Self {
                channel: channel.to_owned(),
                ..Self::default()
            };
        }
        let here = |id: &MemberId| tiles.iter().any(|t| t.id == *id);
        self.gone
            .retain(|(_, t, since)| at.duration_since(*since) < T_OUT && !here(&t.id));
        for (i, t) in self.now.iter().enumerate() {
            if !here(&t.id) {
                self.gone.push((i, t.clone(), at));
            }
        }
        self.now = tiles.to_vec();
        let mut out: Vec<_> = tiles.iter().map(|t| (t.clone(), false)).collect();
        for (i, t, _) in &self.gone {
            out.insert((*i).min(out.len()), (t.clone(), true));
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
        "dock-click" => "timer",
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
        .tooltip(tip(b.label))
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
        .on_click(move |_, w, cx| a(action.clone(), w, cx))
        .child(crate::widgets::icon(glyph, 20., rgb(ink)));
    if let Some(p) = b.pressed {
        el = el.aria_toggled(p.into());
    }
    if b.apart {
        el = el.ml(u(8.));
    }
    el
}

/// The dock: the call's controls, Deafen with its output arrow and right-click.
pub(in crate::views) fn call_dock(s: &CallScreen, on: &OnAction) -> Eased {
    div()
        .id("call-dock")
        .role(Role::Toolbar)
        .aria_label("Call controls")
        .flex()
        .items_center()
        .flex_none()
        .gap(u(6.))
        .p(u(6.))
        .mb_2()
        .rounded(R_LG)
        .bg(rgb(pal().panel))
        .shadow(crate::widgets::tokens::elev_2())
        .children(s.dock.iter().flat_map(|b| {
            let button = dock_button(b, on);
            if b.id != "deafen" {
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
        .enter(Enter::RISE, T_3)
}

/// The call view: the channel and status, the tiles fitted into what `measured` says is left, the dock under them.
/// While someone shares (`x.stage`), the share fills the area and the tiles become a strip under it, as today.
pub fn call_area(s: &CallScreen, mut x: Extras, measured: &Measured, left: &mut Left, on: &OnAction) -> gpui::Div {
    let dock = call_dock(s, on);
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
            .max_w_full()
            .flex()
            .gap_2()
            .overflow_x_scroll();
        for (t, leaving) in &tiles {
            strip = strip.child(tile(t, STRIP_W, &mut x, on, *leaving));
        }
        return area
            .child(div().w_full().flex_1().min_h(px(0.)).flex().child(stage))
            .child(crate::widgets::scroll("call-strip-bar", strip))
            .child(dock);
    }
    let (width, height) = measured.get();
    let (cols, w) = fit_grid(tiles.len(), width - 2. * GAP, height, x.aspect(), GAP);
    // the grid's own width, so the tiles wrap after `cols` of them
    let grid_w = cols as f32 * w + (cols - 1) as f32 * GAP;
    // a short last row starts at the left, as today's grid
    // `px`, not `gap_2`: the fit counts GAP, and a zoomed rem gap wrapped every row early (one tile under another)
    let mut grid = div().w(px(grid_w)).flex().flex_wrap().gap(px(GAP));
    for (t, leaving) in &tiles {
        grid = grid.child(glide(
            ("glide", t.id.0),
            (width, height),
            tile(t, w, &mut x, on, *leaving),
        ));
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
    if s.alone {
        let words = div().text_size(FS_MD).text_color(rgb(pal().muted));
        middle = middle.child(words.child("Waiting for friends to join…"));
    }
    area.child(middle).child(dock)
}

/// Who is in a voice channel (or a song's jam voice), a row each under it.
pub(super) fn voice_people(c: &VoiceChannelVm, on: &OnAction) -> Vec<Eased> {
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
                .pl(u(18.))
                .pr_2()
                .py(u(3.))
                .rounded(R_XS)
                .flex()
                .items_center()
                .gap_2()
                .overflow_hidden()
                .text_size(FS_UI)
                .text_color(rgb(if p.speaking { pal().text } else { pal().muted }))
                .opacity(if p.connecting { 0.55 } else { 1.0 })
                // today: presence, name style and marks only in the call we are in; other channels are plain rows
                .child(avatar(p, 24.0, pal().panel, c.here).children(speaking))
                .child(
                    if c.here {
                        super::people::styled_name(&p.name, p.profile.as_ref())
                    } else {
                        div().child(p.name.clone())
                    }
                    .min_w(px(0.))
                    .truncate(),
                )
                .children(c.here.then(|| marks(p, "row")).into_iter().flatten());
            let row = opens_ears(row, p, on).eased();
            if p.you {
                row
            } else {
                row.hover_ease(|s| s.bg(rgba(pal().wash_1)))
            }
        })
        .collect()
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
    let mut out = div().flex().flex_col().gap(u(1.)).child(head);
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
            out = out.children(voice_people(c, on));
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
                .on_click(move |_, w, cx| a(CallAction::JoinVoice(name.clone()), w, cx))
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
                .child(crate::widgets::icon(
                    "volume-2",
                    18.,
                    rgb(if c.here { pal().positive } else { pal().muted }),
                ))
                .child(
                    div()
                        .min_w(px(0.))
                        .truncate()
                        .child(pf_core::people::voice_title(&c.name)),
                )
                .children(c.elsewhere.then(join_here)),
        );
        out = out.children(voice_people(c, on));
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
        assert_eq!(tint(TILE, TILE), TILE);
        // white over 0x181825: 12% of the way, 0x34, and 0x3f for the blue
        assert_eq!(tint(0x00ff_ffff, TILE), 0x0034_343f);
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
            Some((all[0].id.clone(), true))
        );
        assert_eq!(after.len(), all.len());
        assert_eq!(left.merge("lounge", &all[1..], at + T_OUT).len(), all.len() - 1);
        // another channel starts clean
        assert_eq!(left.merge("studio", &[], at).len(), 0);
    }
}
