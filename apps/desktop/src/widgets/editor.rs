//! The message box (#998): a multi-line editor on `text_field.rs`'s IME-correct `EntityInputHandler`, wrapped at the
//! box's width, with the message's markdown drawn live (pf-core `chat::compose`) while the text stays markdown.
//! Untrusted text is only ever shaped as plain glyphs here; the look comes from our own scan, never a toolkit parser.
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity, EntityInputHandler,
    FocusHandle, Focusable, FontStyle, FontWeight, GlobalElementId, Hsla, KeyBinding, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollHandle, SharedString, StrikethroughStyle, Task,
    TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine, div, fill, hsla, point, prelude::*, px, relative,
    rgb, size,
};

use crate::palette::pal;
use crate::speller::{self, Speller};
use pf_core::chat::compose::{self, Edit, Mark, Marks};
use unicode_segmentation::UnicodeSegmentation;

#[allow(missing_docs)] // the macro writes the types
mod keys {
    gpui::actions!(
        editor,
        [
            Backspace,
            Delete,
            Left,
            Right,
            Up,
            Down,
            SelectLeft,
            SelectRight,
            SelectUp,
            SelectDown,
            SelectAll,
            Home,
            End,
            Paste,
            Cut,
            Copy,
            Enter,
            Newline,
            Escape,
            Bold,
            Italic,
            Underline,
            Strike,
            Code,
            Link,
            Block,
            Quote,
            Bullets,
            Numbers
        ]
    );
}
pub use keys::*;

#[cfg(target_os = "macos")]
const MONO: &str = "Menlo";
#[cfg(not(target_os = "macos"))]
const MONO: &str = "Consolas";

/// Key bindings the editor needs; call once at start-up.
pub fn bind_keys(cx: &mut App) {
    macro_rules! m {
        ($k:literal) => {
            if cfg!(target_os = "macos") {
                concat!("cmd-", $k)
            } else {
                concat!("ctrl-", $k)
            }
        };
    }
    let c = Some("Editor");
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, c),
        KeyBinding::new("delete", Delete, c),
        KeyBinding::new("left", Left, c),
        KeyBinding::new("right", Right, c),
        KeyBinding::new("up", Up, c),
        KeyBinding::new("down", Down, c),
        KeyBinding::new("shift-left", SelectLeft, c),
        KeyBinding::new("shift-right", SelectRight, c),
        KeyBinding::new("shift-up", SelectUp, c),
        KeyBinding::new("shift-down", SelectDown, c),
        KeyBinding::new("home", Home, c),
        KeyBinding::new("end", End, c),
        KeyBinding::new("enter", Enter, c),
        KeyBinding::new("shift-enter", Newline, c),
        KeyBinding::new("escape", Escape, c),
        KeyBinding::new(m!("a"), SelectAll, c),
        KeyBinding::new(m!("v"), Paste, c),
        KeyBinding::new(m!("c"), Copy, c),
        KeyBinding::new(m!("x"), Cut, c),
        KeyBinding::new(m!("b"), Bold, c),
        KeyBinding::new(m!("i"), Italic, c),
        KeyBinding::new(m!("u"), Underline, c),
        KeyBinding::new(m!("e"), Code, c),
        KeyBinding::new(m!("k"), Link, c),
        KeyBinding::new(m!("shift-x"), Strike, c),
        KeyBinding::new(m!("shift-c"), Block, c),
        KeyBinding::new(m!("shift-9"), Quote, c),
        KeyBinding::new(m!("shift-8"), Bullets, c),
        KeyBinding::new(m!("shift-7"), Numbers, c),
    ]);
}

type OnText = Box<dyn Fn(&str, usize, &mut Window, &mut App)>;
/// The word under a right-click, when there is one: its range and text.
pub type Word = Option<(Range<usize>, String)>;
type OnMenu = Box<dyn Fn(Point<Pixels>, Word, &mut Window, &mut App)>;

/// What the last paint laid out: each hard line wrapped, where it starts in the text and on screen.
struct Laid {
    lines: Vec<WrappedLine>,
    starts: Vec<usize>,
    tops: Vec<Pixels>,
    bounds: Bounds<Pixels>,
    lh: Pixels,
}

