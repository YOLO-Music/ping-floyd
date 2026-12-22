//! The key map's picture of the keyboard (#1445): where each key is, and how it's drawn. Letters are placed as on a
//! US keyboard.
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, rgb,
};

use super::keymap::{self, DEFS, Group};
use super::keys_panel::{accel, color};
use super::{JamView, alpha, u};
use crate::palette::pal;
use crate::widgets::a11y::focus_ring;
use crate::widgets::button::{pick, small};

/// One key cap: what's printed on it, the accelerator's name for it (none: a modifier or a fixed key), and its place
/// on the board in key widths and rows.
#[derive(Clone, Copy)]
pub(super) struct Cap {
    pub label: &'static str,
    pub key: &'static str,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub(super) const UNIT: f32 = 40.;
/// Fifteen key widths: the main block.
pub(super) const MAIN: f32 = 15. * UNIT;
/// The F keys, when one of yours is on one.
const F: [&str; 12] = [
    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
];
/// The main block, a gap, and the block of three beside it.
pub(super) const WIDE: f32 = 18.5 * UNIT;

/// A row of the main block, left to right.
fn row(out: &mut Vec<Cap>, y: f32, keys: &[(&'static str, &'static str, f32)]) {
    let mut x = 0.;
    for &(label, key, w) in keys {
        out.push(Cap {
            label,
            key,
            x,
            y,
            w,
            h: 1.,
        });
        x += w;
    }
}

/// Arrows as an upside-down T, `h` rows each, with ↑ at (`x` + 1, `y`).
fn arrows(out: &mut Vec<Cap>, x: f32, y: f32, h: f32) {
    for (label, key, dx, dy) in [
        ("←", "Left", 0., h),
        ("↑", "Up", 1., 0.),
        ("↓", "Down", 1., h),
        ("→", "Right", 2., h),
    ] {
        out.push(Cap {
            label,
            key,
            x: x + dx,
            y: y + dy,
            w: 1.,
            h,
        });
    }
}

/// The keyboard as it is in front of you: the main block, then the keys that aren't in it, beside it or (`under`)
/// below it, then the F keys above when a key of yours is on one (`f_keys`).
pub(super) fn board(mac: bool, under: bool, f_keys: bool) -> Vec<Cap> {
    let ones = |s: &'static str| s.split_whitespace().map(|k| (k, k, 1.));
    let named = |pc: &'static str, apple: &'static str| if mac { apple } else { pc };
    let mut out = Vec::new();
    let mut digits: Vec<_> = ones("` 1 2 3 4 5 6 7 8 9 0 - =").collect();
    digits.push((named("Backspace", "delete"), "Backspace", 2.));
    row(&mut out, 0., &digits);
    let mut top = vec![(named("Tab", "tab"), "", 1.5)];
    top.extend(ones("Q W E R T Y U I O P [ ]"));
    top.push(("\\", "\\", 1.5));
    row(&mut out, 1., &top);
    let mut home = vec![(named("Caps Lock", "caps lock"), "", 1.75)];
    home.extend(ones("A S D F G H J K L ; '"));
    home.push((named("Enter", "return"), "Enter", 2.25));
    row(&mut out, 2., &home);
    let shift = named("Shift", "shift");
    let mut low = vec![(shift, "", 2.25)];
    low.extend(ones("Z X C V B N M , . /"));
    low.push((shift, "", 2.75));
    row(&mut out, 3., &low);
    if mac {
        let left = [("fn", "", 1.), ("⌃", "", 1.), ("⌥", "", 1.), ("⌘", "", 1.25)];
        let mut bottom = left.to_vec();
        bottom.extend([("Space", "Space", 5.5), ("⌘", "", 1.25), ("⌥", "", 1.)]);
        row(&mut out, 4., &bottom);
        arrows(&mut out, 12., 4., 0.5);
    } else {
        let mut bottom: Vec<_> = ["Ctrl", "Win", "Alt"].map(|k| (k, "", 1.25)).to_vec();
        bottom.push(("Space", "Space", 6.25));
        bottom.extend(["Alt", "Win", "Menu", "Ctrl"].map(|k| (k, "", 1.25)));
        row(&mut out, 4., &bottom);
    }
    let (x, y) = if under { (0., 5.5) } else { (15.5, 0.) };
    for (i, (label, key)) in [
        ("Ins", "Insert"),
        ("Home", "Home"),
        ("PgUp", "PageUp"),
        ("Del", "Delete"),
        ("End", "End"),
        ("PgDn", "PageDown"),
    ]
    .into_iter()
    .enumerate()
    {
        let (col, down) = (
            f32::from(u8::from(i % 3 == 1)) + 2. * f32::from(u8::from(i % 3 == 2)),
            i / 3,
        );
        let y = y + f32::from(u8::from(down == 1));
        out.push(Cap {
            label,
            key,
            x: x + col,
            y,
            w: 1.,
            h: 1.,
        });
    }
    if !mac {
        // on the bottom two rows of the main block; below it, after the two rows above
        arrows(&mut out, x, if under { y + 2. } else { 3. }, 1.);
    }
    if f_keys {
        for c in &mut out {
            c.y += 1.25;
        }
        row(&mut out, 0., &F.map(|k| (k, k, 1.25)));
    }
    out
}

/// What a Mac laptop presses for a key it doesn't have.
fn laptop(key: &str) -> Option<&'static str> {
    match key {
        "Home" => Some("fn ←"),
        "End" => Some("fn →"),
        "PageUp" => Some("fn ↑"),
        "PageDown" => Some("fn ↓"),
        "Delete" => Some("fn delete"),
        _ => None,
    }
}

