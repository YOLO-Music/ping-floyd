//! Pick one from a list (ADR-027): a button saying what's picked, and under it the choices in groups with headings, a
//! group folded to one row, search past [`SEARCH_PAST`] rows, the picked row marked (with chips of its own), a row
//! that says why it can't be picked. ↑ ↓ move, Enter picks, ← → change the picked row's chip, Escape or a click
//! outside closes. It knows nothing about what is being picked: the owner [`Picker::set`]s it on every draw.
//! [`Picker::popup`] is the list alone, for an owner that has its own opener (a plug-in slot).
use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    Anchor, App, AppContext as _, Bounds, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Point, Render, Role, ScrollHandle, StatefulInteractiveElement as _, Styled, Window,
    anchored, canvas, deferred, div, point, prelude::FluentBuilder as _, px, rgb,
};

use super::a11y::{FocusRule, disclosure, focus_ring};
use super::lamp::lamp_look;
use super::motion::{Enter, Motion as _, Presence, T_2};
use super::tokens as t;
use super::{TextInput, icon};
use crate::mixer::look;
use crate::palette::current as pal;

/// More rows than this get a search box.
pub const SEARCH_PAST: usize = 8;

/// A choice of the picked row's own (a chip under it).
#[derive(Clone, Debug, PartialEq)]
pub struct Chip {
    /// For screen readers.
    pub label: String,
    /// What it says.
    pub text: String,
    /// The one in use.
    pub on: bool,
}

/// One row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    /// What the owner gets back.
    pub key: String,
    /// What the row says.
    pub name: String,
    /// For screen readers.
    pub label: String,
    /// A second, quieter line.
    pub note: String,
    /// The one in use: marked, and listed even from a fold.
    pub picked: bool,
    /// Why it can't be picked.
    pub disabled: Option<String>,
    /// Today's `.ui-ic` before its name (`icons.rs`).
    pub icon: Option<&'static str>,
    /// `icon` in this colour (0xRRGGBB), also on the lit row.
    pub tint: Option<u32>,
    /// Shown under the picked row.
    pub chips: Vec<Chip>,
}

/// Rows under one heading.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    /// Over the rows; empty for none.
    pub heading: String,
    /// Shown as one row with its count until opened (never while the picked row is in it).
    pub folded: bool,
    /// The rows, in order.
    pub rows: Vec<Choice>,
}

/// What the button says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Face {
    /// The two lines: what, and a quieter word about it.
    pub lines: (String, String),
    /// For screen readers; the whole of what the lines cut is in `tip`.
    pub label: String,
    /// Its tooltip.
    pub tip: String,
    /// Test name.
    pub selector: String,
    /// Something to put right (`Unplugged`), and whether it asks for a pick (lit).
    pub warn: Option<(String, bool)>,
    /// Why nothing can be changed now.
    pub locked: Option<String>,
    /// One line, as tall and filled as the small controls and fields of a menu.
    pub small: bool,
    /// Today's `.ui-picker` with this icon in a tinted tile: the settings' own pickers. None: the mixer's small well.
    pub icon: Option<&'static str>,
    /// `icon` in this colour (0xRRGGBB) instead of the accent's.
    pub tint: Option<u32>,
}

/// The button and its list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Content {
    /// The button.
    pub face: Face,
    /// The list's name, for screen readers.
    pub title: String,
    /// The list.
    pub sections: Vec<Section>,
    /// Said above the rows.
    pub note: Option<String>,
    /// Said when there are no rows.
    pub empty: String,
    /// Actions under the list (not choices): picking one leaves it open.
    pub foot: Vec<String>,
}

/// What was picked.
#[derive(Clone, Debug, PartialEq)]
pub enum Picked {
    /// A row, by its key.
    Row(String),
    /// The picked row's chip.
    Chip(usize),
    /// One of the foot's actions.
    Foot(usize),
    /// A [`Picker::popup`] closed: its owner drops it.
    Closed,
}

