// Copied from zed-industries/gpui crates/gpui/examples/input.rs (Apache-2.0), trimmed.
// Changes: label, placeholder and on_change; key bindings via `bind_keys`; IME logging removed; macOS secure keyboard entry while a secret field has focus.
use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity, EntityInputHandler,
    FocusHandle, Focusable, GlobalElementId, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PaintQuad, Pixels, Point, ShapedLine, SharedString, Style, Subscription, TextRun, UTF16Selection,
    UnderlineStyle, Window, actions, div, fill, point, prelude::*, px, relative, rgb, rgba, size,
};

use unicode_segmentation::*;

actions!(
    text_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        ShowCharacterPalette,
        Paste,
        Cut,
        Copy,
        Submit,
    ]
);

#[cfg(target_os = "macos")]
const MOD_A: &str = "cmd-a";
#[cfg(target_os = "macos")]
const MOD_V: &str = "cmd-v";
#[cfg(target_os = "macos")]
const MOD_C: &str = "cmd-c";
#[cfg(target_os = "macos")]
const MOD_X: &str = "cmd-x";
#[cfg(not(target_os = "macos"))]
const MOD_A: &str = "ctrl-a";
#[cfg(not(target_os = "macos"))]
const MOD_V: &str = "ctrl-v";
#[cfg(not(target_os = "macos"))]
const MOD_C: &str = "ctrl-c";
#[cfg(not(target_os = "macos"))]
const MOD_X: &str = "ctrl-x";

/// Key bindings the text field needs; call once at start-up.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("TextInput")),
        KeyBinding::new("delete", Delete, Some("TextInput")),
        KeyBinding::new("left", Left, Some("TextInput")),
        KeyBinding::new("right", Right, Some("TextInput")),
        KeyBinding::new("shift-left", SelectLeft, Some("TextInput")),
        KeyBinding::new("shift-right", SelectRight, Some("TextInput")),
        KeyBinding::new(MOD_A, SelectAll, Some("TextInput")),
        KeyBinding::new(MOD_V, Paste, Some("TextInput")),
        KeyBinding::new(MOD_C, Copy, Some("TextInput")),
        KeyBinding::new(MOD_X, Cut, Some("TextInput")),
        KeyBinding::new("home", Home, Some("TextInput")),
        KeyBinding::new("end", End, Some("TextInput")),
        KeyBinding::new("enter", Submit, Some("TextInput")),
    ]);
}

type OnChange = Box<dyn Fn(&str, &mut Window, &mut App)>;
type OnSubmit = Box<dyn Fn(&str, &mut Window, &mut App)>;

/// A single-line text field with IME support.
pub struct TextInput {
    label: SharedString,
    on_change: Option<OnChange>,
    on_submit: Option<OnSubmit>,
    secret: bool,
    tall: bool,
    compact: bool,
    search: bool,
    labelled: bool,
    /// The focus ring touches the box.
    flush: bool,
    /// A secret field's focus, blur and window-activation listeners, made on its first render (they need the window).
    secure_watch: Vec<Subscription>,
    /// Whether this field turned on macOS secure keyboard entry.
    secure_on: bool,
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
}

impl TextInput {
    /// A field with an accessible `label` (its UIA name) and a `placeholder`.
    pub fn new(label: impl Into<SharedString>, placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            label: label.into(),
            on_change: None,
            on_submit: None,
            secret: false,
            tall: false,
            compact: false,
            search: false,
            labelled: false,
            flush: false,
            secure_watch: Vec::new(),
            secure_on: false,
            focus_handle: cx.focus_handle().tab_stop(true),
            content: "".into(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
        }
    }

    /// Calls `f` with the new text after every edit.
    #[must_use]
    pub fn on_change(mut self, f: impl Fn(&str, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Box::new(f));
        self
    }

    /// Calls `f` with the text when Enter is pressed.
    #[must_use]
    pub fn on_submit(mut self, f: impl Fn(&str, &mut Window, &mut App) + 'static) -> Self {
        self.on_submit = Some(Box::new(f));
        self
    }

    /// The larger size, for a screen's own form (the join card).
    #[must_use]
    pub fn tall(mut self) -> Self {
        self.tall = true;
        self
    }

