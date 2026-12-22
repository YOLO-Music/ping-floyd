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
pub use ring::RingPop;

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
        out.push(div().text_color(rgb(colors[1])).child("Connecting…").into_any_element());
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
                .child(c.name.clone()),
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

impl Shell {
    /// A friend rings us: the dialog, and a trill every 3 s while it has its tone, until it stops or 20 s pass.
    pub(super) fn rang(&mut self, from: MemberId, channel: String, cx: &mut Context<Self>) {
        let since_ms = now_ms();
        self.voice_ui.ringing = Some(Ringing {
            from: from.clone(),
            channel,
            since_ms,
        });
        let ui = &self.voice_ui;
        if let Some(v) = (ui.ringing.as_ref())
            .and_then(|r| ring_vm(r, &self.people, &ui.feed, since_ms))
            .filter(|v| v.tone)
        {
            self.ring_attention(&v.title, from, cx);
        }
        cx.spawn(async move |this, cx| {
            let mut at = 0;
            while at < RING_MS {
                let ringing = this.update(cx, |s, cx| {
                    let ui = &s.voice_ui;
                    let vm = (ui.ringing.as_ref())
                        .filter(|r| r.since_ms == since_ms) // a newer ring runs its own
                        .and_then(|r| ring_vm(r, &s.people, &ui.feed, now_ms()));
                    if vm.as_ref().is_some_and(|v| v.tone) {
                        s.voice_ui.cue(Some(Cue::Ring));
                    }
                    cx.notify();
                    vm.is_some()
                });
                if !matches!(ringing, Ok(true)) {
                    return;
                }
                let step = RING_EVERY_MS.min(RING_MS - at);
                cx.background_executor().timer(Duration::from_millis(step)).await;
                at += step;
            }
            // the time is up: the redraw drops the dialog
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn voice_action(&mut self, a: &CallAction, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let mine = my_channel(&self.people).map(str::to_string);
        if let Some(mic) = my_mic(&self.people, &self.voice_ui.feed) {
            // shortcut: the Notifications switch and jam takes join the rules once their settings land here
            let rules = BlipRules {
                in_voice: mine.is_some(),
                ..BlipRules::default()
            };
            self.voice_ui.cue(dock_cue(a, mic, rules));
        }
        if matches!(a, CallAction::RingJoin(_)) {
            self.voice_ui.ringing = None;
        }
        match a {
            // our own channel again: only show the call
            CallAction::JoinVoice(c) if mine.as_ref() == Some(c) => {}
            // shortcut: opened by keyboard it sits at the pointer, not by the focused tile; anchor it to the element then
            CallAction::OpenEars(id) => {
                self.voice_ui.ears_open = Some((id.clone(), at));
                self.ears_pop(cx).update(cx, |p, cx| p.opening(window, cx));
            }
            CallAction::CloseEars => {
                self.voice_ui.ears_open = None;
                self.ears_pop(cx).update(cx, |p, cx| p.closing(cx));
            }
            CallAction::OpenProfile(id) => {
                self.voice_ui.ears_open = None;
                self.ears_pop(cx).update(cx, |p, cx| p.closing(cx));
                // a frame later: the popover has given the focus back to its tile, so the card takes it from there and
                // returns it there when it closes
                let id = id.clone();
                cx.on_next_frame(window, move |s, w, cx| s.open_person(&id, w, cx));
            }
            // shortcut: opened by keyboard it sits at the pointer too; anchor it to the row then
            CallAction::ChannelMenu(name) => self.voice_menu(name, at, window, cx),
            CallAction::PersonMenu(id) => {
                self.person_menu(id, at, window, cx);
                if let (Some(l), Some(m)) = (self.voice_ui.feed.links.get(id), &self.menu) {
                    let (chips, info) = (l.chips(), l.tip());
                    let t: crate::widgets::Tooltip = Rc::new(tip(info.clone()));
                    m.menu.update(cx, |m, _| m.chips(chips, info, t));
                }
            }
            CallAction::DeleteVoice(name) => self.ask_delete_voice(name.clone(), window, cx),
            CallAction::RenameVoice(name) => self.start_channel_rename(true, name.clone(), window, cx),
            CallAction::CopyLink(name) => cx.write_to_clipboard(ClipboardItem::new_string(voice_link(name))),
            CallAction::AskVoiceName => self.ask_voice_name(window, cx),
            CallAction::RingDecline => self.voice_ui.ringing = None,
            CallAction::Share(on) => self.share_cmd(if *on {
                pf_core::ShareCommand::OpenPicker
            } else {
                pf_core::ShareCommand::StopShare
            }),
            CallAction::Mixer => self.toggle_mixer(cx),
            CallAction::OutputMenu(at) => self.output_menu(*at, window, cx),
            // the shared metronome lives in the jam room's core; the dock only starts and stops it
            // starting asks for the tempo and beats first (today's together popover); stopping needs no question
            CallAction::Click(true) => self.ask_click(window, cx),
            CallAction::Click(false) => self.send_command(Command::Jam(JamCmd::StopClick)),
            CallAction::Soundboard => self.open_board(window, cx),
            CallAction::Camera(on) => self.share_cmd(if *on {
                pf_core::ShareCommand::OpenCamera
            } else {
                pf_core::ShareCommand::StopCamera
            }),
            _ => {
                if let Some(c) = a.command() {
                    self.send_command(c);
                }
            }
        }
        if matches!(a, CallAction::JoinVoice(_) | CallAction::RingJoin(_)) {
            self.voice_ui.show_chat = false;
            // macOS turned the mic off for us: friends would hear silence, so say where to allow it (#1031)
            if crate::platform::permission(crate::platform::Permission::Mic) == crate::platform::Access::Denied {
                self.notice = Some(crate::platform::how_to_allow(crate::platform::Permission::Mic));
            }
        }
        cx.notify();
    }

    /// A `pf:voice:<name>` link in chat: joins that voice channel (ours: shows the call); a notice when there's none.
    pub(super) fn voice_link_clicked(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.room.voice_channels.iter().any(|c| c == name) {
            let title = pf_core::people::voice_title(name);
            self.notice = Some(format!("There's no voice channel {title} in this room."));
            return cx.notify();
        }
        let at = window.mouse_position();
        self.voice_action(&CallAction::JoinVoice(name.to_owned()), at, window, cx);
    }

    pub(super) fn on_action(cx: &mut Context<Self>) -> OnAction {
        let this = cx.weak_entity();
        Rc::new(move |a, w, cx| {
            let at = w.mouse_position();
            this.update(cx, |s, cx| s.voice_action(&a, at, w, cx)).ok();
        })
    }

    /// The open popover's meters, from the feed's levels.
    pub(super) fn meter_ears(&mut self, cx: &mut Context<Self>) {
        let (Some((id, _)), Some(pop)) = (&self.voice_ui.ears_open, &self.voice_ui.pop) else {
            return;
        };
        let levels = super::ears::levels_of(&self.voice_ui.feed, id);
        pop.update(cx, |p, cx| {
            if let Some(vm) = p.vm.as_mut().filter(|vm| vm.levels != levels) {
                vm.levels = levels;
                cx.notify();
            }
        });
    }

    fn ears_pop(&mut self, cx: &mut Context<Self>) -> Entity<EarsPop> {
        self.voice_ui
            .pop
            .get_or_insert_with(|| cx.new(|_| EarsPop::default()))
            .clone()
    }

    fn ring_pop(&mut self, vm: Option<RingVm>, on: OnAction, cx: &mut Context<Self>) -> Entity<RingPop> {
        let pop = (self.voice_ui.ring_pop)
            .get_or_insert_with(|| cx.new(|_| RingPop::default()))
            .clone();
        pop.update(cx, |p, cx| {
            p.vm = vm;
            p.on = Some(on);
            cx.notify();
        });
        pop
    }

    /// The Output setting as a menu, by Deafen.
    pub(super) fn output_menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let vm = self.mixer.vm.borrow().clone();
        // during a take nothing here can be picked: what you hear on, and why, as lines
        // the picker's order and names, as a plain menu
        let items = (pf_core::device_groups(&vm.output_devices, false).into_iter())
            .flat_map(|g| g.rows)
            .filter(|_| !vm.taking)
            .map(|d| {
                let commands = self.mixer.commands.clone();
                let pick = Some(d.id).filter(|id| !id.is_empty());
                let pick = pf_core::MixerCommand::OutputDevice(pick);
                MenuItem::new(d.full, move |_, _| {
                    let _ = commands.send(pick.clone());
                })
                .hint(d.note)
                .checked(d.picked)
            })
            .collect();
        let mut notes: Vec<gpui::SharedString> = Vec::new();
        if vm.taking {
            let on = vm.output_devices.iter().find(|d| d.picked);
            notes.extend(on.map(|d| format!("You hear on {}", d.name).into()));
            notes.push("Stop the take to change the output".into());
        }
        if vm.output_devices.is_empty() {
            notes.push(vm.devices_text.unwrap_or_else(|| "No output device".into()).into());
        }
        notes.extend(vm.output_problem.map(Into::into));
        self.open_menu("Output device", at, items, window, cx);
        if let Some(m) = &self.menu {
            m.menu.update(cx, |m, _| m.notes = notes);
        }
    }

    fn voice_menu(&mut self, name: &str, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let list = super::call_model::voice_list(&self.room.voice_channels, &self.people, &self.voice_ui.feed);
        let Some(c) = list.iter().find(|c| c.name == name) else {
            return;
        };
        let on = Self::on_action(cx);
        let items = channel_menu(c, self.am_admin(), list.len())
            .into_iter()
            .map(|r| {
                let (on, action) = (on.clone(), r.action);
                let item = MenuItem::new(r.label, move |w, cx| on(action.clone(), w, cx));
                if r.danger { item.danger() } else { item }
            })
            .collect();
        self.open_menu(format!("{name} voice channel"), at, items, window, cx);
    }

    /// Admins: Delete asks first (as today), since it takes everyone in it out of voice.
    fn ask_delete_voice(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open_modal(
            format!("Delete the voice channel {name}?"),
            move |_, _, cx| {
                let name = name.clone();
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        crate::widgets::button::quiet("cancel", "Cancel")
                            .on_click(cx.listener(|s, _, w, cx| s.close_modal(w, cx))),
                    )
                    .child(crate::widgets::button::danger("delete", "Delete").on_click(cx.listener(
                        move |s, _, w, cx| {
                            if let Some(c) = CallAction::DeleteVoice(name.clone()).command() {
                                s.send_command(c);
                            }
                            s.close_modal(w, cx);
                        },
                    )))
                    .into_any_element()
            },
            window,
            cx,
        );
    }

    /// The Click button's prompt: tempo (20-300) and beats a bar (1-12), then everyone hears the click.
    fn ask_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (t1, t2) = (
            cx.new(|cx| TextInput::new("Tempo in beats per minute", "120", cx)),
            cx.new(|cx| TextInput::new("Beats in a bar", "4", cx)),
        );
        t1.update(cx, |t, cx| t.set_text("120", cx));
        t2.update(cx, |t, cx| t.set_text("4", cx));
        self.voice_ui.click_fields = Some((t1.clone(), t2));
        self.voice_ui.click_error = None;
        self.open_modal(
            "Click for everyone",
            move |s, _, cx| {
                let Some((t, b)) = s.voice_ui.click_fields.clone() else {
                    return div().into_any_element();
                };
                let go = cx.listener(|s, _, w, cx| s.start_click(w, cx));
                let mut col = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child("Tempo (beats a minute)")
                    .child(t)
                    .child("Beats in a bar")
                    .child(b);
                if let Some(e) = s.voice_ui.click_error {
                    col = col.child(
                        div()
                            .id("click-error")
                            .role(Role::Status)
                            .text_color(rgb(pal().error))
                            .child(e),
                    );
                }
                col.child(
                    div()
                        .flex()
                        .justify_end()
                        .child(super::button("click-start", "Start").on_click(go)),
                )
                .into_any_element()
            },
            window,
            cx,
        );
        window.focus(&t1.focus_handle(cx), cx);
    }

