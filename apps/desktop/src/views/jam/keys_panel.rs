//! The key map (#1445): a picture of the keyboard with the room's keys lit, the list of them with what the mouse does,
//! and changing them. Everything shown comes from `keymap`'s table. Letters are placed as on a US keyboard.
use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, Modifiers, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, Window, canvas,
    div, prelude::FluentBuilder as _, rgb,
};

use super::keymap::{self, DEFS, Do, FIXED, Group, MAC};
use super::{CYCLE, GREEN, JamView, alpha, u, un};
use crate::palette::pal;
use crate::widgets::TextInput;
use crate::widgets::a11y::focus_ring;
use crate::widgets::button::{icon_btn, pick, quiet, small};
use crate::widgets::keybind::{self, Capture, Pressed};
use crate::widgets::segmented::segment;

/// A change waiting for "Use it".
#[derive(Clone)]
enum Change {
    Set(Do, String),
    Reset(Do),
}

/// The open key map.
pub(super) struct KeysUi {
    back: Option<FocusHandle>,
    focus: FocusHandle,
    /// The computer whose keys are shown.
    mac: bool,
    /// The modifiers held, and those switched on by a click.
    held: Modifiers,
    pinned: Modifiers,
    /// The picture's cursor: row, key.
    at: (usize, usize),
    search: Entity<TextInput>,
    waiting: Option<(Do, Capture)>,
    ask: Option<(Change, String)>,
    note: String,
    /// The panel's size as last painted, in design pixels.
    size: Rc<Cell<(f32, f32)>>,
}

/// One key cap: what's printed on it, the accelerator's name for it (none: a modifier or a fixed key), its width.
type Cap = (&'static str, &'static str, f32);

const UNIT: f32 = 40.;
/// Fifteen key widths.
const PICTURE: f32 = 15. * UNIT;

fn rows(mac: bool) -> [Vec<Cap>; 5] {
    let keys = |s: &'static str| -> Vec<Cap> { s.split_whitespace().map(|k| (k, k, 1.)).collect() };
    let mut digits = keys("` 1 2 3 4 5 6 7 8 9 0 - =");
    digits.push(("⌫", "Backspace", 2.));
    let mut top = vec![("Tab", "", 1.5)];
    top.extend(keys("Q W E R T Y U I O P [ ]"));
    top.push(("\\", "\\", 1.5));
    let mut home = vec![("Caps", "", 1.75)];
    home.extend(keys("A S D F G H J K L ; '"));
    home.push(("Enter", "Enter", 2.25));
    let mut low = vec![("Shift", "", 2.25)];
    low.extend(keys("Z X C V B N M , . /"));
    low.push(("Shift", "", 2.75));
    let mods: [Cap; 3] = if mac {
        [("⌃", "", 1.), ("⌥", "", 1.), ("⌘", "", 1.25)]
    } else {
        [("Ctrl", "", 1.25), ("Win", "", 1.), ("Alt", "", 1.)]
    };
    let mut bottom = mods.to_vec();
    bottom.extend([
        ("Space", "Space", 5.75),
        ("Home", "Home", 1.),
        ("Del", "Delete", 1.),
        ("←", "Left", 1.),
        ("↑", "Up", 1.),
        ("↓", "Down", 1.),
        ("→", "Right", 1.),
    ]);
    [digits, top, home, low, bottom]
}

/// What `key` types with Shift on a US keyboard, when that is another character.
fn shifted(key: &str) -> Option<&'static str> {
    const PAIRS: &str = "`~1!2@3#4$5%6^7&8*9(0)-_=+[{]}\\|;:'\",<.>/?";
    let mut c = key.chars();
    let (Some(k), None) = (c.next(), c.next()) else {
        return None;
    };
    let chars: Vec<(usize, char)> = PAIRS.char_indices().collect();
    let i = chars.chunks(2).position(|p| p[0].1 == k)?;
    let at = chars[2 * i + 1].0;
    Some(&PAIRS[at..=at])
}

