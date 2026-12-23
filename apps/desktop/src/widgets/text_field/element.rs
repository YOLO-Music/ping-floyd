//! The text itself: shaped, slid to keep the caret in the box, with its selection and caret.
use super::*;

pub(super) struct TextElement {
    pub input: Entity<TextInput>,
}

pub(super) struct PrepaintState {
    line: Option<ShapedLine>,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
    shift: Pixels,
}

/// `runs` with the bytes `at` in `color`.
fn inked(runs: Vec<TextRun>, at: &Range<usize>, color: gpui::Hsla) -> Vec<TextRun> {
    let (mut from, mut out) = (0, Vec::new());
    for run in runs {
        let end = from + run.len;
        let (a, b) = (at.start.clamp(from, end), at.end.clamp(from, end));
        for (len, ink) in [(a - from, None), (b - a, Some(color)), (end - b, None)] {
            if len > 0 {
                out.push(TextRun {
                    len,
                    color: ink.unwrap_or(run.color),
                    ..run.clone()
                });
            }
        }
        from = end;
    }
    out
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.content.clone();
        let selected_range = input.selected_range.clone();
        let cursor = input.cursor_offset();
        let style = window.text_style();

        let (display_text, text_color) = if content.is_empty() {
            // Chrome's own placeholder grey: today's fields set none
            (input.placeholder.clone(), rgb(0x75_75_75).into())
        } else {
            (
                if input.secret {
                    "*".repeat(content.chars().count()).into()
                } else {
                    content
                },
                style.color,
            ) // one star per character; `display_index` maps offsets
        };

        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if let Some(marked_range) = input.marked_range.as_ref().filter(|_| !input.secret) {
            vec![
                TextRun {
                    len: marked_range.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked_range.end - marked_range.start,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len() - marked_range.end,
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect()
        } else {
            vec![run]
        };

        // what's selected is written in the highlight's text colour, where it has one (Windows)
        let (highlight, ink) = crate::palette::selection();
        let runs = match ink {
            Some(ink) if !selected_range.is_empty() => {
                let at = input.display_index(selected_range.start)..input.display_index(selected_range.end);
                inked(runs, &at, ink)
            }
            _ => runs,
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window.text_system().shape_line(display_text, font_size, &runs, None);

        let cursor_pos = if input.content.is_empty() {
            px(-2.) // beside the placeholder, not over its first letter
        } else {
            line.x_for_index(input.display_index(cursor))
        };
        // a long text slides left so the caret stays in the box; unfocused, it shows from its start
        let shift = if input.focus_handle.is_focused(window) {
            (cursor_pos + px(2.) - bounds.size.width).max(px(0.))
        } else {
            px(0.)
        };
        let mut bounds = bounds;
        bounds.origin.x -= shift;
        let (selection, cursor) = if selected_range.is_empty() {
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(bounds.left() + cursor_pos, bounds.top()),
                        size(px(2.), bounds.bottom() - bounds.top()),
                    ),
                    style.color,
                )),
            )
        } else {
            (
                Some(fill(
                    Bounds::from_corners(
                        point(
                            bounds.left() + line.x_for_index(input.display_index(selected_range.start)),
                            bounds.top(),
                        ),
                        point(
                            bounds.left() + line.x_for_index(input.display_index(selected_range.end)),
                            bounds.bottom(),
                        ),
                    ),
                    if ink.is_some() {
                        highlight
                    } else {
                        rgba(crate::palette::current().link << 8 | 0x55)
                    },
                )),
                None,
            )
        };
        PrepaintState {
            line: Some(line),
            cursor,
            selection,
            shift,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mut bounds = bounds;
        bounds.origin.x -= prepaint.shift;
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(&focus_handle, ElementInputHandler::new(bounds, self.input.clone()), cx);
        if let Some(selection) = prepaint.selection.take() {
            window.paint_quad(selection)
        }
        let Some(line) = prepaint.line.take() else { return };
        line.paint(
            bounds.origin,
            window.line_height(),
            gpui::TextAlign::Left,
            None,
            window,
            cx,
        )
        .ok(); // a failed glyph paint only drops this frame's text

        if focus_handle.is_focused(window)
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }

        self.input.update(cx, |input, _cx| {
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
        });
    }
}

#[cfg(test)]
mod ink_tests {
    #[test]
    fn selected_bytes_take_the_ink() {
        let run = gpui::TextRun {
            len: 10,
            font: gpui::font("x"),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let got = super::inked(vec![run], &(2..5), gpui::white());
        let got: Vec<_> = got.iter().map(|r| (r.len, r.color == gpui::white())).collect();
        assert_eq!(got, [(2, false), (3, true), (5, false)]);
    }
}