/// A multi-line text box with IME support and the message box's live markdown look.
pub struct Editor {
    label: SharedString,
    placeholder: SharedString,
    focus_handle: FocusHandle,
    content: String,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    laid: Option<Laid>,
    is_selecting: bool,
    /// The column ↑ and ↓ keep while moving through lines.
    goal_x: Option<Pixels>,
    reveal: bool,
    scroll: ScrollHandle,
    on_change: Option<OnText>,
    on_submit: Option<OnText>,
    on_menu: Option<OnMenu>,
    on_link: Option<OnLink>,
    on_paste_files: Option<OnPasteFiles>,
    /// The spell checker, and what it said of each word seen (true = misspelt); the words ignored this session.
    speller: Option<Arc<dyn Speller>>,
    spelled: HashMap<String, bool>,
    seen_changes: u64,
    spell_task: Option<Task<()>>,
}

/// The Link button or shortcut: whoever takes it asks for the text and address.
type OnLink = Box<dyn Fn(&mut Window, &mut App)>;

/// A paste with no text: the clipboard's pictures or files (a screenshot, copied files).
type OnPasteFiles = Box<dyn Fn(ClipboardItem, &mut Window, &mut App)>;

impl Editor {
    /// The grey hint shown while the box is empty ("Message #general").
    pub fn set_placeholder(&mut self, p: impl Into<SharedString>) {
        self.placeholder = p.into();
    }

    /// A box with an accessible `label` and a `placeholder`.
    pub fn new(label: impl Into<SharedString>, placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            label: label.into(),
            placeholder: placeholder.into(),
            focus_handle: cx.focus_handle().tab_stop(true),
            content: String::new(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            laid: None,
            is_selecting: false,
            goal_x: None,
            reveal: false,
            scroll: ScrollHandle::new(),
            on_change: None,
            on_submit: None,
            on_menu: None,
            on_link: None,
            on_paste_files: None,
            speller: speller::system(),
            spelled: HashMap::new(),
            seen_changes: speller::changes(),
            spell_task: None,
        }
    }

    /// Uses `s` to check spelling instead of the system's.
    #[must_use]
    pub fn speller(mut self, s: Arc<dyn Speller>) -> Self {
        self.speller = Some(s);
        self
    }

    /// The fixes for a word when it's misspelt (and not ignored), else `None`: the right-click menu's rows.
    pub fn spelling_fixes(&self, word: &str) -> Option<Vec<String>> {
        let s = self.speller.as_ref()?;
        (!speller::ignored(word) && s.misspelt(word)).then(|| s.suggest(word))
    }

    /// The menu's Learn: adds `word` to the user's dictionary.
    pub fn learn(&mut self, word: &str, cx: &mut Context<Self>) {
        if let Some(s) = &self.speller {
            s.learn(word);
        }
        speller::learnt();
        cx.notify();
    }

    /// The menu's Ignore: no squiggle under `word` until the app restarts.
    pub fn ignore(&mut self, word: &str, cx: &mut Context<Self>) {
        speller::ignore(word);
        cx.notify();
    }

    /// The words (at most 64, a small batch) the checker hasn't seen yet.
    fn unknown_words(&mut self) -> Vec<String> {
        let now = speller::changes();
        if now != self.seen_changes {
            self.seen_changes = now; // Learn or Ignore ran (maybe in the other box): ask again
            self.spelled.clear();
        }
        let mut out: Vec<String> = Vec::new();
        for r in speller::candidates(&self.content) {
            let w = &self.content[r];
            if !self.spelled.contains_key(w) && !out.iter().any(|o| o == w) {
                out.push(w.to_string());
                if out.len() == 64 {
                    break;
                }
            }
        }
        out
    }

