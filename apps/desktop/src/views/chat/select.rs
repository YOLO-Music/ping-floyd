//! Selecting the messages' text by dragging, as a browser does in today's app: a drag over one or many messages,
//! double click for a word, triple for a line, Shift to extend, Cmd/Ctrl+C to copy. The list only draws what is in
//! view, so the selection is kept as message key, text segment and byte, never as elements: each drawn piece of text
//! ([`At::mark`]) registers itself for hit testing and paints its share, and copying reads the messages themselves.
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, CursorStyle, DispatchPhase, Element, ElementId, GlobalElementId, HighlightStyle, Hitbox,
    HitboxBehavior, InspectorElementId, IntoElement, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, SharedString, StyledText, TextLayout, Window, fill, point, px,
};
use unicode_segmentation::UnicodeSegmentation as _;

/// The segments of a message, in the order they're drawn. A body block takes the next number from [`seg::BODY`].
pub(in crate::views) mod seg {
    pub const REPLY: u32 = 0;
    pub const NAME: u32 = 10;
    pub const TIME: u32 = 11;
    pub const EDITED: u32 = 12;
    pub const FWD: u32 = 20;
    pub const BODY: u32 = 100;
    /// The question; option `i` is `POLL + 1 + 2 * i` with its count after it; [`POLL_FOOT`] ends the card.
    pub const POLL: u32 = 1000;
    pub const POLL_FOOT: u32 = 1100;
    pub const REACT: u32 = 2000;
}

/// A piece of a message's text as it's copied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::views) struct Part {
    pub seg: u32,
    /// What goes between it and the piece before it in the same message.
    pub glue: &'static str,
    pub text: String,
    /// Words to put in at a byte of `text`: a room emoji drawn as its picture.
    pub extra: Vec<(usize, String)>,
}

impl Part {
    pub(in crate::views) fn new(seg: u32, text: impl Into<String>) -> Self {
        Self {
            seg,
            glue: "\n",
            text: text.into(),
            extra: Vec::new(),
        }
    }

    pub(in crate::views) fn glued(mut self, glue: &'static str) -> Self {
        self.glue = glue;
        self
    }
}

/// Where in the channel: the message's place, its segment and the byte.
pub(in crate::views) type Spot = (usize, u32, usize);

/// The text from `from` to `to`, out of each message's parts (`parts(i)`), a line between messages.
pub(in crate::views) fn copied(from: Spot, to: Spot, mut parts: impl FnMut(usize) -> Vec<Part>) -> String {
    let mut out = String::new();
    for i in from.0..=to.0 {
        let mut first = true;
        for p in parts(i) {
            let at = (i, p.seg);
            if at < (from.0, from.1) || at > (to.0, to.1) {
                continue;
            }
            let cut = |x: usize| {
                let mut x = x.min(p.text.len());
                while !p.text.is_char_boundary(x) {
                    x -= 1;
                }
                x
            };
            let a = if at == (from.0, from.1) { cut(from.2) } else { 0 };
            let b = if at == (to.0, to.1) { cut(to.2) } else { p.text.len() };
            if a > b || (a == b && !p.text.is_empty()) {
                continue;
            }
            let mut piece = String::new();
            let mut done = a;
            for (x, word) in &p.extra {
                // a picture at the very end of the text belongs to it
                if *x >= a && (*x < b || (*x == p.text.len() && b == *x)) {
                    piece.push_str(&p.text[done..*x]);
                    piece.push_str(word);
                    done = *x;
                }
            }
            piece.push_str(&p.text[done..b]);
            if piece.is_empty() {
                continue;
            }
            if !out.is_empty() {
                out.push_str(if first { "\n" } else { p.glue });
            }
            first = false;
            // inline code's padding and an emoji's hole are drawing, not text
            out.extend(piece.chars().filter(|c| !matches!(c, '\u{202f}' | '\u{2007}')));
        }
    }
    out
}

/// The word (or run of spaces, or one mark) around byte `at`: a double click.
fn word(text: &str, at: usize) -> Range<usize> {
    text.split_word_bound_indices()
        .map(|(i, w)| i..i + w.len())
        .find(|r| at < r.end)
        .or_else(|| text.split_word_bound_indices().next_back().map(|(i, w)| i..i + w.len()))
        .unwrap_or(0..0)
}

/// The line around byte `at`: a triple click (a browser takes a kept line break as a paragraph's end).
fn line(text: &str, at: usize) -> Range<usize> {
    let at = at.min(text.len());
    let start = text.get(..at).and_then(|t| t.rfind('\n')).map_or(0, |i| i + 1);
    let end = text.get(at..).and_then(|t| t.find('\n')).map_or(text.len(), |i| at + i);
    start..end
}

