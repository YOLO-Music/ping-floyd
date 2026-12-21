//! The mixer's own window, opened by its button.

use gpui::{Modifiers, TestAppContext, VisualTestContext};
use pf_core::testing::MemStorage;
use pf_core::{Mixer, MixerCommand as C, StripId};
use tokio::sync::{mpsc, watch};

use super::harness::shell;

fn click(cx: &mut VisualTestContext, what: &'static str) {
    let at = cx.debug_bounds(what).unwrap_or_else(|| panic!("no {what}")).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn reset_strip_is_pressed_twice_on_a_mic_too_and_says_why_it_waits_for_a_take(cx: &mut TestAppContext) {
    let h = shell("mixer-reset", false, cx);
    let (commands, mut sent) = mpsc::unbounded_channel();
    let mut vm = Mixer::load(&MemStorage::default()).vm();
    let (tx, rx) = watch::channel(vm.clone());
    h.window
        .update(cx, |s, _, cx| {
            s.mixer.commands = commands;
            s.mixer.vm = rx;
            s.toggle_mixer(cx);
        })
        .unwrap();
    cx.run_until_parked();
    let mixer = h.window.update(cx, |s, _, _| s.mixer_window.unwrap()).unwrap();
    let mut v = VisualTestContext::from_window(mixer.into(), cx);
    let mut reset = move || {
        std::iter::from_fn(|| sent.try_recv().ok())
            .filter(|c| *c == C::ResetStrip(StripId(0)))
            .count()
    };

    click(&mut v, "name-0");
    click(&mut v, "more-0");
    assert!(v.debug_bounds("take-first").is_none());
    click(&mut v, "reset-0");
    assert_eq!(reset(), 0, "the first press only asks");
    vm.taking = true;
    tx.send(vm).unwrap();
    v.run_until_parked();
    assert!(v.debug_bounds("take-first").is_some());
}