    /// Checks new words off the UI thread, a moment after typing stops; the squiggles appear on the next paint.
    fn schedule_spelling(&mut self, cx: &mut Context<Self>) {
        let Some(sp) = self.speller.clone() else { return };
        if self.spell_task.is_some() || self.unknown_words().is_empty() {
            return;
        }
        self.spell_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let Ok(words) = this.update(cx, |e, _| e.unknown_words()) else {
                return;
            };
            let got = cx
                .background_executor()
                .spawn(async move { words.into_iter().map(|w| (sp.misspelt(&w), w)).collect::<Vec<_>>() })
                .await;
            this.update(cx, |e, cx| {
                e.spell_task = None;
                if e.spelled.len() > 5000 {
                    e.spelled.clear();
                }
                e.spelled.extend(got.into_iter().map(|(bad, w)| (w, bad)));
                cx.notify();
            })
            .ok();
        }));
    }

    /// Where the squiggles go: misspelt words, but not the one being typed (the caret in or at its end).
    fn misspelt_ranges(&self) -> Vec<Range<usize>> {
        let caret = self.selected_range.is_empty().then_some(self.selected_range.start);
        speller::candidates(&self.content)
            .into_iter()
            .filter(|r| {
                let w = &self.content[r.clone()];
                self.spelled.get(w) == Some(&true)
                    && !speller::ignored(w)
                    && caret.is_none_or(|c| !(r.start <= c && c <= r.end))
            })
            .collect()
    }

    /// Calls `f` with the clipboard when a paste has no text (a picture or files); text pastes as usual. Excel and Word
    /// copy a picture of the text alongside it, and the text is what's meant.
    #[must_use]
    pub fn on_paste_files(mut self, f: impl Fn(ClipboardItem, &mut Window, &mut App) + 'static) -> Self {
        self.on_paste_files = Some(Box::new(f));
        self
    }

    /// Calls `f` with the text and caret after every edit (not after `set_text`).
    #[must_use]
    pub fn on_change(mut self, f: impl Fn(&str, usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Box::new(f));
        self
    }

    /// Calls `f` with the text when Enter sends (not in a list item or an open code block).
    #[must_use]
    pub fn on_submit(mut self, f: impl Fn(&str, usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_submit = Some(Box::new(f));
        self
    }

    /// Calls `f` on a right-click with where it was and the word under it (no selection), for the edit menu.
    #[must_use]
    pub fn on_menu(mut self, f: impl Fn(Point<Pixels>, Word, &mut Window, &mut App) + 'static) -> Self {
        self.on_menu = Some(Box::new(f));
        self
    }

    /// Calls `f` for Link instead of wrapping the selection.
    #[must_use]
    pub fn on_link(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_link = Some(Box::new(f));
        self
    }

    /// The text.
    pub fn text(&self) -> &str {
        &self.content
    }

    /// The selection (a caret when empty), in bytes.
    pub fn selection(&self) -> Range<usize> {
        self.selected_range.clone()
    }

    /// The text and selection, for pf-core's edits.
    pub fn edit(&self) -> Edit {
        Edit::new(&self.content, self.selected_range.start, self.selected_range.end)
    }

    /// The marks on where the caret is (the Aa bar's pressed buttons).
    pub fn active(&self) -> Marks {
        compose::active(&self.edit())
    }
    /// A screen reader's or UI Automation's `SetValue`: the whole text becomes `value`, as typed (`on_change` runs).
    fn set_value(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        let all = 0..self.content.encode_utf16().count();
        self.replace_text_in_range(Some(all), value, window, cx);
    }

    /// Replaces the text (without calling `on_change`) and puts the caret at its end.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let n = text.len();
        self.set_edit(Edit::new(text, n, n), cx);
    }

    /// Replaces the text and selection without calling `on_change`.
    pub fn set_edit(&mut self, e: Edit, cx: &mut Context<Self>) {
        let n = e.value.len();
        self.content = e.value;
        self.selected_range = e.start.min(n)..e.end.min(n);
        self.selection_reversed = false;
        self.marked_range = None;
        self.reveal = true;
        cx.notify();
    }

    /// An edit as the user's own typing: `on_change` runs.
    pub fn apply(&mut self, e: Edit, window: &mut Window, cx: &mut Context<Self>) {
        self.set_edit(e, cx);
        window.notify_text_input_changed(&self.focus_handle);
        self.changed(window, cx);
    }

    /// The Aa bar's button or shortcut. A link goes to `on_link`'s dialog; without one it wraps the selection as
    /// `[text](https://)` with the address selected.
    pub fn format(&mut self, mark: Mark, window: &mut Window, cx: &mut Context<Self>) {
        if mark == Mark::Link
            && let Some(f) = &self.on_link
        {
            return f(window, cx);
        }
        let e = self.edit();
        let next = if mark == Mark::Link {
            // a `]` or a line break would end the link's text early
            let sel = e.value[e.start..e.end].replace([']', '\n'], " ");
            let head = format!("{}[{}](", &e.value[..e.start], sel.trim());
            let value = format!("{head}https://){}", &e.value[e.end..]);
            Edit::new(&value, head.len(), head.len() + "https://".len())
        } else {
            compose::apply(&e, mark)
        };
        self.apply(next, window, cx);
    }

    /// Replaces the selection with `text` (the emoji picker, the edit menu's spelling fixes).
    pub fn insert(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_text_in_range(None, text, window, cx);
    }

    /// Replaces `range` with `text`, caret after it.
    pub fn replace(&mut self, range: Range<usize>, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let at = range.start + text.len();
        let value = format!("{}{text}{}", &self.content[..range.start], &self.content[range.end..]);
        self.apply(Edit::new(&value, at, at), window, cx);
    }

    fn changed(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = &self.on_change {
            f(&self.content, self.cursor_offset(), window, cx);
        }
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.goal_x = None;
        self.reveal = true;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset;
        } else {
            self.selected_range.end = offset;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        self.reveal = true;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(i, _)| (i < offset).then_some(i))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(i, _)| (i > offset).then_some(i))
            .unwrap_or(self.content.len())
    }

    /// The word around `at` (for spelling and a double-click).
    fn word_at(&self, at: usize) -> Option<(Range<usize>, String)> {
        self.content
            .unicode_word_indices()
            .find(|(i, w)| *i <= at && at <= i + w.len())
            .map(|(i, w)| (i..i + w.len(), w.to_string()))
    }

    /// Where `index` is drawn, from the element's top left (the row's top).
    fn point_for(&self, index: usize) -> Option<Point<Pixels>> {
        let l = self.laid.as_ref()?;
        let i = l.starts.iter().rposition(|s| *s <= index)?;
        let p = l.lines[i].position_for_index(index - l.starts[i], l.lh)?;
        Some(point(p.x, l.tops[i] + p.y))
    }

    /// The text index nearest a point from the element's top left.
    fn index_for_local(&self, p: Point<Pixels>) -> usize {
        let Some(l) = self.laid.as_ref() else { return 0 };
        if p.y < px(0.) {
            return 0;
        }
        let i = l.tops.iter().rposition(|t| *t <= p.y).unwrap_or(0);
        // nothing laid out (shaping failed): the start
        let (Some(top), Some(line), Some(start)) = (l.tops.get(i), l.lines.get(i), l.starts.get(i)) else {
            return 0;
        };
        let at = line
            .closest_index_for_position(point(p.x, p.y - *top), l.lh)
            .unwrap_or_else(|e| e);
        (start + at).min(self.content.len())
    }

    fn index_for_mouse(&self, p: Point<Pixels>) -> usize {
        let origin = self.laid.as_ref().map_or(Point::default(), |l| l.bounds.origin);
        self.index_for_local(p - origin)
    }

    fn vertical(&mut self, rows: f32, select: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(p), Some(lh)) = (self.point_for(self.cursor_offset()), self.laid.as_ref().map(|l| l.lh)) else {
            return;
        };
        let x = *self.goal_x.get_or_insert(p.x);
        let y = p.y + lh * rows + lh / 2.;
        let height = self.laid.as_ref().map_or(px(0.), |l| l.bounds.size.height);
        let to = if y < px(0.) {
            0
        } else if y > height {
            self.content.len()
        } else {
            self.index_for_local(point(x, y))
        };
        if select {
            self.select_to(to, window, cx);
        } else {
            self.move_to(to, window, cx);
        }
        self.goal_x = Some(x);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        let to = if self.selected_range.is_empty() {
            self.previous_boundary(self.cursor_offset())
        } else {
            self.selected_range.start
        };
        self.move_to(to, window, cx);
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        let to = if self.selected_range.is_empty() {
            self.next_boundary(self.selected_range.end)
        } else {
            self.selected_range.end
        };
        self.move_to(to, window, cx);
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.content[..self.cursor_offset()].rfind('\n').map_or(0, |i| i + 1);
        self.move_to(at, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        let c = self.cursor_offset();
        let at = self.content[c..].find('\n').map_or(self.content.len(), |i| c + i);
        self.move_to(at, window, cx);
    }

    /// Enter: the next list item, a new line in an open code block, else send.
    fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(next) = compose::enter(&self.edit()) {
            return self.apply(next, window, cx);
        }
        if !compose::enter_sends(&self.content, self.cursor_offset()) {
            return self.insert("\n", window, cx);
        }
        if let Some(f) = &self.on_submit {
            f(&self.content, self.cursor_offset(), window, cx);
        }
    }

    /// Cut, Copy, Paste and Select all, also for the edit menu.
    pub fn clip(&mut self, what: &str, window: &mut Window, cx: &mut Context<Self>) {
        let sel = self.content[self.selected_range.clone()].to_string();
        match what {
            "cut" | "copy" if !sel.is_empty() => {
                cx.write_to_clipboard(ClipboardItem::new_string(sel));
                if what == "cut" {
                    self.insert("", window, cx);
                }
            }
            "paste" => {
                let Some(item) = cx.read_from_clipboard() else { return };
                // a Finder copy carries its names as text too: files win; a picture of copied text (Word) doesn't
                let files = item.entries().iter().any(|e| match e {
                    gpui::ClipboardEntry::ExternalPaths(_) => true,
                    gpui::ClipboardEntry::String(_) => false,
                    gpui::ClipboardEntry::Image(_) => !item
                        .entries()
                        .iter()
                        .any(|e| matches!(e, gpui::ClipboardEntry::String(_))),
                });
                if let (true, Some(f)) = (files, &self.on_paste_files) {
                    f(item, window, cx);
                } else if let Some(t) = item.text() {
                    let plain = t.replace("\r\n", "\n");
                    // rich text (a page, Word, Docs) pastes as markdown when that keeps more than the text; never as HTML
                    let md = crate::platform::clipboard_html()
                        .map(|h| pf_core::chat::paste::md_from_html(&h))
                        .filter(|m| !m.is_empty() && *m != pf_core::chat::paste::tidy(&plain));
                    self.insert(md.as_deref().unwrap_or(&plain), window, cx);
                }
            }
            "all" => {
                self.move_to(0, window, cx);
                self.select_to(self.content.len(), window, cx);
            }
            _ => {}
        }
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.index_for_mouse(e.position);
        if e.button == MouseButton::Right {
            if !(self.selected_range.start <= at && at <= self.selected_range.end) {
                self.move_to(at, window, cx);
            }
            let word = self.selected_range.is_empty().then(|| self.word_at(at)).flatten();
            if let Some(f) = &self.on_menu {
                f(e.position, word, window, cx);
            }
            return;
        }
        self.is_selecting = true;
        window.request_virtual_keyboard();
        if e.click_count == 2
            && let Some((r, _)) = self.word_at(at)
        {
            self.move_to(r.start, window, cx);
            self.select_to(r.end, window, cx);
        } else if e.modifiers.shift {
            self.select_to(at, window, cx);
        } else {
            self.move_to(at, window, cx);
        }
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse(e.position), window, cx);
        }
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf16 = 0;
        for (i, ch) in self.content.char_indices() {
            if utf16 >= offset {
                return i;
            }
            utf16 += ch.len_utf16();
        }
        self.content.len()
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        self.content[..offset.min(self.content.len())].encode_utf16().count()
    }

    fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(r.start)..self.offset_to_utf16(r.end)
    }

    fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(r.start)..self.offset_from_utf16(r.end)
    }

    /// The runs that draw the text: the markdown look, with the IME's marked text underlined.
    fn runs(&self, window: &Window) -> Vec<TextRun> {
        let style = window.text_style();
        let base = TextRun {
            len: 0,
            font: style.font(),
            color: style.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let mut runs: Vec<TextRun> = compose::look(&self.content)
            .into_iter()
            .map(|r| styled(&base, r.len, r.marks, r.syntax))
            .collect();
        if let Some(m) = &self.marked_range {
            for at in [m.start, m.end] {
                split_at(&mut runs, at);
            }
            let mut pos = 0;
            for r in &mut runs {
                if pos >= m.start && pos + r.len <= m.end {
                    r.underline = Some(UnderlineStyle {
                        color: Some(r.color),
                        thickness: px(1.),
                        wavy: false,
                    });
                }
                pos += r.len;
            }
        }
        for m in self.misspelt_ranges() {
            for at in [m.start, m.end] {
                split_at(&mut runs, at);
            }
            let mut pos = 0;
            for r in &mut runs {
                if pos >= m.start && pos + r.len <= m.end {
                    r.underline = Some(UnderlineStyle {
                        color: Some(rgb(pal().error).into()),
                        thickness: px(1.),
                        wavy: true,
                    });
                }
                pos += r.len;
            }
        }
        runs
    }
}