/// How a point relates to the piece of text it picks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    In,
    Start,
    End,
}

/// The piece of text a point selects, `boxes` in drawing order: the one on its line (the last starting left of it),
/// else the end of the last one above, else the start of the first.
fn pick(boxes: &[Bounds<Pixels>], p: Point<Pixels>) -> Option<(usize, Side)> {
    let on_line = |b: &Bounds<Pixels>| p.y >= b.top() && p.y < b.bottom();
    let line = || boxes.iter().enumerate().filter(|(_, b)| on_line(b));
    if let Some((i, _)) = line().rfind(|(_, b)| p.x >= b.left()).or_else(|| line().next()) {
        return Some((i, Side::In));
    }
    match boxes.iter().rposition(|b| b.bottom() <= p.y) {
        Some(i) => Some((i, Side::End)),
        None => (!boxes.is_empty()).then_some((0, Side::Start)),
    }
}

/// One visual row of a laid-out text: its bytes, and where a byte is along it.
struct Row {
    bytes: Range<usize>,
    /// From the text's top.
    top: Pixels,
    /// The x of each end of `bytes[..]`, from the text's left.
    line: std::sync::Arc<gpui::WrappedLineLayout>,
    /// Where the hard line it's part of starts.
    base: usize,
}

impl Row {
    fn x(&self, at: usize) -> Pixels {
        let x = |i: usize| self.line.unwrapped_layout.x_for_index(i - self.base);
        x(at.clamp(self.bytes.start, self.bytes.end)) - x(self.bytes.start)
    }
}

fn rows(layout: &TextLayout) -> Vec<Row> {
    let lh = layout.line_height();
    let (mut out, mut base, mut top) = (Vec::new(), 0, px(0.));
    for l in layout.line_layouts() {
        let breaks = l.wrap_boundaries.iter().filter_map(|b| {
            let glyph = l.unwrapped_layout.runs.get(b.run_ix)?.glyphs.get(b.glyph_ix)?;
            Some(base + glyph.index)
        });
        let end = base + l.len();
        let mut from = base;
        for to in breaks.chain([end]) {
            out.push(Row {
                bytes: from..to,
                top,
                line: l.clone(),
                base,
            });
            from = to;
            top += lh;
        }
        base = end + 1;
    }
    out
}

/// The byte a point is at: the nearest gap between letters, or (`floor`) the letter under it.
fn byte_at(layout: &TextLayout, p: Point<Pixels>, floor: bool) -> usize {
    if floor {
        return layout.index_for_position(p).unwrap_or_else(|e| e);
    }
    let (b, lh) = (layout.bounds(), layout.line_height());
    let (mut base, mut top) = (0, b.top());
    for l in layout.line_layouts() {
        let bottom = top + l.size(lh).height;
        if p.y < bottom {
            let local = point(p.x - b.left(), (p.y - top).max(px(0.)));
            return base + l.closest_index_for_position(local, lh).unwrap_or_else(|e| e);
        }
        base += l.len() + 1;
        top = bottom;
    }
    base.saturating_sub(1)
}

/// A drawn piece of text, or (no layout) a box taken whole.
struct Frag {
    spot: Spot,
    key: SharedString,
    len: usize,
    layout: Option<TextLayout>,
    bounds: Bounds<Pixels>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Pos {
    key: SharedString,
    seg: u32,
    at: usize,
}

/// A press and where it has been dragged, each end a range (a word or a line after two or three clicks).
struct Drag {
    anchor: (Pos, Pos),
    head: (Pos, Pos),
    clicks: usize,
}

#[derive(Default)]
struct State {
    drag: Option<Drag>,
    held: bool,
    /// Whether this press became a selection: what it ends on isn't clicked.
    moved: bool,
    down: Point<Pixels>,
    pointer: Point<Pixels>,
    frags: Vec<Frag>,
    /// A message's place by its key, in what the area shows.
    order: Option<Order>,
}

type Order = Rc<dyn Fn(&str) -> Option<usize>>;

impl State {
    fn index(&self, key: &str) -> Option<usize> {
        self.order.as_ref()?(key)
    }

