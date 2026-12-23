//! A popup menu (the message ⋯, a person's right-click, the bell …): today's rows, lines, headings, switches and
//! flyout submenus (▸, after 150 ms of hover, a click or →). ↑ ↓ Home End move, Enter or a click picks, ← or Escape
//! leaves a submenu, Escape or a click outside closes it. The owner draws it where it was opened and drops it on
//! `on_close` (see `Shell::open_menu`).
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use super::Slider;

use super::motion::{Eased, Enter, Motion as _, Pressed, T_2};
use super::tokens as t;

use gpui::{
    App, Bounds, Context, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement, Pixels, Point,
    Render, Role, SharedString, StatefulInteractiveElement, Styled, Window, div, point, prelude::FluentBuilder as _,
    px, rgb,
};

type Action = Rc<dyn Fn(&mut Window, &mut App)>;
/// A tooltip's view.
pub type Tooltip = Rc<dyn Fn(&mut Window, &mut App) -> gpui::AnyView>;

/// One row of a menu.
#[derive(Clone)]
pub struct MenuItem {
    /// What it says.
    pub label: SharedString,
    /// A hint on the right (a shortcut, a state).
    pub hint: Option<SharedString>,
    /// Drawn red (Delete, Kick …).
    pub danger: bool,
    /// A checked (`Some(true)`) or unchecked radio/check row.
    pub checked: Option<bool>,
    /// A colour square before its label (a track's colour). A menu of checkable swatches alone is today's grid.
    pub swatch: Option<u32>,
    /// Today's icon column (`icons.rs`).
    pub icon: Option<&'static str>,
    /// The icon's own colour (a status dot), else the row's.
    pub tint: Option<u32>,
    /// A second, quieter line.
    pub desc: Option<SharedString>,
    /// An on/off row with today's small switch on the right.
    pub toggle: Option<bool>,
    part: Part,
    /// A submenu instead of an action.
    pub sub: Option<Rc<Vec<MenuItem>>>,
    on_pick: Option<Action>,
}

impl MenuItem {
    /// A row that runs `f` when picked (the menu closes first).
    pub fn new(label: impl Into<SharedString>, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            label: label.into(),
            hint: None,
            danger: false,
            checked: None,
            swatch: None,
            sub: None,
            on_pick: Some(Rc::new(f)),
            icon: None,
            tint: None,
            desc: None,
            toggle: None,
            part: Part::Row,
        }
    }

    /// A row that opens `items`.
    pub fn sub(label: impl Into<SharedString>, items: Vec<MenuItem>) -> Self {
        Self {
            sub: Some(Rc::new(items)),
            on_pick: None,
            ..Self::new(label, |_, _| {})
        }
    }

    /// A line between groups.
    #[must_use]
    pub fn separator() -> Self {
        Self {
            part: Part::Separator,
            on_pick: None,
            ..Self::new("", |_, _| {})
        }
    }

    /// A group's name.
    #[must_use]
    pub fn heading(label: impl Into<SharedString>) -> Self {
        Self {
            part: Part::Heading,
            on_pick: None,
            ..Self::new(label, |_, _| {})
        }
    }

    /// A volume inside the menu, named `label`, at `value` percent; `set` hears every change.
    pub fn fader(
        label: impl Into<SharedString>,
        value: f64,
        set: impl Fn(f64, &mut Window, &mut App) + 'static,
    ) -> Self {
        let fader = Fader {
            at: Rc::new(Cell::new(value)),
            set: Rc::new(set),
        };
        Self {
            part: Part::Fader(fader),
            on_pick: None,
            ..Self::new(label, |_, _| {})
        }
    }

    /// A choice of `of` named `label`, `at` the one in use; `set` hears every pick.
    pub fn segments(
        label: impl Into<SharedString>,
        of: Vec<SharedString>,
        at: usize,
        set: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        let seg = Segments {
            of: Rc::new(of),
            at: Rc::new(Cell::new(at)),
            set: Rc::new(set),
        };
        Self {
            part: Part::Segments(seg),
            on_pick: None,
            ..Self::new(label, |_, _| {})
        }
    }

    /// Whether the keys stop on it.
    fn stop(&self) -> bool {
        matches!(self.part, Part::Row | Part::Fader(_) | Part::Segments(_))
    }

    /// Adds today's icon.
    #[must_use]
    pub fn icon(mut self, name: &'static str) -> Self {
        self.icon = Some(name);
        self
    }

    /// Adds an icon drawn in `color` (0xRRGGBB).
    #[must_use]
    pub fn tinted(mut self, name: &'static str, color: u32) -> Self {
        (self.icon, self.tint) = (Some(name), Some(color));
        self
    }

    /// Adds a second line.
    #[must_use]
    pub fn desc(mut self, d: impl Into<SharedString>) -> Self {
        self.desc = Some(d.into());
        self
    }

    /// Shows a small switch, on or off.
    #[must_use]
    pub fn toggle(mut self, on: bool) -> Self {
        self.toggle = Some(on);
        self
    }

    /// Adds a hint on the right.
    #[must_use]
    pub fn hint(mut self, h: impl Into<SharedString>) -> Self {
        self.hint = Some(h.into());
        self
    }

    /// Draws it red.
    #[must_use]
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    /// Shows a check mark (or room for one).
    #[must_use]
    pub fn checked(mut self, on: bool) -> Self {
        self.checked = Some(on);
        self
    }

    /// Shows a square of `color` (0xRRGGBB) before the label.
    #[must_use]
    pub fn swatch(mut self, color: u32) -> Self {
        self.swatch = Some(color);
        self
    }
}

