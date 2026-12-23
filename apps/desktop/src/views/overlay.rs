//! What opens over the room: one popup menu at a time (anchored where it was opened) and one modal dialog (a card
//! over a dimmed window, × or Escape or a click outside closes it, focus goes back where it was).
use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement,
    Pixels, Point, SharedString, Window, anchored, deferred,
};

use super::Shell;
use crate::widgets::modal::modal;
use crate::widgets::{Menu, MenuItem};

/// Builds a dialog's body each frame from the shell's current state.
pub(crate) type ModalBody = Rc<dyn Fn(&mut Shell, &mut Window, &mut Context<Shell>) -> AnyElement>;

/// The open dialog.
#[derive(Clone)]
pub(crate) struct Modal {
    pub(super) title: SharedString,
    body: ModalBody,
    pub(super) focus: FocusHandle,
    back: Option<FocusHandle>,
}

/// The open menu and where it hangs.
pub(crate) struct OpenMenu {
    at: Point<Pixels>,
    /// Opens upwards from `at`, so it never covers the row of buttons it was opened from.
    pub(super) above: bool,
    /// The button it was clicked open from: it hangs off that instead.
    by: Option<crate::widgets::ByButton>,
    pub(super) menu: Entity<Menu>,
    /// Set as it closes: the menu draws itself fading.
    leaving: Rc<Cell<bool>>,
    back: Option<FocusHandle>,
}

impl Shell {
    /// Opens a menu of `items` at `at` (a click's position), closing any other.
    pub(crate) fn open_menu(
        &mut self,
        label: impl Into<SharedString>,
        at: Point<Pixels>,
        items: Vec<MenuItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        let close = move |w: &mut Window, cx: &mut App| {
            this.update(cx, |s, cx| s.close_menu(w, cx)).ok();
        };
        let label = label.into();
        let by = crate::widgets::by_button_at(at, cx);
        let menu = cx.new(|cx| Menu::new(label, items, close, cx));
        if std::mem::take(&mut self.menu_by_key) {
            menu.update(cx, |m, _| m.light_first());
        }
        // what had focus before the menu takes it, so closing gives it back
        let back = window.focused(cx);
        window.focus(&menu.focus_handle(cx), cx);
        // a right-click on a focusable row would take the focus back, and Escape with it
        window.prevent_default();
        let leaving = menu.read(cx).leaving.clone();
        self.left_menu.clear();
        self.menu = Some(OpenMenu {
            at,
            above: false,
            by,
            menu,
            leaving,
            back,
        });
        cx.notify();
    }

