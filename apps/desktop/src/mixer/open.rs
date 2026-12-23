//! Opening the mixer's window, where it was last, and reaching the main window from it.

use super::engine::Engine;
use super::*;
use crate::views::Shell;
use gpui::{App, AppContext as _, Bounds, Window, WindowBounds, WindowHandle, WindowOptions, point, px, size};
use pf_core::{MixerCommand, MixerVm};
use std::sync::Arc;
use tokio::sync::{mpsc, watch};

/// The key the window's last size and place are saved under.
pub(super) const PLACE: &str = "mixerWindow";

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

/// The window's last place: on which screen (its uuid), where on it, its size when not maximized, and maximized.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct Place {
    pub(super) display: String,
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) w: f32,
    pub(super) h: f32,
    pub(super) maximized: bool,
}

/// Where the window opens: its last size and place on the same screen, kept on that screen (smaller if it has to
/// be); centred on the main screen at that size when that screen is gone; else centred at 940 × 750.
pub(super) fn place(saved: &FileStorage, cx: &App) -> (WindowBounds, Option<gpui::DisplayId>) {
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

/// The app's main window, for what is pressed or set here but lives there.
pub(crate) fn main_window(cx: &App) -> Option<WindowHandle<Shell>> {
    cx.windows().into_iter().find_map(|w| w.downcast::<Shell>())
}

/// The main window's zoom applies to the app's other windows too: call first in their render.
pub(crate) fn follow_zoom(window: &mut Window, cx: &App) {
    if let Some(zoom) = main_window(cx).and_then(|h| h.read(cx).ok().map(Shell::zoom_pct)) {
        #[allow(clippy::cast_precision_loss)] // a percentage
        window.set_rem_size(gpui::px(16. * zoom as f32 / 100.));
    }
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
