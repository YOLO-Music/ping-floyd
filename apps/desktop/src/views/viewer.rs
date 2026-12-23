//! The picture viewer (chat-media.ts `viewImage`): a picture fitted to the window, never upscaled, with its link.
//! A click on it toggles fit and actual size (a small one: 200%); the wheel and + − 0 1 zoom around the pointer
//! (fit to 800%); a drag pans; a right-click opens a linked one in the browser. A click beside it, × or Esc closes.

use gpui::{
    AnyElement, App, ClipboardItem, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Role, ScrollEvent, Size,
    StatefulInteractiveElement, Styled, Task, WeakEntity, Window, div, point, px, rgb, rgba,
};

use std::time::Duration;

use super::rich::{Rich, open_link};
use crate::images::{Load, size_of};
use crate::palette::pal;
use crate::widgets::a11y::focus_ring;
use crate::widgets::motion::tween;
use crate::widgets::tokens::{FS_SM, u};

/// The open picture and how it's zoomed.
pub(crate) struct Viewer {
    src: String,
    link: String,
    /// `None`: fitted to the window.
    scale: Option<f32>,
    /// The picture's centre, from the window's centre.
    offset: Point<f32>,
    /// A press: where, and the offset then.
    down: Option<(Point<f32>, Point<f32>)>,
    moved: bool,
    /// What had the keyboard before it opened: it gets it back on close.
    back: Option<FocusHandle>,
    /// `.viewer-zoom`: the scale it last said, whether it still shows, and the second it shows for.
    chip: (f32, bool, Option<Task<()>>),
}

impl Viewer {
    /// Shows the zoom chip for a second when `scale` is news.
    fn say(&mut self, scale: f32, cx: &mut Context<Rich>) {
        if self.chip.0.to_bits() == scale.to_bits() {
            return;
        }
        let off = cx.spawn(async move |r, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            r.update(cx, |r, cx| {
                if let Some(v) = r.viewer.as_mut() {
                    v.chip.1 = false;
                    cx.notify();
                }
            })
            .ok();
        });
        self.chip = (scale, true, Some(off));
    }

    pub(crate) fn new(src: String, link: String, back: Option<FocusHandle>) -> Self {
        Self {
            src,
            link,
            back,
            scale: None,
            offset: point(0., 0.),
            down: None,
            moved: false,
            chip: (0., false, None),
        }
    }
}

/// The window's and the picture's sizes, for one frame.
#[derive(Debug, Clone, Copy)]
struct Frame {
    view: Size<f32>,
    natural: Size<f32>,
}

impl Frame {
    /// Fitted: 94% of the width, 86% of the height (room for the link), never upscaled.
    fn fit(self) -> f32 {
        (self.view.width * 0.94 / self.natural.width)
            .min(self.view.height * 0.86 / self.natural.height)
            .min(1.)
    }

    /// The picture's top-left and size at `scale` and `offset`.
    fn rect(self, scale: f32, offset: Point<f32>) -> (Point<f32>, Size<f32>) {
        let (w, h) = (self.natural.width * scale, self.natural.height * scale);
        let at = point(
            self.view.width / 2. + offset.x - w / 2.,
            self.view.height / 2. + offset.y - h / 2.,
        );
        (at, Size { width: w, height: h })
    }

    /// The offset that keeps the picture's point under `p` there at `new` scale, held so the picture can't leave.
    fn zoom(self, old: f32, new: f32, offset: Point<f32>, p: Point<f32>) -> Point<f32> {
        let (at, size) = self.rect(old, offset);
        let (fx, fy) = ((p.x - at.x) / size.width, (p.y - at.y) / size.height);
        let (w, h) = (self.natural.width * new, self.natural.height * new);
        let wanted = point(
            p.x - fx * w + w / 2. - self.view.width / 2.,
            p.y - fy * h + h / 2. - self.view.height / 2.,
        );
        self.held(new, wanted)
    }

    /// Like a scrolled box: a picture smaller than the window stays centred, a bigger one can't move past its edges.
    fn held(self, scale: f32, o: Point<f32>) -> Point<f32> {
        let room = |len: f32, view: f32| ((len - view) / 2.).max(0.);
        let (rx, ry) = (
            room(self.natural.width * scale, self.view.width),
            room(self.natural.height * scale, self.view.height),
        );
        point(o.x.clamp(-rx, rx), o.y.clamp(-ry, ry))
    }
}

impl Viewer {
    fn scale(&self, f: Frame) -> f32 {
        self.scale.unwrap_or_else(|| f.fit())
    }

    /// chat-media.ts `viewZoom`: from fit to 800% (or the fit, if bigger).
    fn zoom_to(&mut self, f: Frame, s: f32, p: Point<f32>) {
        let fit = f.fit();
        let s = s.clamp(fit, fit.max(8.));
        self.offset = f.zoom(self.scale(f), s, self.offset, p);
        self.scale = (s > fit).then_some(s);
    }

    /// A click on the picture: fit ↔ actual size (a small picture: 200%).
    fn toggle(&mut self, f: Frame, p: Point<f32>) {
        let fit = f.fit();
        let to = if self.scale(f) > fit {
            fit
        } else if fit < 1. {
            1.
        } else {
            2.
        };
        self.zoom_to(f, to, p);
    }
}

