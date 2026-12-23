//! Which strips are new: one added while the window is open rises in.
use std::collections::HashMap;

use gpui::{App, Instant};

use crate::widgets::motion::T_3;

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
}