/// One line of the open list.
#[derive(Debug, PartialEq)]
enum Line<'a> {
    Heading(&'a str),
    /// A folded section: its heading and how many are in it.
    Fold(&'a str, usize),
    Row(&'a Choice),
}

impl Line<'_> {
    /// Which line it is, whatever else is listed; `None` for one that can't be highlighted.
    fn id(&self) -> Option<String> {
        match self {
            Line::Heading(_) => None,
            Line::Fold(h, _) => Some(format!("fold {h}")),
            Line::Row(r) => r.disabled.is_none().then(|| format!("row {}", r.key)),
        }
    }
}

/// The lines shown: a search matches a row's words or its heading and opens every fold.
fn lines<'a>(sections: &'a [Section], query: &str, unfolded: &HashSet<String>) -> Vec<Line<'a>> {
    let q = query.trim().to_lowercase();
    let mut out = Vec::new();
    for s in sections {
        let under = s.heading.to_lowercase().contains(&q);
        let rows: Vec<_> = (s.rows.iter())
            .filter(|r| under || format!("{} {}", r.name, r.note).to_lowercase().contains(&q))
            .collect();
        if rows.is_empty() {
            continue;
        }
        if s.folded && q.is_empty() && !unfolded.contains(&s.heading) && !rows.iter().any(|r| r.picked) {
            out.push(Line::Fold(&s.heading, rows.len()));
            continue;
        }
        if !s.heading.is_empty() {
            out.push(Line::Heading(&s.heading));
        }
        out.extend(rows.into_iter().map(Line::Row));
    }
    out
}

type OnPick = Rc<dyn Fn(Picked, &mut Window, &mut App)>;

/// The button and, while open, its list.
pub struct Picker {
    content: Content,
    open: bool,
    /// The list just closed, drawn fading out.
    left: Presence<()>,
    /// No button, only the list.
    bare: bool,
    /// Where a bare list goes, if not where its owner draws it.
    put: Option<Point<Pixels>>,
    /// The button a popup was clicked open from: it hangs off that.
    by: Option<super::ByButton>,
    query: Entity<TextInput>,
    /// The highlighted line, by [`Line::id`]: a list that changes under it never moves it onto another.
    at: Option<String>,
    unfolded: HashSet<String>,
    /// Where the button is drawn.
    button: Rc<Cell<Bounds<Pixels>>>,
    focus: FocusRule,
    scroll: ScrollHandle,
    on_pick: OnPick,
}

impl Picker {
    /// A closed picker; `on_pick` gets what the user picks.
    pub fn new(on_pick: impl Fn(Picked, &mut Window, &mut App) + 'static, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        let submit = this.clone();
        let query = cx.new(|cx| {
            TextInput::new("Search", "Search…", cx)
                .on_change(move |_, _, cx| {
                    this.update(cx, |p, cx| {
                        p.at = None;
                        cx.notify();
                    })
                    .ok();
                })
                .on_submit(move |_, w, cx| {
                    // after the field's own update: `enter` reads it
                    let submit = submit.clone();
                    w.defer(cx, move |w, cx| {
                        submit.update(cx, |p, cx| p.enter(w, cx)).ok();
                    });
                })
        });
        Self {
            content: Content::default(),
            open: false,
            left: Presence::default(),
            bare: false,
            put: None,
            by: None,
            query,
            at: None,
            unfolded: HashSet::new(),
            button: Rc::default(),
            focus: FocusRule::new(cx),
            scroll: ScrollHandle::new(),
            on_pick: Rc::new(on_pick),
        }
    }