    fn start_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((t, b)) = self.voice_ui.click_fields.clone() else {
            return;
        };
        match parse_click(t.read(cx).text(), b.read(cx).text()) {
            Ok((bpm, beats)) => {
                self.voice_ui.click_fields = None;
                self.send_command(Command::Jam(JamCmd::Click {
                    bpm: Some(bpm),
                    beats: Some(beats),
                }));
                self.close_modal(window, cx);
            }
            Err(why) => {
                self.voice_ui.click_error = Some(why);
                self.announcer.say(why);
                cx.notify();
            }
        }
    }

    /// Admins: a name for a new voice channel (the room checks it and says why when it refuses).
    fn ask_voice_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let add = Rc::new(move |name: &str, w: &mut Window, cx: &mut App| {
            let name = name.to_string();
            this.update(cx, |s, cx| {
                if !name.trim().is_empty() {
                    s.voice_action(&CallAction::AddVoice(name), Point::default(), w, cx);
                    s.close_modal(w, cx);
                }
            })
            .ok();
        });
        let submit = add.clone();
        let field = cx.new(|cx| {
            TextInput::new("Voice channel name", "letters, numbers, - or _", cx)
                .on_submit(move |n, w, cx| submit(n, w, cx))
        });
        self.voice_ui.voice_name = Some(field.clone());
        self.open_modal(
            "Add a voice channel",
            move |s, _, _| {
                let Some(field) = s.voice_ui.voice_name.clone() else {
                    return div().into_any_element();
                };
                let f2 = field.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(field)
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(super::button("add-voice", "Add").on_click({
                                let add = add.clone();
                                move |_, w, cx| {
                                    let name = f2.read(cx).text().to_string();
                                    add(&name, w, cx);
                                }
                            })),
                    )
                    .into_any_element()
            },
            window,
            cx,
        );
        // after the modal opens, or it takes the focus back to the field when it closes
        window.focus(&field.focus_handle(cx), cx);
    }

    /// A new roster's knock or door, before it replaces ours (`set_people`), so none waits for a frame.
    pub(super) fn voice_roster(&mut self, next: &PeopleVm) {
        let deafened = my_mic(&self.people, &self.voice_ui.feed).is_some_and(|m| m.1);
        self.voice_ui.cue(roster_cues(&self.people, next, deafened));
        if let Some(out) = &self.voice_ui.cue_out
            && super::in_voice(&self.people)
            && !super::in_voice(next)
        {
            out.stop_kind(pf_engine::Kind::Board); // Leave stops soundboard sounds
        }
    }

    /// The Store's call state into the feed: our Mute and Deafen as pressed, and Mute friends' instruments.
    pub(super) fn sync_feed(&mut self) {
        let call = &self.room.call;
        if let Some(out) = &self.voice_ui.cue_out {
            if call.deafened && self.voice_ui.feed.mic.is_none_or(|m| !m.1) {
                out.stop_kind(pf_engine::Kind::Board); // Deafen stops soundboard sounds and holds the rest
            }
            out.deafen(call.deafened);
        }
        self.voice_ui.feed.mic = Some((call.muted, call.deafened));
        self.voice_ui.feed.instruments_off = call.instruments_off;
    }

    /// The sidebar's voice channels and who is in each, the quick popover when one is open, and in the chat view our
    /// dock (Mute, Deafen, Leave), as today keeps them by your name there.
    pub(super) fn render_voice_list(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let on = Self::on_action(cx);
        let list = super::call_model::voice_list(&self.room.voice_channels, &self.people, &self.voice_ui.feed);
        let feed = &self.voice_ui.feed;
        let open = self.voice_ui.ears_open.clone();
        // a friend who left voice takes their popover with them
        let vm = open
            .as_ref()
            .and_then(|(id, _)| ears_vm(&self.people, feed, id, now_ms()));
        let pop = self.ears_pop(cx);
        if vm.is_none() && self.voice_ui.ears_open.take().is_some() {
            pop.update(cx, |p, cx| p.closing(cx));
        }
        pop.update(cx, |p, cx| {
            p.vm = vm;
            p.at = open.map_or_else(Point::default, |(_, at)| at);
            p.on = Some(on.clone());
            cx.notify();
        });
        let can_add = can_add_voice(self.am_admin(), list.len());
        let ring =
            (self.voice_ui.ringing.as_ref()).and_then(|r| ring_vm(r, &self.people, &self.voice_ui.feed, now_ms()));
        if ring.is_none() {
            self.voice_ui.ringing = None;
        }
        let renaming = (list.iter()).find_map(|c| Some((c.name.clone(), self.renaming(true, &c.name)?.element())));
        voice_list(&list, can_add, &on, renaming)
            .child(pop)
            .child(self.ring_pop(ring, on, cx))
    }

    /// The middle column is the call, with its dock.
    pub(super) fn call_shown(&self) -> bool {
        !(self.voice_ui.show_chat || self.pane == super::Pane::Jam && self.jam_window.is_none())
            && call_screen(&self.people, &self.voice_ui.feed).is_some()
    }

    /// The call view, while we are in voice and haven't picked a text channel.
    pub(super) fn render_call(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if self.voice_ui.show_chat {
            return None;
        }
        let mut s = call_screen(&self.people, &self.voice_ui.feed)?;
        // a song's jam voice goes by the song's name
        s.channel = self.voice_name(s.channel);
        let me = s.tiles.iter().find(|t| t.you).map(|t| t.id.clone());
        let extras = self.call_extras(me, window, cx);
        Some(call_area(&s, extras, &self.voice_ui.measured, &Self::on_action(cx)))
    }
}

/// The Click prompt's two fields as a tempo and a meter, or what is wrong with them.
fn parse_click(bpm: &str, beats: &str) -> Result<(f64, u32), &'static str> {
    let bpm = bpm.trim().parse::<f64>().ok().filter(|b| (20.0..=300.0).contains(b));
    let beats = beats.trim().parse::<u32>().ok().filter(|b| (1..=12).contains(b));
    match (bpm, beats) {
        (Some(b), Some(m)) => Ok((b, m)),
        (None, _) => Err("Tempo is 20 to 300 beats a minute."),
        _ => Err("Beats in a bar is 1 to 12."),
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
