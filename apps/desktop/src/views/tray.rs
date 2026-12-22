//! The tray (#1082): the Mac's menu bar icon with the unread count beside it and a menu that follows the app (Mute or
//! Unmute, the update), the window's close button hiding the app to it, and the Dock icon. On Windows (`platform/win.rs`) the
//! same menu is the tray icon's: left-click opens, and a one-time balloon says the app is still running.
use gpui::{AnyWindowHandle, App, AppContext as _, Context, Entity, Subscription, Window};
use tokio::sync::mpsc;

use super::Shell;
use crate::platform::{self, LoginItem, Permission, Tray, TrayRow};
use crate::update::UpdateState;

/// What a tray row does; its number is the row's tag, and `PICKS` lists them in that order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pick {
    Open,
    Mute,
    Deafen,
    Update,
    MenuBar,
    DockIcon,
    CloseQuits,
    StartWithComputer,
    Quit,
}

const PICKS: [Pick; 9] = [
    Pick::Open,
    Pick::Mute,
    Pick::Deafen,
    Pick::Update,
    Pick::MenuBar,
    Pick::DockIcon,
    Pick::CloseQuits,
    Pick::StartWithComputer,
    Pick::Quit,
];

/// A row of the menu; `pick` `None` is a separator.
#[derive(Debug, Clone, PartialEq)]
struct Row {
    label: String,
    checked: bool,
    enabled: bool,
    pick: Option<Pick>,
}

/// What the menu shows.
#[allow(clippy::struct_excessive_bools)] // the menu's switches
struct Look<'a> {
    muted: bool,
    deafened: bool,
    update: &'a UpdateState,
    dock_icon: bool,
    close_quits: bool,
    /// `None`: not offered (a dev build macOS can't register).
    start_with_computer: Option<bool>,
}

/// Today's tray menu (main.ts `trayMenu`): Open, Mute, Deafen, the update, the Mac's two icons, Close button quits,
/// Start with the computer (installed app only), Quit.
fn menu(l: &Look) -> Vec<Row> {
    let row = |label: &str, pick| Row {
        label: label.into(),
        checked: false,
        enabled: true,
        pick: Some(pick),
    };
    let check = |label: &str, checked, pick| Row {
        checked,
        ..row(label, pick)
    };
    let sep = Row {
        label: String::new(),
        checked: false,
        enabled: false,
        pick: None,
    };
    let app = crate::APP_NAME;
    let (update, can) = match l.update {
        UpdateState::Ready { .. } => ("Restart to update", true),
        UpdateState::Checking => ("Checking for updates…", false),
        UpdateState::UpToDate => ("You're up to date", false),
        UpdateState::Downloading { .. } => ("Downloading the update…", false),
        _ => ("Check for updates", true),
    };
    let mut rows = vec![
        row(&format!("Open {app}"), Pick::Open),
        row(if l.muted { "Unmute" } else { "Mute" }, Pick::Mute),
        row(if l.deafened { "Undeafen" } else { "Deafen" }, Pick::Deafen),
        Row {
            enabled: can,
            ..row(update, Pick::Update)
        },
        sep.clone(),
    ];
    if cfg!(target_os = "macos") {
        rows.push(check("Show in menu bar", true, Pick::MenuBar)); // the icon this menu is on; back on in settings
        rows.push(check("Show Dock icon", l.dock_icon, Pick::DockIcon));
    }
    rows.push(check("Close button quits the app", l.close_quits, Pick::CloseQuits));
    if let Some(on) = l.start_with_computer {
        rows.push(check("Start with the computer", on, Pick::StartWithComputer));
    }
    rows.extend([sep, row(&format!("Quit {app}"), Pick::Quit)]);
    rows
}

/// Where the app shows: the menu bar icon as set, and the Dock icon unless the menu bar icon is there instead (the app
/// can always be reached).
fn placement(menu_bar: bool, dock_icon: bool) -> (bool, bool) {
    (menu_bar, dock_icon || !menu_bar)
}

/// What the close button does.
#[derive(Debug, PartialEq, Eq)]
enum Close {
    Quit,
    Restart,
    Hide,
}