    /// The selection, first end first; none when it's empty or its messages have gone.
    fn range(&self) -> Option<(Spot, Spot)> {
        let d = self.drag.as_ref()?;
        if d.anchor.0 == d.head.1 && d.anchor == d.head {
            return None;
        }
        let spot = |p: &Pos| Some((self.index(&p.key)?, p.seg, p.at));
        let from = spot(&d.anchor.0)?.min(spot(&d.head.0)?);
        let to = spot(&d.anchor.1)?.max(spot(&d.head.1)?);
        (from < to).then_some((from, to))
    }

    /// What a press or the dragged pointer at `p` takes, `clicks` deciding its grain.
    fn at(&self, p: Point<Pixels>, clicks: usize) -> Option<(Pos, Pos)> {
        let boxes: Vec<_> = self.frags.iter().map(|f| f.bounds).collect();
        let (i, side) = pick(&boxes, p)?;
        let f = self.frags.get(i)?;
        let (_, seg, base) = f.spot;
        let range = match (&f.layout, side) {
            (_, Side::Start) => 0..0,
            (_, Side::End) => f.len..f.len,
            (None, Side::In) if clicks > 1 => 0..f.len,
            (None, Side::In) => {
                let x = if p.x < f.bounds.center().x { 0 } else { f.len };
                x..x
            }
            (Some(layout), Side::In) => match clicks {
                1 => {
                    let x = byte_at(layout, p, false).min(f.len);
                    x..x
                }
                2 => word(&layout.text(), byte_at(layout, p, true)),
                _ => line(&layout.text(), byte_at(layout, p, true)),
            },
        };
        let pos = |at| Pos {
            key: f.key.clone(),
            seg,
            at: base + at,
        };
        Some((pos(range.start), pos(range.end)))
    }

    /// Moves the dragged end to the pointer; whether it changed.
    fn extend(&mut self) -> bool {
        let Some(clicks) = self.drag.as_ref().map(|d| d.clicks) else {
            return false;
        };
        let Some(head) = self.at(self.pointer, clicks) else {
            return false;
        };
        let Some(d) = &mut self.drag else { return false };
        let changed = d.head != head;
        d.head = head;
        changed
    }
}

/// The open channel's selection.
#[derive(Clone, Default)]
pub(in crate::views) struct Sel(Rc<RefCell<State>>);

impl Sel {
    /// The press now ending was a drag (so a link, name or option under it isn't clicked).
    pub(in crate::views) fn dragged(&self) -> bool {
        self.0.borrow().moved
    }

    pub(in crate::views) fn clear(&self) {
        let mut s = self.0.borrow_mut();
        s.drag = None;
        s.held = false;
    }

    /// The selected text, `parts(i)` being message `i`'s.
    pub(in crate::views) fn text(&self, parts: impl FnMut(usize) -> Vec<Part>) -> Option<String> {
        let (from, to) = self.0.borrow().range()?;
        let text = copied(from, to, parts);
        (!text.is_empty()).then_some(text)
    }

    /// The handle one message's text is drawn with.
    pub(in crate::views) fn row(&self, ix: usize, key: &str) -> At {
        At {
            sel: self.clone(),
            ix,
            key: SharedString::from(key.to_owned()),
        }
    }

    /// Around a message list: presses, drags and the scroll past its edges. `order` places its messages' keys;
    /// `scroll` moves it by so much, downwards.
    pub(in crate::views) fn area(
        &self,
        order: impl Fn(&str) -> Option<usize> + 'static,
        scroll: impl Fn(Pixels) + 'static,
        child: AnyElement,
    ) -> Area {
        self.0.borrow_mut().order = Some(Rc::new(order));
        Area {
            sel: self.clone(),
            scroll: Box::new(scroll),
            child,
        }
    }
}

/// One message's [`Sel`]: what its text is drawn through.
#[derive(Clone)]
pub(in crate::views) struct At {
    sel: Sel,
    ix: usize,
    key: SharedString,
}

impl At {
    pub(in crate::views) fn dragged(&self) -> bool {
        self.sel.dragged()
    }

    /// The bytes of segment `seg`, which now reads `text`, that are selected. The ends were taken when it was
    /// selected: after an edit (or a room emoji arriving) they can fall inside a letter, and gpui slices there.
    pub(in crate::views) fn selected(&self, seg: u32, text: &str) -> Option<Range<usize>> {
        let (from, to) = self.sel.0.borrow().range()?;
        let len = text.len();
        let (start, end) = ((self.ix, seg, 0), (self.ix, seg, len));
        (from < end && to > start).then(|| {
            let a = if from > start { from.2 } else { 0 };
            text.floor_char_boundary(a)..text.floor_char_boundary(if to < end { to.2 } else { len })
        })
    }