    /// An open list with no button, at `at` or where its owner draws it. It says [`Picked::Closed`] when it closes;
    /// giving the focus back is the owner's.
    pub fn popup(
        content: Content,
        at: Option<Point<Pixels>>,
        on_pick: impl Fn(Picked, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut p = Self::new(on_pick, cx);
        (p.bare, p.put) = (true, at);
        p.by = at.and_then(|at| super::by_button_at(at, cx));
        p.set(content);
        p.toggle(window, cx);
        p
    }

    /// What it shows from now on (no repaint: call it while drawing the owner).
    pub fn set(&mut self, content: Content) {
        self.open &= content.face.locked.is_none();
        self.content = content;
    }

    fn searches(&self) -> bool {
        self.content.sections.iter().map(|s| s.rows.len()).sum::<usize>() > SEARCH_PAST
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = !self.open && self.content.face.locked.is_none();
        // the keys start on the one in use, as today's
        self.at = (self.content.sections.iter())
            .flat_map(|g| &g.rows)
            .find(|r| r.picked && r.disabled.is_none())
            .map(|r| format!("row {}", r.key));
        self.unfolded.clear();
        // focus moves on the next draw, when the list (and its search box) is there
        if self.open {
            if !self.bare {
                self.by = Some(super::ByButton::of(self.button.clone()));
            }
            self.query.update(cx, |t, cx| t.set_text("", cx));
            self.focus.opening(window, cx);
        } else {
            self.focus.closing();
            self.left.dismiss((), cx);
        }
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.toggle(window, cx);
            if self.bare {
                (self.on_pick)(Picked::Closed, window, cx);
            }
        }
    }

    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        let query = self.query.read(cx).text().to_owned();
        let shown = lines(&self.content.sections, &query, &self.unfolded);
        let stops: Vec<(usize, String)> = (shown.iter().enumerate())
            .filter_map(|(i, l)| l.id().map(|id| (i, id)))
            .collect();
        let now = self.at.as_ref().and_then(|a| stops.iter().position(|s| &s.1 == a));
        let last = stops.len().saturating_sub(1);
        let next = match (now, down) {
            (None, true) => 0,
            (None, false) => last,
            (Some(n), true) => (n + 1) % stops.len(),
            (Some(n), false) => n.checked_sub(1).unwrap_or(last),
        };
        if let Some((i, id)) = stops.get(next) {
            self.at = Some(id.clone());
            self.scroll.scroll_to_item(*i);
        }
        cx.notify();
    }

    /// Enter: the highlighted line, else the first one a search left.
    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query.read(cx).text().to_owned();
        let shown = lines(&self.content.sections, &query, &self.unfolded);
        let line = match &self.at {
            Some(at) => shown.iter().find(|l| l.id().as_ref() == Some(at)),
            None => (!query.is_empty())
                .then(|| shown.iter().find(|l| l.id().is_some()))
                .flatten(),
        };
        match line {
            Some(Line::Fold(heading, _)) => {
                let heading = (*heading).to_owned();
                self.unfolded.insert(heading);
                cx.notify();
            }
            Some(Line::Row(r)) => {
                let key = r.key.clone();
                self.pick(key, window, cx);
            }
            _ => {}
        }
    }

    fn pick(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        self.close(window, cx);
        (self.on_pick)(Picked::Row(key), window, cx);
    }

    /// ← →: the picked row's next chip.
    fn chip_step(&mut self, right: bool, window: &mut Window, cx: &mut Context<Self>) {
        let row = (self.content.sections.iter()).flat_map(|s| &s.rows).find(|r| r.picked);
        let Some(chips) = row.map(|r| &r.chips).filter(|c| !c.is_empty()) else {
            return;
        };
        let on = chips.iter().position(|c| c.on).unwrap_or(0);
        let next = if right {
            (on + 1).min(chips.len() - 1)
        } else {
            on.saturating_sub(1)
        };
        if next != on {
            (self.on_pick)(Picked::Chip(next), window, cx);
        }
    }

    fn lit(&self, kind: &str, key: &str) -> bool {
        self.at.as_deref().and_then(|a| a.strip_prefix(kind)) == Some(key)
    }

    fn face(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let f = &self.content.face;
        let lit = f.warn.as_ref().is_some_and(|w| w.1);
        let line = |text: &str| div().min_w(px(0.)).truncate().child(text.to_owned());
        let (selector, state) = (f.selector.clone(), f.selector.clone());
        let at = self.button.clone();
        if let Some(name) = f.icon {
            return self.settings_face(name, cx);
        }
        let button = look::well()
            .id("picker-face")
            .debug_selector(move || selector)
            .role(Role::Button)
            .aria_label(f.label.clone())
            .focusable()
            .tab_stop(true)
            .map(focus_ring)
            .px_2()
            .map(|d| {
                if f.small {
                    d.h(gpui::rems(22. / 16.)).bg(rgb(pal().row))
                } else {
                    d.min_h(t::u(36.))
                }
            })
            .flex()
            .flex_col()
            .justify_center()
            .overflow_hidden()
            .text_size(gpui::rems(11. / 16.))
            .when(lit, |d| {
                d.bg(look::tint(look::LED_AMBER, 0.35))
                    .border_1()
                    .border_color(rgb(look::ink(look::LED_AMBER)))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(gpui::rems(2. / 16.))
                    .when(f.locked.is_some(), |d| d.opacity(0.5))
                    // on the words only: over the arrow it would cover it
                    .child(
                        div()
                            .id("picker-words")
                            .flex_1()
                            .min_w(px(0.))
                            .child(line(&f.lines.0))
                            .when(!f.lines.1.is_empty(), |d| {
                                d.child(line(&f.lines.1).text_color(rgb(pal().muted)))
                            })
                            .tooltip(super::tooltip::tip(f.tip.clone())),
                    )
                    .child(icon("chevron-down", 10., rgb(pal().muted))),
            )
            .children(f.warn.clone().map(|(words, lit)| {
                div()
                    .debug_selector({
                        let words = words.clone();
                        move || format!("{state}-state: {words}")
                    })
                    .text_size(gpui::rems(10. / 16.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(rgb(if lit { pal().text } else { look::ink(look::LED_AMBER) }))
                    .child(words)
            }))
            // inset: without it an absolute child starts where it would have flowed, not over its parent (#1442)
            .child(
                canvas(move |b, _, _| at.set(b), |_, (), _, _| {})
                    .absolute()
                    .inset_0()
                    .size_full(),
            );
        if let Some(why) = f.locked.clone() {
            let selector = format!("{}-locked", f.selector);
            return div()
                .flex()
                .flex_col()
                .child(button.aria_disabled(true))
                // empty: the view says why once, for more than this control
                .children((!why.is_empty()).then(|| {
                    div()
                        .debug_selector(move || selector)
                        .text_size(gpui::rems(10. / 16.))
                        .text_color(rgb(pal().muted))
                        .child(why)
                }))
                .into_any_element();
        }
        let open = self.open;
        let entity = cx.entity();
        disclosure(button, open, move |w, cx| entity.update(cx, |p, cx| p.toggle(w, cx))).into_any_element()
    }

    /// Today's `button.ui-picker`: the icon in its tile, the choice over a second line, and ⇅.
    fn settings_face(&mut self, name: &'static str, cx: &mut Context<Self>) -> gpui::AnyElement {
        let (f, p, at) = (&self.content.face, pal(), self.button.clone());
        let line = |text: &str| {
            (div().min_w(px(0.)).truncate().line_height(gpui::relative(t::LH_TIGHT))).child(text.to_owned())
        };
        let selector = f.selector.clone();
        let button = div()
            .id("picker-face")
            .debug_selector(move || selector)
            .role(Role::Button)
            .aria_label(f.label.clone())
            .focusable()
            .tab_stop(true)
            .map(focus_ring)
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(t::S_2)
            .min_h(t::u(36.))
            .min_w(t::u(150.))
            .max_w_full()
            .py(t::S_1)
            .pr(t::S_2)
            .pl(t::u(6.))
            .rounded(t::R_MD)
            .bg(rgb(p.raised))
            // `.ui-picker[aria-expanded="true"]`: an accent edge while open, over the same lift
            .shadow(
                (self.open.then(|| gpui::BoxShadow {
                    color: rgb(p.accent).into(),
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(1.),
                    inset: false,
                }))
                .into_iter()
                .chain(t::elev_1())
                .collect(),
            )
            .child(
                div()
                    .flex_none()
                    .size(t::u(26.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(t::R_SM)
                    .bg(look::tint(p.accent, 0.16))
                    .child(icon(name, 15., rgb(f.tint.unwrap_or(p.accent_text)))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(
                        line(&f.lines.0)
                            .text_size(t::FS_MD)
                            .font_weight(gpui::FontWeight::SEMIBOLD),
                    )
                    .when(!f.lines.1.is_empty(), |d| {
                        d.child(line(&f.lines.1).text_size(t::FS_XS).text_color(rgb(p.text_2)))
                    }),
            )
            .child(icon("chevrons-up-down", 14., rgb(p.muted)))
            .child(
                canvas(move |b, _, _| at.set(b), |_, (), _, _| {})
                    .absolute()
                    .inset_0()
                    .size_full(),
            )
            .hover_ease(move |s| s.bg(rgb(p.raised_hover)));
        let entity = cx.entity();
        disclosure(button, self.open, move |w, cx| {
            entity.update(cx, |p, cx| p.toggle(w, cx));
        })
        .into_any_element()
    }

    fn row(&self, i: usize, r: &Choice, cx: &mut Context<Self>) -> gpui::Div {
        let (key, picked, label) = (r.key.clone(), r.picked, r.label.clone());
        let off = r.disabled.is_some();
        let named = label.clone();
        let on = pal();
        let lit = self.lit("row ", &r.key);
        let quiet = rgb(if lit { on.on_accent } else { on.muted });
        let muted = |text: String| div().text_size(t::FS_SM).text_color(quiet).child(text);
        let over = r.key.clone();
        // today's `.ui-opt`: the icon, the name over its note, and the check on the right
        let mut row = div()
            .id(("choice", i))
            .debug_selector(move || named)
            .role(Role::RadioButton)
            .aria_label(label)
            .aria_toggled(picked.into())
            .focusable()
            .tab_stop(true)
            .map(focus_ring)
            .flex()
            .items_center()
            .gap(t::u(10.))
            .min_h(t::u(if r.note.is_empty() && r.disabled.is_none() {
                32.
            } else {
                44.
            }))
            .py(t::u(6.))
            .px(t::u(10.))
            .rounded(t::R_SM)
            .when(lit, |d| d.bg(rgb(on.accent)).text_color(rgb(on.on_accent)))
            .children((r.icon).map(|n| {
                let own = if lit { on.on_accent } else { on.text_2 };
                icon(n, 16., rgb(r.tint.unwrap_or(own)))
            }))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .line_height(gpui::relative(t::LH_TIGHT))
                    // one line each, as today's `.ui-txt`
                    .child(div().truncate().child(r.name.clone()))
                    .when(!r.note.is_empty(), |d| d.child(muted(r.note.clone()).truncate()))
                    .children(r.disabled.clone().map(muted)),
            )
            .child(div().w(t::u(16.)).flex_none().when(picked, |d| {
                d.child(icon("check", 16., rgb(if lit { on.on_accent } else { on.accent_text })))
            }))
            // the pointer's row is where the keys are
            .on_hover(cx.listener(move |p, over_it: &bool, _, cx| {
                if *over_it && !off {
                    p.at = Some(format!("row {over}"));
                    cx.notify();
                }
            }));
        row = if off {
            row.opacity(0.5).aria_disabled(true)
        } else {
            row.on_click(cx.listener(move |p, _, w, cx| p.pick(key.clone(), w, cx)))
        };
        let chips = (r.chips.iter().enumerate().filter(|_| picked)).map(|(k, c)| {
            let named = c.label.clone();
            div()
                .id(("choice-chip", k))
                .debug_selector(move || named)
                .role(Role::RadioButton)
                .aria_label(c.label.clone())
                .aria_toggled(c.on.into())
                .focusable()
                .tab_stop(true)
                .map(|e| lamp_look(e, c.on, pal().accent))
                .flex_none()
                .px_2()
                .h(gpui::rems(22. / 16.))
                .child(c.text.clone())
                .on_click(cx.listener(move |p, _, w, cx| (p.on_pick)(Picked::Chip(k), w, cx)))
        });
        let chips: Vec<_> = chips.collect();
        div().child(row).when(!chips.is_empty(), |d| {
            d.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .pl(gpui::rems(30. / 16.))
                    .py_1()
                    .children(chips),
            )
        })
    }

    #[allow(clippy::too_many_lines)] // the list's element tree, top to bottom
    fn panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.query.read(cx).text().to_owned();
        let c = self.content.clone();
        let note = |text: String| {
            div()
                .px_2()
                .text_size(gpui::rems(11. / 16.))
                .text_color(rgb(pal().muted))
                .child(text)
        };
        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        for (i, l) in lines(&c.sections, &query, &self.unfolded).into_iter().enumerate() {
            rows.push(match l {
                Line::Heading(h) => div()
                    .px(t::S_2)
                    .pt(t::S_2)
                    .pb(t::S_1)
                    .text_size(t::FS_XS)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(pal().muted))
                    .child(h.to_owned())
                    .into_any_element(),
                Line::Row(r) => self.row(i, r, cx).into_any_element(),
                Line::Fold(h, count) => {
                    let (heading, label) = (h.to_owned(), format!("{h}: {count}"));
                    let named = label.clone();
                    div()
                        .id(("fold", i))
                        .debug_selector(move || named)
                        .role(Role::Button)
                        .aria_label(label)
                        .aria_expanded(false)
                        .focusable()
                        .tab_stop(true)
                        .map(focus_ring)
                        .flex()
                        .items_center()
                        .gap(t::u(10.))
                        .min_h(t::u(32.))
                        .px(t::u(10.))
                        .rounded(t::R_SM)
                        .when(self.lit("fold ", h), |d| d.bg(rgb(pal().row)))
                        .hover_ease(|s| s.bg(rgb(pal().row)))
                        .child(icon("chevron-right", 14., rgb(pal().muted)))
                        .child(div().flex_1().child(h.to_owned()))
                        .child(div().text_color(rgb(pal().muted)).child(count.to_string()))
                        .on_click(cx.listener(move |p, _, _, cx| {
                            p.unfolded.insert(heading.clone());
                            cx.notify();
                        }))
                        .into_any_element()
                }
            });
        }
        if rows.is_empty() {
            let said = if query.is_empty() {
                c.empty.clone()
            } else {
                "Nothing matches".into()
            };
            rows.push(note(said).into_any_element());
        }
        let list = div()
            .id("picker-rows")
            .flex()
            .flex_col()
            .min_h(px(0.))
            .max_h(t::u(320.))
            .overflow_y_scroll()
            .accessibility_id(super::SCROLLS)
            .track_scroll(&self.scroll)
            .children(rows);
        let searches = self.searches();
        div()
            .id("picker-list")
            .role(Role::Dialog)
            .aria_label(c.title.clone())
            .key_context("Menu") // a view's own Escape, Enter and arrows stay out of it
            .track_focus(&self.focus.first)
            .occlude()
            // today's list is as wide as its words, at least its button; the mixer's keeps its own width
            .map(|d| {
                if c.face.icon.is_some() {
                    d.min_w(self.button.get().size.width).max_w(gpui::rems(360. / 16.))
                } else {
                    d.w(gpui::rems(272. / 16.))
                }
            })
            .max_h(window.viewport_size().height - px(16.))
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded(t::R_MD)
            .shadow(t::elev_2())
            .bg(rgb(pal().float))
            .enter(Enter::POPOVER, T_2)
            .leaving(!self.open)
            .text_color(rgb(pal().text))
            .text_size(t::FS_MD)
            .on_key_down(cx.listener(move |p, e: &gpui::KeyDownEvent, w, cx| {
                match e.keystroke.key.as_str() {
                    "down" => p.step(true, cx),
                    "up" => p.step(false, cx),
                    "escape" => p.close(w, cx),
                    "left" if !searches => p.chip_step(false, w, cx),
                    "right" if !searches => p.chip_step(true, w, cx),
                    "enter" | "space" if !searches && p.at.is_some() => p.enter(w, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .on_mouse_down_out(cx.listener(|p, e: &gpui::MouseDownEvent, w, cx| {
                if p.open && p.button.get().contains(&e.position) {
                    cx.stop_propagation(); // else the button opens it again
                }
                p.close(w, cx);
            }))
            .when(searches, |d| d.child(self.query.clone()))
            .children(c.note.clone().map(note))
            .child(super::scroll_tracked("picker-bar", &self.scroll, list))
            .children((!c.foot.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(c.foot.iter().enumerate().map(|(k, words)| {
                        let named = words.clone();
                        look::well()
                            .id(("picker-foot", k))
                            .debug_selector(move || named)
                            .role(Role::Button)
                            .aria_label(words.clone())
                            .focusable()
                            .tab_stop(true)
                            .map(focus_ring)
                            .px_2()
                            .py_1()
                            .child(words.clone())
                            .on_click(cx.listener(move |p, _, w, cx| (p.on_pick)(Picked::Foot(k), w, cx)))
                    }))
            }))
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = self.query.read(cx).focus_handle(cx);
        let target = self.searches().then_some(&field);
        self.focus.settle(window, cx, self.open, target);
        let face = (!self.bare).then(|| self.face(cx));
        let (at, by) = (self.put, self.by.clone());
        let leaving = !self.open && self.left.get(cx).is_some();
        let list = (self.open || leaving).then(|| {
            let panel = self.panel(window, cx);
            // off its button, over whatever is under it, and in the window
            // over a panel that is itself deferred (Song settings)
            let list = match by {
                Some(by) => by.hang(panel).into_any_element(),
                None => anchored()
                    .anchor(Anchor::TopLeft)
                    .when_some(at, gpui::Anchored::position)
                    .snap_to_window_with_margin(px(8.))
                    .child(panel)
                    .into_any_element(),
            };
            div().h_0().child(deferred(list).with_priority(2))
        });
        div().flex().flex_col().children(face).children(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(heading: &str, folded: bool, names: &[&str]) -> Section {
        Section {
            heading: heading.into(),
            folded,
            rows: (names.iter())
                .map(|n| Choice {
                    key: (*n).into(),
                    name: (*n).into(),
                    ..Choice::default()
                })
                .collect(),
        }
    }

    fn said(lines: &[Line]) -> Vec<String> {
        (lines.iter())
            .map(|l| match l {
                Line::Heading(h) => format!("# {h}"),
                Line::Fold(h, n) => format!("> {h} {n}"),
                Line::Row(r) => r.name.clone(),
            })
            .collect()
    }

    #[test]
    fn a_fold_is_one_row_until_opened_searched_or_holding_the_picked_one() {
        let mut sections = vec![
            section("Desk", false, &["One", "Two"]),
            section("Virtual", true, &["Cable"]),
        ];
        let none = HashSet::new();
        assert_eq!(
            said(&lines(&sections, "", &none)),
            ["# Desk", "One", "Two", "> Virtual 1"]
        );
        assert_eq!(said(&lines(&sections, "cab", &none)), ["# Virtual", "Cable"]);
        assert_eq!(said(&lines(&sections, "desk", &none)), ["# Desk", "One", "Two"]);
        let open = HashSet::from(["Virtual".to_owned()]);
        assert_eq!(said(&lines(&sections, "", &open))[3..], ["# Virtual", "Cable"]);
        sections[1].rows[0].picked = true;
        assert_eq!(said(&lines(&sections, "", &none))[3..], ["# Virtual", "Cable"]);
    }

    /// The search box's Enter picks the first hit (it once read the box while the box was still being updated).
    #[gpui::test]
    fn enter_in_the_search_box_picks_what_is_left(cx: &mut gpui::TestAppContext) {
        cx.update(crate::widgets::text_field::bind_keys);
        let picked = Rc::new(std::cell::RefCell::new(Vec::new()));
        let to = Rc::clone(&picked);
        let (view, cx) = cx.add_window_view(|_, cx| {
            let on_pick = move |p, _: &mut Window, _: &mut App| to.borrow_mut().push(p);
            Picker::new(on_pick, cx)
        });
        let names = ["a", "b", "c", "d", "e", "f", "g", "h", "web"];
        view.update_in(cx, |p, window, cx| {
            p.set(Content {
                sections: vec![section("Desk", false, &names)],
                ..Content::default()
            });
            p.toggle(window, cx);
        });
        cx.run_until_parked();
        cx.simulate_input("web");
        cx.simulate_keystrokes("enter");
        assert_eq!(*picked.borrow(), [Picked::Row("web".into())]);
    }
}
