//! The in-game overlay (#710, today's `desktop/overlay.ts`): a small window over your game, on top of everything and
//! click-through, that lists who is in your voice channel with a ring on whoever talks, and your Mute and Deafen. It
//! shows only while the setting is on and you are in voice, and keeps updating while the app is hidden (it follows the
//! shell's state, not its window's frames). Its hotkey (registered only while it shows) makes it live: it takes clicks
//! and the focus so Mute and Deafen can be pressed; Back to game, Escape, the hotkey again or a click elsewhere hands
//! them back. The window is the Windows half so far; the Mac's panel over full-screen Spaces comes with the Mac half.
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, Bounds, Context, InteractiveElement, IntoElement, ParentElement, Render, Role,
    StatefulInteractiveElement, Styled, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions,
    div, point, px, rgb, rgba, size,
};

use super::call_model::{Mic, call_screen};
use super::{Shell, in_voice};
use crate::ingame::{Corner, SIZE, place};
use crate::palette::{GREEN, pal};
use crate::platform;
use crate::views::people::avatar;
use crate::widgets::a11y::focus_ring;

/// A person in the overlay.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Row {
    name: String,
    pic: Option<std::sync::Arc<str>>,
    speaking: bool,
    mic: Mic,
}

/// What the overlay draws.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Feed {
    rows: Vec<Row>,
    /// Our own `(muted, deafened)`.
    mic: (bool, bool),
    corner: Corner,
    live: bool,
}

/// The shell's side of the overlay.
#[derive(Default)]
pub(super) struct IngameUi {
    window: Option<gpui::WindowHandle<Overlay>>,
    opening: bool,
    live: bool,
    sent: Option<Feed>,
}

impl IngameUi {
    /// Is the overlay's window up (its hotkey exists while it is)?
    pub(super) fn shows(&self) -> bool {
        self.window.is_some() || self.opening
    }
}

/// The overlay's window.
struct Overlay {
    feed: Feed,
    shell: gpui::WeakEntity<Shell>,
    _blur: gpui::Subscription,
}

impl Overlay {
    fn press(&self, deafen: bool, cx: &mut Context<Self>) {
        self.shell.update(cx, |s, cx| s.toggle_mic(deafen, cx)).ok();
    }

    fn done(&self, cx: &mut Context<Self>) {
        self.shell.update(cx, |s, cx| s.set_live(false, cx)).ok();
    }
}

/// Mute and Deafen as today's overlay shows them, `(id, name, icon, on, is Deafen)`: only when on, until it is live.
fn buttons((muted, deafened): (bool, bool), live: bool) -> Vec<(&'static str, &'static str, &'static str, bool, bool)> {
    let muted = muted || deafened;
    let mut b = vec![
        (
            "overlay-mute",
            "Mute",
            if muted { "mic-off" } else { "mic" },
            muted,
            false,
        ),
        (
            "overlay-deafen",
            "Deafen",
            if deafened { "headphone-off" } else { "headphones" },
            deafened,
            true,
        ),
    ];
    b.retain(|b| live || b.3);
    b
}

