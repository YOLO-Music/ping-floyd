//! The ring dialog (#1011): a friend rings us into their voice channel; Join or Decline, Escape declines. Its own view,
//! so it can sit in the middle of the window and take focus (a11y.rs `FocusRule`).
use gpui::{
    App, Context, InteractiveElement, IntoElement, ParentElement, Render, Role, StatefulInteractiveElement, Styled,
    Window, anchored, deferred, div, point, px,
};

use super::OnAction;
use crate::views::call_model::{CallAction, RingVm};
use crate::widgets::a11y::FocusRule;
use crate::widgets::modal::fading_scrim;
use crate::widgets::motion::{Enter, Motion as _, Presence, T_3};

/// The ring dialog's view; the shell sets `vm` and `on` each frame (`vm: None` hides it).
#[derive(Default)]
pub struct RingPop {
    /// The ring to show, if any.
    pub vm: Option<RingVm>,
    /// Where Join and Decline go.
    pub on: Option<OnAction>,
    focus: Option<FocusRule>,
    shown: bool,
    /// What is drawn: `vm`, and while it fades out what it was.
    kept: Presence<RingVm>,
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
        self.kept.set(self.vm.clone(), cx);
        let (Some((vm, closing)), Some(on)) = (self.kept.get(cx), &self.on) else {
            return div().into_any_element();
        };
        // on its way out it takes no clicks
        let on: OnAction = if closing {
            std::rc::Rc::new(|_, _, _| {})
        } else {
            on.clone()
        };
        // today's `showModal`: a backdrop over the window, the card in its middle
        let size = window.viewport_size();
        let layer = fading_scrim("ring", closing)
            .w(size.width)
            .h(size.height)
            .child(dialog(vm, &on, &first).enter(Enter::RISE, T_3).leaving(closing));
        deferred(anchored().position(point(px(0.), px(0.))).child(layer))
            .with_priority(2)
            .into_any_element()
    }
}

fn dialog(vm: &RingVm, on: &OnAction, first: &gpui::FocusHandle) -> gpui::Stateful<gpui::Div> {
    let (join, decline, esc) = (on.clone(), on.clone(), on.clone());
    let channel = vm.channel.clone();
    let button =
        |id: &'static str, label: &'static str, primary: bool| crate::widgets::button::pick(id, label, primary);
    crate::widgets::modal::card(400.0)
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
        .child(vm.title.clone())
        .child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .mt_2() // the card's gap and this: today's 20 px over `.dialog-buttons`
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
