//! Draws `call_model`: the call view (a tile per person, the dock under them) and the sidebar's voice list.
//! Free functions over the model and one action callback, so the shell and `examples/call_demo.rs` draw the same thing.
use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyView, App, AppContext, Context, InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, canvas, div, px, rgb, rgba, transparent_black,
};

use super::Shell;
use super::call_model::{
    CallAction, CallFeed, CallScreen, DockButton, Mic, Status, TileVm, VoiceChannelVm, call_screen, fit_grid,
};

/// Runs a voice UI action; the shell turns it into a `Command`.
pub type OnAction = Rc<dyn Fn(CallAction, &mut Window, &mut App)>;

const WELL: u32 = 0x0011_111b;
const TILE: u32 = 0x0018_1825;
const PANEL: u32 = 0x0031_3244;
const RAISED: u32 = 0x0045_475a;
const TEXT: u32 = 0x00cd_d6f4;
const MUTED_TEXT: u32 = 0x00a6_adc8;
const GREEN: u32 = 0x00a6_e3a1;
const AMBER: u32 = 0x00f9_e2af;
const RED: u32 = 0x00f3_8ba8;
const ASPECT: f32 = 16.0 / 9.0;
const GAP: f32 = 8.0;

/// The space the tiles have, as last laid out (the grid fits itself to it).
pub type Measured = Rc<Cell<(f32, f32)>>;

/// A styled tooltip (the dock's, the bars'), not the OS's.
struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(rgb(PANEL))
            .text_color(rgb(TEXT))
            .text_xs()
            .child(self.0.clone())
    }
}

fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

/// `color` at 12% over the tile's own background: a camera-less tile tinted by its person's colour.
fn tint(color: u32) -> u32 {
    let mix = |shift: u32| {
        let (c, b) = ((color >> shift) & 0xff, (TILE >> shift) & 0xff);
        ((c * 12 + b * 88) / 100) << shift
    };
    mix(16) | mix(8) | mix(0)
}

fn avatar(t: &TileVm, size: f32) -> gpui::Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(t.color))
        .text_color(rgb(0x00ff_ffff))
        .text_size(px(size * 0.45))
        .font_weight(gpui::FontWeight::BOLD)
        .child(t.initial.clone())
}

/// 1–3 bars in green, amber or red, with the connection in their tooltip.
fn bars(id: SharedString, level: u8, text: &str) -> gpui::Stateful<gpui::Div> {
    let color = [RED, AMBER, GREEN][usize::from(level.clamp(1, 3) - 1)];
    let mut b = div()
        .id(id)
        .role(Role::Image)
        .aria_label(text.to_string())
        .tooltip(tip(text.to_string()))
        .flex()
        .items_end()
        .gap_px()
        .h(px(10.));
    for (i, h) in [4.0, 7.0, 10.0].into_iter().enumerate() {
        let on = i < usize::from(level);
        b = b.child(div().w(px(3.)).h(px(h)).bg(rgb(if on { color } else { RAISED })));
    }
    b
}

/// A small marker chip (their mic, Mute for me).
fn chip(text: &'static str) -> gpui::Div {
    div()
        .px_1()
        .rounded_sm()
        .bg(rgb(RED))
        .text_color(rgb(WELL))
        .text_xs()
        .child(text)
}

