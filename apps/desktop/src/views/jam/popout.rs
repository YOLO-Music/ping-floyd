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

/// You opened a song (or asked for the open one): the shell shows it in its window, as Settings says.
pub struct Opened;

impl EventEmitter<Opened> for JamView {}

/// Draws the shell's question over the song's window, when it was asked there.
type Over = Box<dyn Fn(&mut Window, &mut App) -> Vec<AnyElement>>;

/// The song's own window.
pub struct JamWindow {
    jam: Entity<JamView>,
    /// What the shell draws over this window: a question asked from here, the notice.
    over: Over,
    /// The window's own: the app's shortcuts are handled on it, around the jam room's.
    focus: FocusHandle,
    /// The window's title as last set.
    title: String,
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
/// `over` draws what the shell shows over it: a question asked from the song, and the notice.
pub fn open(
    jam: Entity<JamView>,
    closed: impl FnOnce(&mut App) + 'static,
    over: impl Fn(&mut Window, &mut App) -> Vec<AnyElement> + 'static,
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
        crate::widgets::title_bar::on_should_close(window, cx, move |window, cx| {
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
            title: String::new(),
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
            over: Box::new(over),
        })
    })
}

impl Render for JamWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let over = (self.over)(window, cx);
        // shortcuts and keys need a focused element: a name box or a menu that went takes the focus with it
        if window.focused(cx).is_none() {
            window.focus(&self.jam.focus_handle(cx), cx);
        }
        let song = self.jam.read(cx).song.as_ref().map(|s| s.name.clone());
        let title = song.filter(|n| !n.is_empty()).unwrap_or_else(|| "Song".into());
        if title != self.title {
            window.set_window_title(&title);
            self.title.clone_from(&title);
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
            .child(crate::widgets::title_bar::title_bar(title, window))
            .child(div().flex_1().min_h(px(0.)).child(self.jam.clone()))
            .children(over)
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
            jam.update(cx, |j, cx| {
                j.show(Some(song), cx);
                j.set_vm(vm(song), cx);
            });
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

    /// #1445: the keys are the app's, so a new one works in the song's own window at once; and `?` opens the map
    /// there, where a key being recorded runs no shortcut.
    #[gpui::test]
    fn your_keys_work_in_the_songs_window_too(cx: &mut TestAppContext) {
        use crate::views::jam::keymap::{self, Do};
        let h = own_window("song-own-keys", cx);
        cx.update(crate::views::bind_keys);
        cx.update(crate::views::bind_shortcut_keys);
        let jam = h.window.update(cx, |s, _, _| s.jam.clone()).unwrap();
        let mut song = popped(&h, cx);
        song.update(|w, cx| {
            keymap::reset_all(cx);
            keymap::assign(cx, Do::Mix, "Q");
            w.focus(&jam.focus_handle(cx), cx);
        });
        song.run_until_parked();
        song.simulate_keystrokes("q");
        song.run_until_parked();
        assert!(jam.read_with(&song, |j, _| j.mix.on));
        song.simulate_keystrokes("?");
        song.run_until_parked();
        assert!(jam.read_with(&song, |j, _| j.keys_ui.is_some()));
        song.update(|w, cx| jam.update(cx, |j, cx| j.keys_wait(Do::Play, w, cx)));
        song.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-k" } else { "ctrl-k" });
        song.run_until_parked();
        assert!(
            h.window.read_with(&song, |s, _| s.switcher.is_none()).unwrap(),
            "recorded, not run"
        );
        song.update(|_, cx| keymap::reset_all(cx));
    }

    #[gpui::test]
    fn ctrl_k_in_the_songs_window_opens_the_switcher_in_the_main_one(cx: &mut TestAppContext) {
        let h = shell("song-keys", false, cx);
        cx.update(crate::views::bind_keys);
        cx.update(crate::views::bind_shortcut_keys);
        cx.run_until_parked();
        let jam = h.window.update(cx, |s, _, _| s.jam.clone()).unwrap();
        let opening = cx.update(|cx| super::open(jam.clone(), |_| {}, |_, _| Vec::new(), cx));
        cx.run_until_parked();
        let song = cx.foreground_executor().block_test(opening).unwrap();
        let mut window = VisualTestContext::from_window(song.into(), cx);
        window.update(|w, cx| w.focus(&jam.focus_handle(cx), cx));
        window.run_until_parked();
        window.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-k" } else { "ctrl-k" });
        window.run_until_parked();
        assert!(h.window.read_with(&window, |s, _| s.switcher.is_some()).unwrap());
    }

    type Harness = crate::views::harness::Harness;

    /// The shell with Settings' own window on, its main window drawn and in use.
    fn own_window(name: &str, cx: &mut TestAppContext) -> Harness {
        let h = shell(name, false, cx);
        h.window.update(cx, |s, _, _| s.prefs.jam_own_window = true).unwrap();
        h.window.update(cx, |_, w, _| w.activate_window()).unwrap();
        cx.run_until_parked();
        h
    }

    /// Song s1 opened by the room's word, as a click or a friend's Play would have it.
    fn arrives(h: &Harness, cx: &mut TestAppContext) {
        let jam = h.window.update(cx, |s, _, _| s.jam.clone()).unwrap();
        jam.update(cx, |j, cx| j.set_vm(vm("s1"), cx));
        cx.run_until_parked();
    }

    fn song_window(h: &Harness, cx: &mut TestAppContext) -> VisualTestContext {
        let w = h
            .window
            .update(cx, |s, _, _| s.jam_window)
            .unwrap()
            .expect("a song window");
        VisualTestContext::from_window(w.into(), cx)
    }

    /// The song opened by you, out in its window.
    fn popped(h: &Harness, cx: &mut TestAppContext) -> VisualTestContext {
        let jam = h.window.update(cx, |s, _, _| s.jam.clone()).unwrap();
        h.window.update(cx, |s, _, cx| s.open_song("s1", cx)).unwrap();
        cx.run_until_parked();
        jam.update(cx, |j, cx| j.set_vm(vm("s1"), cx));
        cx.run_until_parked();
        song_window(h, cx)
    }

    #[gpui::test]
    fn a_friends_play_opens_the_song_without_a_window(cx: &mut TestAppContext) {
        let h = own_window("song-quiet", cx);
        let jam = h.window.update(cx, |s, _, _| s.jam.clone()).unwrap();
        jam.update(cx, |j, cx| {
            let mut list = pf_core::jam::vm::JamVm::default();
            list.songs.push(pf_core::jam::vm::SongRowVm {
                id: "s1".into(),
                name: "Blue".into(),
                by: "Bo".into(),
                changed: 0.0,
                tracks: 0,
                news: false,
                kept: false,
            });
            j.set_vm(list, cx);
            j.played("s1", "Bo", false);
        });
        arrives(&h, cx);
        assert_eq!(cx.update(|cx| cx.windows().len()), 1, "no window of its own");
        // your click on the song shows it where Settings says
        h.window.update(cx, |s, _, cx| s.open_song("s1", cx)).unwrap();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| cx.windows().len()), 2);
    }

    #[gpui::test]
    fn a_channel_is_not_read_from_behind_the_songs_window(cx: &mut TestAppContext) {
        let mut h = own_window("song-read", cx);
        let mut song = popped(&h, cx);
        song.update(|w, _| w.activate_window());
        song.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                s.chat = std::rc::Rc::new(pf_core::ChatVm {
                    channels: vec![pf_core::ChannelVm {
                        was: None,
                        name: "general".into(),
                        unread: 1,
                        topic: String::new(),
                        messages: Vec::new(),
                        read: pf_proto::Ms(0),
                        mentions: 0,
                        typing: Vec::new(),
                        pins: Vec::new(),
                    }],
                    ..pf_core::ChatVm::default()
                });
                s.channel = 0;
                s.notify_view(cx);
                while h.commands.try_recv().is_ok() {}
                s.mark_read();
            })
            .unwrap();
        let read =
            std::iter::from_fn(|| h.commands.try_recv().ok()).any(|c| matches!(c, pf_core::Command::MarkRead { .. }));
        assert!(!read);
    }

    #[gpui::test]
    fn a_call_rings_for_attention_after_leaving_the_songs_window(cx: &mut TestAppContext) {
        crate::platform::TEST_COPY.store(true, std::sync::atomic::Ordering::Relaxed);
        let h = own_window("song-away", cx);
        let mut song = popped(&h, cx);
        song.update(|w, _| w.activate_window());
        song.run_until_parked();
        h.window.update(&mut song, |s, _, cx| s.notify_view(cx)).unwrap();
        assert!(!h.window.read_with(&song, |s, _| s.notify_ui.away()).unwrap());
        song.deactivate_window();
        song.run_until_parked();
        h.window
            .update(&mut song, |s, _, cx| s.ring_attention("Bo", pf_proto::MemberId(2), cx))
            .unwrap();
        assert!(h.window.read_with(&song, |s, _| s.notify_ui.away()).unwrap());
    }

    #[gpui::test]
    fn the_close_button_quits_with_the_songs_window_out(cx: &mut TestAppContext) {
        let h = own_window("song-quit", cx);
        let mut song = popped(&h, cx);
        assert_eq!(song.window_title().as_deref(), Some("Blue"));
        h.window
            .update(cx, |s, _, cx| {
                s.prefs.close_quits = true;
                assert!(s.close_main(cx));
            })
            .unwrap();
        cx.run_until_parked();
        // only the closing main window is left: main.rs quits once it's gone
        assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    }

    #[gpui::test]
    fn shortcuts_work_in_the_main_window_after_the_song_moved_out(cx: &mut TestAppContext) {
        let h = own_window("song-focus", cx);
        cx.update(crate::views::bind_keys);
        cx.update(crate::views::bind_shortcut_keys);
        let jam = h.window.update(cx, |s, _, _| s.jam.clone()).unwrap();
        h.window.update(cx, |s, _, _| s.prefs.jam_own_window = false).unwrap();
        h.room.send_modify(|r| r.phase = pf_core::Phase::Joined);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                (s.pane, s.entered) = (crate::views::Pane::Jam, true);
                cx.notify();
            })
            .unwrap();
        arrives(&h, cx);
        let mut main = VisualTestContext::from_window(h.window.into(), cx);
        main.update(|w, cx| w.focus(&jam.focus_handle(cx), cx));
        main.run_until_parked();
        let keys = if cfg!(target_os = "macos") { "cmd-k" } else { "ctrl-k" };
        main.simulate_keystrokes(keys);
        main.run_until_parked();
        assert!(
            h.window.read_with(&main, |s, _| s.switcher.is_some()).unwrap(),
            "before the move"
        );
        main.simulate_keystrokes("escape");
        main.run_until_parked();
        main.update(|w, cx| w.focus(&jam.focus_handle(cx), cx));
        main.run_until_parked();
        h.window
            .update(&mut main, |s, _, cx| {
                s.prefs.jam_own_window = true;
                s.open_song("s1", cx);
            })
            .unwrap();
        main.run_until_parked();
        assert_eq!(main.update(|_, cx| cx.windows().len()), 2);
        main.update(|w, _| w.activate_window());
        main.run_until_parked();
        main.simulate_keystrokes(keys);
        main.run_until_parked();
        assert!(
            h.window.read_with(&main, |s, _| s.switcher.is_some()).unwrap(),
            "after it"
        );
    }

    /// #1452: the shell's notice is drawn in the song's own window too.
    #[gpui::test]
    fn the_songs_window_says_the_notice_too(cx: &mut TestAppContext) {
        let h = own_window("song-own-notice", cx);
        let mut song = popped(&h, cx);
        h.window
            .update(&mut song, |s, _, cx| {
                s.notice = Some("That channel is gone.".into());
                cx.notify();
            })
            .unwrap();
        song.run_until_parked();
        assert!(song.debug_bounds("toast").is_some());
    }

    /// #1452: the jam's questions are asked in the window you're in.
    #[gpui::test]
    fn a_question_from_the_songs_window_is_asked_there(cx: &mut TestAppContext) {
        let h = own_window("song-own-asks", cx);
        let jam = h.window.update(cx, |s, _, _| s.jam.clone()).unwrap();
        let mut song = popped(&h, cx);
        for (here, window) in [(true, None), (false, Some(h.window))] {
            match window {
                None => song.update(|w, _| w.activate_window()),
                Some(main) => main.update(&mut song, |_, w, _| w.activate_window()).unwrap(),
            }
            song.run_until_parked();
            jam.update(&mut song, |j, cx| {
                j.ask(super::super::Ask::Marker(serde_json::Value::Null), cx);
            });
            song.run_until_parked();
            assert_eq!(h.window.read_with(&song, |s, _| s.confirm_in_song()).unwrap(), here);
        }
    }
}
