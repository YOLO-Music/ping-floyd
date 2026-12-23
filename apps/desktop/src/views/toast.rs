//! The one notice (#1452): over every view and dialog of the main window, the mixer's and the song's own. News and waits fade after 5 s; an error stays
//! until it's closed.
use std::time::Duration;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Task, div, rgb,
};
use pf_core::notice::{Tone, tone};

use super::{Shell, pal};
use crate::widgets::motion::{Enter, Motion as _, T_2};
use crate::widgets::title_bar::HEIGHT;
use crate::widgets::tokens as t;

const FADE: Duration = Duration::from_secs(5);

impl Shell {
    /// Changing page drops news; an error stays until it's closed.
    pub(super) fn drop_news(&mut self) {
        self.notice.take_if(|n| tone(n) != Tone::Error);
    }

    pub(crate) fn render_notice(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(text) = self.notice.clone() else {
            self.fading = None;
            return None;
        };
        if self.fading.as_ref().is_none_or(|(t, _)| *t != text) {
            let gone = text.clone();
            let task = if tone(&text) == Tone::Error {
                Task::ready(())
            } else {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(FADE).await;
                    this.update(cx, |s, cx| {
                        if s.notice.as_ref() == Some(&gone) {
                            s.notice = None;
                            cx.notify();
                        }
                    })
                    .ok();
                })
            };
            self.fading = Some((text.clone(), task));
        }
        let p = pal();
        let close = crate::widgets::button::icon_btn("notice-close", "x", "Dismiss", None).on_click(cx.listener(
            |s, _, _, cx| {
                s.notice = None;
                cx.notify();
            },
        ));
        let card = div()
            .id("toast")
            .debug_selector(|| "toast".into())
            .occlude()
            .max_w(gpui::rems(560. / 16.))
            .mx_4()
            .pl_3()
            .pr_1()
            .py_1()
            .flex()
            .items_center()
            .gap_2()
            // today's `.acct-toast`: a raised pill that drops in
            .rounded_full()
            .border_1()
            .border_color(gpui::rgba(p.line_2))
            .shadow(t::elev_2())
            .bg(rgb(p.raised))
            .text_size(t::FS_MD)
            .child(crate::widgets::notice::line("notice", text).min_w_0()) // a long one wraps
            .child(close)
            .enter(Enter::DROP, T_2);
        Some(
            gpui::deferred(
                div()
                    .absolute()
                    // under the window's title bar and the 48 px header: it hides nothing you click
                    .top(gpui::px(HEIGHT))
                    .pt(gpui::rems(56. / 16.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(card),
            )
            // over a menu too
            .with_priority(2)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::time::Duration;

    use gpui::{TestAppContext, VisualTestContext};

    use super::super::harness::shell;

    #[gpui::test]
    fn news_fades_and_an_error_stays(cx: &mut TestAppContext) {
        let h = shell("toast", false, cx);
        for (text, stays) in [("Saved for later.", false), ("That channel is gone.", true)] {
            h.window
                .update(cx, |s, _, cx| {
                    s.notice = Some(text.into());
                    cx.notify();
                })
                .unwrap();
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_secs(6));
            cx.run_until_parked();
            h.window
                .update(cx, |s, _, _| assert_eq!(s.notice.is_some(), stays, "{text}"))
                .unwrap();
        }
        // the error left standing outlives a change of page
        h.window
            .update(cx, |s, _, cx| {
                s.open_settings(crate::settings_nav::Section::Appearance, cx);
                s.close_settings(cx);
                assert!(s.notice.is_some());
            })
            .unwrap();
    }

    #[gpui::test]
    fn the_mixers_window_says_it_too(cx: &mut TestAppContext) {
        let h = shell("toast-mixer", false, cx);
        h.window.update(cx, |s, _, cx| s.toggle_mixer(cx)).unwrap();
        cx.run_until_parked();
        let mixer = h.window.update(cx, |s, _, _| s.mixer_window.unwrap()).unwrap();
        let mut v = VisualTestContext::from_window(mixer.into(), cx);
        v.run_until_parked();
        assert!(v.debug_bounds("toast").is_none());
        h.window
            .update(&mut v, |s, _, cx| {
                s.notice = Some("That channel is gone.".into());
                cx.notify();
            })
            .unwrap();
        v.run_until_parked();
        assert!(v.debug_bounds("toast").is_some(), "drawn there, without a nudge");
    }
}
