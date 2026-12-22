//! Rename in place (ADR-027, #1374): a field where the name was. Enter or a click elsewhere saves, Escape cancels,
//! and an empty or unchanged name keeps the old one.
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, Styled as _, Subscription, Window, div, px, rems,
};

use super::TextInput;

/// `keep`: save what's typed (false: Escape).
type End = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// One name being retyped, held by the view while it's on screen.
pub struct Rename {
    input: Entity<TextInput>,
    old: String,
    end: End,
    /// What had focus before: Enter and Escape give it back.
    back: Option<FocusHandle>,
    _left: Subscription,
}

impl Rename {
    /// The field, holding `old` and focused. `done` runs when it ends (drop the `Rename` there; `value` says what was
    /// typed), and may run again after that.
    pub fn new<V: 'static>(
        label: impl Into<SharedString>,
        old: &str,
        window: &mut Window,
        cx: &mut Context<V>,
        done: impl Fn(&mut V, bool, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        let (me, done, back) = (cx.weak_entity(), Rc::new(done), window.focused(cx));
        let end: End = Rc::new(move |keep, window, cx| {
            let (me, done) = (me.clone(), done.clone());
            // after the event: the field being submitted can't be read yet
            window.defer(cx, move |window, cx| {
                me.update(cx, |v, cx| done(v, keep, window, cx)).ok();
            });
        });
        let (enter, after) = (end.clone(), back.clone());
        let input = cx.new(|cx| {
            TextInput::new(label, "", cx).on_submit(move |_, window, cx| {
                if let Some(back) = &after {
                    window.focus(back, cx);
                }
                enter(true, window, cx);
            })
        });
        input.update(cx, |i, cx| i.set_text(old, cx));
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        let left = end.clone();
        let blur = cx.on_blur(&focus, window, move |_, window, cx| left(true, window, cx));
        Self {
            input,
            old: old.to_owned(),
            end,
            back,
            _left: blur,
        }
    }

    /// The new name, or `None` when it's empty or what it was.
    #[must_use]
    pub fn value(&self, cx: &App) -> Option<String> {
        changed(&self.old, self.input.read(cx).text())
    }

    /// The field, to draw where the name was.
    #[must_use]
    pub fn element(&self) -> AnyElement {
        let (escape, outside) = (self.end.clone(), self.end.clone());
        let back = self.back.clone();
        div()
            .flex_1()
            .min_w(px(0.))
            // the box is taller than a line of text: over the row's own padding, so the rows below stay put
            .my(rems(-3.25 / 16.))
            .on_key_down(move |e, window, cx| {
                // the list around it moves and opens menus with these
                match e.keystroke.key.as_str() {
                    "escape" => {
                        escape(false, window, cx);
                        if let Some(back) = &back {
                            window.focus(back, cx);
                        }
                    }
                    "up" | "down" | "f10" | "menu" => {}
                    _ => return,
                }
                cx.stop_propagation();
            })
            .on_mouse_down_out(move |_, window, cx| outside(true, window, cx))
            .child(self.input.clone())
            .into_any_element()
    }
}

fn changed(old: &str, typed: &str) -> Option<String> {
    let typed = typed.trim();
    (!typed.is_empty() && typed != old).then(|| typed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::changed;

    #[test]
    fn an_empty_or_unchanged_name_keeps_the_old_one() {
        assert_eq!(changed("general", "  lobby "), Some("lobby".into()));
        assert_eq!((changed("general", "  "), changed("general", " general")), (None, None));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod window_tests {
    use gpui::{Context, IntoElement, ParentElement as _, Render, TestAppContext, Window, div};

    use super::Rename;

    struct Row {
        field: Option<Rename>,
        ended: Vec<Option<String>>,
    }

    impl Render for Row {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().children(self.field.as_ref().map(Rename::element))
        }
    }

    impl Row {
        fn end(&mut self, keep: bool, _: &mut Window, cx: &mut Context<Self>) {
            let Some(field) = self.field.take() else { return };
            self.ended.push(if keep { field.value(cx) } else { None });
            cx.notify();
        }
    }

    #[gpui::test]
    fn enter_saves_and_escape_keeps_the_old_name(cx: &mut TestAppContext) {
        cx.update(crate::widgets::bind_text_field_keys);
        let (row, cx) = cx.add_window_view(|_, _| Row {
            field: None,
            ended: Vec::new(),
        });
        for key in ["enter", "escape"] {
            cx.update(|w, cx| {
                row.update(cx, |r, cx| {
                    r.field = Some(Rename::new("Channel name", "general", w, cx, Row::end));
                    cx.notify();
                });
            });
            cx.run_until_parked();
            cx.simulate_input("s"); // after the old name
            cx.simulate_keystrokes(key);
            cx.run_until_parked();
        }
        row.read_with(cx, |r, _| {
            assert_eq!(r.ended, [Some("generals".to_owned()), None]);
            assert!(r.field.is_none());
        });
    }
}
