//! Draws `call_model`: the call view (a tile per person, the dock under them) and the sidebar's voice list.
//! Free functions over the model and one action callback, so the shell and `examples/call_demo.rs` draw the same thing.
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, Focusable, InteractiveElement, IntoElement,
    MouseButton, ObjectFit, ParentElement, Pixels, Point, RenderImage, Role, SharedString, StatefulInteractiveElement,
    Styled, StyledImage, Window, canvas, div, img, px, rgb, rgba, transparent_black,
};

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
    CallAction, CallFeed, CallScreen, DockButton, Mic, Status, TileVm, VoiceChannelVm, call_screen, fit_grid,
    my_channel, my_mic,
};
use super::call_model::{RING_MS, RingVm, Ringing, can_add_voice, channel_menu, ring_vm, voice_link};
use super::ears::{EarsPop, ears_vm};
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

/// `color` at 12% over the tile's own background: a camera-less tile tinted by its person's colour.
fn tint(color: u32) -> u32 {
    let mix = |shift: u32| {
        let (c, b) = ((color >> shift) & 0xff, (TILE >> shift) & 0xff);
        ((c * 12 + b * 88) / 100) << shift
    };
    mix(16) | mix(8) | mix(0)
}

fn avatar(t: &TileVm, size: f32) -> gpui::Div {
    let dot = (size * 0.3).max(8.);
    // the status dot sits on the picture's corner, ringed in the tile's own colour so it reads on any picture
    let status = div()
        .absolute()
        .right(gpui::rems(-1. / 16.))
        .bottom(gpui::rems(-1. / 16.))
        .size(px(dot))
        .rounded_full()
        .border_2()
        .border_color(rgb(tint(t.color)))
        .bg(rgb(super::people::dot_color(t.shown)));
    if let Some(i) = t.pic.as_deref().and_then(super::people::pic_image) {
        return div()
            .relative()
            .flex_none()
            .size(px(size))
            .child(gpui::img(i).size_full().rounded_full())
            .child(status);
    }
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(t.color))
        .text_color(rgb(ink_on(t.color)))
        .text_size(px(size * 0.45))
        .font_weight(gpui::FontWeight::BOLD)
        .child(t.initial.clone())
        .child(status)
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
    /// The shares: they fill the area and the tiles become a strip under them.
    pub stage: Option<AnyElement>,
    /// Each camera that's on, drawn in its person's tile (yours mirrored).
    pub cameras: BTreeMap<MemberId, Arc<RenderImage>>,
    /// Who is sharing their screen: LIVE on their tile.
    pub live: BTreeSet<MemberId>,
    /// Flip, on your own tile while your camera is on.
    pub flip: Option<AnyElement>,
}

/// The strip's tile width while a share fills the area.
const STRIP_W: f32 = 176.0;

/// A small marker chip (their mic, Mute for me).
fn chip(text: &'static str) -> gpui::Div {
    div()
        .px_1()
        .rounded_sm()
        .bg(rgb(crate::mixer::look::LED_AMBER))
        .text_color(rgb(0x001b_1d20))
        .text_xs()
        .child(text)
}