fn pt(p: Point<Pixels>) -> Point<f32> {
    point(f32::from(p.x), f32::from(p.y))
}

/// Updates the open viewer with this frame's sizes, then notifies; `go` returning true closes it.
fn with(
    this: &WeakEntity<Rich>,
    f: Frame,
    window: &mut Window,
    cx: &mut App,
    go: impl FnOnce(&mut Viewer, Frame) -> bool,
) {
    this.update(cx, |r, cx| {
        if r.viewer.as_mut().is_some_and(|v| go(v, f)) {
            close(r, window, cx);
        }
        cx.notify();
    })
    .ok();
}

/// Closes the viewer and gives the keyboard back.
fn close(r: &mut Rich, window: &mut Window, cx: &mut App) {
    if let Some(back) = r.viewer.take().and_then(|v| v.back) {
        window.focus(&back, cx);
    }
}

/// The viewer over the window, or `None` when no picture is open.
#[allow(clippy::many_single_char_names)] // r, v, f, p: the viewer, its frame, a point
pub(crate) fn overlay(
    r: &mut Rich,
    this: &WeakEntity<Rich>,
    window: &mut Window,
    cx: &mut Context<Rich>,
) -> Option<AnyElement> {
    let v = r.viewer.as_mut()?;
    let vp = window.viewport_size();
    let view = Size {
        width: f32::from(vp.width),
        height: f32::from(vp.height),
    };
    let picture = match r.images.get(&v.src) {
        Some(Load::Ready(image)) => Some((image.clone(), size_of(image))),
        _ => None,
    };
    let natural = picture.as_ref().map_or(Size { width: 1., height: 1. }, |(_, s)| *s);
    let f = Frame { view, natural };
    let scale = v.scale(f);
    let (at, size) = f.rect(scale, v.offset);
    let inside =
        move |p: Point<f32>| p.x >= at.x && p.x <= at.x + size.width && p.y >= at.y && p.y <= at.y + size.height;
    let link = v.link.clone();
    if picture.is_some() {
        v.say(scale, cx);
    }
    let chip = zoom_chip(scale, v.chip.1);
    let (t1, t2, t3, t4, t5) = (this.clone(), this.clone(), this.clone(), this.clone(), this.clone());

    let mut root = div()
        .id("viewer")
        .role(Role::Dialog)
        .aria_label("Picture")
        .track_focus(&r.focus)
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .bg(rgba(0x0000_00d9))
        .occlude()
        .on_key_down(move |e: &KeyDownEvent, window, cx| {
            let k = &e.keystroke;
            if k.modifiers.control || k.modifiers.alt || k.modifiers.platform {
                return; // Ctrl/⌘ + = - 0 are the app's zoom
            }
            let centre = point(view.width / 2., view.height / 2.);
            with(&t1, f, window, cx, |v, f| {
                let s = v.scale(f);
                match k.key.as_str() {
                    "escape" => return true,
                    "+" | "=" => v.zoom_to(f, s * 1.25, centre),
                    "-" | "−" => v.zoom_to(f, s / 1.25, centre),
                    "0" => v.zoom_to(f, f.fit(), centre),
                    "1" => v.zoom_to(f, 1., centre),
                    _ => {}
                }
                false
            });
        })
        .on_scroll(move |e: &ScrollEvent, window, cx| {
            let dy = f32::from(e.delta.pixel_delta(px(20.)).y);
            with(&t2, f, window, cx, |v, f| {
                v.zoom_to(f, v.scale(f) * (dy / 400.).exp(), pt(e.position));
                false
            });
        })
        .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, window, cx| {
            with(&t3, f, window, cx, |v, _| {
                (v.down, v.moved) = (Some((pt(e.position), v.offset)), false);
                false
            });
        })
        .on_mouse_move(move |e: &MouseMoveEvent, window, cx| {
            with(&t4, f, window, cx, |v, f| {
                if let Some((from, was)) = v.down {
                    let p = pt(e.position);
                    v.moved |= (p.x - from.x).hypot(p.y - from.y) > 5.;
                    v.offset = f.held(v.scale(f), point(was.x + p.x - from.x, was.y + p.y - from.y));
                }
                false
            });
        })
        .on_mouse_up(MouseButton::Left, move |e: &MouseUpEvent, window, cx| {
            let p = pt(e.position);
            with(&t5, f, window, cx, |v, f| {
                let click = v.down.take().is_some() && !v.moved;
                if click && inside(p) {
                    v.toggle(f, p);
                }
                click && !inside(p) // a click beside it closes
            });
        });
    if let Some((image, _)) = picture {
        root = root.child(shown(image, at, size, link.clone()));
    }
    Some(
        root.child(chip)
            .child(crate::widgets::tooltip::Covers)
            .child(bar(&link))
            .child(close_x(this))
            .into_any_element(),
    )
}