/// What a row is: a command, or one of today's other menu parts.
#[derive(Clone)]
enum Part {
    Row,
    Separator,
    Heading,
    Fader(Fader),
    Segments(Segments),
}

/// What a pick of a segment runs.
type SetAt = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Today's `.menu-seg`: a choice across the menu; picking keeps it open.
#[derive(Clone)]
struct Segments {
    of: Rc<Vec<SharedString>>,
    at: Rc<Cell<usize>>,
    set: SetAt,
}

impl Segments {
    fn to(&self, i: usize, window: &mut Window, cx: &mut App) {
        self.at.set(i);
        (self.set)(i, window, cx);
        window.refresh();
    }
}

/// What a change of a menu's volume runs.
type SetTo = Rc<dyn Fn(f64, &mut Window, &mut App)>;

/// Where a menu of `rows` asked for at `at` goes, and whether it grows upwards. A click on a button puts it under the
/// button (over it when there's no room below), left edges together, 4 px off, as today's `uiPopover`; anything else
/// stays at the pointer.
pub fn place(at: Point<Pixels>, rows: usize, window: &Window, cx: &App) -> (Point<Pixels>, bool) {
    let rem = f32::from(window.rem_size()) / 16.;
    let (gap, near) = (px(4. * rem), px(1.));
    let button = cx.try_global::<Pressed>().and_then(|p| p.0).map(|p| p.1);
    let Some(b) = button.filter(|b| b.dilate(near).contains(&at)) else {
        return (at, false);
    };
    // shortcut: the height is guessed from the row count (32 px each), not measured
    #[allow(clippy::cast_precision_loss)] // a menu's rows
    let tall = px((rows as f32 * 32. + 12.) * rem);
    by_button(b, tall, window.viewport_size().height, gap)
}

/// Under button `b` for a menu `tall` high in a view `view` high; over it when only that side has the room.
fn by_button(b: Bounds<Pixels>, tall: Pixels, view: Pixels, gap: Pixels) -> (Point<Pixels>, bool) {
    let under = view - b.bottom();
    if under < tall + gap && b.top() > under {
        (point(b.left(), b.top() - gap), true)
    } else {
        (point(b.left(), b.bottom() + gap), false)
    }
}

/// Today's `.menu-fader`: a volume inside a menu, 0 to 100 in steps of 5.
#[derive(Clone)]
struct Fader {
    at: Rc<Cell<f64>>,
    set: SetTo,
}

const PERCENT: Slider = Slider {
    min: 0.,
    max: 100.,
    step: 5.,
};

impl Fader {
    fn to(&self, v: f64, window: &mut Window, cx: &mut App) {
        self.at.set(v);
        (self.set)(v, window, cx);
        window.refresh();
    }
}

/// A grid of swatches has this many to a row.
const SWATCHES: usize = 6;

/// Where rows that open a submenu were drawn, by (level, row); a level's own panel is at row `PANEL`.
type Spots = Rc<RefCell<HashMap<(usize, usize), Bounds<gpui::Pixels>>>>;
const PANEL: usize = usize::MAX;
/// Today's `--menu-sub-delay`.
const SUB_DELAY: Duration = Duration::from_millis(150);