/// The marks after a name: you, their mic, Mute for me, Connecting…, their delay and bars.
fn marks(t: &TileVm, key: &str) -> Vec<gpui::AnyElement> {
    let mut out = Vec::new();
    if t.you {
        out.push(div().text_color(rgb(MUTED_TEXT)).child("you").into_any_element());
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
        out.push(div().text_color(rgb(AMBER)).child("Connecting…").into_any_element());
    }
    if let (Some(d), Some(level), Some(text)) = (&t.delay, t.bars, &t.tip) {
        out.push(
            div()
                .id(SharedString::from(format!("{key}-ms-{}", t.id.0)))
                .tooltip(tip(text.clone()))
                .text_color(rgb(MUTED_TEXT))
                .child(d.clone())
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
    let (id, a, b) = (t.id.clone(), on.clone(), on.clone());
    let key_id = id.clone();
    el.role(Role::Button)
        .aria_label(format!("{}: volume, mute", t.name))
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .on_click(move |_, w, cx| a(CallAction::OpenEars(id.clone()), w, cx))
        .on_key_down(move |e, w, cx| {
            if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                b(CallAction::OpenEars(key_id.clone()), w, cx);
                cx.stop_propagation();
            }
        })
}

fn tile(t: &TileVm, w: f32, on: &OnAction) -> gpui::Stateful<gpui::Div> {
    let h = w / ASPECT;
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
        .child(avatar(t, (h * 0.3).clamp(40.0, 72.0)))
        .child(
            div()
                .absolute()
                .left(px(8.))
                .bottom(px(8.))
                .max_w(px(w - 16.))
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_0p5()
                .rounded_md()
                .bg(rgba(0x0000_0099))
                .text_color(rgb(TEXT))
                .text_sm()
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(t.name.clone()),
                )
                .children(marks(t, "tile")),
        );
    opens_ears(el, t, on)
}

fn dock_button(b: &DockButton, on: &OnAction) -> gpui::Stateful<gpui::Div> {
    let glyph = match b.id {
        "mute" => "🎙",
        "deafen" => "🎧",
        "leave-voice" => "📞",
        _ => "•",
    };
    let fill = if b.apart || b.pressed == Some(true) {
        RED
    } else {
        RAISED
    };
    let (action, a, k) = (b.action.clone(), on.clone(), on.clone());
    let key_action = action.clone();
    let mut el = div()
        .id(b.id)
        .role(Role::Button)
        .aria_label(b.label)
        .tooltip(tip(b.label))
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .size(px(44.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(fill))
        .on_click(move |_, w, cx| a(action.clone(), w, cx))
        .on_key_down(move |e, w, cx| {
            if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                k(key_action.clone(), w, cx);
                cx.stop_propagation();
            }
        })
        .child(glyph);
    if let Some(p) = b.pressed {
        el = el.aria_toggled(p.into());
    }
    if b.apart {
        el = el.ml_4();
    }
    el
}

