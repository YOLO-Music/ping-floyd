//! What a message body draws besides its text: the chips behind it, the picture placeholders, captions, code colours.
use super::*;

/// Text with rounded backgrounds under some of its ranges (inline code, mentions, spoiler bars) and room emoji in it.
pub(super) struct Chips {
    pub(super) text: AnyElement,
    pub(super) layout: gpui::TextLayout,
    /// Byte range and colour.
    pub(super) spans: Vec<(Range<usize>, gpui::Hsla)>,
    /// The emoji, each at the byte its [`HOLE`] starts.
    pub(super) pics: Vec<(usize, Inline)>,
    /// Their elements, once the text is laid out.
    pub(super) drawn: Vec<AnyElement>,
}

/// What fills a [`HOLE`].
pub(super) enum Inline {
    Room(std::sync::Arc<gpui::RenderImage>),
    Voice,
}

impl gpui::Element for Chips {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, ()) {
        (self.text.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.text.prepaint(window, cx);
        // 1.375 em of the text around them (`img.emoji`), headings' too
        let em = window.text_style().font_size.to_pixels(window.rem_size());
        let (across, line) = (em * 1.375, self.layout.line_height());
        let first = HOLE.chars().next().map_or(0, char::len_utf8);
        for (at, pic) in &self.pics {
            // inside the hole, so a wrap at either end of it can't answer with the other line
            let at_byte = |i| self.layout.position_for_index(at + i);
            let (Some(a), Some(b), Some(end)) = (at_byte(first), at_byte(2 * first), at_byte(HOLE.len())) else {
                continue;
            };
            let left = a.x - (b.x - a.x);
            let middle = gpui::point((left + end.x) / 2., a.y + line / 2.);
            let mut el = match pic {
                Inline::Room(image) => crate::views::anim::picture(image.clone(), ObjectFit::Contain, u(0.))
                    .w(across)
                    .h(across)
                    .into_any_element(),
                Inline::Voice => crate::widgets::icon("volume-2", 14., rgb(pal().muted)).into_any_element(),
            };
            let space = gpui::size(gpui::AvailableSpace::MinContent, gpui::AvailableSpace::MinContent);
            let size = el.layout_as_root(space, window, cx);
            el.prepaint_at(middle - gpui::point(size.width / 2., size.height / 2.), window, cx);
            self.drawn.push(el);
        }
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<gpui::Pixels>,
        (): &mut (),
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let rem = window.rem_size() / 16.;
        let line = self.layout.line_height();
        for (r, color) in &self.spans {
            let (Some(a), Some(b)) = (
                self.layout.position_for_index(r.start),
                self.layout.position_for_index(r.end),
            ) else {
                continue;
            };
            // one box a line it covers
            let mut y = a.y;
            while y <= b.y + px(0.5) {
                let left = if y <= a.y { a.x } else { bounds.left() } - rem * 2.;
                let right = if y + px(0.5) >= b.y { b.x } else { bounds.right() } + rem * 2.;
                if right > left {
                    let at = gpui::Bounds::from_corners(gpui::point(left, y + rem), gpui::point(right, y + line - rem));
                    window.paint_quad(gpui::fill(at, *color).corner_radii(rem * 4.));
                }
                y += line;
            }
        }
        self.text.paint(window, cx);
        for el in &mut self.drawn {
            el.paint(window, cx);
        }
    }
}

/// A picture on its way: a band of the raised colour sweeping across its place (`pic-shimmer`, 1.2 s).
pub(super) fn shimmer((w, h): (f32, f32)) -> AnyElement {
    let p = pal();
    let half = |a: u32, b: u32| {
        div().flex_1().h_full().bg(gpui::linear_gradient(
            90.,
            gpui::linear_color_stop(rgb(a), 0.),
            gpui::linear_color_stop(rgb(b), 1.),
        ))
    };
    let band = div()
        .absolute()
        .top_0()
        .h_full()
        .w(u(w * 1.2)) // `.pic.loading`: a gradient three widths wide, its light 30% to 70%
        .flex()
        .child(half(p.panel, p.raised))
        .child(half(p.raised, p.panel))
        .with_animation(
            "shimmer",
            Animation::new(Duration::from_millis(1200)).repeat(),
            move |d, x| d.left(u(w * (2. * x - 1.1))),
        );
    div()
        .relative()
        .overflow_hidden()
        .w(u(w))
        .h(u(h))
        .rounded(t::R_MD)
        .bg(rgb(p.panel))
        .child(band)
        .into_any_element()
}

/// A picture that didn't load: the image-off mark and its site.
pub(super) fn off(host: &str, grid: bool, id: ElementId) -> AnyElement {
    let (w, h) = if grid { TILE } else { (240., 120.) };
    let site = if host.is_empty() {
        "Couldn't load".to_string()
    } else {
        host.to_string()
    };
    let p = pal();
    div()
        .id(id)
        .w(u(w))
        .h(u(h))
        .p(t::S_2)
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(u(6.))
        .rounded(t::R_MD)
        .bg(rgb(p.panel))
        .border_1()
        .border_color(rgba(p.line))
        .text_color(rgb(p.muted))
        .text_size(t::FS_SM)
        .role(Role::Image)
        .aria_label("The picture didn't load")
        .child(crate::widgets::icon("image-off", 28., rgb(p.muted)))
        .child(site)
        .into_any_element()
}

pub(super) fn caption(s: &str) -> AnyElement {
    div()
        .text_size(t::FS_XS)
        .text_color(rgb(pal().muted))
        .child(s.to_string())
        .into_any_element()
}

/// highlight.rs's classes in today's colours (style.css `.tok-*`, and the light theme's).
pub(super) fn token_style(class: &str) -> Option<HighlightStyle> {
    let (dark, light) = match class {
        "keyword" => (0x00ff_7b72, 0x00a4_0e26),
        "string" => (0x00a5_d6ff, 0x000a_3069),
        "number" | "meta" => (0x0079_c0ff, 0x0005_50ae),
        "comment" => (0x008b_949e, 0x006e_7781),
        "fn" => (0x00d2_a8ff, 0x0066_39ba),
        "type" => (0x00ff_a657, 0x0095_3800),
        "attr" | "add" => (0x007e_e787, 0x0011_6329),
        "del" => (0x00ff_a198, 0x0082_071e),
        _ => return None,
    };
    Some(HighlightStyle {
        color: Some(rgb(if pal().light() { light } else { dark }).into()),
        font_style: (class == "comment").then_some(FontStyle::Italic),
        ..HighlightStyle::default()
    })
}