/// One open panel: the menu, or a submenu flown out of it.
struct Level {
    items: Rc<Vec<MenuItem>>,
    label: SharedString,
    /// The row of the level before that opened it.
    from: usize,
    at: Option<usize>,
    scroll: gpui::ScrollHandle,
}

impl Level {
    fn new(label: SharedString, items: Rc<Vec<MenuItem>>, from: usize) -> Self {
        Self {
            items,
            label,
            from,
            at: None,
            scroll: gpui::ScrollHandle::new(),
        }
    }

    /// The rows the keys visit (not lines or headings).
    fn stops(&self) -> Vec<usize> {
        let rows = self.items.iter().enumerate().filter(|(_, it)| it.stop());
        rows.map(|(i, _)| i).collect()
    }
}

/// An open menu.
pub struct Menu {
    /// The menu, then each submenu open beside it.
    stack: Vec<Level>,
    focus: FocusHandle,
    on_close: Action,
    spots: Spots,
    /// The pointer's wait before a submenu opens or closes.
    hover: Option<gpui::Task<()>>,
    /// Chips on top (someone in voice's connection), and the breakdown behind their ⓘ.
    chips: Option<(Vec<SharedString>, SharedString, Tooltip)>,
    /// Its owner closed it and is drawing it fading out.
    pub(crate) leaving: Rc<Cell<bool>>,
    /// Plain lines under the rows: said, not picked.
    pub notes: Vec<SharedString>,
}

/// Arrows in the swatch grid: across by one, down and up by a row.
fn grid_step(key: &str, at: Option<usize>, count: usize) -> Option<Key> {
    let by = match key {
        "left" => count - 1,
        "right" => 1,
        "up" => count - SWATCHES,
        "down" => SWATCHES,
        _ => return None,
    };
    Some(Key::Move(at.map_or(0, |a| (a + by) % count)))
}

/// What a key does in a menu of `count` rows with `at` highlighted.
#[derive(Debug, PartialEq, Eq)]
enum Key {
    Move(usize),
    Pick(usize),
    Back,
    Close,
    Nothing,
}

fn key_of(key: &str, at: Option<usize>, count: usize) -> Key {
    let Some(last) = count.checked_sub(1) else {
        return if key == "escape" { Key::Close } else { Key::Nothing };
    };
    match key {
        "down" => Key::Move(at.map_or(0, |a| if a >= last { 0 } else { a + 1 })),
        "up" => Key::Move(at.map_or(last, |a| if a == 0 { last } else { a - 1 })),
        "home" => Key::Move(0),
        "end" => Key::Move(last),
        "enter" | "space" | "right" => at.map_or(Key::Nothing, Key::Pick),
        "left" => Key::Back,
        "escape" => Key::Close,
        _ => Key::Nothing,
    }
}

impl Menu {
    /// A menu named `label` (for screen readers) of `items`; `on_close` runs once it should go.
    pub fn new(
        label: impl Into<SharedString>,
        items: Vec<MenuItem>,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let me = cx.weak_entity();
        cx.set_global(super::tooltip::OpenedMenu(me));
        Self {
            stack: vec![Level::new(label.into(), Rc::new(items), 0)],
            focus: cx.focus_handle(),
            on_close: Rc::new(on_close),
            spots: Spots::default(),
            hover: None,
            chips: None,
            leaving: Rc::default(),
            notes: Vec::new(),
        }
    }

    /// Chips above the rows (not items: arrows skip them), and `info`, the breakdown behind their ⓘ (its tooltip
    /// `tip`, read aloud as their label).
    pub fn chips(&mut self, chips: Vec<String>, info: String, tip: Tooltip) {
        self.chips = Some((chips.into_iter().map(Into::into).collect(), info.into(), tip));
    }

    /// Lights the first row, as a menu opened by keyboard does (a mouse-opened one lights nothing).
    pub fn light_first(&mut self) {
        if let Some(top) = self.stack.last_mut() {
            top.at = top.stops().first().copied();
        }
    }

    /// Today's `.jam-menu.swatches`.
    fn grid(&self) -> bool {
        let items = &self.stack[0].items;
        !items.is_empty() && items.iter().all(|i| i.swatch.is_some() && i.checked.is_some())
    }