impl Render for Overlay {
    #[allow(clippy::too_many_lines)] // one card: rows, controls, Back to game
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal();
        let f = &self.feed;
        let bottom = matches!(f.corner, Corner::BottomLeft | Corner::BottomRight);
        let right = matches!(f.corner, Corner::TopRight | Corner::BottomRight);
        let rows = f.rows.iter().enumerate().map(|(i, r)| {
            let label = match r.mic.label() {
                Some(m) => format!("{}, {}{}", r.name, m, if r.speaking { ", talking" } else { "" }),
                None if r.speaking => format!("{}, talking", r.name),
                None => r.name.clone(),
            };
            // today's `.ov-person`: a pill of its own, the name green while they talk
            div()
                .id(("overlay-row", i))
                .role(Role::ListItem)
                .aria_label(label)
                .flex()
                .items_center()
                .gap_2()
                .max_w(px(216.))
                .p_1()
                .pr_3()
                .rounded_full()
                .bg(rgba(p.chip))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .when(right, gpui::Styled::self_end)
                .child(
                    // today's talking ring is outside the face (a box-shadow), so nothing moves
                    div()
                        .relative()
                        .flex_none()
                        .child(avatar(&r.name, r.pic.as_deref(), None, 28.))
                        .when(r.speaking, |d| {
                            let ring = div().absolute().top(px(-2.)).left(px(-2.)).size(px(32.));
                            d.child(ring.rounded_full().border_2().border_color(rgb(GREEN)))
                        }),
                )
                .child(
                    div()
                        .min_w(px(0.))
                        .truncate()
                        .when(r.speaking, |d| d.text_color(rgb(p.positive)))
                        .child(r.name.clone()),
                )
                .children(r.mic.label().map(|m| {
                    let glyph = if m == "Deafened" { "headphone-off" } else { "mic-off" };
                    crate::widgets::icon(glyph, 16., rgb(p.led_red_text))
                }))
        });
        let mut controls = div().flex().items_center().gap_1();
        for (id, name, glyph, on, deafen) in buttons(f.mic, f.live) {
            // today's `.ov-btn`: a round 32 px chip, its icon red while on; click-through until live
            let b = focus_ring(div().id(id))
                .role(Role::Switch)
                .aria_label(name)
                .aria_toggled(on.into())
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .size(px(32.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(p.chip))
                .child(crate::widgets::icon(
                    glyph,
                    16.,
                    rgb(if on { p.led_red_text } else { p.text }),
                ))
                .on_click(cx.listener(move |o, _, _, cx| o.press(deafen, cx)));
            controls = controls.child(b);
        }
        // see-through until live, when it gets today's chip and accent edge
        let mut card = div()
            .id("overlay")
            .role(Role::Group)
            .aria_label("In-game overlay")
            .key_context("Overlay")
            .on_key_down(cx.listener(|o, e: &gpui::KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    o.done(cx);
                }
            }))
            .flex()
            .flex_col()
            .gap_1()
            .p(px(6.)) // 8 with the edge: today's is a shadow outside its padding
            .line_height(gpui::relative(1.25))
            .w(px(SIZE.0))
            .rounded(px(12.))
            .border_2()
            .border_color(if f.live { rgb(p.accent) } else { rgba(0) })
            .when(f.live, |d| d.bg(rgba(p.chip)))
            .text_color(rgb(p.text))
            .text_size(px(13.))
            .children(rows);
        if f.live {
            controls = controls.child(
                focus_ring(div().id("overlay-done"))
                    .role(Role::Button)
                    .aria_label("Back to game")
                    .focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .h(px(32.))
                    .px_3()
                    .flex()
                    .items_center()
                    .rounded_full()
                    .bg(rgb(p.accent))
                    .text_color(rgb(p.on_accent))
                    .child("Back to game")
                    .on_click(cx.listener(|o, _, _, cx| o.done(cx))),
            );
        }
        card = card.child(controls);
        let mut col = div().size_full().flex().flex_col();
        if bottom {
            col = col.justify_end();
        }
        if right {
            col = col.items_end();
        }
        col.child(card)
    }
}

impl Shell {
    /// Opens or closes the overlay's window, and gives it the call as it is now. Runs on every change of the shell, so
    /// it stays current while the app's own window is hidden.
    pub(super) fn sync_ingame(&mut self, cx: &mut Context<Self>) {
        let want = self.prefs.overlay && in_voice(self.voice_people());
        if want && !self.ingame.shows() {
            self.open_ingame(cx);
        } else if !want && self.ingame.window.is_some() {
            self.close_ingame(cx);
        }
        let Some(h) = self.ingame.window else { return };
        let me = super::call_model::my_mic(self.voice_people(), &self.voice_ui.feed);
        let rows = call_screen(self.voice_people(), &self.voice_ui.feed)
            .into_iter()
            .flat_map(|c| c.tiles)
            .map(|t| Row {
                name: t.name,
                pic: t.pic,
                speaking: t.speaking,
                mic: t.mic,
            })
            .collect();
        let feed = Feed {
            rows,
            mic: me.unwrap_or_default(),
            corner: Corner::from_key(&self.prefs.overlay_corner),
            live: self.ingame.live,
        };
        if self.ingame.sent.as_ref() == Some(&feed) {
            return;
        }
        let moved = self.ingame.sent.as_ref().is_none_or(|s| s.corner != feed.corner);
        self.ingame.sent = Some(feed.clone());
        h.update(cx, |o, w, cx| {
            o.feed = feed.clone();
            if moved {
                move_to(feed.corner, w, cx);
            }
            cx.notify();
        })
        .ok();
    }

