//! The mixer window's "are you sure?" (#1452): the app's one question box, over the mixer.
use gpui::{AnyElement, Context, SharedString, Window};

use super::MixerWindow;

type Then = Box<dyn FnOnce(&mut MixerWindow, &mut Context<MixerWindow>)>;

/// The question on screen and what Yes runs.
pub(crate) struct Question {
    text: SharedString,
    yes: &'static str,
    then: Then,
}

impl MixerWindow {
    pub(crate) fn ask(
        &mut self,
        text: impl Into<SharedString>,
        yes: &'static str,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.question = Some(Question {
            text: text.into(),
            yes,
            then: Box::new(then),
        });
        window.focus(&self.asked_focus, cx);
        self.new_field = true;
        cx.notify();
    }

    pub(super) fn render_question(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let q = self.question.as_ref()?;
        let answer = cx.listener(|m, ok: &bool, _, cx| {
            let Some(q) = m.question.take() else { return };
            if *ok {
                (q.then)(m, cx);
            }
            cx.notify();
        });
        Some(crate::widgets::modal::question(
            q.text.clone(),
            "Cancel",
            q.yes,
            true,
            &self.asked_focus,
            false, // shortcut: the mixer's window drops it at once
            move |ok, w, cx| answer(&ok, w, cx),
        ))
    }
}