    /// The keys are the last panel's.
    fn key(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let name = e.keystroke.key.as_str();
        let depth = self.stack.len() - 1;
        let level = &self.stack[depth];
        let (items, stops, at) = (level.items.clone(), level.stops(), level.at);
        let pos = at.and_then(|a| stops.iter().position(|&s| s == a));
        let lit = at.and_then(|a| items.get(a));
        // a volume's and a choice's left and right are their own
        let dir = match name {
            "left" => Some(-1),
            "right" => Some(1),
            _ => None,
        };
        let dir: Option<i8> = dir;
        match (lit.map(|i| &i.part), dir) {
            (Some(Part::Fader(f)), Some(dir)) => {
                f.to(PERCENT.nudged(f.at.get(), f64::from(dir)), window, cx);
                cx.notify();
                return cx.stop_propagation();
            }
            (Some(Part::Segments(seg)), Some(dir)) => {
                let i = seg.at.get().saturating_add_signed(dir.into()).min(seg.of.len() - 1);
                seg.to(i, window, cx);
                cx.notify();
                return cx.stop_propagation();
            }
            _ => {}
        }
        let grid = self.grid().then(|| grid_step(name, pos, stops.len())).flatten();
        // → only opens a submenu; ← and Escape leave one
        if grid.is_none() && name == "right" && lit.is_none_or(|i| i.sub.is_none()) {
            return;
        }
        if depth > 0 && matches!(name, "left" | "escape") {
            self.close_below(depth, cx);
            return cx.stop_propagation();
        }
        match grid.unwrap_or_else(|| key_of(name, pos, stops.len())) {
            Key::Move(i) => self.light(depth, stops[i], cx),
            Key::Pick(i) => self.pick(depth, stops[i], true, window, cx),
            Key::Close => (self.on_close)(window, cx),
            Key::Back => {}
            Key::Nothing => {
                // type-ahead: letters jump to the row that starts with them
                let labels = items.iter().map(|i| if i.stop() { i.label.as_ref() } else { "" });
                match crate::widgets::a11y::typeahead(e.keystroke.key_char.as_deref(), labels, at) {
                    Some(i) => self.light(depth, i, cx),
                    None => return,
                }
            }
        }
        cx.stop_propagation();
    }

    fn light(&mut self, depth: usize, row: usize, cx: &mut Context<Self>) {
        let chips = usize::from(depth == 0 && self.chips.is_some());
        let level = &mut self.stack[depth];
        level.at = Some(row);
        level.scroll.scroll_to_item(row + chips);
        cx.notify();
    }

    /// Closes the submenus past `depth - 1` levels.
    fn close_below(&mut self, depth: usize, cx: &mut Context<Self>) {
        self.stack.truncate(depth);
        cx.notify();
    }

    /// Opens `row`'s submenu beside it (by a key its first row is lit), or keeps it if already open.
    fn open_sub(&mut self, depth: usize, row: usize, keyboard: bool, cx: &mut Context<Self>) {
        let Some(item) = self.stack[depth].items.get(row) else {
            return;
        };
        let Some(sub) = item.sub.clone() else { return };
        let label = item.label.clone();
        if self.stack.get(depth + 1).is_none_or(|l| l.from != row) {
            self.stack.truncate(depth + 1);
            self.stack.push(Level::new(label, sub, row));
        }
        self.stack[depth].at = Some(row);
        if keyboard {
            self.light_first();
        }
        cx.notify();
    }

    /// The pointer came to (or left) a row: it is lit, and after a moment its submenu opens, or another's closes.
    fn pointer(&mut self, depth: usize, row: usize, over: bool, cx: &mut Context<Self>) {
        let Some(level) = self.stack.get_mut(depth) else { return };
        if !over {
            if level.at == Some(row) {
                level.at = None;
                cx.notify();
            }
            return;
        }
        level.at = Some(row);
        cx.notify();
        self.hover = Some(cx.spawn(async move |me, cx| {
            cx.background_executor().timer(SUB_DELAY).await;
            me.update(cx, |m, cx| {
                let Some(item) = m.stack.get(depth).and_then(|l| l.items.get(row)) else {
                    return;
                };
                if item.sub.is_some() {
                    m.open_sub(depth, row, false, cx);
                } else if m.stack.len() > depth + 1 {
                    m.close_below(depth + 1, cx);
                }
            })
            .ok();
        }));
    }

