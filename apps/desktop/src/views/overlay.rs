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
    title: SharedString,
    body: ModalBody,
    focus: FocusHandle,
    back: Option<FocusHandle>,
}

/// The open menu and where it hangs.
pub(crate) struct OpenMenu {
    at: Point<Pixels>,
    /// Opens upwards from `at`, so it never covers the row of buttons it was opened from.
    pub(super) above: bool,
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
        let menu = cx.new(|cx| Menu::new(label, items, close, cx));
        if std::mem::take(&mut self.menu_by_key) {
            menu.update(cx, |m, _| m.light_first());
        }
        // what had focus before the menu takes it, so closing gives it back
        let back = window.focused(cx);
        window.focus(&menu.focus_handle(cx), cx);
        let leaving = menu.read(cx).leaving.clone();
        self.left_menu.clear();
        self.menu = Some(OpenMenu {
            at,
            above: false,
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
        if let Some(d) = self.modal.take() {
            if let Some(f) = &d.back {
                window.focus(f, cx);
            }
            self.left_modal.dismiss(d, cx);
        }
        cx.notify();
    }

    /// For a body whose focused control just went away: Escape still reaches the dialog.
    pub(super) fn focus_modal(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = &self.modal {
            window.focus(&d.focus, cx);
        }
    }

    /// The dialog and the menu, drawn last so they sit on top.
    pub(super) fn render_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let dialog = (self.modal.clone().map(|d| (d, false)))
            .or_else(|| self.left_modal.get(cx).map(|(d, _)| (d.clone(), true)));
        if let Some((d, closing)) = dialog {
            (self.modal_typed, self.modal_wide) = (false, None); // the body says
            let inner = (d.body)(self, window, cx);
            let outside = !self.modal_typed;
            let close = cx.listener(|s, (): &(), w, cx| s.close_modal(w, cx));
            let width = self.modal_wide.unwrap_or(440.);
            out.push(modal(d.title, inner, &d.focus, width, outside, closing, move |w, cx| {
                close(&(), w, cx);
            }));
        } else {
            self.left_modal.clear();
        }
        let menu = self.menu.as_ref().or_else(|| self.left_menu.get(cx).map(|(m, _)| m));
        if let Some(m) = menu {
            out.push(
                deferred(
                    anchored()
                        .anchor(if m.above { Anchor::BottomLeft } else { Anchor::TopLeft })
                        .position(m.at)
                        .child(m.menu.clone()),
                )
                .with_priority(1)
                .into_any_element(),
            );
        } else {
            self.left_menu.clear();
        }
        out
    }
}
