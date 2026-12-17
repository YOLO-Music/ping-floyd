//! The ring dialog (#1011): a friend rings us into their voice channel; Join or Decline, Escape declines. Its own view,
//! so it can sit in the middle of the window and take focus (a11y.rs `FocusRule`).
use gpui::{
    App, Context, InteractiveElement, IntoElement, ParentElement, Render, Role, StatefulInteractiveElement, Styled,
    Window, anchored, deferred, div, point, px, rgb,
};

use super::{OnAction, focus_ring};
use crate::palette::pal;
use crate::views::call_model::{CallAction, RingVm};
use crate::widgets::a11y::FocusRule;

const W: f32 = 320.0;

/// The ring dialog's view; the shell sets `vm` and `on` each frame (`vm: None` hides it).
#[derive(Default)]
pub struct RingPop {
    /// The ring to show, if any.
    pub vm: Option<RingVm>,
    /// Where Join and Decline go.
    pub on: Option<OnAction>,
    focus: Option<FocusRule>,
    shown: bool,
}

impl Render for RingPop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.vm.is_some();
        let rule = self.focus.get_or_insert_with(|| FocusRule::new(cx));
        // a ring that appears takes focus (its Join), and gives it back when it goes
        if open != self.shown {
            self.shown = open;
            if open {
                rule.opening(window, cx);
            } else {
                rule.closing();
            }
        }
        rule.settle(window, cx, open, None);
        let first = rule.first.clone();
        let (Some(vm), Some(on)) = (&self.vm, &self.on) else {
            return div().into_any_element();
        };
        let size = window.viewport_size();
        let at = point((size.width - px(W)) / 2.0, size.height / 3.0);
        deferred(anchored().position(at).child(dialog(vm, on, &first)))
            .with_priority(2)
            .into_any_element()
    }
}

fn dialog(vm: &RingVm, on: &OnAction, first: &gpui::FocusHandle) -> gpui::Stateful<gpui::Div> {
    let (join, decline, esc) = (on.clone(), on.clone(), on.clone());
    let channel = vm.channel.clone();
    let button = |id: &'static str, label: &'static str, primary: bool| {
        focus_ring(div().id(id))
            .role(Role::Button)
            .aria_label(label)
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .px_3()
            .py_1()
            .rounded_md()
            .bg(rgb(if primary { pal().accent } else { pal().row }))
            .text_color(rgb(if primary { pal().on_accent } else { pal().text }))
            .child(label)
    };
    div()
        .id("ring-dialog")
        .role(Role::AlertDialog)
        .aria_label(vm.title.clone())
        .occlude()
        .on_key_down(move |e, w, cx: &mut App| {
            if e.keystroke.key == "escape" {
                esc(CallAction::RingDecline, w, cx);
                cx.stop_propagation();
            }
        })
        .w(px(W))
        .p_4()
        .flex()
        .flex_col()
        .gap_3()
        .rounded_lg()
        .bg(rgb(pal().panel))
        .text_color(rgb(pal().text))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(crate::widgets::icon("volume-2", 16., rgb(pal().muted)))
                .child(vm.title.clone()),
        )
        .child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(button("ring-decline", "Decline", false).on_click(move |_, w, cx| {
                    decline(CallAction::RingDecline, w, cx);
                }))
                .child(
                    button("ring-join", "Join", true)
                        .track_focus(first)
                        .on_click(move |_, w, cx| join(CallAction::RingJoin(channel.clone()), w, cx)),
                ),
        )
}