/// The marks after a name: you, their mic, Mute for me, Connecting…, their delay and bars.
fn marks(t: &TileVm, key: &str) -> Vec<gpui::AnyElement> {
    // tiles are dark in every theme; the sidebar's rows are the theme's
    let (colors, muted) = if key == "tile" {
        ([RED, AMBER, GREEN], ON_TILE_MUTED)
    } else {
        ([pal().error, pal().caution, pal().positive], pal().muted)
    };
    let mut out = Vec::new();
    if t.you {
        out.push(div().text_color(rgb(muted)).child("you").into_any_element());
    }
    if let Some(m) = t.mic.label() {
        out.push(
            chip(if t.mic == Mic::Deafened { "deafened" } else { "mic off" })
                .id(SharedString::from(format!("{key}-mic-{}", t.id.0)))
                .role(Role::Image)
                .aria_label(m)
                .into_any_element(),
        );
    }
    if t.muted_for_me {
        out.push(
            chip("muted for you")
                .id(SharedString::from(format!("{key}-mfm-{}", t.id.0)))
                .role(Role::Image)
                .aria_label("Muted for you")
                .into_any_element(),
        );
    }
    if t.connecting {
        // a narrow row cuts it with dots, not mid-letter
        let word = div()
            .min_w(gpui::px(0.))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis();
        out.push(word.text_color(rgb(colors[1])).child("Connecting…").into_any_element());
    }
    if let (Some(d), Some(level), Some(text)) = (&t.delay, t.bars, &t.tip) {
        out.push(
            div()
                .id(SharedString::from(format!("{key}-ms-{}", t.id.0)))
                .tooltip(tip(text.clone()))
                .text_color(rgb(muted))
                .child(d.clone())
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

fn tile(t: &TileVm, w: f32, extras: &mut Extras, on: &OnAction) -> gpui::Stateful<gpui::Div> {
    let h = w / ASPECT;
    let face = match extras.cameras.get(&t.id) {
        // a camera fills its tile (cover), as today
        Some(c) => img(c.clone())
            .absolute()
            .inset_0()
            .size_full()
            .object_fit(ObjectFit::Cover)
            .into_any_element(),
        None => avatar(t, (h * 0.3).clamp(40.0, 72.0)).into_any_element(),
    };
    let live = extras.live.contains(&t.id).then(|| {
        div()
            .absolute()
            .top(px(8.))
            .left(px(8.))
            .px_1()
            .rounded_sm()
            .bg(rgb(RED))
            .text_color(rgb(0x00ff_ffff))
            .text_xs()
            .font_weight(gpui::FontWeight::BOLD)
            .child("LIVE")
    });
    let flip = if t.you { extras.flip.take() } else { None };
    let el = div()
        .id(("tile", t.id.0))
        .relative()
        .flex_none()
        .w(px(w))
        .h(px(h))
        .rounded_lg()
        .overflow_hidden()
        .bg(rgb(tint(t.color)))
        // the speaking ring: always 3 px, only its colour changes, so nothing moves
        .border_3()
        .border_color(if t.speaking {
            rgb(GREEN).into()
        } else {
            transparent_black()
        })
        .opacity(if t.connecting { 0.55 } else { 1.0 })
        .flex()
        .items_center()
        .justify_center()
        .child(face)
        .children(live)
        .children(flip.map(|f| div().absolute().top(px(6.)).right(px(6.)).child(f)))
        .child(
            div()
                .absolute()
                .left(gpui::rems(8. / 16.))
                .bottom(gpui::rems(8. / 16.))
                .max_w(px(w - 16.))
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_0p5()
                .rounded_md()
                .overflow_hidden()
                .bg(rgba(0x0000_0099))
                .text_color(rgb(0x00ff_ffff))
                .text_sm()
                .child(
                    // the name keeps its room; marks past the edge are cut instead
                    div().flex_shrink_0().whitespace_nowrap().child(t.name.clone()),
                )
                .children(marks(t, "tile")),
        );
    opens_ears(el, t, on)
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

fn dock_button(b: &DockButton, on: &OnAction) -> gpui::Stateful<gpui::Div> {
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
    // amber = muted, red = leaving or stopping
    let amber = lit && matches!(b.id, "mute" | "deafen");
    let fill = match (amber, b.apart || lit) {
        (true, _) => crate::mixer::look::LED_AMBER,
        (false, true) => crate::palette::RED,
        _ => pal().row,
    };
    let ink = match (amber, b.apart || lit) {
        (true, _) => 0x001b_1d20,
        (false, true) => 0x00ff_ffff,
        _ => pal().text,
    };
    let (action, a) = (b.action.clone(), on.clone());
    let mut el = focus_ring(div().id(b.id))
        .role(Role::Button)
        .aria_label(b.label)
        .tooltip(tip(b.label))
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .size(gpui::rems(44. / 16.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(fill))
        .on_click(move |_, w, cx| a(action.clone(), w, cx))
        .child(crate::widgets::icon(glyph, 22., rgb(ink)));
    if let Some(p) = b.pressed {
        el = el.aria_toggled(p.into());
    }
    if b.apart {
        el = el.ml_4();
    }
    el
}

/// The dock: the call's controls, Deafen with its output arrow and right-click.
fn call_dock(s: &CallScreen, on: &OnAction) -> gpui::Stateful<gpui::Div> {
    div()
        .id("call-dock")
        .role(Role::Toolbar)
        .aria_label("Call controls")
        .flex()
        .items_center()
        .gap_2()
        .p_2()
        .rounded_full()
        .bg(rgb(pal().panel))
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
}

/// The call view: the channel and status, the tiles fitted into what `measured` says is left, the dock under them.
/// While someone shares (`x.stage`), the share fills the area and the tiles become a strip under it, as today.
pub fn call_area(s: &CallScreen, mut x: Extras, measured: &Measured, on: &OnAction) -> gpui::Div {
    let status_color = if s.status == Status::Connecting {
        pal().caution
    } else {
        pal().positive
    };
    let dock = call_dock(s, on);
    let head = div()
        .w_full()
        .flex()
        .items_center()
        .gap_2()
        .child(crate::widgets::icon("volume-2", 20., rgb(pal().muted)))
        .child(div().font_weight(gpui::FontWeight::BOLD).child(s.channel.clone()))
        .child(
            div()
                .id("voice-status")
                .role(Role::Status)
                .text_color(rgb(status_color))
                .aria_label(s.status.text())
                .child(s.status.text()),
        );
    let area = div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .p_2()
        .bg(rgb(pal().deep))
        .text_color(rgb(pal().text))
        .child(head);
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
        for t in &s.tiles {
            strip = strip.child(tile(t, STRIP_W, &mut x, on));
        }
        return area
            .child(div().w_full().flex_1().min_h(px(0.)).flex().child(stage))
            .child(crate::widgets::scroll("call-strip-bar", strip))
            .child(dock);
    }
    let (width, height) = measured.get();
    let (cols, w) = fit_grid(s.tiles.len(), width, height, ASPECT, GAP);
    // the grid's own width, so the tiles wrap after `cols` of them
    let grid_w = cols as f32 * w + (cols - 1) as f32 * GAP;
    let mut grid = div().w(px(grid_w)).flex().flex_wrap().justify_center().gap_2();
    for t in &s.tiles {
        grid = grid.child(tile(t, w, &mut x, on));
    }
    let m = measured.clone();
    // a resize re-fits the tiles on the next frame (today's ResizeObserver)
    let measure = canvas(
        move |b, w, _| {
            let size = (f32::from(b.size.width), f32::from(b.size.height));
            // a refresh asked for mid-draw is dropped, so ask for it once this frame is done
            if m.replace(size) != size {
                w.on_next_frame(|w, _| w.refresh());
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
        middle = middle.child(div().text_color(rgb(pal().muted)).child("Waiting for friends to join…"));
    }
    area.child(middle).child(dock)
}

/// Who is in a voice channel (or a song's jam voice), a row each under it.
pub(super) fn voice_people(c: &VoiceChannelVm, on: &OnAction) -> Vec<gpui::Stateful<gpui::Div>> {
    (c.people.iter())
        .map(|p| {
            let row = div()
                .id(("voice-row", p.id.0))
                .pl(gpui::rems(26. / 16.))
                .py(gpui::rems(3. / 16.))
                .flex()
                .items_center()
                .gap_2()
                .overflow_hidden()
                .text_sm()
                .text_color(rgb(if p.speaking { pal().text } else { pal().muted }))
                .child(avatar(p, 24.0).border_2().border_color(if p.speaking {
                    rgb(pal().positive).into()
                } else {
                    transparent_black()
                }))
                .child(div().flex_shrink_0().whitespace_nowrap().child(p.name.clone()))
                .children(marks(p, "row"));
            opens_ears(row, p, on)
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
    on: &OnAction,
    mut renaming: Option<(String, gpui::AnyElement)>,
) -> gpui::Div {
    let mut head = div()
        .flex()
        .items_center()
        .justify_between()
        .px_2()
        .pt_4()
        .pb_1()
        .text_size(gpui::rems(12. / 16.))
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(rgb(crate::palette::current().muted))
        .child("VOICE CHANNELS");
    if can_add {
        let a = on.clone();
        head = head.child(
            focus_ring(div().id("add-voice"))
                .role(Role::Button)
                .aria_label("Add a voice channel")
                .tooltip(tip("Add a voice channel"))
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(gpui::rems(6. / 16.))
                .px_2()
                .py(gpui::rems(5. / 16.))
                .rounded(gpui::rems(4. / 16.))
                .on_click(move |_, w, cx| a(CallAction::AskVoiceName, w, cx))
                .child(crate::widgets::icon("plus", 16., rgb(pal().muted))),
        );
    }
    let mut out = div().flex().flex_col().gap_1().child(head);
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
                    .py(gpui::rems(5. / 16.))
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
        out = out.child(
            focus_ring(div().id(SharedString::from(format!("voice-channel-{}", c.name))))
                .role(Role::Button)
                .aria_label(label)
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(gpui::rems(6. / 16.))
                .px_2()
                .py(gpui::rems(5. / 16.))
                .rounded(gpui::rems(4. / 16.))
                .hover(|s| s.bg(rgb(pal().row)))
                .text_color(rgb(if c.here { pal().text } else { pal().muted }))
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
                .child(c.name.clone())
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

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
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
        for fg in [pal().positive, pal().caution, pal().text, pal().muted] {
            assert!(contrast(fg, pal().deep) >= 4.5, "{fg:06x} on the well");
        }
    }

    #[test]
    fn a_tint_is_twelve_percent_of_the_colour() {
        assert_eq!(tint(TILE), TILE);
        // white over 0x181825: (255 × 12 + 0x18 × 88) / 100 = 0x33, and 0x3f for the blue
        assert_eq!(tint(0x00ff_ffff), 0x0033_333f);
    }
}