/// Where an arrow key takes the board's cursor from cap `at`: along its row, or to the nearest cap above or below.
pub(super) fn step(caps: &[Cap], at: usize, arrow: &str) -> usize {
    let mid = |c: &Cap| (c.x + c.w / 2., c.y + c.h / 2.);
    let (x, y) = mid(&caps[at]);
    let cost = |c: &Cap| {
        let (dx, dy) = (mid(c).0 - x, mid(c).1 - y);
        let beside = c.y.floor() == caps[at].y.floor();
        match arrow {
            "left" => (beside && dx < -0.01).then_some(-dx * 10. + dy.abs()),
            "right" => (beside && dx > 0.01).then_some(dx * 10. + dy.abs()),
            "up" => (dy < -0.01).then_some(-dy + dx.abs() * 0.75),
            "down" => (dy > 0.01).then_some(dy + dx.abs() * 0.75),
            _ => None,
        }
    };
    (0..caps.len())
        .filter_map(|i| cost(&caps[i]).map(|d| (i, d)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(at, |(i, _)| i)
}

impl JamView {
    /// The keyboard, with the switches for its modifiers and what the key under the cursor does.
    #[allow(clippy::too_many_lines)] // one layout, top to bottom
    pub(super) fn keys_picture(&self, wide: f32, beside: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ui = self.keys_ui.as_ref()?;
        let (mac, mods) = (ui.mac, ui.shown_mods());
        let keys = self.keys_shown(cx);
        let caps = self.keys_board(cx);
        let rows = caps.iter().map(|c| c.y + c.h).fold(0., f32::max);
        let of = |acc: &str| keys.iter().position(|k| k.iter().any(|k| k == acc));
        let mut info = String::new();
        let board = caps.into_iter().enumerate().map(|(i, c)| {
            let Cap { label, key, .. } = c;
            let held = match label {
                "Shift" | "shift" => mods.shift,
                "⌘" => mods.platform,
                "⌃" | "Ctrl" => mods.control,
                "⌥" | "Alt" => mods.alt,
                _ => false,
            };
            let acc = (!key.is_empty()).then(|| accel(key, mods, mac));
            let def = acc
                .as_deref()
                .and_then(of)
                .map(|i| (&DEFS[i], keys[i] != keymap::defaults(DEFS[i].act, mac)));
            let words = match (&acc, def) {
                (Some(a), Some((d, _))) => {
                    format!("{}: {} · {}", keymap::shown(a, mac), d.words, d.group.words())
                }
                (Some(a), None) => format!("{}: nothing", keymap::shown(a, mac)),
                (None, _) if label.eq_ignore_ascii_case("tab") => "Tab: next control (can't be changed)".to_owned(),
                (None, _) if matches!(label, "fn" | "Menu") || label.eq_ignore_ascii_case("caps lock") => {
                    format!("{label}: not used here")
                }
                (None, _) => format!("{label}: hold or click to see what the keys do with it"),
            };
            let on_laptop = laptop(key).filter(|_| mac).map(|k| format!("On a laptop: {k}"));
            let words = match &on_laptop {
                Some(l) => format!("{words}. {l}"),
                None => words,
            };
            let cursor = ui.at == i;
            if cursor {
                info.clone_from(&words);
            }
            let lit = def.map(|(d, _)| color(d.group));
            let cap = div()
                .id(("jam-cap", i))
                .role(Role::Button)
                .aria_label(SharedString::from(words))
                .absolute()
                // 3 px in: room for the focus ring around the keys
                .left(u(3. + c.x * UNIT))
                .top(u(3. + c.y * UNIT))
                .w(u(c.w * UNIT))
                .h(u(c.h * UNIT))
                .p(u(1.))
                .when_some(on_laptop, |d, t| d.tooltip(crate::widgets::tooltip::tip(t)))
                .on_hover(cx.listener(move |s, over: &bool, _, cx| {
                    if let Some(ui) = &mut s.keys_ui
                        && *over
                    {
                        ui.at = i;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |s, _, w, cx| s.keys_cap(i, w, cx)));
            cap.child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .rounded(u(5.))
                    .border_1()
                    .border_color(rgb(if cursor {
                        pal().focus
                    } else {
                        lit.unwrap_or(crate::mixer::look::line())
                    }))
                    .when(cursor, Styled::border_2)
                    .bg(match lit {
                        Some(c) => alpha(c, 0.28),
                        None if held => alpha(pal().accent, 0.6),
                        None => alpha(pal().row, 1.0),
                    })
                    .child(
                        div()
                            .text_size(u(11.))
                            .line_height(u(13.))
                            .when(lit.is_none(), |d| d.text_color(rgb(pal().muted)))
                            .child(match def {
                                Some((_, true)) => format!("{label} •"),
                                _ => label.to_owned(),
                            }),
                    )
                    .children(def.filter(|_| c.h >= 1.).map(|(d, _)| {
                        div()
                            .text_size(u(9.))
                            .line_height(u(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .whitespace_nowrap()
                            .child(d.short)
                    })),
            )
        });
        let board: Vec<_> = board.collect();
        let board = focus_ring(div().id("jam-keyboard"))
            .relative()
            .m(u(-3.))
            .role(Role::Group)
            .aria_label(SharedString::from(format!("Keyboard, arrows move over it. {info}")))
            .track_focus(&ui.focus)
            .flex_none()
            .w(u(wide + 6.))
            .h(u(rows * UNIT + 6.))
            .rounded(u(6.))
            .children(board);
        let names: [(&str, &str, bool); 4] = if mac {
            [
                ("jam-mod-cmd", "⌘", mods.platform),
                ("jam-mod-shift", "⇧", mods.shift),
                ("jam-mod-alt", "⌥", mods.alt),
                ("jam-mod-ctrl", "⌃", mods.control),
            ]
        } else {
            [
                ("jam-mod-ctrl", "Ctrl", mods.control),
                ("jam-mod-shift", "Shift", mods.shift),
                ("jam-mod-alt", "Alt", mods.alt),
                ("jam-mod-cmd", "Win", mods.platform),
            ]
        };
        // the last is in no key of the room's on Windows
        let switches = names.into_iter().take(if mac { 4 } else { 3 }).map(|(id, label, on)| {
            small(pick(id, label, on))
                .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                .on_click(cx.listener(move |s, _, _, cx| {
                    if let Some(ui) = &mut s.keys_ui {
                        let m = &mut ui.pinned;
                        let flag = match label {
                            "⌘" | "Win" => &mut m.platform,
                            "⇧" | "Shift" => &mut m.shift,
                            "⌥" | "Alt" => &mut m.alt,
                            _ => &mut m.control,
                        };
                        *flag = !*flag;
                    }
                    cx.notify();
                }))
        });
        let legend = Group::ALL.map(|g| {
            div()
                .flex()
                .items_center()
                .gap(u(4.))
                .child(div().size(u(8.)).rounded_full().bg(rgb(color(g))))
                .child(g.words())
        });
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(u(8.))
                .w(u(wide))
                .when(beside, Styled::justify_start)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(6.))
                        .child(div().text_color(rgb(pal().muted)).child("With"))
                        .children(switches),
                )
                .child(board)
                .child(div().min_h(u(34.)).line_height(u(17.)).child(info))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(u(10.))
                        .text_size(u(11.))
                        .text_color(rgb(pal().muted))
                        .children(legend),
                )
                .child(
                    div()
                        .text_size(u(11.))
                        .text_color(rgb(pal().muted))
                        .child("Keys are placed as on a US keyboard. A press is matched by the character it types."),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Is `c` in the main block (the F row left out)?
    fn main(c: &Cap, under: bool) -> bool {
        if under { c.y < 5. } else { c.x < 15. }
    }

    #[test]
    fn the_main_block_is_five_rows_of_one_width() {
        for (mac, under) in [(true, false), (true, true), (false, false), (false, true)] {
            let caps = board(mac, under, false);
            for row in 0..5u8 {
                let mut spans: Vec<(f32, f32)> = caps
                    .iter()
                    .filter(|c| main(c, under) && c.y.floor() == f32::from(row))
                    .map(|c| (c.x, c.x + c.w))
                    .collect();
                spans.sort_by(|a, b| a.0.total_cmp(&b.0));
                spans.dedup(); // ↑ and ↓ share one width
                // end to end from 0 to 15, no gap and no overlap
                let end = spans.iter().fold(0., |at, &(from, to)| {
                    assert_eq!(from, at, "mac {mac}, row {row}");
                    to
                });
                assert_eq!(end, 15., "mac {mac}, row {row}");
            }
        }
    }

    #[test]
    fn every_bindable_key_is_on_the_board_once_and_no_cap_covers_another() {
        let named = "Space Enter Backspace Delete Insert Home End PageUp PageDown Up Down Left Right";
        let typed = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789`-=[]\\;',./";
        for (mac, under, f_keys) in [(true, false, false), (false, true, false), (false, false, true)] {
            let caps = board(mac, under, f_keys);
            let count = |key: &str| caps.iter().filter(|c| c.key == key).count();
            for key in named
                .split(' ')
                .map(str::to_owned)
                .chain(typed.chars().map(String::from))
            {
                assert_eq!(count(&key), 1, "{key}, mac {mac}");
            }
            assert_eq!(count("F5"), usize::from(f_keys));
            for (i, a) in caps.iter().enumerate() {
                for b in &caps[i + 1..] {
                    let apart = a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;
                    assert!(apart, "{} covers {}", a.label, b.label);
                }
            }
        }
    }

    #[test]
    fn home_and_del_are_never_in_the_main_block() {
        for (mac, under) in [(true, false), (true, true), (false, false), (false, true)] {
            let caps = board(mac, under, false);
            for key in ["Home", "Delete"] {
                let c = caps.iter().find(|c| c.key == key).unwrap();
                assert!(!main(c, under), "{key}, mac {mac}, under {under}");
            }
        }
    }

    #[test]
    fn the_arrow_keys_walk_the_board_where_the_keys_are() {
        let caps = board(true, false, false);
        let at = |label: &str| caps.iter().position(|c| c.label == label).unwrap();
        let go = |from: &str, arrow: &str| caps[step(&caps, at(from), arrow)].label;
        assert_eq!(caps[15].label, "Q"); // where the cursor starts
        assert_eq!([go("Q", "up"), go("Q", "down"), go("Q", "left")], ["1", "A", "tab"]);
        assert_eq!(
            [go("↓", "up"), go("↑", "down"), go("↑", "left"), go("←", "right")],
            ["↑", "↓", "←", "↓"]
        );
        assert_eq!(
            [go("delete", "right"), go("Ins", "left"), go("Ins", "down")],
            ["Ins", "delete", "Del"]
        );
        assert_eq!(go("Ins", "up"), "Ins"); // nothing there
    }
}