    /// Today's `.rich-link input`: a little lower.
    #[must_use]
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// A field inside a small-capitals label (today's `.event-form`, `#room-form`): it takes the label's small semibold.
    #[must_use]
    pub fn labelled(mut self) -> Self {
        self.labelled = true;
        self
    }

    /// [`Self::labelled`] on or off: a field two forms share (the join screen's, and the dialog over the room).
    pub fn set_labelled(&mut self, on: bool) {
        self.labelled = on;
    }

    /// Today's `.search-field`: the magnifier inside a taller, rounder box.
    #[must_use]
    pub fn search(mut self) -> Self {
        self.search = true;
        self
    }

    /// Draws the focus ring against the box, not 2 px off it: today's `.acct-form input` and `.acct-in input`.
    #[must_use]
    pub fn flush(mut self) -> Self {
        self.flush = true;
        self
    }

    /// Shows dots instead of the text and keeps it from the accessibility tree and the clipboard (a password).
    #[must_use]
    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }

    /// Replaces the text (without calling `on_change`) and puts the cursor at its end.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.content = text.to_string().into();
        self.selected_range = text.len()..text.len();
        self.marked_range = None;
        cx.notify();
    }

    pub fn placeholder(&self) -> &str {
        &self.placeholder
    }

    /// For the next paint: set it as the view that holds the field renders.
    pub fn set_placeholder(&mut self, text: &'static str) {
        self.placeholder = text.into();
    }

    fn submit(&mut self, _: &Submit, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = &self.on_submit {
            f(&self.content, window, cx);
        }
    }

    fn changed(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = &self.on_change {
            f(&self.content, window, cx);
        }
    }
    /// A screen reader's or UI Automation's `SetValue`: the whole text becomes `value`, as typed (`on_change` runs).
    fn set_value(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        let all = 0..self.content.encode_utf16().count();
        self.replace_text_in_range(Some(all), value, window, cx);
    }

    /// The current text.
    pub fn text(&self) -> &str {
        &self.content
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx)
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx)
        }
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx)
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if self.cursor_offset() == prev {
                window.play_system_bell();
                return;
            }
            self.select_to(prev, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if self.cursor_offset() == next {
                window.play_system_bell();
                return;
            }
            self.select_to(next, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.is_selecting = true;
        window.request_virtual_keyboard();

        if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), window, cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        }
    }

    fn show_character_palette(&mut self, _: &ShowCharacterPalette, window: &mut Window, _: &mut Context<Self>) {
        window.show_character_palette();
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_text_in_range(None, &text.replace("\n", " "), window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.secret && !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }
    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.secret && !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }

        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref()) else {
            return 0;
        };
        // one line: a press in the box above or below the words still lands beside the nearest letter
        self.content_index(line.closest_index_for_x(position.x - bounds.left()))
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    /// Where `byte` sits in what is drawn: a password draws one star per character, so byte offsets differ.
    fn display_index(&self, byte: usize) -> usize {
        if self.secret {
            display_index(&self.content, byte)
        } else {
            byte
        }
    }

    /// The byte offset in the text of an index in what is drawn (always a character boundary).
    fn content_index(&self, shown: usize) -> usize {
        if self.secret {
            content_index(&self.content, shown)
        } else {
            shown
        }
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;

        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }

        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;

        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }

        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        // a password never reaches the OS's text services (IMEs, dictation): they get dots, one per character
        if self.secret {
            return Some("*".repeat(self.content[range].chars().count()));
        }
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(&mut self, range_utf16: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        self.changed(window, cx);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content = (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..]).into();
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.selection_reversed = false;
        self.marked_range.take();
        window.notify_text_input_changed(&self.focus_handle);
        self.changed(window, cx);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content = (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..]).into();
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_length_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_length_utf16)),
                )
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;

        window.notify_text_input_changed(&self.focus_handle);
        self.changed(window, cx);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text != self.content {
            return None;
        }
        let range = self.range_from_utf16(&range_utf16);
        Some(Bounds::from_corners(
            point(bounds.left() + last_layout.x_for_index(range.start), bounds.top()),
            point(bounds.left() + last_layout.x_for_index(range.end), bounds.bottom()),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;

        if last_layout.text != self.content {
            return None;
        }
        let utf8_index = last_layout.closest_index_for_x(line_point.x);
        Some(self.offset_to_utf16(utf8_index))
    }
}

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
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

