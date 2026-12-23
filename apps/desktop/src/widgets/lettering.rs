//! What GPUI's text can't say for itself: CSS `letter-spacing` and `font-size-adjust`.
use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels,
    ShapedLine, SharedString, Style, TextRun, TextStyleRefinement, Window, point, px, relative, size,
};

use super::tokens::u;

/// `text` on one line with `em` of the type size after each letter (CSS `letter-spacing`).
pub fn spaced(text: impl Into<SharedString>, em: f32) -> Spaced {
    Spaced { text: text.into(), em }
}

/// See [`spaced`].
pub struct Spaced {
    text: SharedString,
    em: f32,
}

impl Element for Spaced {
    type RequestLayoutState = (ShapedLine, Pixels, Pixels);
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let look = window.text_style();
        let em = look.font_size.to_pixels(window.rem_size());
        let run = TextRun {
            len: self.text.len(),
            font: look.font(),
            color: look.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window.text_system().shape_line(self.text.clone(), em, &[run], None);
        let (gap, height) = (em * self.em, window.line_height());
        #[allow(clippy::cast_precision_loss)] // a heading's letters
        let letters = self.text.chars().count() as f32;
        let style = Style {
            size: size((line.width() + gap * letters).into(), height.into()),
            flex_shrink: 0.,
            ..Style::default()
        };
        (window.request_layout(style, [], cx), (line, gap, height))
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (line, gap, height): &mut Self::RequestLayoutState,
        (): &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        let color = window.text_style().color;
        // the baseline as GPUI's own lines have it
        let base = bounds.top() + (*height - line.ascent - line.descent) / 2. + line.ascent;
        for run in &line.runs {
            for g in &run.glyphs {
                #[allow(clippy::cast_precision_loss)]
                let before = self.text[..g.index].chars().count() as f32;
                let at = point(bounds.left() + g.position.x + *gap * before, base + g.position.y);
                // a glyph that can't be drawn is left out, as in GPUI's text
                let _ = if g.is_emoji {
                    window.paint_emoji(at, run.font_id, g.id, line.font_size)
                } else {
                    window.paint_glyph(at, run.font_id, g.id, line.font_size, color)
                };
            }
        }
    }
}

/// An emoji on its own, as big as Chrome draws it at `size` CSS px: under 24 px a Mac's own text makes it a quarter
/// bigger, which Chrome doesn't.
pub fn emoji(text: impl Into<SharedString>, size: f32) -> gpui::Div {
    use gpui::{ParentElement as _, Styled as _};
    let small = cfg!(target_os = "macos") && size <= 16.;
    let mac = gpui::div().w(u((size * 1.25).round()));
    if small { mac } else { gpui::div() }
        .text_size(u(if small { size * 0.8 } else { size }))
        .child(text.into())
}

/// `child` in the font around it, sized so its small letters are as tall as the app's own font's (today's
/// `font-size-adjust: 0.5`, profiles.ts `paintName`): no name font looks bigger or smaller. Lines keep their height.
pub fn evened(child: impl IntoElement) -> Evened {
    Evened(child.into_any_element())
}

/// See [`evened`].
pub struct Evened(AnyElement);

impl Element for Evened {
    type RequestLayoutState = TextStyleRefinement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, TextStyleRefinement) {
        let look = window.text_style();
        let em = look.font_size.to_pixels(window.rem_size());
        let font = window.text_system().resolve_font(&look.font());
        // Chrome's x: the top of the glyph on a Mac, the font's own number on Windows
        let text = window.text_system();
        let x = match text.typographic_bounds(font, em, 'x') {
            Ok(b) if cfg!(target_os = "macos") => b.origin.y + b.size.height,
            _ => text.x_height(font, em),
        };
        // a font that doesn't say how tall its x is stays as it is
        let sized = if x > px(0.) { em * (0.5 * (em / x)) } else { em };
        let more = TextStyleRefinement {
            font_size: Some(sized.into()),
            line_height: Some(window.line_height().into()),
            ..Default::default()
        };
        let mut style = Style::default();
        style.min_size.width = px(0.).into();
        style.max_size.width = relative(1.).into();
        let child = window.with_text_style(Some(more.clone()), |w| self.0.request_layout(w, cx));
        (window.request_layout(style, [child], cx), more)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        more: &mut TextStyleRefinement,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_text_style(Some(more.clone()), |w| self.0.prepaint(w, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        more: &mut TextStyleRefinement,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_text_style(Some(more.clone()), |w| self.0.paint(w, cx));
    }
}
