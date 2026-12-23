//! A picture that moves (GIF, animated WebP), in today's way: it plays whether or not the window has the focus or motion is
//! reduced. It asks for a redraw only when it was just painted, on screen, with nothing over it, so scrolled away, in a
//! hidden window (which paints nothing) or behind a dialog it costs nothing. GPUI's own `img()` redraws at the display's
//! rate instead, and only while the window is focused.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use gpui::{App, Bounds, Canvas, Corners, EntityId, ObjectFit, Pixels, Rems, RenderImage, Styled as _, Window, canvas};

use crate::widgets::motion;

thread_local! {
    /// What is painted now lies under a dialog.
    static COVERED: Cell<bool> = const { Cell::new(false) };
    /// The redraw already on its way, per view.
    static DUE: RefCell<HashMap<EntityId, Instant>> = RefCell::default();
}

/// Put where the painting passes under (or out from under) a dialog: what paints after it is `covered` or not.
pub(crate) fn cover(covered: bool) -> Canvas<()> {
    canvas(|_, _, _| (), move |_, (), _, _| COVERED.set(covered)).absolute()
}

/// The frame `at` into an animation of these delays, and how long it still shows.
fn frame_at(delays: impl Iterator<Item = Duration> + Clone, at: Duration) -> (usize, Duration) {
    // as browsers: a delay of 10 ms or less means 100 ms
    let delays = delays.map(|d| {
        if d <= Duration::from_millis(10) {
            Duration::from_millis(100)
        } else {
            d
        }
    });
    let all: Duration = delays.clone().sum();
    let mut into = Duration::from_nanos((at.as_nanos() % all.as_nanos().max(1)) as u64);
    for (i, d) in delays.enumerate() {
        if into < d {
            return (i, d.saturating_sub(into));
        }
        into -= d;
    }
    (0, Duration::ZERO)
}

/// The frame to draw now, and a redraw booked for the next one.
fn playing(image: &RenderImage, window: &mut Window, cx: &mut App) -> usize {
    static FROM: LazyLock<Instant> = LazyLock::new(Instant::now);
    let now = motion::now(cx);
    let delays = (0..image.frame_count()).map(|i| image.frame_duration(i));
    let (i, left) = frame_at(delays, now.saturating_duration_since(*FROM));
    let (view, due) = (window.current_view(), now + left);
    if !COVERED.get()
        && DUE.with_borrow_mut(|d| d.get(&view).is_none_or(|p| due < *p) && d.insert(view, due) != Some(due))
    {
        window
            .spawn(cx, async move |cx| {
                cx.background_executor().timer(left).await;
                cx.update(|_, cx| {
                    DUE.with_borrow_mut(|d| {
                        if d.get(&view) == Some(&due) {
                            d.remove(&view);
                        }
                    });
                    cx.notify(view);
                })
                .ok();
            })
            .detach();
    }
    i
}

/// `image` in the box the caller sizes, fitted as `fit`, its corners `radius`.
pub(crate) fn picture(image: Arc<RenderImage>, fit: ObjectFit, radius: Rems) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, (), window, cx| {
            let seen = bounds.intersects(&window.content_mask().bounds);
            let i = if seen && image.frame_count() > 1 {
                playing(&image, window, cx)
            } else {
                0
            };
            let radius = radius.to_pixels(window.rem_size());
            let fitted = fit.get_bounds(bounds, image.size(i));
            let _ = window.paint_image(
                bounds.intersect(&fitted),
                fitted,
                Corners::all(radius),
                image.clone(),
                i,
                false,
            );
        },
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use gpui::{Context, ImageFrame, IntoElement, ParentElement as _, Render, TestAppContext, div, px};

    use super::*;

    #[test]
    fn frames_follow_their_delays_round_and_round() {
        let ms = Duration::from_millis;
        let delays = [ms(100), ms(0), ms(300)].into_iter();
        assert_eq!(frame_at(delays.clone(), ms(0)), (0, ms(100)));
        assert_eq!(frame_at(delays.clone(), ms(150)), (1, ms(50)), "no delay is 100 ms");
        assert_eq!(frame_at(delays.clone(), ms(499)), (2, ms(1)));
        assert_eq!(frame_at(delays, ms(500)), (0, ms(100)));
    }

    struct Probe {
        image: Arc<RenderImage>,
        covered: bool,
        scrolled: bool,
        drawn: usize,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.drawn += 1;
            let top = if self.scrolled { px(-500.) } else { px(0.) };
            div().size_full().child(
                div().size(px(100.)).overflow_hidden().child(cover(self.covered)).child(
                    picture(self.image.clone(), ObjectFit::Fill, Rems(0.))
                        .relative()
                        .top(top)
                        .size(px(50.)),
                ),
            )
        }
    }

    /// Redraws over one second, the picture changing every 100 ms.
    #[gpui::test]
    fn a_moving_picture_redraws_only_while_it_can_be_seen(cx: &mut TestAppContext) {
        let frame = || ImageFrame::from_bgra(2, 2, vec![0; 16], Duration::from_millis(100)).unwrap();
        let image = Arc::new(RenderImage::from_frames([frame(), frame()]));
        let (probe, cx) = cx.add_window_view(|_, _| Probe {
            image,
            covered: false,
            scrolled: false,
            drawn: 0,
        });
        let mut second = |covered, scrolled| {
            probe.update(cx, |p, cx| {
                (p.covered, p.scrolled) = (covered, scrolled);
                cx.notify();
            });
            cx.run_until_parked();
            // a redraw already booked runs out first
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
            let before = probe.read_with(cx, |p, _| p.drawn);
            for _ in 0..10 {
                cx.executor().advance_clock(Duration::from_millis(100));
                cx.run_until_parked();
            }
            probe.read_with(cx, |p, _| p.drawn) - before
        };
        assert_eq!(
            second(false, false),
            10,
            "seen: once a frame, not at the display's rate"
        );
        assert_eq!(second(true, false), 0, "under a dialog");
        assert_eq!(second(false, true), 0, "scrolled away");
        assert_eq!(second(false, false), 10, "back again");
    }
}