    /// What a selected piece that isn't text runs (a name, a chip) writes itself in, if the highlight says so.
    pub(in crate::views) fn ink(&self, seg: u32, text: &str) -> Option<gpui::Hsla> {
        crate::palette::selection()
            .1
            .filter(|_| self.selected(seg, text).is_some())
    }

    /// `child` draws `layout`'s text, which is segment `seg` from byte `base` on.
    pub(in crate::views) fn mark(&self, seg: u32, base: usize, layout: TextLayout, child: AnyElement) -> AnyElement {
        gpui::Element::into_any(Mark {
            at: self.clone(),
            seg,
            base,
            layout: Some(layout),
            len: 0,
            child,
        })
    }

    /// `child` is selected whole, as `len` bytes of segment `seg`.
    pub(in crate::views) fn boxed(&self, seg: u32, len: usize, child: impl IntoElement) -> AnyElement {
        gpui::Element::into_any(Mark {
            at: self.clone(),
            seg,
            base: 0,
            layout: None,
            len,
            child: child.into_any_element(),
        })
    }
}

/// `runs` (sorted, apart) with `color` over the bytes `sel`: each cut at its ends, the gaps between them filled.
pub(in crate::views) fn recolor(
    runs: Vec<(Range<usize>, HighlightStyle)>,
    sel: &Range<usize>,
    color: gpui::Hsla,
) -> Vec<(Range<usize>, HighlightStyle)> {
    if sel.is_empty() {
        return runs;
    }
    let mut cuts: Vec<usize> = runs.iter().flat_map(|(r, _)| [r.start, r.end]).collect();
    cuts.extend([sel.start, sel.end]);
    cuts.sort_unstable();
    cuts.dedup();
    let mut out = Vec::new();
    for w in cuts.windows(2) {
        let &[a, b] = w else { continue };
        let run = runs.iter().find(|(r, _)| r.start <= a && b <= r.end);
        let selected = sel.start <= a && b <= sel.end;
        if run.is_none() && !selected {
            continue;
        }
        let mut style = run.map_or_else(HighlightStyle::default, |(_, s)| *s);
        if selected {
            style.color = Some(color);
        }
        out.push((a..b, style));
    }
    out
}

/// A plain string as selectable text where there is a selection (`at`), else as it is.
pub(in crate::views) fn words(at: Option<&At>, seg: u32, text: impl Into<SharedString>) -> AnyElement {
    let text = text.into();
    let Some(at) = at else {
        return text.into_any_element();
    };
    let sel = at.selected(seg, &text);
    let mut styled = StyledText::new(text);
    if let (Some(sel), Some(color)) = (sel, crate::palette::selection().1) {
        styled = styled.with_highlights(recolor(Vec::new(), &sel, color));
    }
    let layout = styled.layout().clone();
    at.mark(seg, 0, layout, styled.into_any_element())
}

struct Mark {
    at: At,
    seg: u32,
    base: usize,
    layout: Option<TextLayout>,
    len: usize,
    child: AnyElement,
}

impl Element for Mark {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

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
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        // under the text's own, so a link's pointing hand wins over the I-beam
        let hit = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.child.prepaint(window, cx);
        hit
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        hit: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        // a reply's line, a poll's options and the reactions are buttons: the pointing hand stays
        if self.seg != seg::REPLY && self.seg != seg::REPLY + 1 && self.seg < seg::POLL {
            window.set_cursor_style(CursorStyle::IBeam, hit);
        }
        let len = self.layout.as_ref().map_or(self.len, TextLayout::len);
        let spot = (self.at.ix, self.seg, self.base);
        let range = self.at.sel.0.borrow().range();
        if let Some((from, to)) = range {
            let (start, end) = (spot, (spot.0, spot.1, spot.2 + len));
            if from < end && to > start {
                let a = if from > start { from.2 - self.base } else { 0 };
                let b = if to < end { to.2 - self.base } else { len };
                let color = crate::palette::selection().0;
                match &self.layout {
                    None => window.paint_quad(fill(bounds, color)),
                    Some(l) => {
                        let text = l.text();
                        let (a, b) = (text.floor_char_boundary(a), text.floor_char_boundary(b));
                        let (origin, lh) = (l.bounds().origin, l.line_height());
                        for r in rows(l) {
                            if r.bytes.end < a || r.bytes.start > b || (r.bytes.start == b && a < b) {
                                continue;
                            }
                            let (x0, mut x1) = (r.x(a), r.x(b));
                            // a sliver for a selected line break
                            if b > r.bytes.end || (b == len && to > end) {
                                x1 += px(4.);
                            }
                            if x1 > x0 {
                                let at = origin + point(x0, r.top);
                                window.paint_quad(fill(Bounds::new(at, gpui::size(x1 - x0, lh)), color));
                            }
                        }
                    }
                }
            }
        }
        self.at.sel.0.borrow_mut().frags.push(Frag {
            spot,
            key: self.at.key.clone(),
            len,
            layout: self.layout.clone(),
            bounds,
        });
        self.child.paint(window, cx);
    }
}