/// One run of the look as a text run.
fn styled(base: &TextRun, len: usize, marks: Marks, syntax: bool) -> TextRun {
    let on = |m: Mark| marks & m.bit() != 0;
    let mut r = base.clone();
    r.len = len;
    if on(Mark::Bold) || on(Mark::H1) || on(Mark::H2) || on(Mark::H3) {
        r.font.weight = FontWeight::BOLD;
    }
    if on(Mark::Italic) || on(Mark::Quote) {
        r.font.style = FontStyle::Italic;
    }
    if on(Mark::Code) || on(Mark::Block) {
        r.font.family = MONO.into();
        r.background_color = Some(rgb(pal().row).into());
    }
    if on(Mark::Link) {
        r.color = rgb(pal().accent).into();
    }
    if on(Mark::Spoiler) {
        r.background_color = Some(hsla(0., 0., 0., 0.45));
    }
    if on(Mark::Underline) {
        r.underline = Some(UnderlineStyle {
            color: None,
            thickness: px(1.),
            wavy: false,
        });
    }
    if on(Mark::Strike) {
        r.strikethrough = Some(StrikethroughStyle {
            thickness: px(1.),
            color: None,
        });
    }
    if syntax {
        r.color = Hsla { a: 0.45, ..r.color };
    }
    r
}