/// Close button quits, or no tray to hide in: quit. Else hide, but an update installs only on a real quit, which a
/// tray app rarely gets: out of voice with nothing to lose, restart into it (main.ts's close handler).
fn on_close(close_quits: bool, update_ready: bool, in_voice: bool) -> Close {
    if close_quits || !platform::HAS_TRAY {
        Close::Quit
    } else if update_ready && !in_voice {
        Close::Restart
    } else {
        Close::Hide
    }
}

/// The shell's tray, set up once its window exists (`Shell::attach_window`).
pub(super) struct TrayUi {
    window: AnyWindowHandle,
    tray: Option<Tray>,
    picks: mpsc::UnboundedSender<isize>,
    /// The menu and unread count last given to the tray: it's rebuilt only when they change.
    shown: Option<(Vec<Row>, String)>,
    /// The Dock icon as last set (the app starts with it).
    dock_icon: bool,
    /// Start with the computer can be offered: macOS finds this app (installed, not a dev build).
    login_item: bool,
    _follow: Subscription,
}

impl Shell {
    /// Ties the shell to its window: the close button hides the app to the tray (unless Close button quits), and the
    /// tray follows the shell's state from now on.
    pub fn attach_window(shell: &Entity<Self>, window: &mut Window, cx: &mut App) {
        let (picks, mut rx) = mpsc::unbounded_channel();
        let (closing, picking) = (shell.downgrade(), shell.downgrade());
        crate::widgets::title_bar::on_should_close(window, cx, move |_, cx| {
            closing.update(cx, Self::close_main).unwrap_or(true)
        });
        cx.spawn(async move |cx| {
            while let Some(tag) = rx.recv().await {
                let Some(&pick) = usize::try_from(tag).ok().and_then(|i| PICKS.get(i)) else {
                    continue;
                };
                if picking.update(cx, |s, cx| s.tray_pick(pick, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let asking = shell.downgrade();
        platform::ask_before_quit(cx, move |cx| {
            if asking.update(cx, Shell::quit_asked).is_err() {
                cx.quit();
            }
        });
        let follow = cx.observe(shell, |shell, cx| shell.update(cx, Self::sync_tray));
        // the icon must not outlive the app: an icon left behind stays in the tray until the mouse passes over it
        let quitting = shell.downgrade();
        cx.on_app_quit(move |cx| {
            drop(quitting.update(cx, |s, _| s.tray_ui.as_mut().map(|u| u.tray = None)));
            async {}
        })
        .detach();
        let ui = TrayUi {
            window: window.window_handle(),
            tray: None,
            picks,
            shown: None,
            dock_icon: true,
            login_item: platform::HAS_TRAY && platform::start_with_computer() != LoginItem::NotFound,
            _follow: follow,
        };
        shell.update(cx, |s, cx| {
            s.tray_ui = Some(ui);
            s.sync_tray(cx);
        });
    }

    /// What the close button does now.
    fn close_choice(&self, cx: &gpui::App) -> Close {
        let ready = matches!(self.update, UpdateState::Ready { .. });
        // a take under way is never cut by the X: it hides, whatever the close setting says
        let taking = self.jam.read(cx).taking();
        let busy = taking || self.quit_question(cx).is_some();
        on_close(
            self.prefs.close_quits && !taking,
            ready && !busy,
            self.room.call.voice.is_some(),
        )
    }

    /// The window's close button (and ⌘W): `true` lets it close (and the app quit).
    pub(super) fn close_main(&mut self, cx: &mut Context<Self>) -> bool {
        let taking = self.jam.read(cx).taking();
        match self.close_choice(cx) {
            Close::Quit => {
                // the song's window or the mixer would keep the app running with no way back to it (never mid-take:
                // where there's no tray to hide in, that stays as it was)
                // (with them gone, the last-window rule quits)
                if !taking {
                    cx.defer(|cx| {
                        let main = crate::mixer::main_window(cx).map(|w| w.window_id());
                        for w in cx.windows().into_iter().filter(|w| Some(w.window_id()) != main) {
                            drop(w.update(cx, |_, w, _| w.remove_window()));
                        }
                    });
                }
                return true;
            }
            Close::Restart => self.updater.restart_to_update(),
            Close::Hide => {
                self.riff_stop(cx); // a hidden window draws nothing: the rule in riff.rs can't see it
                platform::hide_app(cx);
                self.tray_hint(cx);
            }
        }
        false
    }

    /// The one-time Windows balloon "still running in the tray" (today's `hinted`).
    fn tray_hint(&mut self, cx: &mut Context<Self>) {
        if !cfg!(windows) || self.prefs.tray_hint_shown {
            return;
        }
        if let Some(t) = self.tray_ui.as_ref().and_then(|u| u.tray.as_ref()) {
            t.balloon(
                &format!("{} is still running in the tray", crate::APP_NAME),
                "Right-click its icon to quit.",
            );
            self.set_prefs(|p| p.tray_hint_shown = true, cx);
        }
    }

    /// Brings the app and its window back (the tray's Open, a notification's click).
    pub(super) fn show_main(&self, cx: &mut Context<Self>) {
        let Some(w) = self.tray_ui.as_ref().map(|t| t.window) else {
            return;
        };
        cx.defer(move |cx| {
            drop(w.update(cx, |_, w, cx| platform::show_window(w, cx)));
            // the taskbar button is made anew by the show (it lands a moment later): the unread overlay goes back on
            cx.spawn(async |cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(400))
                    .await;
                platform::reapply_badge();
            })
            .detach();
        });
    }

    /// Puts the tray and the Dock icon where the settings say, and the menu in step with the app. Runs on every
    /// change of the shell; it never notifies.
    fn sync_tray(&mut self, cx: &mut Context<Self>) {
        let Some(ui) = self.tray_ui.as_mut() else { return };
        if !platform::HAS_TRAY {
            return;
        }
        let (menu_bar, dock) = placement(self.prefs.show_menu_bar, self.prefs.show_dock_icon);
        if !menu_bar {
            ui.tray = None;
        } else if ui.tray.is_none() {
            ui.tray = Tray::new(ui.picks.clone());
            ui.shown = None;
        }
        let dock = dock || ui.tray.is_none();
        if dock != ui.dock_icon {
            ui.dock_icon = dock;
            platform::set_dock_icon(cx, dock);
        }
        let Some(tray) = &ui.tray else { return };
        let rows = menu(&Look {
            muted: self.room.call.muted || self.room.call.deafened,
            deafened: self.room.call.deafened,
            update: &self.update,
            dock_icon: self.prefs.show_dock_icon,
            close_quits: self.prefs.close_quits,
            start_with_computer: ui.login_item.then_some(self.prefs.start_with_computer),
        });
        let unread = self.notify_ui.badge().map_or_else(String::new, platform::Badge::label);
        if ui.shown.as_ref().is_some_and(|(r, u)| *r == rows && *u == unread) {
            return;
        }
        let tagged: Vec<TrayRow> = rows
            .iter()
            .map(|r| match r.pick {
                Some(p) => TrayRow::Item {
                    label: &r.label,
                    checked: r.checked,
                    enabled: r.enabled,
                    tag: p as isize,
                },
                None => TrayRow::Separator,
            })
            .collect();
        tray.set(&tagged, &unread);
        ui.shown = Some((rows, unread));
    }

    fn tray_pick(&mut self, pick: Pick, cx: &mut Context<Self>) {
        match pick {
            Pick::Open => self.show_main(cx),
            Pick::Mute => self.toggle_mute(),
            Pick::Deafen => self.toggle_deafen(),
            Pick::Update => self.press_update(cx),
            Pick::MenuBar => self.toggle_menu_bar(cx),
            Pick::DockIcon => self.toggle_dock_icon(cx),
            Pick::CloseQuits => self.set_prefs(|p| p.close_quits = !p.close_quits, cx),
            Pick::StartWithComputer => self.toggle_start_with_computer(cx),
            Pick::Quit => self.quit_asked(cx),
        }
    }

    /// The menu bar icon on or off; off brings the Dock icon back, so the app can be reached.
    pub(super) fn toggle_menu_bar(&mut self, cx: &mut Context<Self>) {
        self.set_prefs(
            |p| {
                p.show_menu_bar = !p.show_menu_bar;
                p.show_dock_icon |= !p.show_menu_bar;
            },
            cx,
        );
    }

    /// The Dock icon on or off; off brings the menu bar icon back, and says when macOS may still show the app in the
    /// Dock (its suggested and recent apps, #628).
    pub(super) fn toggle_dock_icon(&mut self, cx: &mut Context<Self>) {
        let off = self.prefs.show_dock_icon;
        self.set_prefs(
            |p| {
                p.show_dock_icon = !off;
                p.show_menu_bar |= off;
            },
            cx,
        );
        if !off {
            return;
        }
        cx.spawn(async move |this, cx| {
            let recents = cx.background_spawn(async { platform::dock_recents_on() }).await;
            if recents == Some(true) {
                let note = format!(
                    "macOS's \"Show suggested and recent apps in Dock\" is on, so {} can still appear in the Dock.",
                    crate::APP_NAME
                );
                this.update(cx, |s, cx| {
                    s.notice = Some(note);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Start with the computer on or off: the Mac's login item (macOS may want the user's OK), Windows' Run key.
    pub(super) fn toggle_start_with_computer(&mut self, cx: &mut Context<Self>) {
        let on = !self.prefs.start_with_computer;
        match platform::set_start_with_computer(on) {
            Ok(now) => {
                self.notice = (now == LoginItem::NeedsApproval).then(|| platform::how_to_allow(Permission::LoginItem));
                self.set_prefs(|p| p.start_with_computer = on, cx);
            }
            Err(e) => {
                self.notice = Some(format!("Couldn't change it: {e}"));
                cx.notify();
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn look(update: &UpdateState) -> Look<'_> {
        Look {
            muted: false,
            deafened: false,
            update,
            dock_icon: true,
            close_quits: false,
            start_with_computer: Some(false),
        }
    }

    fn labels(rows: &[Row]) -> Vec<&str> {
        rows.iter()
            .map(|r| if r.pick.is_some() { r.label.as_str() } else { "-" })
            .collect()
    }

    #[test]
    fn the_menu_is_todays_and_follows_the_app() {
        let idle = UpdateState::Idle;
        let rows = menu(&look(&idle));
        let mac: &[&str] = if cfg!(target_os = "macos") {
            &["Show in menu bar", "Show Dock icon"]
        } else {
            &[]
        };
        let mut want = vec!["Open Ping Floyd Next", "Mute", "Deafen", "Check for updates", "-"];
        want.extend(mac);
        want.extend([
            "Close button quits the app",
            "Start with the computer",
            "-",
            "Quit Ping Floyd Next",
        ]);
        assert_eq!(labels(&rows), want);

        let muted = menu(&Look {
            muted: true,
            deafened: true,
            close_quits: true,
            start_with_computer: None,
            ..look(&idle)
        });
        assert_eq!(labels(&muted)[1..3], ["Unmute", "Undeafen"]);
        assert!(
            !labels(&muted).contains(&"Start with the computer"),
            "not offered in a dev build"
        );
        assert!(muted.iter().any(|r| r.pick == Some(Pick::CloseQuits) && r.checked));
    }

    #[test]
    fn the_update_row_says_how_it_goes() {
        for (state, label, enabled) in [
            (UpdateState::Idle, "Check for updates", true),
            (UpdateState::Checking, "Checking for updates…", false),
            (UpdateState::UpToDate, "You're up to date", false),
            (
                UpdateState::Downloading { percent: 40 },
                "Downloading the update…",
                false,
            ),
            (
                UpdateState::Ready {
                    version: "1.2.3".into(),
                },
                "Restart to update",
                true,
            ),
        ] {
            let rows = menu(&look(&state));
            let row = rows
                .iter()
                .find(|r| r.pick == Some(Pick::Update))
                .map(|r| (r.label.as_str(), r.enabled));
            assert_eq!(row, Some((label, enabled)), "{state:?}");
        }
    }

    #[test]
    fn every_pick_has_its_own_tag() {
        assert_eq!(PICKS[0], Pick::Open, "a click on the Windows icon sends tag 0");
        for p in PICKS {
            assert_eq!(PICKS[p as usize], p, "PICKS is in the enum's order");
        }
    }

    #[test]
    fn the_close_button_hides_restarts_into_an_update_or_quits() {
        if !platform::HAS_TRAY {
            assert_eq!(on_close(false, false, false), Close::Quit, "no tray to hide in");
            return;
        }
        assert_eq!(on_close(false, false, false), Close::Hide);
        assert_eq!(on_close(false, false, true), Close::Hide);
        assert_eq!(
            on_close(false, true, false),
            Close::Restart,
            "out of voice: into the update"
        );
        assert_eq!(
            on_close(false, true, true),
            Close::Hide,
            "never in the middle of a call"
        );
        assert_eq!(on_close(true, true, true), Close::Quit, "Close button quits");
    }

    #[test]
    fn the_app_can_always_be_reached() {
        assert_eq!(placement(true, true), (true, true));
        assert_eq!(placement(true, false), (true, false), "the menu bar icon alone");
        assert_eq!(
            placement(false, false),
            (false, true),
            "no menu bar icon: the Dock icon stays"
        );
    }

    /// The whole way from a toast's click (Windows calls back on its own thread) to the window.
    #[gpui::test]
    fn a_clicked_notification_brings_the_window_back(cx: &mut gpui::TestAppContext) {
        let h = crate::views::harness::shell("toast-click", false, cx);
        let window = h.window.into();
        let clicks = h
            .window
            .update(cx, |s, _, _| {
                // no real tray icon in a test
                s.tray_ui = Some(TrayUi {
                    window,
                    tray: None,
                    picks: mpsc::unbounded_channel().0,
                    shown: None,
                    dock_icon: true,
                    login_item: false,
                    _follow: Subscription::new(|| {}),
                });
                s.notify_ui.clicks.clone()
            })
            .unwrap();
        let other = cx.add_window(|_, _| gpui::Empty);
        other.update(cx, |_, w, _| w.activate_window()).unwrap();
        cx.run_until_parked();
        let front = |cx: &mut gpui::TestAppContext| h.window.update(cx, |_, w, _| w.is_window_active()).unwrap();
        assert!(!front(cx));
        std::thread::spawn(move || clicks.send(pf_core::notify::Target::Schedule).unwrap())
            .join()
            .unwrap();
        cx.run_until_parked();
        assert!(front(cx));
    }

    #[gpui::test]
    fn an_update_never_restarts_over_a_hosted_room(cx: &mut gpui::TestAppContext) {
        let h = super::super::harness::shell("tray-hosting", false, cx);
        cx.run_until_parked();
        let fake = crate::update::FakeUpdater::default();
        let task = h
            .window
            .update(cx, |s, _, _| {
                s.updater = Box::new(fake.clone());
                s.update = UpdateState::Ready {
                    version: "9.0.0".into(),
                };
                s.prefs.close_quits = false;
                s.host_ui.host.start("pw", 0)
            })
            .unwrap();
        h.rt.block_on(task).unwrap().unwrap();
        h.window
            .update(cx, |s, _, cx| {
                // (close_main itself hides through the platform, which the test one can't)
                assert_eq!(s.close_choice(cx), Close::Hide, "the X hides");
                s.press_update(cx);
                assert_eq!(fake.calls(), Vec::<&str>::new(), "Restart to update asks first");
                assert!(s.confirm.is_some(), "it asks");
            })
            .unwrap();
    }

    #[gpui::test]
    fn quitting_by_hand_asks_only_when_something_would_be_lost(cx: &mut gpui::TestAppContext) {
        let h = super::super::harness::shell("tray-quit", false, cx);
        cx.run_until_parked();
        let task = h.window.update(cx, |s, _, _| s.host_ui.host.start("pw", 0)).unwrap();
        h.rt.block_on(task).unwrap().unwrap();
        h.window
            .update(cx, |s, _, cx| {
                // hosting with nobody else there: no nagging
                s.quit_asked(cx);
                assert!(s.confirm.is_none());
                s.host_ui.host.stop();
            })
            .unwrap();
    }
}
