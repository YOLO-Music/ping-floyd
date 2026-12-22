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
use super::keys_board::{Cap, MAIN, UNIT, WIDE, board, step};
use super::{CYCLE, GREEN, JamView, u, un};
use crate::palette::pal;
use crate::widgets::TextInput;
use crate::widgets::button::{icon_btn, quiet, small};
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
    pub(super) focus: FocusHandle,
    /// The computer whose keys are shown.
    pub(super) mac: bool,
    /// The modifiers held, and those switched on by a click.
    held: Modifiers,
    pub(super) pinned: Modifiers,
    /// The picture's cursor: a place in [`board`].
    pub(super) at: usize,
    search: Entity<TextInput>,
    waiting: Option<(Do, Capture)>,
    ask: Option<(Change, String)>,
    note: String,
    /// The panel's size as last painted, in design pixels.
    size: Rc<Cell<(f32, f32)>>,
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
pub(super) fn accel(key: &str, m: Modifiers, mac: bool) -> String {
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

pub(super) fn color(g: Group) -> u32 {
    match g {
        Group::Play => GREEN,
        Group::Move => 0x0038_bdf8,
        Group::Edit => 0x00ff_9f43,
        Group::View => 0x00b6_9bff,
        Group::Notes => CYCLE,
        Group::Roll => 0x00ff_7eb6,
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
            at: 15, // Q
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
        match e.keystroke.key.as_str() {
            k @ ("left" | "right" | "up" | "down") => {
                let to = step(&self.keys_board(cx), self.keys_ui.as_ref().map_or(0, |ui| ui.at), k);
                if let Some(ui) = &mut self.keys_ui {
                    ui.at = to;
                }
            }
            "enter" => {
                let at = ui.at;
                self.keys_cap(at, window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The keys of the computer being shown: yours for this one, the defaults for the other.
    pub(super) fn keys_shown(&self, cx: &Context<Self>) -> Vec<Vec<String>> {
        let mac = self.keys_ui.as_ref().is_some_and(|ui| ui.mac);
        if mac == MAC {
            keymap::now(cx)
        } else {
            DEFS.iter().map(|d| keymap::defaults(d.act, mac)).collect()
        }
    }

    /// The board as it is shown now.
    pub(super) fn keys_board(&self, cx: &Context<Self>) -> Vec<Cap> {
        let Some(ui) = &self.keys_ui else { return Vec::new() };
        // a panel not yet painted is taken as wide
        let under = ui.size.get().0 > 0. && ui.size.get().0 < WIDE + 24.;
        let f_keys = self.keys_shown(cx).iter().flatten().any(|k| {
            let key = k.rsplit('+').next().unwrap_or_default();
            key.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok())
        });
        board(ui.mac, under, f_keys)
    }

    /// A cap was chosen: a modifier switches, a lit key waits for the action's new key.
    pub(super) fn keys_cap(&mut self, at: usize, window: &Window, cx: &mut Context<Self>) {
        let Some(&Cap { label, key, .. }) = self.keys_board(cx).get(at) else {
            return;
        };
        let Some(ui) = &mut self.keys_ui else { return };
        ui.at = at;
        match label {
            "Shift" | "shift" => ui.pinned.shift = !ui.pinned.shift,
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
        let picture = w >= MAIN + 24. && h >= 430.;
        // the block beside the main one if it fits whole, else under it
        let wide = if w >= WIDE + 24. { WIDE } else { MAIN };
        let beside = picture && w >= WIDE + 380.;
        let rows = self.keys_board(cx).iter().map(|c| c.y + c.h).fold(0., f32::max);
        // too short for the list to keep a place of its own under the board: the two scroll as one
        let one_scroll = picture && !beside && h < rows * UNIT + 400.;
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
        let map = picture.then(|| self.keys_picture(wide, beside, cx)).flatten();
        let list = self.keys_list(!one_scroll, cx);
        let ui = self.keys_ui.as_ref()?;
        let body = div()
            .flex()
            .gap(u(12.))
            .map(|d| if beside { d.flex_row() } else { d.flex_col() })
            .children(map)
            .child(list);
        let body = if one_scroll {
            let body = body
                .id("jam-key-body")
                .role(Role::Group)
                .aria_label("The keyboard and the list")
                .accessibility_id(crate::widgets::SCROLLS)
                .size_full()
                .overflow_y_scroll()
                .pl(u(3.)) // the keyboard's focus ring, which a scrolling box would cut off
                .pr(u(14.));
            div()
                .flex_1()
                .min_h(u(0.))
                .child(crate::widgets::scroll("jam-key-body-bar", body))
                .into_any_element()
        } else {
            body.flex_1().min_h(u(0.)).into_any_element()
        };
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
                        .max_w(u(if beside {
                            wide + 500.
                        } else {
                            wide + if one_scroll { 17. } else { 0. }
                        }))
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

    #[allow(clippy::too_many_lines)] // one layout, top to bottom
    fn keys_list(&self, own_scroll: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(ui) = &self.keys_ui else {
            return div().into_any_element();
        };
        let mac = ui.mac;
        let q = ui.search.read(cx).text().trim().to_lowercase();
        let found = |words: &str, keys: &str| {
            q.is_empty() || words.to_lowercase().contains(&q) || keys.to_lowercase().contains(&q)
        };
        let keys = self.keys_shown(cx);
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
            .flex()
            .flex_col()
            .children(out);
        let list = if own_scroll {
            let list = list
                .accessibility_id(crate::widgets::SCROLLS)
                .size_full()
                .overflow_y_scroll()
                .pl(u(3.)) // the keyboard's focus ring, which a scrolling box would cut off
                .pr(u(14.));
            div()
                .flex_1()
                .min_h(u(0.))
                .child(crate::widgets::scroll("jam-key-bar", list))
                .into_any_element()
        } else {
            list.into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .when(own_scroll, |d| d.flex_1().min_h(u(0.)))
            .min_w(u(0.))
            .gap(u(4.))
            .child(div().flex_none().child(ui.search.clone()))
            .child(list)
            .into_any_element()
    }
}

impl KeysUi {
    pub(super) fn shown_mods(&self) -> Modifiers {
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