pub(in crate::views) struct Area {
    sel: Sel,
    scroll: Box<dyn Fn(Pixels)>,
    child: AnyElement,
}

impl Element for Area {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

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
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        let hit = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.child.prepaint(window, cx);
        hit
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        hit: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.sel.0.borrow_mut().frags.clear();
        // clearing runs before anything else can take the press; starting one after, so that a control that keeps
        // its press (the edit box, a player) starts none
        let (s, h) = (self.sel.clone(), hit.clone());
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, _| {
            if e.button != MouseButton::Left {
                return;
            }
            let mut st = s.0.borrow_mut();
            if phase == DispatchPhase::Capture {
                st.moved = false;
                // over the list's own floating bars (the tools, the jump pill) it stays
                if !bounds.contains(&e.position) && st.drag.take().is_some() {
                    window.refresh();
                }
                return;
            }
            if !h.is_hovered(window) {
                return;
            }
            let clicks = e.click_count.clamp(1, 3);
            let Some(here) = st.at(e.position, clicks) else {
                return;
            };
            match &mut st.drag {
                Some(d) if e.modifiers.shift => {
                    d.head = here;
                    st.moved = true;
                }
                _ => {
                    st.moved = clicks > 1;
                    st.drag = Some(Drag {
                        anchor: here.clone(),
                        head: here,
                        clicks,
                    });
                }
            }
            (st.held, st.down, st.pointer) = (true, e.position, e.position);
            window.refresh();
        });
        let s = self.sel.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, _| {
            if phase != DispatchPhase::Capture {
                return;
            }
            let mut st = s.0.borrow_mut();
            if !st.held {
                return;
            }
            if e.pressed_button != Some(MouseButton::Left) {
                st.held = false;
                return;
            }
            st.pointer = e.position;
            let far = (e.position - st.down).magnitude() > 3.;
            st.moved |= far;
            if st.extend() || !bounds.contains(&e.position) {
                window.refresh();
            }
        });
        let s = self.sel.clone();
        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, _| {
            if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                s.0.borrow_mut().held = false;
            }
        });
        self.child.paint(window, cx);
        // held past an edge, the list scrolls towards the pointer and the selection follows what comes into view
        let mut st = self.sel.0.borrow_mut();
        if !st.held {
            return;
        }
        let y = st.pointer.y;
        let past = (y - bounds.bottom()).max(px(0.)) + (y - bounds.top()).min(px(0.));
        if past != px(0.) {
            let step = (past / 4.).clamp(px(-30.), px(30.));
            (self.scroll)(step);
            window.request_animation_frame();
        }
        if st.extend() {
            window.request_animation_frame();
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use gpui::{Modifiers, TestAppContext, VisualTestContext, Window, size};
    use pf_core::{ChannelVm, Delivery, MessageVm};
    use pf_proto::{Ms, MsgId};

    use pf_core::ChatVm;

    use super::*;
    use crate::views::harness::shell;

    fn message(i: u32, name: &str, text: &str) -> MessageVm {
        MessageVm {
            key: format!("k{i}"),
            id: Some(MsgId(i)),
            from: None,
            name: name.into(),
            text: text.into(),
            ts: Ms(u64::from(i)),
            mine: false,
            edited: false,
            delivery: Delivery::Sent,
            pinned: false,
            reply: None,
            image: None,
            poll: None,
            riff: None,
            file: None,
            reactions: Vec::new(),
            fwd: None,
            mentions_me: false,
            system: false,
        }
    }

    /// the ends are byte offsets taken before the edit: both land inside an é afterwards, where gpui would slice
    #[gpui::test]
    fn a_selected_message_edited_under_the_highlight_stays_whole(cx: &mut TestAppContext) {
        crate::palette::WINDOWS_INK.set(true);
        let h = shell("select-edit", false, cx);
        cx.run_until_parked();
        let mut chat = ChatVm {
            channels: vec![ChannelVm {
                name: "general".into(),
                messages: vec![message(1, "Robin", "hello there"), message(2, "Jo", "abcdef")],
                unread: 0,
                was: None,
                topic: String::new(),
                read: Ms(0),
                mentions: 0,
                typing: Vec::new(),
                pins: Vec::new(),
            }],
            ..ChatVm::default()
        };
        h.room.send_modify(|r| r.phase = pf_core::Phase::Joined);
        cx.run_until_parked();
        let mut v = VisualTestContext::from_window(h.window.into(), cx);
        let show = |v: &mut VisualTestContext, chat: &ChatVm| {
            h.window
                .update(v, |s, _, cx| {
                    s.entered = true;
                    s.set_chat(chat, cx);
                    cx.notify();
                })
                .unwrap();
            v.run_until_parked();
        };
        show(&mut v, &chat);
        let end = |key: &'static str, at| {
            let pos = || Pos {
                key: key.into(),
                seg: seg::BODY,
                at,
            };
            (pos(), pos())
        };
        h.window
            .update(&mut v, |s, _, cx| {
                s.chat_fx.select.0.borrow_mut().drag = Some(Drag {
                    anchor: end("k1", 2),
                    head: end("k2", 3),
                    clicks: 1,
                });
                cx.notify();
            })
            .unwrap();
        v.run_until_parked();
        chat.channels[0].messages = vec![message(1, "Robin", "h\u{e9} there"), message(2, "Jo", "ab\u{e9}")];
        show(&mut v, &chat);
        let got = h
            .window
            .update(&mut v, |s, _, cx| s.selection(cx))
            .unwrap()
            .unwrap_or_default();
        assert!(got.starts_with("\u{e9} there\n") && got.ends_with("\nab"), "{got:?}");
        crate::palette::WINDOWS_INK.set(false);
    }

    #[gpui::test]
    fn a_drag_over_the_real_list_selects_and_copies(cx: &mut TestAppContext) {
        let h = shell("select", false, cx);
        cx.run_until_parked();
        let chat = ChatVm {
            channels: vec![ChannelVm {
                name: "general".into(),
                messages: vec![
                    message(1, "Robin", "hello there friend"),
                    message(2, "Jo", "a ||spoiler|| here"),
                ],
                unread: 0,
                was: None,
                topic: String::new(),
                read: Ms(0),
                mentions: 0,
                typing: Vec::new(),
                pins: Vec::new(),
            }],
            ..ChatVm::default()
        };
        h.room.send_modify(|r| r.phase = pf_core::Phase::Joined);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                s.entered = true;
                s.set_chat(&chat, cx);
                cx.notify();
            })
            .unwrap();
        let mut v = VisualTestContext::from_window(h.window.into(), cx);
        v.simulate_resize(size(px(1200.), px(800.)));
        v.run_until_parked();
        // the first message's text, then the second's
        let bodies = |v: &mut VisualTestContext| {
            h.window
                .update(v, |s, _, _| {
                    let st = s.chat_fx.select.0.borrow();
                    let body = st.frags.iter().filter(|f| f.spot.1 == seg::BODY);
                    body.map(|f| f.layout.as_ref().unwrap().bounds()).collect::<Vec<_>>()
                })
                .unwrap()
        };
        let b = bodies(&mut v);
        assert_eq!(b.len(), 2, "both bodies registered");
        let y = |i: usize| b[i].top() + px(5.);
        let start = point(b[0].left(), y(0));
        let end = point(b[1].right(), y(1));
        v.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        v.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        v.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        let copy = |v: &mut VisualTestContext| {
            v.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
            v.simulate_keystrokes("secondary-c");
            v.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default()
        };
        let got = copy(&mut v);
        assert!(
            got.starts_with("hello there friend\nJo") && got.ends_with("\na spoiler here"),
            "{got:?}"
        );
        let revealed = |v: &mut VisualTestContext| {
            h.window
                .update(v, |s, _, cx| s.compose.rich.read(cx).any_revealed())
                .unwrap()
        };
        // a drag that starts on the hidden spoiler doesn't show it
        let on_spoiler = point(b[1].left() + px(30.), y(1));
        v.simulate_mouse_down(on_spoiler, MouseButton::Left, Modifiers::default());
        v.simulate_mouse_move(
            on_spoiler + point(px(12.), px(0.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        v.simulate_mouse_up(
            on_spoiler + point(px(12.), px(0.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        assert!(!revealed(&mut v), "a drag isn't a click");
        v.simulate_click(on_spoiler, Modifiers::default());
        assert!(revealed(&mut v), "a click still is");
        assert_eq!(copy(&mut v), "", "a click leaves nothing selected");
        // a double click takes the word, a third the line
        let at = point(b[0].left() + px(4.), y(0));
        for (clicks, want) in [(2, "hello"), (3, "hello there friend")] {
            v.simulate_event(MouseDownEvent {
                position: at,
                button: MouseButton::Left,
                click_count: clicks,
                modifiers: Modifiers::default(),
                first_mouse: false,
            });
            v.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
            assert_eq!(copy(&mut v), want);
        }
        // Shift + click extends from there
        v.simulate_click(point(b[1].right(), y(1)), Modifiers::shift());
        assert!(copy(&mut v).ends_with("a spoiler here"));
        // a press outside the list clears it
        v.simulate_click(point(px(2.), px(2.)), Modifiers::default());
        assert_eq!(copy(&mut v), "");
    }

    fn said(i: usize) -> Vec<Part> {
        match i {
            0 => vec![
                Part::new(seg::NAME, "Robin"),
                Part::new(seg::TIME, "8:02 PM").glued(""),
                // "hi " + a room emoji's picture + " you 👨‍👩‍👧"
                Part {
                    extra: vec![(3, ":blob:".into())],
                    ..Part::new(seg::BODY, "hi  you 👨‍👩‍👧")
                },
            ],
            1 => vec![Part::new(seg::BODY, "and the \u{202f}capo\u{202f}")],
            _ => vec![
                Part::new(seg::BODY, "one"),
                Part::new(seg::BODY + 1, "two\nthree"),
                Part {
                    extra: vec![(0, ":a:".into())],
                    ..Part::new(seg::BODY + 2, "")
                },
            ],
        }
    }

    #[test]
    fn copies_what_is_between_two_spots_across_messages() {
        let all = copied((0, 0, 0), (2, seg::REACT, 0), said);
        assert_eq!(
            all,
            "Robin8:02 PM\nhi :blob: you 👨‍👩‍👧\nand the capo\none\ntwo\nthree\n:a:"
        );
        assert_eq!(
            copied((0, seg::BODY, 1), (0, seg::BODY, 4), said),
            "i :blob: ",
            "within one run, the emoji's words"
        );
        assert_eq!(
            copied((0, seg::NAME, 3), (1, seg::BODY, 3), said),
            "in8:02 PM\nhi :blob: you 👨‍👩‍👧\nand"
        );
        // a byte inside a character (the message was edited under the selection) rounds down
        assert_eq!(copied((0, seg::BODY, 9), (0, seg::BODY, 99), said), "👨‍👩‍👧");
        assert_eq!(
            copied((2, seg::BODY, 3), (2, seg::BODY + 1, 3), said),
            "two",
            "from a block's end"
        );
    }

    #[test]
    fn selected_bytes_are_recoloured_across_runs_and_gaps() {
        let bold = HighlightStyle {
            font_weight: Some(gpui::FontWeight::BOLD),
            ..HighlightStyle::default()
        };
        let got = recolor(vec![(2..6, bold)], &(4..9), gpui::white());
        let got: Vec<_> = got
            .iter()
            .map(|(r, s)| (r.clone(), s.font_weight.is_some(), s.color == Some(gpui::white())))
            .collect();
        assert_eq!(got, [(2..4, true, false), (4..6, true, true), (6..9, false, true)]);
    }

    #[test]
    fn words_and_lines() {
        let t = "hi there, friend\ndon't 👨‍👩‍👧 go";
        assert_eq!(&t[word(t, 4)], "there");
        assert_eq!(&t[word(t, 8)], ",");
        assert_eq!(&t[word(t, t.find("on'").unwrap_or(0))], "don't");
        assert_eq!(&t[word(t, t.find('👨').unwrap_or(0) + 4)], "👨‍👩‍👧");
        assert_eq!(&t[word(t, t.len())], "go");
        assert_eq!(&t[line(t, 3)], "hi there, friend");
        assert_eq!(&t[line(t, t.len())], "don't 👨‍👩‍👧 go");
        assert_eq!(word("", 0), 0..0);
    }

    #[test]
    fn a_point_picks_the_text_on_its_line_else_the_end_above() {
        let b = |x: f32, y: f32, w: f32| Bounds::new(point(px(x), px(y)), gpui::size(px(w), px(20.)));
        // a name and a time side by side, their text under them, a gap, the next message
        let boxes = [b(10., 0., 40.), b(60., 2., 30.), b(10., 22., 300.), b(10., 60., 300.)];
        let at = |x: f32, y: f32| pick(&boxes, point(px(x), px(y)));
        assert_eq!(at(20., 10.), Some((0, Side::In)));
        assert_eq!(at(70., 10.), Some((1, Side::In)));
        assert_eq!(at(0., 10.), Some((0, Side::In)), "left of the line: its first");
        assert_eq!(at(200., 30.), Some((2, Side::In)));
        assert_eq!(at(20., 50.), Some((2, Side::End)), "between messages");
        assert_eq!(at(20., -5.), Some((0, Side::Start)));
        assert_eq!(at(20., 500.), Some((3, Side::End)));
        assert_eq!(pick(&[], point(px(0.), px(0.))), None);
    }

    #[gpui::test]
    fn a_room_emoji_stays_in_its_line_and_is_copied_as_its_name(cx: &mut TestAppContext) {
        let h = shell("select-emoji", false, cx);
        let chat = ChatVm {
            channels: vec![ChannelVm {
                name: "general".into(),
                messages: vec![message(
                    1,
                    "Jo",
                    "a long enough line of words before :blob: and after it",
                )],
                unread: 0,
                was: None,
                topic: String::new(),
                read: Ms(0),
                mentions: 0,
                typing: Vec::new(),
                pins: Vec::new(),
            }],
            emoji: vec![pf_proto::Emoji {
                name: "blob".into(),
                pic: "data:image/png;base64,AA".into(),
            }],
            ..ChatVm::default()
        };
        h.room.send_modify(|r| r.phase = pf_core::Phase::Joined);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                s.entered = true;
                s.set_chat(&chat, cx);
                cx.notify();
            })
            .unwrap();
        let mut v = VisualTestContext::from_window(h.window.into(), cx);
        v.simulate_resize(size(px(1200.), px(800.)));
        v.run_until_parked();
        let body = h
            .window
            .update(&mut v, |s, _, _| {
                let st = s.chat_fx.select.0.borrow();
                let mut body = st.frags.iter().filter(|f| f.spot.1 == seg::BODY);
                let one = body.next().unwrap().layout.clone().unwrap();
                assert!(body.next().is_none(), "one text, not a piece each side of the picture");
                one
            })
            .unwrap();
        let (at, lh) = (body.bounds().origin + point(px(3.), px(5.)), body.line_height());
        assert_eq!(body.bounds().size.height, lh, "it all fits on one line");
        v.simulate_event(MouseDownEvent {
            position: at,
            button: MouseButton::Left,
            click_count: 3,
            modifiers: Modifiers::default(),
            first_mouse: false,
        });
        v.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        v.simulate_keystrokes("secondary-c");
        let got = v.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
        assert_eq!(got, "a long enough line of words before :blob: and after it");
    }

    #[gpui::test]
    fn held_past_the_top_it_scrolls_and_keeps_selecting(cx: &mut TestAppContext) {
        let h = shell("select-scroll", false, cx);
        let chat = ChatVm {
            channels: vec![ChannelVm {
                name: "general".into(),
                messages: (0..100).map(|i| message(i, "Jo", &format!("line {i}"))).collect(),
                unread: 0,
                was: None,
                topic: String::new(),
                read: Ms(0),
                mentions: 0,
                typing: Vec::new(),
                pins: Vec::new(),
            }],
            ..ChatVm::default()
        };
        h.room.send_modify(|r| r.phase = pf_core::Phase::Joined);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                s.entered = true;
                s.set_chat(&chat, cx);
                cx.notify();
            })
            .unwrap();
        let mut v = VisualTestContext::from_window(h.window.into(), cx);
        v.simulate_resize(size(px(1200.), px(800.)));
        v.run_until_parked();
        let view = h.window.update(&mut v, |s, _, _| s.list.viewport_bounds()).unwrap();
        let start = point(view.center().x, view.bottom() - px(30.));
        v.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        let above = point(view.left() + px(80.), view.top() - px(40.));
        v.simulate_mouse_move(above, MouseButton::Left, Modifiers::default());
        for _ in 0..200 {
            v.update(Window::simulate_next_frame);
            v.run_until_parked();
        }
        v.simulate_mouse_up(above, MouseButton::Left, Modifiers::default());
        v.simulate_keystrokes("secondary-c");
        let got = v.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
        assert!(got.contains("line 10\n") && got.contains("line 98"), "{got:?}");
        // the frame it had asked for, then none
        v.update(Window::simulate_next_frame);
        v.run_until_parked();
        assert_eq!(
            v.update(Window::simulate_next_frame),
            0,
            "let go, it asks for no frames"
        );
    }
}