/// Splits the run that spans byte `at`, so a run boundary falls there.
fn split_at(runs: &mut Vec<TextRun>, at: usize) {
    let mut pos = 0;
    for i in 0..runs.len() {
        let len = runs[i].len;
        if pos < at && at < pos + len {
            let mut tail = runs[i].clone();
            tail.len = pos + len - at;
            runs[i].len = at - pos;
            runs.insert(i + 1, tail);
            return;
        }
        pos += len;
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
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

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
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
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let new_text = new_text.replace("\r\n", "\n");
        self.content = format!(
            "{}{new_text}{}",
            &self.content[..range.start],
            &self.content[range.end..]
        );
        let at = range.start + new_text.len();
        self.selected_range = at..at;
        self.selection_reversed = false;
        self.marked_range = None;
        self.goal_x = None;
        self.reveal = true;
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
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        self.content = format!(
            "{}{new_text}{}",
            &self.content[..range.start],
            &self.content[range.end..]
        );
        self.marked_range = (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        let start16 = self.offset_to_utf16(range.start);
        let len16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16.map_or_else(
            || range.start + new_text.len()..range.start + new_text.len(),
            |s| self.range_from_utf16(&(start16 + s.start.min(len16)..start16 + s.end.min(len16))),
        );
        self.selection_reversed = false;
        self.reveal = true;
        window.notify_text_input_changed(&self.focus_handle);
        self.changed(window, cx);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let lh = self.laid.as_ref()?.lh;
        let a = self.point_for(range.start)?;
        let b = self
            .point_for(range.end)
            .filter(|b| b.y == a.y)
            .unwrap_or(point(a.x, a.y));
        Some(Bounds::from_corners(
            bounds.origin + a,
            bounds.origin + point(b.x, b.y + lh),
        ))
    }

    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let at = self.index_for_mouse(p);
        Some(self.offset_to_utf16(at))
    }
}