    pub(crate) fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut m) = self.menu.take() {
            if let Some(f) = m.back.take() {
                window.focus(&f, cx);
            }
            // not through the entity: it may be the one calling
            m.leaving.set(true);
            self.left_menu.dismiss(m, cx);
        }
        cx.notify();
    }

    /// Opens a modal dialog titled `title` whose body `body` builds each frame.
    pub(crate) fn open_modal(
        &mut self,
        title: impl Into<SharedString>,
        body: impl Fn(&mut Shell, &mut Window, &mut Context<Shell>) -> AnyElement + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = cx.focus_handle();
        let back = window.focused(cx);
        window.focus(&focus, cx);
        self.left_modal.clear();
        self.modal = Some(Modal {
            title: title.into(),
            body: Rc::new(body),
            focus,
            back,
        });
        cx.notify();
    }

    pub(crate) fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.account_closing(cx) {
            return;
        }
        if let Some(d) = self.modal.take() {
            if let Some(f) = &d.back {
                window.focus(f, cx);
            }
            self.left_modal.dismiss(d, cx);
        }
        cx.notify();
    }

    /// Tab and Shift+Tab; inside a dialog they go round in it (today's modal `<dialog>`).
    pub(super) fn tab(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.by_pointer = false;
        // the emoji dialog lies over the status one, so it comes first
        let emoji = self.people_ui.emoji_open.then(|| self.people_ui.emoji_focus.clone());
        // then a question, which lies over the dialog it was asked from
        let confirm = self.confirm.as_ref().map(|c| c.focus.clone());
        let inside = (emoji.into_iter())
            .chain(confirm)
            .chain(self.modal.as_ref().map(|m| m.focus.clone()))
            .find(|f| f.contains_focused(window, cx));
        crate::widgets::a11y::tab(back, window, cx);
        let Some(dialog) = inside.filter(|f| !f.contains_focused(window, cx)) else {
            return;
        };
        window.focus(&dialog, cx);
        crate::widgets::a11y::tab(false, window, cx);
        if back {
            // the dialog's last control: forward until the next step leaves it
            let mut last = window.focused(cx);
            for _ in 0..500 {
                window.focus_next(cx);
                let now = window.focused(cx);
                if !dialog.contains_focused(window, cx) {
                    break;
                }
                last = now;
            }
            if let Some(f) = last {
                window.focus(&f, cx);
                window.dispatch_action(Box::new(crate::widgets::a11y::Reveal), cx);
            }
        }
    }

    /// For a body whose focused control just went away: Escape still reaches the dialog.
    pub(super) fn focus_modal(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = &self.modal {
            window.focus(&d.focus, cx);
        }
    }

    /// The dialog and the menu, drawn last so they sit on top.
    pub(super) fn render_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.account_pending(window, cx);
        let mut out = Vec::new();
        let dialog = (self.modal.clone().map(|d| (d, false)))
            .or_else(|| self.left_modal.get(cx).map(|(d, _)| (d.clone(), true)));
        if let Some((d, closing)) = dialog {
            (self.modal_typed, self.modal_light, self.modal_wide) = (false, false, None); // the body says
            (self.modal_title, self.modal_sub) = (None, None);
            let inner = (d.body)(self, window, cx);
            // today's `closedby="any"` dialogs alone close on a click outside, and none that would lose something typed
            let outside = self.modal_light && !self.modal_typed;
            let close = cx.listener(|s, (): &(), w, cx| s.close_modal(w, cx));
            let width = self.modal_wide.unwrap_or(440.);
            out.push(modal(
                (self.modal_title.clone().unwrap_or(d.title), self.modal_sub.clone()),
                inner,
                &d.focus,
                width,
                outside,
                closing,
                move |w, cx| {
                    close(&(), w, cx);
                },
            ));
        } else {
            self.left_modal.clear();
        }
        let menu = self.menu.as_ref().or_else(|| self.left_menu.get(cx).map(|(m, _)| m));
        if let Some(m) = menu {
            let menu = m.menu.clone();
            let placed = match &m.by {
                Some(by) => by.hang(menu).into_any_element(),
                None => anchored()
                    .anchor(if m.above { Anchor::BottomLeft } else { Anchor::TopLeft })
                    .position(m.at)
                    .child(menu)
                    .into_any_element(),
            };
            out.push(deferred(placed).with_priority(1).into_any_element());
        } else {
            self.left_menu.clear();
        }
        out
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use gpui::{InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _, div, px};

    use super::super::harness::shell;
    use crate::widgets::MenuItem;
    use crate::widgets::motion::T_OUT;

    /// A closed dialog stays for `--t-out`, takes no clicks meanwhile, and is then gone.
    #[gpui::test]
    fn a_closed_dialog_fades_out_and_lets_clicks_through(cx: &mut gpui::TestAppContext) {
        let h = shell("leaving", false, cx);
        cx.update(|cx| cx.set_reduce_motion(false));
        cx.run_until_parked();
        h.window
            .update(cx, |s, w, cx| {
                let body = |_: &mut super::Shell, _: &mut gpui::Window, _: &mut gpui::Context<super::Shell>| {
                    div()
                        .debug_selector(|| "in-it".into())
                        .size(px(20.))
                        .child("x")
                        .into_any_element()
                };
                s.open_modal("T", body, w, cx);
            })
            .unwrap();
        let mut v = gpui::VisualTestContext::from_window(h.window.into(), cx);
        v.run_until_parked();
        let at = v.debug_bounds("in-it").unwrap().center();
        h.window.update(&mut v, super::super::Shell::close_modal).unwrap();
        v.run_until_parked();
        assert!(v.debug_bounds("in-it").is_some(), "still drawn");
        // a click where its scrim was is not the dialog's any more
        v.simulate_click(at, gpui::Modifiers::none());
        v.executor().advance_clock(T_OUT);
        v.update(|w, _| w.refresh());
        v.run_until_parked();
        assert!(v.debug_bounds("in-it").is_none(), "gone");
        h.window
            .update(&mut v, |s, _, cx| assert!(s.left_modal.get(cx).is_none()))
            .unwrap();
    }

    /// A click made while the menu is still coming in (4 px off its place) is the row's it is aimed at, not the
    /// next one's: at the row as drawn, and at where it will rest.
    #[gpui::test]
    fn a_fast_click_on_an_entering_menu_lands_on_its_row(cx: &mut gpui::TestAppContext) {
        let h = shell("entering-menu", false, cx);
        cx.update(|cx| cx.set_reduce_motion(false)); // the test clock stands still: the menu stays mid-way
        cx.run_until_parked();
        let mut v = gpui::VisualTestContext::from_window(h.window.into(), cx);
        for rest in [0., 4.] {
            let picked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            h.window
                .update(&mut v, |s, w, cx| {
                    let items = ["Alpha", "Beta", "Gamma"].map(|name| {
                        let picked = picked.clone();
                        MenuItem::new(name, move |_, _| picked.borrow_mut().push(name))
                    });
                    s.open_menu("M", gpui::point(px(200.), px(200.)), items.into(), w, cx);
                })
                .unwrap();
            v.run_until_parked();
            let row = v.debug_bounds("menu-row-Beta").unwrap();
            // the edge that is nearest a neighbour, both ways
            for y in [row.top() + px(1.), row.bottom() - px(1.)] {
                let at = gpui::point(row.center().x, y - px(rest));
                if at.y > row.top() && at.y < row.bottom() {
                    v.simulate_click(at, gpui::Modifiers::none());
                    v.run_until_parked();
                    break;
                }
            }
            assert_eq!(*picked.borrow(), ["Beta"], "rest {rest}");
        }
    }

    /// today's modal dialog keeps Tab inside itself, both ways
    #[gpui::test]
    fn tab_goes_round_inside_a_dialog(cx: &mut gpui::TestAppContext) {
        let h = shell("tab-trap", false, cx);
        cx.run_until_parked();
        let mut v = gpui::VisualTestContext::from_window(h.window.into(), cx);
        h.window.update(&mut v, crate::views::Shell::open_board).unwrap();
        v.run_until_parked();
        for back in [false, true] {
            for n in 0..20 {
                h.window.update(&mut v, |s, w, cx| s.tab(back, w, cx)).unwrap();
                v.run_until_parked();
                let inside = h
                    .window
                    .update(&mut v, |s, w, cx| {
                        s.modal.as_ref().unwrap().focus.contains_focused(w, cx)
                    })
                    .unwrap();
                assert!(inside, "back {back}, step {n}");
            }
        }
    }

    /// a question asked from a dialog keeps Tab in itself, not in the dialog under it
    #[gpui::test]
    fn tab_stays_in_a_question_over_a_dialog(cx: &mut gpui::TestAppContext) {
        let h = shell("tab-confirm", false, cx);
        cx.run_until_parked();
        let mut v = gpui::VisualTestContext::from_window(h.window.into(), cx);
        h.window.update(&mut v, crate::views::Shell::open_board).unwrap();
        v.run_until_parked();
        h.window
            .update(&mut v, |s, _, cx| s.ask("Sure?", "Yes", |_, _| {}, cx))
            .unwrap();
        v.run_until_parked();
        for back in [false, true] {
            for n in 0..5 {
                h.window.update(&mut v, |s, w, cx| s.tab(back, w, cx)).unwrap();
                v.run_until_parked();
                let inside = h
                    .window
                    .update(&mut v, |s, w, cx| {
                        s.confirm.as_ref().unwrap().focus.contains_focused(w, cx)
                    })
                    .unwrap();
                assert!(inside, "back {back}, step {n}");
            }
        }
    }

    /// Today's menu keys: the arrows skip lines and headings, → flies a submenu out, ← and Escape leave it, and a
    /// hover opens it after its wait.
    #[gpui::test]
    fn a_submenu_flies_out_by_keys_and_by_hover(cx: &mut gpui::TestAppContext) {
        let h = shell("flyout-menu", false, cx);
        cx.run_until_parked();
        let mut v = gpui::VisualTestContext::from_window(h.window.into(), cx);
        let picked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let open = |v: &mut gpui::VisualTestContext| {
            h.window
                .update(v, |s, w, cx| {
                    let item = |name: &'static str| {
                        let picked = picked.clone();
                        MenuItem::new(name, move |_, _| picked.borrow_mut().push(name))
                    };
                    let items = vec![
                        item("Alpha"),
                        MenuItem::separator(),
                        MenuItem::heading("Group"),
                        MenuItem::sub("More", vec![item("Gamma"), item("Delta")]),
                    ];
                    s.open_menu("M", gpui::point(px(200.), px(200.)), items, w, cx);
                })
                .unwrap();
            v.run_until_parked();
        };
        open(&mut v);
        v.simulate_keystrokes("down down right");
        assert!(v.debug_bounds("menu-row-Gamma").is_some(), "flown out");
        assert!(v.debug_bounds("menu-row-Alpha").is_some(), "beside, not instead");
        v.simulate_keystrokes("left");
        v.run_until_parked();
        assert!(v.debug_bounds("menu-row-Gamma").is_none());
        v.simulate_keystrokes("right escape");
        v.run_until_parked();
        assert!(v.debug_bounds("menu-row-Gamma").is_none() && v.debug_bounds("menu-row-Alpha").is_some());
        v.simulate_keystrokes("right down enter");
        assert_eq!(*picked.borrow(), ["Delta"]);
        v.executor().advance_clock(T_OUT);
        v.run_until_parked();
        open(&mut v);
        let at = v.debug_bounds("menu-row-More").unwrap().center();
        v.simulate_mouse_move(at, None, gpui::Modifiers::none());
        v.executor().advance_clock(std::time::Duration::from_millis(200));
        v.run_until_parked();
        let inside = v.debug_bounds("menu-row-Gamma").expect("hover opened it").center();
        // a press in the flyout is not a press outside the menu
        v.simulate_click(inside, gpui::Modifiers::none());
        assert_eq!(*picked.borrow(), ["Delta", "Gamma"]);
    }
}