/// The picture at its place and size; a right-click opens its link (a sent picture, data:, has none).
fn shown(image: std::sync::Arc<gpui::RenderImage>, at: Point<f32>, size: Size<f32>, link: String) -> impl IntoElement {
    div()
        .id("viewer-img")
        .role(Role::Image)
        .aria_label("Image")
        .absolute()
        .left(px(at.x))
        .top(px(at.y))
        .w(px(size.width))
        .h(px(size.height))
        .child(super::anim::picture(image, gpui::ObjectFit::Fill, crate::widgets::tokens::u(0.)).size_full())
        .on_mouse_down(MouseButton::Right, move |_, _, cx| {
            if link.starts_with("https://") {
                open_link(&link, cx);
            }
        })
}

/// The zoom, top middle: it shows for a second after a change and fades (`.viewer-zoom`).
fn zoom_chip(scale: f32, on: bool) -> impl IntoElement {
    let says = format!("{}%", (scale * 100.).round());
    let fade = tween(
        "viewer-zoom",
        if on { 1. } else { 0. },
        Duration::from_millis(200),
        move |a| {
            div()
                .px(u(10.))
                .py(u(4.))
                .rounded(u(8.))
                .bg(rgba(0x0000_0099))
                .text_size(FS_SM)
                .text_color(rgb(0x00ff_ffff))
                .opacity(a)
                .child(says)
                .into_any_element()
        },
    );
    let top = div().absolute().top(u(12.)).left_0().w_full();
    top.flex().justify_center().child(fade)
}

/// The bottom bar: the link and Copy link.
fn bar(link: &str) -> impl IntoElement {
    let copy = link.to_string();
    let button = |id: &'static str, label: &'static str| {
        focus_ring(div().id(id))
            .role(Role::Button)
            .aria_label(label)
            .focusable()
            .tab_stop(true)
            .px_2()
            .rounded_md()
            .bg(rgb(pal().panel))
            .cursor_pointer()
            .child(label)
    };
    let mut row = div()
        .absolute()
        .bottom(gpui::rems(12. / 16.))
        .left_0()
        .w_full()
        .flex()
        .justify_center()
        .items_center()
        .gap_2();
    if !link.is_empty() {
        row = row
            .child(
                div()
                    .max_w(u(600.))
                    .truncate()
                    .text_size(FS_SM)
                    .text_color(rgb(pal().viewer_text))
                    .child(link.to_string()),
            )
            .child(
                button("viewer-copy", "Copy link")
                    .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))),
            );
    }
    // the bar's clicks are its own: not a click beside the picture (which closes), nor a pan
    row.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// Today's `.viewer-x`: a round × on a dark chip, top right.
fn close_x(this: &WeakEntity<Rich>) -> impl IntoElement {
    let t = this.clone();
    focus_ring(div().id("viewer-close").rounded_full())
        .role(Role::Button)
        .aria_label("Close")
        .focusable()
        .tab_stop(true)
        .absolute()
        .top(u(12.))
        .right(u(12.))
        .size(u(40.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x0000_0080))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(pal().chip)))
        .child(crate::widgets::icon("x", 20., rgb(0x00ff_ffff)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            t.update(cx, |r, cx| {
                close(r, window, cx);
                cx.notify();
            })
            .ok();
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Frame {
        Frame {
            view: Size {
                width: 1000.,
                height: 800.,
            },
            natural: Size {
                width: 2000.,
                height: 1000.,
            },
        }
    }

    #[test]
    fn fitted_never_upscaled_and_toggled_to_actual_size() {
        let f = frame();
        assert!((f.fit() - 0.47).abs() < 1e-6);
        let small = Frame {
            natural: Size {
                width: 100.,
                height: 100.,
            },
            ..f
        };
        assert!((small.fit() - 1.).abs() < f32::EPSILON);
        let mut v = Viewer::new("s".into(), String::new(), None);
        v.toggle(f, point(500., 400.));
        assert_eq!(v.scale, Some(1.));
        v.toggle(f, point(500., 400.));
        assert_eq!(v.scale, None, "back to fit");
        let mut s = Viewer::new("s".into(), String::new(), None);
        s.toggle(small, point(500., 400.));
        assert_eq!(s.scale, Some(2.), "a small picture: 200%");
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer_and_stays_in_bounds() {
        let f = frame();
        let mut v = Viewer::new("s".into(), String::new(), None);
        let p = point(600., 420.); // near the middle: at 100% nothing is held at an edge
        let (at, size) = f.rect(v.scale(f), v.offset);
        let before = ((p.x - at.x) / size.width, (p.y - at.y) / size.height);
        v.zoom_to(f, 1., p);
        let (at, size) = f.rect(v.scale(f), v.offset);
        assert!(((p.x - at.x) / size.width - before.0).abs() < 1e-4);
        assert!(((p.y - at.y) / size.height - before.1).abs() < 1e-4);
        v.zoom_to(f, 100., p);
        assert_eq!(v.scale, Some(8.), "800% at most");
        v.zoom_to(f, 0.01, p);
        assert_eq!((v.scale, v.offset), (None, point(0., 0.)), "fit at least, centred");
        assert_eq!(f.held(1., point(5000., -5000.)), point(500., -100.));
    }
}