impl TextInput {
    /// Secure keyboard entry is on exactly while this secret field has focus in the active window.
    fn sync_secure_input(&mut self, window: &Window) {
        let on = self.focus_handle.is_focused(window) && window.is_window_active();
        if on != self.secure_on {
            self.secure_on = on;
            pf_capture::secure_input(on);
        }
    }
}

impl Drop for TextInput {
    fn drop(&mut self) {
        if self.secure_on {
            pf_capture::secure_input(false);
        }
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.secret && self.secure_watch.is_empty() {
            let focus = self.focus_handle.clone();
            self.secure_watch = vec![
                cx.on_focus(&focus, window, |this, window, _| this.sync_secure_input(window)),
                cx.on_blur(&focus, window, |this, window, _| this.sync_secure_input(window)),
                cx.observe_window_activation(window, |this, window, _| this.sync_secure_input(window)),
            ];
            self.sync_secure_input(window); // it may have had focus before these listeners existed
        }
        let p = crate::palette::current();
        div()
            .flex()
            .id(ElementId::NamedChild(
                std::sync::Arc::new("text-field".into()),
                self.label.clone(),
            ))
            .role(gpui::Role::TextInput)
            .aria_label(self.label.clone())
            .aria_value(if self.secret {
                SharedString::default()
            } else {
                self.content.clone()
            })
            .on_a11y_action(gpui::AccessibleAction::SetValue, {
                let this = cx.entity().downgrade();
                move |data, window, cx| {
                    if let Some(accesskit::ActionData::Value(v)) = data {
                        this.update(cx, |t, cx| t.set_value(v, window, cx)).ok();
                    }
                }
            })
            .key_context("TextInput")
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::submit))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .line_height(gpui::rems(22. / 16.))
            .text_size(gpui::rems(15. / 16.))
            .when(self.labelled, |d| {
                d.text_size(crate::widgets::tokens::FS_SM)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
            })
            .child(
                div()
                    .relative()
                    .w_full()
                    .child(
                        div()
                            // rems: the text scales with the zoom, so must its box (#1194)
                            // today's `input`: 10 px around one line
                            .h(gpui::rems(
                                if self.labelled {
                                    36.
                                } else if self.compact {
                                    37.
                                } else {
                                    41.
                                } / 16.,
                            ))
                            .rounded(gpui::rems(if self.tall && !self.labelled { 8. } else { 4. } / 16.))
                            .w_full()
                            .px(gpui::rems(if self.tall { 10. } else { 8. } / 16.))
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            // today's `input`: the deepest surface, no edge (High contrast: its line, the fields being black
                            // on black). The focus ring is outside, below.
                            .border_2()
                            .border_color(if p.theme == crate::palette::Theme::Contrast {
                                gpui::rgba(p.line)
                            } else {
                                gpui::rgba(0)
                            })
                            .bg(rgb(p.deep))
                            .when(self.search, |d| {
                                d.relative()
                                    .h(gpui::rems(40. / 16.))
                                    .rounded(crate::widgets::tokens::R_MD)
                                    .pl(gpui::rems(34. / 16.)) // today's 36, less the 2px border
                                    .child(
                                        crate::widgets::icon("search", 16., rgb(crate::palette::current().muted))
                                            .absolute()
                                            .left(gpui::rems(10. / 16.))
                                            .top(gpui::rems(10. / 16.)),
                                    )
                            })
                            .child(TextElement { input: cx.entity() })
                            // Chrome's `type=search` clear button: the pointer's only, as there
                            .when(self.search && !self.content.is_empty(), |d| {
                                d.child(
                                    div()
                                        .id("search-clear")
                                        .role(gpui::Role::Button)
                                        .aria_label("Clear search")
                                        .debug_selector(|| "search-clear".into())
                                        .flex_none()
                                        .ml(gpui::rems(4. / 16.))
                                        .cursor_pointer()
                                        .child(crate::widgets::icon("x", 16., rgb(p.text)))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|s, _, w, cx| {
                                                cx.stop_propagation();
                                                w.prevent_default();
                                                s.set_value("", w, cx);
                                            }),
                                        ),
                                )
                            }),
                    )
                    // `:focus-visible` (a text field has it however it was focused): 2 px, 2 px off the box
                    .children(self.focus_handle.is_focused(window).then(|| {
                        let off = if self.flush { 2. } else { 4. };
                        let radius = if self.search || (self.tall && !self.labelled) {
                            8.
                        } else {
                            4.
                        };
                        let out = gpui::rems(-off / 16.);
                        div()
                            .debug_selector(|| "field-ring".into())
                            .absolute()
                            .top(out)
                            .left(out)
                            .right(out)
                            .bottom(out)
                            .rounded(gpui::rems((radius + off) / 16.))
                            .border_2()
                            .border_color(rgb(p.focus))
                    })),
            )
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// The drawn index (characters) of a byte offset into `s`.
fn display_index(s: &str, byte: usize) -> usize {
    s.get(..byte).map_or_else(|| s.chars().count(), |p| p.chars().count())
}