    fn pick(&mut self, depth: usize, row: usize, keyboard: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.stack.get(depth).and_then(|l| l.items.get(row)) else {
            return;
        };
        if item.sub.is_some() {
            self.hover = None;
            self.open_sub(depth, row, keyboard, cx);
        } else if let Some(f) = item.on_pick.clone() {
            (self.on_close)(window, cx);
            f(window, cx);
        }
    }
}

impl Focusable for Menu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// A menu row's shape and hover, also for lists that live inside a panel (the mixer's Add input and plug-in list).
pub fn row_face(e: gpui::Stateful<gpui::Div>) -> Eased {
    let p = crate::palette::pal();
    // at least a row high: a long room name wraps onto a second line instead of over its neighbour
    e.min_h(t::CTL_MD)
        .flex_none()
        .px(t::u(10.))
        .flex()
        .items_center()
        .gap(t::u(10.))
        .rounded(t::R_SM)
        .text_size(t::FS_MD)
        .hover_ease(move |s| s.bg(rgb(p.accent)).text_color(rgb(p.on_accent)))
}

impl Menu {
    /// One row, by what it is.
    fn row(&self, depth: usize, i: usize, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let p = crate::palette::pal();
        let level = &self.stack[depth];
        let it = &level.items[i];
        let open = self.stack.get(depth + 1).is_some_and(|l| l.from == i);
        // (the open submenu's row is washed instead)
        let lit = level.at == Some(i) && !open;
        let quiet = rgb(if lit { p.on_accent } else { p.muted });
        match &it.part {
            Part::Separator => return separator().into_any_element(),
            Part::Heading => return heading(it.label.clone()).into_any_element(),
            Part::Fader(f) => return fader_row(i, &it.label, f, lit, window, cx),
            Part::Segments(s) => return segments_row(&it.label, s, lit, cx),
            Part::Row => {}
        }
        let (label, danger, check) = (it.label.clone(), it.danger, it.checked);
        let toggled = it.toggle.or(check);
        let name = label.clone();
        // today's `data-hint`: the hint, else a tick beside an icon
        let ticked = it.icon.is_some() && check == Some(true);
        let hint = it.hint.clone().or_else(|| ticked.then(|| "\u{2713}".into()));
        let left = it.icon.or((check == Some(true)).then_some("check"));
        let ink = match it.tint {
            Some(c) => c,
            None if lit => p.on_accent,
            None if danger => p.error,
            None => p.text_2,
        };
        let mut r = div()
            .id(("menu-row", depth * 1000 + i))
            .debug_selector(move || format!("menu-row-{name}"))
            .role(match (it.toggle, check) {
                (Some(_), _) => Role::MenuItemCheckBox,
                (None, Some(_)) => Role::MenuItemRadio,
                (None, None) => Role::MenuItem,
            })
            .aria_label(label.clone())
            .aria_position_in_set(i + 1)
            .aria_size_of_set(level.items.len())
            .map(row_face)
            .when(it.desc.is_some(), |d| d.min_h(t::u(44.)))
            .text_color(rgb(if danger { p.error } else { p.text }))
            .when(danger, |d| {
                d.hover_ease(move |s| s.bg(rgb(p.red)).text_color(rgb(p.on_accent)))
            })
            // the pointer's row is the lit one, so its quiet words turn with it
            .on_hover(cx.listener(move |m, over: &bool, _, cx| m.pointer(depth, i, *over, cx)))
            // its submenu is open
            .when(open, |d| d.bg(gpui::rgba(p.wash_2)))
            // where the keys are looks like the pointer's row
            .when(lit, |d| {
                d.bg(rgb(if danger { p.red } else { p.accent }))
                    .text_color(rgb(p.on_accent))
            })
            .child(
                div()
                    .flex_none()
                    .w(t::u(16.))
                    .children(left.map(|n| crate::widgets::icon(n, 16., rgb(ink)))),
            )
            .children((it.swatch).map(|c| div().flex_none().size(gpui::rems(0.75)).rounded_sm().bg(rgb(c))))
            .child(
                div().flex_1().min_w(gpui::px(0.)).child(label).children(
                    it.desc
                        .clone()
                        .map(|d| div().text_size(t::FS_SM).text_color(quiet).child(d)),
                ),
            );
        if let Some(on) = toggled {
            r = r.aria_toggled(on.into());
        }
        if let Some(d) = &it.desc {
            r = r.aria_description(d.clone());
        }
        if let Some(h) = hint {
            r = r.child(
                div()
                    .pl(t::u(14.)) // 24 px from the label with the row's gap
                    .text_size(t::FS_SM)
                    .text_color(quiet)
                    .child(h),
            );
        }
        if it.sub.is_some() {
            let spots = self.spots.clone();
            let spot = gpui::canvas(
                move |b, _, _| {
                    spots.borrow_mut().insert((depth, i), b);
                },
                |_, (), _, _| {},
            );
            r = r
                .relative()
                .aria_expanded(open)
                .child(spot.absolute().top_0().left_0().size_full())
                .child(crate::widgets::icon("chevron-right", 16., quiet));
        }
        if let Some(on) = it.toggle {
            r = r.child(small_switch(on));
        }
        r.on_click(cx.listener(move |m, e: &gpui::ClickEvent, w, cx| m.pick(depth, i, e.is_keyboard(), w, cx)))
            .into_any_element()
    }

