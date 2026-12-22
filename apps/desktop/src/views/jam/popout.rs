//! The song in its own window (parity "The song pops out (⧉)"): the same `JamView`, moved there whole, so its keys,
//! menus, Import and drops work as in the room. Closing the window closes the song; leaving the song closes the window.
use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, Styled as _, Subscription, Window,
    WindowBounds, WindowHandle, WindowOptions, div, px, size,
};

use super::JamView;
use crate::mixer::{main_window, to_main};
use crate::views::{
    ChannelNext, ChannelPrev, FocusNext, FocusPrev, OpenSettings, OpenShortcuts, OpenSwitcher, Shell, UnreadNext,
    UnreadPrev, ZoomIn, ZoomOut, ZoomReset,
};

/// Asks the shell to move the open song into its own window.
pub struct PopOut;

impl EventEmitter<PopOut> for JamView {}

/// A song was opened (or another one in its place): the shell shows it in its window, as Settings says.
pub struct Opened;

impl EventEmitter<Opened> for JamView {}

/// Draws the shell's question over the song's window, when it was asked there.
type Ask = Box<dyn Fn(&mut Window, &mut App) -> Option<AnyElement>>;

/// The song's own window.
pub struct JamWindow {
    jam: Entity<JamView>,
    /// The shell's question asked from here (Stop recording?), drawn over this window.
    ask: Ask,
    /// The window's own: the app's shortcuts are handled on it, around the jam room's.
    focus: FocusHandle,
    _left: Subscription,
    _away: Subscription,
}

/// Runs `f` on the main window's view, where push-to-talk lives.
fn shell(cx: &mut App, f: impl FnOnce(&mut Shell, &mut Context<Shell>)) {
    if let Some(main) = main_window(cx) {
        let _ = main.update(cx, |s, _, cx| f(s, cx));
    }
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
        window.on_window_should_close(cx, move |window, cx| {
            // a take is asked about first, as the song's ← does; Stop closes the song, and the window goes with it
            if back.read(cx).taking() {
                back.update(cx, JamView::close_asked);
                window.refresh();
                return false;
            }
            back.update(cx, |j, _| j.close_song());
            done2(&back, cx);
            true
        });
        window.focus(&jam.focus_handle(cx), cx);
        cx.new(|cx| JamWindow {
            focus: cx.focus_handle(),
            // a held push-to-talk key lets go when this window loses the focus (its key-up would never come)
            _away: cx.observe_window_activation(window, |_, w, cx| {
                if !w.is_window_active() {
                    shell(cx, Shell::ptt_release);
                }
            }),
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
        // shortcuts and keys need a focused element: a name box or a menu that went takes the focus with it
        if window.focused(cx).is_none() {
            window.focus(&self.jam.focus_handle(cx), cx);
        }
        div()
            .track_focus(&self.focus)
            // Tab and Shift+Tab move here, the app's other shortcuts act on the main window (as the mixer's does)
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
            .capture_key_down(|e: &KeyDownEvent, w, cx| {
                let typing = w.context_stack().iter().any(|c| c.contains("TextInput"));
                shell(cx, |s, _| s.ptt_down(e, typing));
            })
            .capture_key_up(|e, _, cx| shell(cx, |s, cx| s.ptt_up(e, cx)))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .child(crate::widgets::title_bar::title_bar("Song", window))
            .child(div().flex_1().min_h(px(0.)).child(self.jam.clone()))
            .children(ask)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Focusable as _, TestAppContext, VisualTestContext};

    use crate::views::harness::shell;

    fn vm(song: &str) -> pf_core::jam::vm::JamVm {
        let mut v = crate::views::jam::window_tests::open(&serde_json::json!([]));
        v.open.as_mut().unwrap().id = song.into();
        v
    }

    /// #867: a song opens in its own window, the next one in the same window; closing it mid-take asks first.
    #[gpui::test]
    fn a_song_opens_in_its_own_window_and_a_take_is_asked_about_before_it_closes(cx: &mut TestAppContext) {
        let h = shell("song-own-window", false, cx);
        let jam = h.window.update(cx, |s, _, _| s.jam.clone()).unwrap();
        let open = |cx: &mut TestAppContext, song: &str| {
            jam.update(cx, |j, cx| j.set_vm(vm(song), cx));
            cx.run_until_parked();
        };
        let windows = |cx: &mut TestAppContext| cx.update(|cx| cx.windows().len());
        open(cx, "s1");
        assert_eq!(windows(cx), 1, "switched off: inside the main window");
        jam.update(cx, |j, cx| j.set_vm(pf_core::jam::vm::JamVm::default(), cx));
        h.window.update(cx, |s, _, _| s.prefs.jam_own_window = true).unwrap();
        open(cx, "s1");
        assert_eq!(windows(cx), 2);
        open(cx, "s2");
        assert_eq!(windows(cx), 2, "another song uses the same window");
        let song = cx
            .update(|cx| cx.windows().into_iter().find_map(|w| w.downcast::<super::JamWindow>()))
            .unwrap();
        let mut window = VisualTestContext::from_window(song.into(), cx);
        jam.update(&mut window, |j, _| j.wait_for_lock());
        assert!(!window.simulate_close(), "not before you say so");
        window.run_until_parked();
        assert!(jam.read_with(&window, |j, _| j.taking()), "the take goes on");
        assert!(h.window.read_with(&window, |s, _| s.confirm_in_song()).unwrap());
    }

    #[gpui::test]
    fn ctrl_k_in_the_songs_window_opens_the_switcher_in_the_main_one(cx: &mut TestAppContext) {
        let h = shell("song-keys", false, cx);
        cx.update(crate::views::bind_keys);
        cx.update(crate::views::bind_shortcut_keys);
        cx.run_until_parked();
        let jam = h.window.update(cx, |s, _, _| s.jam.clone()).unwrap();
        let opening = cx.update(|cx| super::open(jam.clone(), |_| {}, |_, _| None, cx));
        cx.run_until_parked();
        let song = cx.foreground_executor().block_test(opening).unwrap();
        let mut window = VisualTestContext::from_window(song.into(), cx);
        window.update(|w, cx| w.focus(&jam.focus_handle(cx), cx));
        window.run_until_parked();
        window.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-k" } else { "ctrl-k" });
        window.run_until_parked();
        assert!(h.window.read_with(&window, |s, _| s.switcher.is_some()).unwrap());
    }
}