/// The byte offset of the `shown`th character of `s` (its length past the end).
fn content_index(s: &str, shown: usize) -> usize {
    s.char_indices().nth(shown).map_or(s.len(), |(i, _)| i)
}

#[cfg(test)]
mod secret_tests {
    use super::*;

    #[test]
    fn a_click_between_dots_is_a_character_boundary() {
        let s = "pä!";
        assert_eq!(content_index(s, 0), 0);
        assert_eq!(content_index(s, 1), 1);
        assert_eq!(content_index(s, 2), 3, "after ä, not inside it");
        assert_eq!(content_index(s, 9), s.len());
        for shown in 0..6 {
            assert!(s.is_char_boundary(content_index(s, shown)));
        }
        assert_eq!(display_index(s, 3), 2);
        assert_eq!(display_index(s, s.len()), 3);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod press_tests {
    use gpui::{Modifiers, TestAppContext, point, px};

    use super::TextInput;

    #[gpui::test]
    fn a_press_above_or_below_the_words_lands_beside_the_nearest_letter(cx: &mut TestAppContext) {
        let (field, cx) = cx.add_window_view(|_, cx| TextInput::new("Name", "", cx).tall());
        cx.update(|_, cx| field.update(cx, |f, cx| f.set_text("abcdef", cx)));
        cx.run_until_parked();
        let text = field.read_with(cx, |f, _| f.last_bounds.unwrap());
        for y in [text.top() - px(4.), text.bottom() + px(4.)] {
            for (x, at) in [(text.left(), 0), (text.right(), 6)] {
                cx.simulate_click(point(x, y), Modifiers::default());
                assert_eq!(field.read_with(cx, |f, _| f.selected_range.start), at);
            }
        }
    }

    #[gpui::test]
    fn the_focus_ring_stands_off_the_box_unless_flush(cx: &mut TestAppContext) {
        for (flush, off) in [(false, px(4.)), (true, px(2.))] {
            let (field, cx) = cx.add_window_view(|_, cx| {
                let f = TextInput::new("Name", "", cx);
                if flush { f.flush() } else { f }
            });
            cx.update(|w, cx| {
                let focus = field.read(cx).focus_handle.clone();
                w.focus(&focus, cx);
            });
            cx.run_until_parked();
            let (text, ring) = (
                field.read_with(cx, |f, _| f.last_bounds.unwrap()),
                cx.debug_bounds("field-ring").unwrap(),
            );
            // the words sit 8 px of padding and a 2 px edge inside the box
            assert_eq!(text.left() - ring.left(), px(10.) + off, "flush: {flush}");
        }
    }

    #[gpui::test]
    fn a_long_text_slides_to_keep_the_caret_in_the_box(cx: &mut TestAppContext) {
        let (field, cx) = cx.add_window_view(|_, cx| TextInput::new("Name", "", cx));
        cx.update(|w, cx| {
            let focus = field.read(cx).focus_handle.clone();
            w.focus(&focus, cx);
            field.update(cx, |f, cx| f.set_text(&"long ".repeat(400), cx));
        });
        cx.run_until_parked();
        let (text, end) = field.read_with(cx, |f, _| {
            let line = f.last_layout.as_ref().unwrap();
            (f.last_bounds.unwrap(), line.x_for_index(f.content.len()))
        });
        assert!(text.left() < px(0.), "slid left");
        let shown = text.left() + end + px(2.);
        assert!(
            shown <= cx.update(|w, _| w.viewport_size().width),
            "the caret is on screen: {shown:?}"
        );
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