/// The call view: the channel and status, the tiles fitted into what `measured` says is left, the dock under them.
pub fn call_area(s: &CallScreen, measured: &Measured, on: &OnAction) -> gpui::Div {
    let (width, height) = measured.get();
    let (cols, w) = fit_grid(s.tiles.len(), width, height, ASPECT, GAP);
    // the grid's own width, so the tiles wrap after `cols` of them
    let grid_w = cols as f32 * w + (cols - 1) as f32 * GAP;
    let status_color = if s.status == Status::Connecting { AMBER } else { GREEN };
    let mut grid = div().w(px(grid_w)).flex().flex_wrap().justify_center().gap_2();
    for t in &s.tiles {
        grid = grid.child(tile(t, w, on));
    }
    let m = measured.clone();
    // a resize re-fits the tiles on the next frame (today's ResizeObserver)
    let measure = canvas(
        move |b, w, _| {
            let size = (f32::from(b.size.width), f32::from(b.size.height));
            if m.replace(size) != size {
                w.refresh();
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
        middle = middle.child(div().text_color(rgb(MUTED_TEXT)).child("Waiting for friends to join…"));
    }
    let dock = div()
        .id("call-dock")
        .role(Role::Toolbar)
        .aria_label("Call controls")
        .flex()
        .items_center()
        .gap_2()
        .p_2()
        .rounded_full()
        .bg(rgb(PANEL))
        .children(s.dock.iter().map(|b| dock_button(b, on)));
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .p_2()
        .bg(rgb(WELL))
        .text_color(rgb(TEXT))
        .child(
            div().w_full().flex().gap_2().child(format!("🔊 {}", s.channel)).child(
                div()
                    .id("voice-status")
                    .role(Role::Status)
                    .text_color(rgb(status_color))
                    .child(s.status.text()),
            ),
        )
        .child(middle)
        .child(dock)
}

/// The sidebar's voice channels: each joins on click, ours highlighted, with who is in each under it.
pub fn voice_list(list: &[VoiceChannelVm], on: &OnAction) -> gpui::Div {
    let mut out = div().flex().flex_col().gap_1().child("Voice");
    for c in list {
        let (name, a) = (c.name.clone(), on.clone());
        let label = if c.here {
            format!("{}, you're here", c.name)
        } else {
            format!("Join voice: {}", c.name)
        };
        out = out.child(
            div()
                .id(SharedString::from(format!("voice-channel-{}", c.name)))
                .role(Role::Button)
                .aria_label(label)
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .px_2()
                .rounded_sm()
                .bg(rgb(if c.here { RAISED } else { PANEL }))
                .text_color(rgb(if c.here { TEXT } else { MUTED_TEXT }))
                .on_click(move |_, w, cx| a(CallAction::JoinVoice(name.clone()), w, cx))
                .child(format!("🔊 {}", c.name)),
        );
        for p in &c.people {
            let row = div()
                .id(("voice-row", p.id.0))
                .pl_4()
                .flex()
                .items_center()
                .gap_1()
                .text_sm()
                .child(avatar(p, 22.0).border_2().border_color(if p.speaking {
                    rgb(GREEN).into()
                } else {
                    transparent_black()
                }))
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(p.name.clone()),
                )
                .children(marks(p, "row"));
            out = out.child(opens_ears(row, p, on));
        }
    }
    out
}

/// The voice UI's own state in the shell: the calls' feed and whether the main column shows the call or the chat.
#[derive(Default)]
pub(super) struct VoiceUi {
    /// Empty until #978's call wiring fills it.
    pub(super) feed: CallFeed,
    /// In voice, a text channel picked: the chat instead of the call (like Discord).
    pub(super) show_chat: bool,
    measured: Measured,
}

impl Shell {
    fn voice_action(&mut self, a: &CallAction, cx: &mut Context<Self>) {
        let mine = call_screen(&self.people, &self.voice_ui.feed).map(|s| s.channel);
        match a {
            // our own channel again: only show the call
            CallAction::JoinVoice(c) if mine.as_ref() == Some(c) => {}
            // shortcut: the quick popover is slice 2 (#1011); until then a tile's click does nothing
            CallAction::OpenEars(_) => {}
            _ => {
                if let Some(c) = a.command() {
                    self.send_command(c);
                }
            }
        }
        if matches!(a, CallAction::JoinVoice(_)) {
            self.voice_ui.show_chat = false;
        }
        cx.notify();
    }

    fn on_action(cx: &mut Context<Self>) -> OnAction {
        let this = cx.weak_entity();
        Rc::new(move |a, _, cx| {
            this.update(cx, |s, cx| s.voice_action(&a, cx)).ok();
        })
    }

    /// The sidebar's voice channels and who is in each.
    pub(super) fn render_voice_list(&self, cx: &mut Context<Self>) -> gpui::Div {
        let list = super::call_model::voice_list(&self.room.voice_channels, &self.people, &self.voice_ui.feed);
        voice_list(&list, &Self::on_action(cx))
    }

    /// The call view, while we are in voice and haven't picked a text channel.
    pub(super) fn render_call(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if self.voice_ui.show_chat {
            return None;
        }
        let s = call_screen(&self.people, &self.voice_ui.feed)?;
        Some(call_area(&s, &self.voice_ui.measured, &Self::on_action(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tint_is_twelve_percent_of_the_colour() {
        assert_eq!(tint(TILE), TILE);
        // white over 0x181825: (255 × 12 + 0x18 × 88) / 100 = 0x33, and 0x3f for the blue
        assert_eq!(tint(0x00ff_ffff), 0x0033_333f);
    }
}
