//! The song in its own window (parity "The song pops out (⧉)"): the same `JamView`, moved there whole, so its keys,
//! menus, Import and drops work as in the room. Closing the window closes the song; leaving the song closes the window.
use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, EventEmitter, Focusable as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, Window, WindowBounds, WindowHandle, WindowOptions, div, px,
    size,
};

use super::JamView;

/// Asks the shell to move the open song into its own window.
pub struct PopOut;

impl EventEmitter<PopOut> for JamView {}

/// Draws the shell's question over the song's window, when it was asked there.
type Ask = Box<dyn Fn(&mut Window, &mut App) -> Option<AnyElement>>;

/// The song's own window.
pub struct JamWindow {
    jam: Entity<JamView>,
    /// The shell's question asked from here (Stop recording?), drawn over this window.
    ask: Ask,
    _left: Subscription,
}

/// Opens `jam` in its own window; `closed` runs once it's gone (by its close button or by leaving the song), and
/// `ask` draws a question asked from the song over it.
pub fn open(
    jam: Entity<JamView>,
    closed: impl FnOnce(&mut App) + 'static,
    ask: impl Fn(&mut Window, &mut App) -> Option<AnyElement> + 'static,
    cx: &mut App,
) -> gpui::Task<anyhow::Result<WindowHandle<JamWindow>>> {
    // shortcut: a fixed first size, centred; keep its place as the mixer's does if people move it about
    let opts = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1100.), px(720.)),
            cx,
        ))),
        titlebar: Some(crate::widgets::title_bar::options("Song")),
        ..Default::default()
    };
    jam.update(cx, |j, _| j.popped = true);
    // run once, by whichever way the window goes
    let closed = Rc::new(RefCell::new(Some(closed)));
    let done = move |jam: &Entity<JamView>, cx: &mut App| {
        jam.update(cx, |j, cx| {
            j.popped = false;
            cx.notify();
        });
        if let Some(f) = closed.borrow_mut().take() {
            f(cx);
        }
    };
    cx.open_window(opts, move |window, cx| {
        let (back, done2) = (jam.clone(), done.clone());
        window.on_window_should_close(cx, move |_, cx| {
            back.update(cx, |j, _| j.close_song());
            done2(&back, cx);
            true
        });
        window.focus(&jam.focus_handle(cx), cx);
        cx.new(|cx| JamWindow {
            // leaving the song (its ← or a delete) takes the window with it
            _left: cx.observe_in(&jam, window, move |_, jam, window, cx| {
                if jam.read(cx).popped && !jam.read(cx).has_song() {
                    done(&jam, cx);
                    window.remove_window();
                }
            }),
            jam,
            ask: Box::new(ask),
        })
    })
}

impl Render for JamWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ask = (self.ask)(window, cx);
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .child(crate::widgets::title_bar::title_bar("Song", window))
            .child(div().flex_1().min_h(px(0.)).child(self.jam.clone()))
            .children(ask)
    }
}