    /// Today's swatch grid.
    fn swatches(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let p = crate::palette::pal();
        let items = self.stack[0].items.clone();
        let cells = items.iter().enumerate().map(|(i, it)| {
            let (name, on) = (it.label.clone(), it.checked == Some(true));
            let selector = name.clone();
            let ring = |color: u32, inset: bool, spread: f32| gpui::BoxShadow {
                color: rgb(color).into(),
                offset: gpui::point(gpui::px(0.), gpui::px(0.)),
                blur_radius: gpui::px(0.),
                spread_radius: gpui::px(spread),
                inset,
            };
            let mut rings = Vec::new();
            if on {
                // today's two insets: the text's colour with the menu's inside it
                rings.extend([ring(p.float, true, 4.), ring(p.text, true, 2.)]);
            }
            if self.stack[0].at == Some(i) {
                rings.push(ring(p.focus, false, 2.));
            }
            div()
                .id(("menu-row", i))
                .debug_selector(move || format!("menu-row-{selector}"))
                .role(Role::MenuItemRadio)
                .aria_label(name)
                .aria_toggled(on.into())
                .size(t::u(24.))
                .rounded(t::R_SM)
                .bg(rgb(it.swatch.unwrap_or_default()))
                .shadow(rings)
                .cursor_pointer()
                .on_click(cx.listener(move |m, _, w, cx| m.pick(0, i, false, w, cx)))
        });
        let width = SWATCHES as f32 * 24. + (SWATCHES - 1) as f32 * 6.;
        div()
            .flex()
            .flex_wrap()
            .gap(t::u(6.))
            .p(gpui::px(2.))
            .w(t::u(width + 4.))
            .children(cells)
            .into_any_element()
    }
}

/// Today's line between groups: 1 px, 4 and 8 round it.
fn separator() -> gpui::Div {
    div()
        .flex_none()
        .h(gpui::px(1.))
        .mx(t::u(8.))
        .my(t::u(4.))
        .bg(gpui::rgba(crate::palette::pal().line_2))
}

/// Today's `.jam-menu-h`.
fn heading(label: SharedString) -> gpui::Div {
    div()
        .px(t::u(10.))
        .pt(t::S_2)
        .pb(t::S_1)
        .text_size(t::FS_XS)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(crate::palette::pal().muted))
        .child(label)
}

/// Today's `.jam-menu-switch`: 28 x 16, green while on.
fn small_switch(on: bool) -> gpui::Div {
    let p = crate::palette::pal();
    div()
        .flex_none()
        .w(t::u(28.))
        .h(t::u(16.))
        .rounded_full()
        .relative()
        .bg(if on { rgb(p.green) } else { gpui::rgba(p.line_2) })
        .child(
            div()
                .absolute()
                .top(t::u(2.))
                .left(t::u(if on { 14. } else { 2. }))
                .size(t::u(12.))
                .rounded_full()
                .bg(rgb(p.knob)),
        )
}

fn segments_row(label: &SharedString, s: &Segments, lit: bool, cx: &mut Context<Menu>) -> gpui::AnyElement {
    let segs = s.of.iter().enumerate().map(|(i, name)| {
        let (seg, menu, on) = (s.clone(), cx.weak_entity(), s.at.get() == i);
        super::segmented::face(("menu-seg", i), name.clone(), on)
            .flex_1()
            .justify_center()
            .on_click(move |_, w, cx| {
                seg.to(i, w, cx);
                menu.update(cx, |_, cx| cx.notify()).ok();
            })
    });
    let p = crate::palette::pal();
    div()
        .flex_none()
        .px(t::u(4.))
        .pt(t::u(4.))
        .pb(t::u(8.))
        .rounded(t::R_SM)
        .when(lit, |d| d.bg(gpui::rgba(p.wash_2)))
        .child(
            super::segmented::seg_track()
                .self_stretch()
                .id("menu-segments")
                .role(Role::Group)
                .aria_label(label.clone())
                .children(segs),
        )
        .into_any_element()
}