struct EditorElement {
    editor: Entity<Editor>,
}

/// Each hard line shaped and wrapped at `width`.
fn shape(text: &str, runs: &[TextRun], width: Option<Pixels>, window: &Window) -> Vec<WrappedLine> {
    let size = window.text_style().font_size.to_pixels(window.rem_size());
    window
        .text_system()
        .shape_text(text.to_string().into(), size, runs, width, None)
        .map_or_else(|_| Vec::new(), |l| l.into_iter().collect())
}

fn height(lines: &[WrappedLine], lh: Pixels) -> Pixels {
    lines
        .iter()
        .map(|l| l.size(lh).height)
        .fold(px(0.), |a, b| a + b)
        .max(lh)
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
        let (text, runs) = (ed.content.clone(), ed.runs(window));
        let mut style = gpui::Style::default();
        style.size.width = relative(1.).into();
        let id = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known.width.or(match available.width {
                gpui::AvailableSpace::Definite(w) => Some(w),
                _ => None,
            });
            let lh = window.line_height();
            size(width.unwrap_or(px(0.)), height(&shape(&text, &runs, width, window), lh))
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
        shape(&ed.content, &ed.runs(window), Some(bounds.size.width), window)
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

impl Editor {
    /// Paints the selection, the text (or the placeholder) and the caret, and keeps the caret in view.
    fn paint_into(&mut self, bounds: Bounds<Pixels>, focused: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(l) = self.laid.as_ref() else { return };
        let lh = l.lh;
        let sel = self.selected_range.clone();
        if !sel.is_empty()
            && let (Some(a), Some(b)) = (self.point_for(sel.start), self.point_for(sel.end))
        {
            let w = bounds.size.width;
            let rect = |x0: Pixels, y0: Pixels, x1: Pixels, y1: Pixels| {
                fill(
                    Bounds::from_corners(bounds.origin + point(x0, y0), bounds.origin + point(x1, y1)),
                    gpui::Hsla::from(rgb(pal().accent)).opacity(0.35),
                )
            };
            if a.y == b.y {
                window.paint_quad(rect(a.x, a.y, b.x, a.y + lh));
            } else {
                // its first row from the start, whole rows between, its last row to the end
                window.paint_quad(rect(a.x, a.y, w, a.y + lh));
                window.paint_quad(rect(px(0.), a.y + lh, w, b.y));
                window.paint_quad(rect(px(0.), b.y, b.x, b.y + lh));
            }
        }
        if self.content.is_empty() {
            let style = window.text_style();
            let run = TextRun {
                len: self.placeholder.len(),
                font: style.font(),
                color: rgb(pal().muted).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            for p in shape(&self.placeholder, &[run], Some(bounds.size.width), window) {
                p.paint(bounds.origin, lh, gpui::TextAlign::Left, Some(bounds), window, cx)
                    .ok();
            }
        } else {
            for (line, top) in l.lines.iter().zip(&l.tops) {
                let origin = bounds.origin + point(px(0.), *top);
                line.paint_background(origin, lh, gpui::TextAlign::Left, Some(bounds), window, cx)
                    .ok();
                line.paint(origin, lh, gpui::TextAlign::Left, Some(bounds), window, cx)
                    .ok(); // a failed glyph paint drops one frame's text
            }
        }
        let caret = self.point_for(self.cursor_offset()).unwrap_or_default();
        if focused && sel.is_empty() {
            window.paint_quad(fill(
                Bounds::new(bounds.origin + caret, size(px(2.), lh)),
                rgb(pal().accent),
            ));
        }
        if std::mem::take(&mut self.reveal) {
            self.reveal_caret(caret, lh, window);
        }
    }

    /// Scrolls the box so the caret's row shows.
    fn reveal_caret(&self, caret: Point<Pixels>, lh: Pixels, window: &mut Window) {
        let view = self.scroll.bounds().size.height;
        let top = -self.scroll.offset().y;
        let want = if caret.y < top {
            caret.y
        } else if caret.y + lh > top + view {
            caret.y + lh - view
        } else {
            return;
        };
        self.scroll.set_offset(point(px(0.), -want));
        window.refresh();
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.schedule_spelling(cx);
        div()
            .id(ElementId::NamedChild(
                std::sync::Arc::new("editor".into()),
                self.label.clone(),
            ))
            .role(gpui::Role::MultilineTextInput)
            .aria_label(self.label.clone())
            .aria_value(SharedString::from(self.content.clone()))
            .on_a11y_action(gpui::AccessibleAction::SetValue, {
                let this = cx.entity().downgrade();
                move |data, window, cx| {
                    if let Some(accesskit::ActionData::Value(v)) = data {
                        this.update(cx, |t, cx| t.set_value(v, window, cx)).ok();
                    }
                }
            })
            .key_context("Editor")
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(|s, _: &Up, w, cx| s.vertical(-1., false, w, cx)))
            .on_action(cx.listener(|s, _: &Down, w, cx| s.vertical(1., false, w, cx)))
            .on_action(cx.listener(|s, _: &SelectUp, w, cx| s.vertical(-1., true, w, cx)))
            .on_action(cx.listener(|s, _: &SelectDown, w, cx| s.vertical(1., true, w, cx)))
            .on_action(cx.listener(|s, _: &SelectLeft, w, cx| {
                s.select_to(s.previous_boundary(s.cursor_offset()), w, cx);
            }))
            .on_action(cx.listener(|s, _: &SelectRight, w, cx| {
                s.select_to(s.next_boundary(s.cursor_offset()), w, cx);
            }))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(|s, _: &Newline, w, cx| s.insert("\n", w, cx)))
            .on_action(cx.listener(|s, _: &SelectAll, w, cx| s.clip("all", w, cx)))
            .on_action(cx.listener(|s, _: &Paste, w, cx| s.clip("paste", w, cx)))
            .on_action(cx.listener(|s, _: &Copy, w, cx| s.clip("copy", w, cx)))
            .on_action(cx.listener(|s, _: &Cut, w, cx| s.clip("cut", w, cx)))
            .on_action(cx.listener(|s, _: &Bold, w, cx| s.format(Mark::Bold, w, cx)))
            .on_action(cx.listener(|s, _: &Italic, w, cx| s.format(Mark::Italic, w, cx)))
            .on_action(cx.listener(|s, _: &Underline, w, cx| s.format(Mark::Underline, w, cx)))
            .on_action(cx.listener(|s, _: &Strike, w, cx| s.format(Mark::Strike, w, cx)))
            .on_action(cx.listener(|s, _: &Code, w, cx| s.format(Mark::Code, w, cx)))
            .on_action(cx.listener(|s, _: &Link, w, cx| s.format(Mark::Link, w, cx)))
            .on_action(cx.listener(|s, _: &Block, w, cx| s.format(Mark::Block, w, cx)))
            .on_action(cx.listener(|s, _: &Quote, w, cx| s.format(Mark::Quote, w, cx)))
            .on_action(cx.listener(|s, _: &Bullets, w, cx| s.format(Mark::Ul, w, cx)))
            .on_action(cx.listener(|s, _: &Numbers, w, cx| s.format(Mark::Ol, w, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _: &MouseUpEvent, _, _| s.is_selecting = false),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, _: &MouseUpEvent, _, _| s.is_selecting = false),
            )
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .w_full()
            .max_h(gpui::rems(220. / 16.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px_4()
            .py(gpui::rems(11. / 16.))
            .child(EditorElement { editor: cx.entity() })
    }
}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