/// The accelerator `key` makes with `m` held.
fn accel(key: &str, m: Modifiers, mac: bool) -> String {
    let typed = shifted(key).filter(|_| m.shift);
    let mut out = String::new();
    for (on, name) in [
        (if mac { m.platform } else { m.control }, "CommandOrControl"),
        (mac && m.control, "Control"),
        (m.alt, "Alt"),
        (m.shift && typed.is_none(), "Shift"),
    ] {
        if on {
            out.push_str(name);
            out.push('+');
        }
    }
    match typed.unwrap_or(key) {
        "+" => out.push_str("Plus"),
        k => out.push_str(k),
    }
    out
}

fn color(g: Group) -> u32 {
    match g {
        Group::Play => GREEN,
        Group::Move => 0x0038_bdf8,
        Group::Edit => 0x00ff_9f43,
        Group::View => 0x00b6_9bff,
        Group::Notes => CYCLE,
    }
}

impl JamView {
    /// Opens the key map with the keys on it, or closes it (the toolbar's button, `?`, the ⋯ menu).
    pub(crate) fn toggle_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.keys_ui.is_some() {
            self.close_keys(window, cx);
        } else {
            self.open_keys(window, cx);
        }
    }

    pub(crate) fn open_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.keys_ui.is_some() {
            return;
        }
        let me = cx.weak_entity();
        let search = cx.new(|cx| {
            TextInput::new("Search the keys", "Search", cx).on_change(move |_, _, cx| {
                let me = me.clone();
                cx.defer(move |cx| {
                    me.update(cx, |_, cx| cx.notify()).ok();
                });
            })
        });
        let focus = cx.focus_handle().tab_stop(true);
        let back = window.focused(cx);
        window.focus(&focus, cx);
        self.keys_ui = Some(KeysUi {
            back,
            focus,
            mac: MAC,
            held: Modifiers::default(),
            pinned: Modifiers::default(),
            at: (1, 1),
            search,
            waiting: None,
            ask: None,
            note: String::new(),
            size: Rc::default(),
        });
        cx.notify();
    }

    fn close_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ui) = self.keys_ui.take() {
            window.focus(ui.back.as_ref().unwrap_or(&self.focus), cx);
            cx.notify();
        }
    }

    /// Back on the map itself: the button that was pressed may be gone with its question.
    fn keys_refocus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ui) = &self.keys_ui {
            window.focus(&ui.focus, cx);
        }
    }

    /// Escape: the question first, then the map. Whether the map was open.
    pub(super) fn keys_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match &mut self.keys_ui {
            Some(ui) if ui.ask.is_some() => ui.ask = None,
            Some(_) => self.close_keys(window, cx),
            None => return false,
        }
        cx.notify();
        true
    }

    /// `d` waits for its new key: nothing else acts on a press until it has one.
    pub(super) fn keys_wait(&mut self, d: Do, window: &Window, cx: &mut Context<Self>) {
        let me = cx.weak_entity();
        let capture = keybind::capture(window, cx, move |p, _, cx| {
            me.update(cx, |s, cx| s.keys_pressed(p, cx)).ok();
        });
        if let Some(ui) = &mut self.keys_ui {
            ui.waiting = Some((d, capture));
            ui.ask = None;
            ui.note.clear();
        }
        cx.notify();
    }

    fn keys_pressed(&mut self, p: Pressed, cx: &mut Context<Self>) {
        let Some(ui) = &mut self.keys_ui else { return };
        let Some(&(d, _)) = ui.waiting.as_ref() else { return };
        let acc = match p {
            Pressed::Unusable => {
                ui.note = "That key can't be used: letters, numbers, punctuation and named keys can.".into();
                return cx.notify();
            }
            Pressed::Cancel => None,
            Pressed::Key(acc) => Some(acc),
        };
        ui.waiting = None;
        if let Some(acc) = acc {
            let shown = keymap::shown(&acc, MAC);
            if let Some(why) = keymap::reserved(&acc, MAC) {
                ui.note = format!("{shown} can't be used: {why}.");
            } else if let Some(what) = keymap::app_user(cx, &acc) {
                ui.note =
                    format!("{shown} is your {what} hotkey for the whole app. Change it in Keyboard shortcuts first.");
            } else {
                let words = DEFS[d as usize].words;
                let mut ask = String::new();
                let others: Vec<&str> = keymap::users(cx, &acc).into_iter().filter(|w| *w != words).collect();
                if !others.is_empty() {
                    ask = format!("{shown} is “{}”. Use it for “{words}” instead?", others.join("”, “"));
                } else if let Some(app) = keymap::shadows(&acc) {
                    ask = format!("{shown} is “{app}” in the app. In a song it would do “{words}” instead. Use it?");
                }
                if ask.is_empty() {
                    let said = keymap::assign(cx, d, &acc);
                    ui.note = said;
                } else {
                    ui.ask = Some((Change::Set(d, acc), ask));
                }
            }
        }
        cx.notify();
    }

    fn keys_reset(&mut self, d: Do, cx: &mut Context<Self>) {
        let mine = DEFS[d as usize].words;
        let back = keymap::defaults(d, MAC);
        let mut others: Vec<&str> = back
            .iter()
            .flat_map(|k| keymap::users(cx, k))
            .filter(|w| *w != mine)
            .collect();
        others.dedup();
        let Some(ui) = &mut self.keys_ui else { return };
        (ui.waiting, ui.ask) = (None, None);
        ui.note.clear();
        if others.is_empty() {
            ui.note = keymap::reset(cx, d);
        } else {
            let ask = format!(
                "{} is now “{}”. Give it back to “{mine}”?",
                keymap::text(&back, MAC),
                others.join("”, “")
            );
            ui.ask = Some((Change::Reset(d), ask));
        }
        cx.notify();
    }

    fn keys_move(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ui) = &mut self.keys_ui else { return };
        if !ui.focus.is_focused(window) {
            return;
        }
        let rows = rows(ui.mac);
        let (r, c) = ui.at;
        // the key under the middle of the one we leave
        let mid = |row: &[Cap], i: usize| row[..i].iter().map(|k| k.2).sum::<f32>() + row[i].2 / 2.;
        let under = |row: &[Cap], x: f32| {
            (0..row.len())
                .min_by(|a, b| (mid(row, *a) - x).abs().total_cmp(&(mid(row, *b) - x).abs()))
                .unwrap_or(0)
        };
        ui.at = match e.keystroke.key.as_str() {
            "left" => (r, c.saturating_sub(1)),
            "right" => (r, (c + 1).min(rows[r].len() - 1)),
            "up" if r > 0 => (r - 1, under(&rows[r - 1], mid(&rows[r], c))),
            "down" if r + 1 < rows.len() => (r + 1, under(&rows[r + 1], mid(&rows[r], c))),
            "up" | "down" => (r, c),
            "enter" => {
                let at = ui.at;
                self.keys_cap(at, window, cx);
                cx.stop_propagation();
                return;
            }
            _ => return,
        };
        cx.stop_propagation();
        cx.notify();
    }

    /// A cap was chosen: a modifier switches, a lit key waits for the action's new key.
    fn keys_cap(&mut self, (r, c): (usize, usize), window: &Window, cx: &mut Context<Self>) {
        let Some(ui) = &mut self.keys_ui else { return };
        ui.at = (r, c);
        let (label, key, _) = rows(ui.mac)[r][c];
        match label {
            "Shift" => ui.pinned.shift = !ui.pinned.shift,
            "⌘" => ui.pinned.platform = !ui.pinned.platform,
            "⌃" | "Ctrl" => ui.pinned.control = !ui.pinned.control,
            "⌥" | "Alt" => ui.pinned.alt = !ui.pinned.alt,
            _ if !key.is_empty() && ui.mac == MAC => {
                let acc = accel(key, ui.shown_mods(), MAC);
                let on = keymap::now(cx).iter().position(|k| k.contains(&acc));
                match on {
                    Some(i) => return self.keys_wait(DEFS[i].act, window, cx),
                    None => {
                        ui.note = format!(
                            "Nothing is on {}. Pick an action in the list to put it there.",
                            keymap::shown(&acc, MAC)
                        );
                    }
                }
            }
            _ => {}
        }
        cx.notify();
    }

    #[allow(clippy::too_many_lines)] // one layout, top to bottom
    pub(super) fn render_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ui = self.keys_ui.as_ref()?;
        let (w, h) = ui.size.get();
        // before the first paint: the window's own size
        let (w, h) = if w > 0.0 {
            (w, h)
        } else {
            let v = window.viewport_size();
            (un(v.width), un(v.height))
        };
        let picture = w >= PICTURE + 24. && h >= 430.;
        let beside = picture && w >= PICTURE + 380.;
        let size = ui.size.clone();
        let measure = canvas(
            move |b, window, _| {
                let now = (un(b.size.width), un(b.size.height));
                if size.replace(now) != now {
                    window.request_animation_frame();
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full();
        let (mac, waiting) = (ui.mac, ui.waiting.is_some());
        let head = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(u(6.))
            .child(
                div()
                    .flex_1()
                    .text_size(u(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Keys"),
            )
            .children(
                [("jam-keys-mac", "Mac", true), ("jam-keys-win", "Windows", false)].map(|(id, label, m)| {
                    segment(
                        id,
                        label,
                        mac == m,
                        cx.listener(move |s, _, _, cx| {
                            if let Some(ui) = &mut s.keys_ui {
                                ui.mac = m;
                                ui.pinned = Modifiers::default();
                                (ui.waiting, ui.ask) = (None, None);
                                ui.note.clear();
                            }
                            cx.notify();
                        }),
                    )
                }),
            )
            .when(mac == MAC, |d| {
                d.child(
                    small(quiet("jam-keys-reset-all", "Reset all")).on_click(cx.listener(|s, _, _, cx| {
                        let said = keymap::reset_all(cx);
                        if let Some(ui) = &mut s.keys_ui {
                            (ui.waiting, ui.ask) = (None, None);
                            ui.note = if said.is_empty() {
                                "Every key is back as it came.".into()
                            } else {
                                said
                            };
                        }
                        cx.notify();
                    })),
                )
            })
            .child(
                icon_btn("jam-keys-close", "x", "Close the key map", None)
                    .on_click(cx.listener(|s, _, w, cx| s.close_keys(w, cx))),
            );
        let ask = ui.ask.clone().map(|(change, text)| {
            let (yes, no) = (cx.weak_entity(), cx.weak_entity());
            keybind::ask(
                text,
                move |window, cx| {
                    let change = change.clone();
                    yes.update(cx, |s, cx| {
                        s.keys_refocus(window, cx);
                        let said = match change {
                            Change::Set(d, acc) => keymap::assign(cx, d, &acc),
                            Change::Reset(d) => keymap::reset(cx, d),
                        };
                        if let Some(ui) = &mut s.keys_ui {
                            (ui.ask, ui.note) = (None, said);
                        }
                        cx.notify();
                    })
                    .ok();
                },
                move |window, cx| {
                    no.update(cx, |s, cx| {
                        s.keys_refocus(window, cx);
                        if let Some(ui) = &mut s.keys_ui {
                            ui.ask = None;
                        }
                        cx.notify();
                    })
                    .ok();
                },
            )
        });
        let note = (!ui.note.is_empty()).then(|| {
            div()
                .id("jam-keys-note")
                .role(Role::Status)
                .aria_label(SharedString::from(ui.note.clone()))
                .flex_none()
                .text_color(rgb(pal().error))
                .child(ui.note.clone())
        });
        let map = picture.then(|| self.keys_picture(beside, cx)).flatten();
        let list = self.keys_list(cx);
        let ui = self.keys_ui.as_ref()?;
        let body = div()
            .flex()
            .flex_1()
            .min_h(u(0.))
            .gap(u(12.))
            .map(|d| if beside { d.flex_row() } else { d.flex_col() })
            .children(map)
            .child(list);
        Some(
            div()
                .id("jam-key-map")
                .role(Role::Dialog)
                .aria_label("Keys")
                .key_context("KeyMap")
                // without the picture the panel itself holds the focus
                .when(!picture, |d| d.track_focus(&ui.focus))
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .flex_col()
                .items_center()
                .p(u(12.))
                .bg(rgb(pal().panel))
                .text_color(rgb(pal().text))
                .text_size(u(13.))
                .on_key_down(cx.listener(Self::keys_move))
                .on_modifiers_changed(cx.listener(|s, e: &gpui::ModifiersChangedEvent, _, cx| {
                    if let Some(ui) = &mut s.keys_ui {
                        ui.held = e.modifiers;
                        cx.notify();
                    }
                }))
                .child(measure)
                // a list as wide as a wide window puts a key far from its words
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h(u(0.))
                        .w_full()
                        .max_w(u(if beside { PICTURE + 500. } else { PICTURE }))
                        .gap(u(8.))
                        .child(head)
                        .children(ask)
                        .children(note)
                        .when(waiting, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .text_color(rgb(pal().muted))
                                    .child("Press the new key or combination. Escape cancels."),
                            )
                        })
                        .child(body),
                )
                .into_any_element(),
        )
    }

    /// The keyboard, with the switches for its modifiers and what the key under the cursor does.
    #[allow(clippy::too_many_lines)] // one layout, top to bottom
    fn keys_picture(&self, beside: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ui = self.keys_ui.as_ref()?;
        let (mac, mods) = (ui.mac, ui.shown_mods());
        // the other computer's keys are its defaults, to look at only
        let keys: Vec<Vec<String>> = if mac == MAC {
            keymap::now(cx)
        } else {
            DEFS.iter().map(|d| keymap::defaults(d.act, mac)).collect()
        };
        let of = |acc: &str| keys.iter().position(|k| k.iter().any(|k| k == acc));
        let mut info = String::new();
        let board = rows(mac).into_iter().enumerate().map(|(r, row)| {
            div()
                .flex()
                .children(row.into_iter().enumerate().map(|(c, (label, key, width))| {
                    let held = match label {
                        "Shift" => mods.shift,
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
                    let fixed = matches!(label, "Tab");
                    let words = match (&acc, def) {
                        (Some(a), Some((d, _))) => {
                            format!("{}: {} · {}", keymap::shown(a, mac), d.words, d.group.words())
                        }
                        (Some(a), None) => format!("{}: nothing", keymap::shown(a, mac)),
                        (None, _) if fixed => "Tab: next control (can't be changed)".to_owned(),
                        (None, _) => format!("{label}: hold or click to see what the keys do with it"),
                    };
                    let cursor = ui.at == (r, c);
                    if cursor {
                        info.clone_from(&words);
                    }
                    let lit = def.map(|(d, _)| color(d.group));
                    let cap = div()
                        .id(("jam-cap", r * 100 + c))
                        .role(Role::Button)
                        .aria_label(SharedString::from(words))
                        .flex_none()
                        .w(u(width * UNIT))
                        .h(u(UNIT))
                        .p(u(1.))
                        .on_hover(cx.listener(move |s, over: &bool, _, cx| {
                            if let Some(ui) = &mut s.keys_ui
                                && *over
                            {
                                ui.at = (r, c);
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |s, _, w, cx| s.keys_cap((r, c), w, cx)));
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
                            .children(def.map(|(d, _)| {
                                div()
                                    .text_size(u(9.))
                                    .line_height(u(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .whitespace_nowrap()
                                    .child(d.short)
                            })),
                    )
                }))
        });
        let board: Vec<gpui::Div> = board.collect();
        let board = focus_ring(div().id("jam-keyboard"))
            .p(u(3.)) // the focus ring clear of the keys
            .m(u(-3.))
            .role(Role::Group)
            .aria_label(SharedString::from(format!("Keyboard, arrows move over it. {info}")))
            .track_focus(&ui.focus)
            .flex()
            .flex_col()
            .flex_none()
            .w(u(PICTURE + 6.))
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
                .w(u(PICTURE))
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

    #[allow(clippy::too_many_lines)] // one layout, top to bottom
    fn keys_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(ui) = &self.keys_ui else {
            return div().into_any_element();
        };
        let mac = ui.mac;
        let q = ui.search.read(cx).text().trim().to_lowercase();
        let found = |words: &str, keys: &str| {
            q.is_empty() || words.to_lowercase().contains(&q) || keys.to_lowercase().contains(&q)
        };
        let keys: Vec<Vec<String>> = if mac == MAC {
            keymap::now(cx)
        } else {
            DEFS.iter().map(|d| keymap::defaults(d.act, mac)).collect()
        };
        let heading = |words: &'static str, c: Option<u32>| {
            div()
                .flex()
                .items_center()
                .gap(u(6.))
                .pt(u(8.))
                .font_weight(FontWeight::BOLD)
                .children(c.map(|c| div().size(u(8.)).rounded_full().bg(rgb(c))))
                .child(words)
        };
        let row = || div().flex().flex_none().items_center().gap(u(6.)).min_h(u(26.));
        let words = |w: &'static str| div().flex_1().min_w(u(0.)).line_height(u(16.)).child(w);
        let mut out: Vec<AnyElement> = Vec::new();
        for g in Group::ALL {
            let mut of_group = Vec::new();
            for (d, k) in DEFS.iter().zip(&keys).filter(|(d, _)| d.group == g) {
                let text = keymap::text(k, mac);
                if !found(d.words, &text) {
                    continue;
                }
                let text = if text.is_empty() { "No key".to_owned() } else { text };
                let changed = mac == MAC && keymap::changed(&keys, d.act);
                let waiting = ui.waiting.as_ref().is_some_and(|w| w.0 == d.act);
                let act = d.act;
                let key: AnyElement = if mac == MAC {
                    keybind::key_button(("jam-key", act as usize), d.words, &text, waiting)
                        .flex_none()
                        .on_click(cx.listener(move |s, _, w, cx| s.keys_wait(act, w, cx)))
                        .into_any_element()
                } else {
                    div()
                        .flex_none()
                        .text_color(rgb(pal().muted))
                        .child(text)
                        .into_any_element()
                };
                of_group.push(
                    row()
                        .child(words(d.words))
                        .when(changed, |r| {
                            r.child(
                                div()
                                    .flex_none()
                                    .text_size(u(11.))
                                    .text_color(rgb(pal().accent))
                                    .child("changed"),
                            )
                            .child(
                                small(quiet(("jam-key-reset", act as usize), "Reset"))
                                    .aria_label(SharedString::from(format!("Reset {}", d.words)))
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        s.keys_refocus(w, cx);
                                        s.keys_reset(act, cx);
                                    })),
                            )
                        })
                        .child(key)
                        .into_any_element(),
                );
            }
            if !of_group.is_empty() {
                out.push(heading(g.words(), Some(color(g))).into_any_element());
                out.append(&mut of_group);
            }
        }
        let fixed: Vec<AnyElement> = FIXED
            .iter()
            .filter_map(|(what, m, w)| {
                let keys = if mac { *m } else { *w };
                found(what, keys).then(|| {
                    row()
                        .child(words(what))
                        .child(div().flex_none().text_color(rgb(pal().muted)).child(keys))
                        .into_any_element()
                })
            })
            .collect();
        if !fixed.is_empty() {
            out.push(heading("Mouse and fixed keys", None).into_any_element());
            out.push(
                div()
                    .text_size(u(11.))
                    .text_color(rgb(pal().muted))
                    .child("These stay as they are: the system, the app or the mouse owns them.")
                    .into_any_element(),
            );
            out.extend(fixed);
        }
        if out.is_empty() {
            out.push(div().child("No key matches.").into_any_element());
        }
        let list = div()
            .id("jam-key-list")
            .role(Role::List)
            .aria_label("Keys by group")
            .accessibility_id(crate::widgets::SCROLLS)
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .pr(u(14.))
            .children(out);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(u(0.))
            .min_h(u(0.))
            .gap(u(4.))
            .child(div().flex_none().child(ui.search.clone()))
            .child(
                div()
                    .flex_1()
                    .min_h(u(0.))
                    .child(crate::widgets::scroll("jam-key-bar", list)),
            )
            .into_any_element()
    }
}

impl KeysUi {
    fn shown_mods(&self) -> Modifiers {
        let (a, b) = (self.held, self.pinned);
        Modifiers {
            control: a.control || b.control,
            alt: a.alt || b.alt,
            shift: a.shift || b.shift,
            platform: a.platform || b.platform,
            function: false,
        }
    }
}