fn fader_row(
    i: usize,
    label: &SharedString,
    f: &Fader,
    lit: bool,
    window: &mut Window,
    cx: &mut Context<Menu>,
) -> gpui::AnyElement {
    let p = crate::palette::pal();
    let (set, menu) = (f.clone(), cx.weak_entity());
    let value = f.at.get();
    let slider = crate::widgets::slider(
        ("menu-fader", i),
        label,
        value,
        PERCENT,
        move |v, w, cx| {
            set.to(v, w, cx);
            menu.update(cx, |_, cx| cx.notify()).ok();
        },
        window,
        cx,
    );
    div()
        .debug_selector(|| "menu-fader".into())
        .flex_none()
        .min_h(t::CTL_MD)
        .px(t::u(10.))
        .flex()
        .items_center()
        .gap(t::u(10.))
        .rounded(t::R_SM)
        .when(lit, |d| d.bg(gpui::rgba(p.wash_2)))
        .child(crate::widgets::icon("volume-2", 16., rgb(p.text_2)))
        .child(slider.flex_1().min_w(gpui::px(0.)))
        .child(
            div()
                .flex_none()
                .w(t::u(36.))
                .text_size(t::FS_SM)
                .text_color(rgb(p.muted))
                .child(format!("{value}%")),
        )
        .into_any_element()
}

impl Menu {
    /// One level's box: the menu itself, or a submenu beside it.
    fn panel(&mut self, depth: usize, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let level = &self.stack[depth];
        let (label, scroll, count) = (level.label.clone(), level.scroll.clone(), level.items.len());
        let fader = level.items.iter().any(|i| matches!(i.part, Part::Fader(_)));
        let grid = depth == 0 && self.grid();
        let rows = if grid {
            vec![self.swatches(cx)]
        } else {
            (0..count).map(|i| self.row(depth, i, window, cx)).collect()
        };
        let top = depth == 0;
        let spots = self.spots.clone();
        let menu = div()
            .id(("menu", depth))
            .role(Role::Menu)
            .aria_label(label)
            .occlude()
            // its keys are its own: a view's Escape, Enter and arrows bind with `!Menu`
            .when(top, |d| {
                d.key_context("Menu")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::key))
                    .on_mouse_down_out(cx.listener(|m, e: &gpui::MouseDownEvent, w, cx| {
                        let spots = m.spots.borrow();
                        let inside =
                            (1..m.stack.len()).any(|d| spots.get(&(d, PANEL)).is_some_and(|b| b.contains(&e.position)));
                        drop(spots);
                        // on its way out every press is outside it: not to close the next one
                        if !inside && !m.leaving.get() {
                            (m.on_close)(w, cx);
                        }
                    }))
            })
            .when(!grid, |d| d.min_w(gpui::rems(200. / 16.)))
            // today's menu with a volume in it is 240
            .when(fader, |d| d.w(gpui::rems(240. / 16.)))
            .max_w(gpui::rems(320. / 16.))
            .p(t::u(6.))
            .rounded(t::R_MD)
            // today's 94% over a backdrop blur; GPUI has no blur, so opaque
            .bg(rgb(crate::palette::pal().float))
            .shadow(t::elev_2())
            .flex()
            .flex_col()
            .children(self.chips.clone().filter(|_| top).map(chips_row))
            .children(rows)
            .children(self.notes.iter().filter(|_| top).enumerate().map(|(i, line)| {
                div()
                    .id(("menu-note", i))
                    .role(Role::Status)
                    .aria_label(line.clone())
                    .px_2()
                    .py_1()
                    .text_size(gpui::rems(11. / 16.))
                    .text_color(rgb(crate::palette::pal().muted))
                    .child(line.clone())
            }))
            .max_h(window.viewport_size().height * 0.8)
            .overflow_y_scroll()
            .track_scroll(&scroll);
        let measured = gpui::canvas(
            move |b, _, _| {
                spots.borrow_mut().insert((depth, PANEL), b);
            },
            |_, (), _, _| {},
        );
        div()
            .relative()
            .child(super::scroll_tracked(
                ("menu-bar", depth),
                &scroll,
                menu.enter(Enter::POPOVER, T_2).leaving(self.leaving.get()),
            ))
            .child(measured.absolute().top_0().left_0().size_full())
            .into_any_element()
    }

    /// Where `depth`'s panel flies out: right of its row, 6 above it; left of it when the window ends there.
    fn flyout(&mut self, depth: usize, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let from = self.stack[depth].from;
        let row = *self.spots.borrow().get(&(depth - 1, from))?;
        let two = gpui::px(2.);
        let room = window.viewport_size().width - row.right();
        // shortcut: its width isn't known before it is drawn: the usual 240 rem-pixels, the window's edge snaps the rest
        let left = room < window.rem_size() * 15.;
        let at = gpui::point(
            if left { row.left() - two } else { row.right() + two },
            row.top() - window.rem_size() * 0.375,
        );
        let panel = self.panel(depth, window, cx);
        Some(
            gpui::anchored()
                .anchor(if left {
                    gpui::Anchor::TopRight
                } else {
                    gpui::Anchor::TopLeft
                })
                .position(at)
                .snap_to_window_with_margin(gpui::px(8.))
                .child(panel)
                .into_any_element(),
        )
    }
}

