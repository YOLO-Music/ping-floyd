//! The message box on screen: shaping its lines and drawing the caret.
use super::*;

pub(super) struct EditorElement {
    pub(super) editor: Entity<Editor>,
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Vec<WrappedLine>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let ed = self.editor.read(cx);
        // an empty box is as tall as its placeholder, which wraps in a narrow one
        let (text, runs) = if ed.content.is_empty() {
            let run = ed.placeholder_run(window.text_style().font());
            (ed.placeholder.to_string(), vec![run])
        } else {
            (ed.content.clone(), ed.runs(window))
        };
        let mut style = gpui::Style::default();
        style.size.width = relative(1.).into();
        // read here: the measure closure runs outside the box's text style (its height came out 4 px too tall)
        let (lh, font) = (window.line_height(), font_size(window));
        let id = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known.width.or(match available.width {
                gpui::AvailableSpace::Definite(w) => Some(w),
                _ => None,
            });
            size(
                width.unwrap_or(px(0.)),
                height(&shape(&text, &runs, width, font, window), lh),
            )
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<WrappedLine> {
        let ed = self.editor.read(cx);
        shape(
            &ed.content,
            &ed.runs(window),
            Some(bounds.size.width),
            font_size(window),
            window,
        )
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        lines: &mut Vec<WrappedLine>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let lh = window.line_height();
        let (mut starts, mut tops, mut at, mut y) = (Vec::new(), Vec::new(), 0, px(0.));
        for l in lines.iter() {
            starts.push(at);
            tops.push(y);
            at += l.len() + 1;
            y += l.size(lh).height;
        }
        let laid = Laid {
            lines: std::mem::take(lines),
            starts,
            tops,
            bounds,
            lh,
        };
        let focus = self.editor.read(cx).focus_handle.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.editor.clone()), cx);
        self.editor.update(cx, |ed, cx| {
            ed.laid = Some(laid);
            ed.paint_into(bounds, focus.is_focused(window), window, cx);
        });
    }
}

/// Each hard line shaped and wrapped at `width`.
pub(super) fn shape(
    text: &str,
    runs: &[TextRun],
    width: Option<Pixels>,
    size: Pixels,
    window: &Window,
) -> Vec<WrappedLine> {
    window
        .text_system()
        .shape_text(text.to_string().into(), size, runs, width, None)
        .map_or_else(|_| Vec::new(), |l| l.into_iter().collect())
}

fn font_size(window: &Window) -> Pixels {
    window.text_style().font_size.to_pixels(window.rem_size())
}

pub(super) fn height(lines: &[WrappedLine], lh: Pixels) -> Pixels {
    lines
        .iter()
        .map(|l| l.size(lh).height)
        .fold(px(0.), |a, b| a + b)
        .max(lh)
}