    fn open_ingame(&mut self, cx: &mut Context<Self>) {
        self.ingame.opening = true;
        let corner = Corner::from_key(&self.prefs.overlay_corner);
        let shell = cx.weak_entity();
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: point(px(16.), px(16.)),
                size: size(px(SIZE.0), px(SIZE.1)),
            })),
            titlebar: None,
            focus: false,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let opening = cx.open_window(opts, move |window, cx| {
            platform::overlay_setup(window);
            move_to(corner, window, cx);
            cx.new(|cx: &mut Context<Overlay>| Overlay {
                feed: Feed::default(),
                _blur: cx.observe_window_activation(window, move |o, w, cx| {
                    // a click back in the game: the clicks go back to it
                    if !w.is_window_active() && o.feed.live {
                        o.done(cx);
                    }
                }),
                shell,
            })
        });
        cx.spawn(async move |this, cx| {
            let opened = opening.await;
            this.update(cx, |s, cx| {
                s.ingame.opening = false;
                match opened {
                    Ok(h) => s.ingame.window = Some(h),
                    Err(e) => tracing::warn!("opening the overlay: {e:#}"),
                }
                s.sync_hotkeys();
                s.sync_ingame(cx);
            })
            .ok();
        })
        .detach();
    }

    fn close_ingame(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.ingame.window.take() {
            h.update(cx, |_, w, _| w.remove_window()).ok();
        }
        self.ingame.live = false;
        self.ingame.sent = None;
        self.sync_hotkeys(); // its hotkey is let go with it
    }

    /// Live: the overlay takes clicks and the focus; not live: the game does.
    pub(super) fn set_live(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(h) = self.ingame.window else { return };
        if self.ingame.live == on {
            return;
        }
        self.ingame.live = on;
        h.update(cx, |_, w, _| {
            platform::overlay_live(w, on);
            if on {
                w.activate_window();
            }
        })
        .ok();
        self.sync_ingame(cx);
    }

    /// The overlay's hotkey: live, or back to the game.
    pub(super) fn toggle_live(&mut self, cx: &mut Context<Self>) {
        self.set_live(!self.ingame.live, cx);
    }

    /// Our Mute or Deafen toggled (the dock's buttons, the global hotkeys, the overlay), each only its own flag, with
    /// the dock's blip. Only in voice.
    pub(super) fn toggle_mic(&mut self, deafen: bool, cx: &mut Context<Self>) {
        use super::call_model::cues::dock_cue;
        use super::call_model::{CallAction, my_channel, my_mic};
        if my_channel(self.voice_people()).is_none() {
            return;
        }
        let Some((muted, deafened)) = my_mic(self.voice_people(), &self.voice_ui.feed) else {
            return;
        };
        let a = CallAction::SetMic {
            muted: muted == deafen,
            deafened: deafened != deafen,
        };
        let rules = self.blip_rules(true, cx);
        self.voice_ui.cue(dock_cue(&a, (muted, deafened), rules));
        if let Some(c) = a.command() {
            self.send_command(c);
        }
        cx.notify();
    }
}

/// Puts the overlay in its corner of the main display's work area.
fn move_to(corner: Corner, window: &mut Window, cx: &mut gpui::App) {
    let Some(area) = platform::work_area(window, cx) else {
        return;
    };
    let (x, y) = place(corner, area);
    window.set_bounds(
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(SIZE.0), px(SIZE.1)),
        },
        None,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_show_only_when_on_until_live() {
        assert_eq!(buttons((false, false), false).len(), 0);
        let ids = |v: Vec<(&'static str, &str, &str, bool, bool)>| v.iter().map(|b| b.0).collect::<Vec<_>>();
        assert_eq!(ids(buttons((true, false), false)), ["overlay-mute"]);
        assert_eq!(ids(buttons((false, true), false)), ["overlay-mute", "overlay-deafen"]);
        assert_eq!(ids(buttons((false, false), true)), ["overlay-mute", "overlay-deafen"]);
    }
}
