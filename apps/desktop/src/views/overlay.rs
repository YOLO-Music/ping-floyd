//! What opens over the room: one popup menu at a time (anchored where it was opened) and one modal dialog (a card
//! over a dimmed window, × or Escape or a click outside closes it, focus goes back where it was).
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Pixels, Point, Role, SharedString, StatefulInteractiveElement, Styled, Window, anchored, deferred,
    div, rgb, rgba,
};

use super::Shell;
use crate::widgets::{Menu, MenuItem};

/// Builds a dialog's body each frame from the shell's current state.
pub(crate) type ModalBody = Rc<dyn Fn(&mut Shell, &mut Window, &mut Context<Shell>) -> AnyElement>;

/// The open dialog.
pub(crate) struct Modal {
    title: SharedString,
    body: ModalBody,
    focus: FocusHandle,
    back: Option<FocusHandle>,
}

/// The open menu and where it hangs.
pub(crate) struct OpenMenu {
    at: Point<Pixels>,
    pub(super) menu: Entity<Menu>,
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
        self.menu = Some(OpenMenu { at, menu, back });
        cx.notify();
    }

    pub(crate) fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(m) = self.menu.take()
            && let Some(f) = m.back
        {
            window.focus(&f, cx);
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
        self.modal = Some(Modal {
            title: title.into(),
            body: Rc::new(body),
            focus,
            back,
        });
        cx.notify();
    }

    pub(crate) fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = self.modal.take()
            && let Some(f) = d.back
        {
            window.focus(&f, cx);
        }
        cx.notify();
    }

    /// The dialog and the menu, drawn last so they sit on top.
    pub(super) fn render_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if let Some((title, body, focus)) = self
            .modal
            .as_ref()
            .map(|d| (d.title.clone(), d.body.clone(), d.focus.clone()))
        {
            let inner = body(self, window, cx);
            let card = div()
                .id("dialog")
                .role(Role::Dialog)
                .aria_label(title.clone())
                .track_focus(&focus)
                .on_key_down(cx.listener(|s, e: &gpui::KeyDownEvent, w, cx| {
                    if e.keystroke.key == "escape" {
                        s.close_modal(w, cx);
                        cx.stop_propagation();
                    }
                }))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .w(gpui::rems(440. / 16.))
                .max_h(gpui::relative(0.9))
                .p(gpui::rems(24. / 16.))
                .rounded(gpui::rems(12. / 16.))
                .bg(rgb(crate::palette::pal().deep))
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(div().flex_1().text_size(gpui::rems(18. / 16.)).child(title))
                        .child(
                            div()
                                .id("dialog-x")
                                .role(Role::Button)
                                .aria_label("Close")
                                .focusable()
                                .tab_stop(true)
                                .px_2()
                                .child(crate::widgets::icon("x", 14., gpui::rgb(super::pal().muted)))
                                .on_click(cx.listener(|s, _, w, cx| s.close_modal(w, cx))),
                        ),
                )
                .child(crate::widgets::scroll(
                    "dialog-bar",
                    div()
                        .id("dialog-body")
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(inner),
                ));
            out.push(
                div()
                    .id("scrim")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(rgba(0x0000_0099))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|s, _, w, cx| s.close_modal(w, cx)))
                    .child(card)
                    .into_any_element(),
            );
        }
        if let Some(m) = &self.menu {
            out.push(
                deferred(anchored().position(m.at).snap_to_window().child(m.menu.clone()))
                    .with_priority(1)
                    .into_any_element(),
            );
        }
        out
    }
}