impl Render for Menu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut all = vec![self.panel(0, window, cx)];
        for depth in 1..self.stack.len() {
            all.extend(self.flyout(depth, window, cx));
        }
        div().children(all)
    }
}

/// The chips above a menu's rows, and the ⓘ with their breakdown.
fn chips_row((chips, info, tip): (Vec<SharedString>, SharedString, Tooltip)) -> impl IntoElement {
    let chip = |t: SharedString| {
        div()
            // today's .ui-chip
            .px(t::u(7.))
            .h(t::u(20.))
            .flex()
            .items_center()
            .rounded_full()
            .text_size(t::FS_XS)
            .font_weight(gpui::FontWeight::BOLD)
            .bg(rgb(crate::palette::pal().row))
            .child(t)
    };
    div()
        .id("menu-chips")
        .role(Role::Group)
        .aria_label(info.clone())
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .px_2()
        .pb(gpui::rems(6. / 16.))
        .children(chips.into_iter().map(chip))
        .child(
            div()
                .id("menu-chips-info") // the group's label already says the breakdown: the ⓘ is for the pointer
                .tooltip(move |w, cx| tip(w, cx))
                .child(crate::widgets::icon("info", 14., rgb(crate::palette::pal().muted))),
        )
}

#[cfg(test)]
mod tests {
    use super::{Key, key_of};

    #[test]
    fn arrows_wrap_and_enter_picks() {
        assert_eq!(key_of("down", None, 3), Key::Move(0));
        assert_eq!(key_of("down", Some(2), 3), Key::Move(0));
        assert_eq!(key_of("up", Some(0), 3), Key::Move(2));
        assert_eq!(key_of("enter", Some(1), 3), Key::Pick(1));
        assert_eq!(key_of("enter", None, 3), Key::Nothing);
        assert_eq!(key_of("escape", None, 0), Key::Close);
        assert_eq!(key_of("left", Some(1), 3), Key::Back);
    }

    #[test]
    fn a_buttons_menu_opens_under_it_or_over_it_at_the_foot() {
        use gpui::{bounds, point, px, size};
        let at = |y: f32| bounds(point(px(10.), px(y)), size(px(32.), px(32.)));
        let place = |y| super::by_button(at(y), px(200.), px(600.), px(4.));
        assert_eq!(place(40.), (point(px(10.), px(76.)), false));
        assert_eq!(place(550.), (point(px(10.), px(546.)), true));
    }

    #[test]
    fn the_keys_cross_the_swatch_grid_and_skip_lines() {
        assert_eq!(super::grid_step("down", Some(1), 12), Some(Key::Move(7)));
        assert_eq!(super::grid_step("up", Some(1), 12), Some(Key::Move(7)));
        assert_eq!(super::grid_step("left", Some(0), 12), Some(Key::Move(11)));
        assert_eq!(super::grid_step("enter", Some(0), 12), None);
        assert!(!super::MenuItem::separator().stop() && !super::MenuItem::heading("Moderation").stop());
    }
}
