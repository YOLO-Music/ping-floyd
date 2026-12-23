//! Which strips are new: one added while the window is open rises in.
use std::collections::HashMap;

use gpui::{App, Instant};

use crate::widgets::motion::{EASE, T_1, T_3};

/// When each strip first showed: one added while the window is open rises in (today's `.strip.new`).
#[derive(Default)]
pub(super) struct Born {
    at: HashMap<u32, Option<Instant>>,
    seen: bool,
}

impl Born {
    pub(super) fn see(&mut self, ids: impl Iterator<Item = u32>, cx: &App) {
        let now = cx.background_executor().now();
        let first = !std::mem::replace(&mut self.seen, true);
        for id in ids {
            self.at.entry(id).or_insert_with(|| (!first).then_some(now));
        }
    }

    pub(super) fn rising(&self, id: u32, cx: &App) -> bool {
        let now = cx.background_executor().now();
        matches!(self.at.get(&id), Some(Some(born)) if now.duration_since(*born) < T_3)
    }
}

/// How much of a dragged thing's landing is left, 1 to 0 over today's `--t-1`; `None` once it's there.
pub(crate) fn still_to_go(since: Instant, cx: &App) -> Option<f32> {
    let x = cx.background_executor().now().duration_since(since).as_secs_f32() / T_1.as_secs_f32();
    (x < 1. && !cx.reduce_motion()).then(|| 1. - EASE.at(x))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn only_a_strip_added_while_the_window_is_open_rises(cx: &mut gpui::TestAppContext) {
        let mut born = Born::default();
        cx.update(|cx| {
            born.see([1].into_iter(), cx);
            born.see([1, 2].into_iter(), cx);
            assert!(!born.rising(1, cx) && born.rising(2, cx));
        });
        cx.executor().advance_clock(T_3);
        cx.update(|cx| assert!(!born.rising(2, cx), "it settles"));
    }

    #[gpui::test]
    fn a_landing_runs_down_to_nothing(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(false));
        let at = cx.update(|cx| cx.background_executor().now());
        assert_eq!(cx.update(|cx| still_to_go(at, cx)), Some(1.));
        cx.executor().advance_clock(T_1);
        assert_eq!(cx.update(|cx| still_to_go(at, cx)), None);
    }
}
