//! Keyboard: the quick switcher (Ctrl/⌘ + K), Alt + ↑ ↓ through the channels, and the Keyboard shortcuts dialog
//! (Ctrl/⌘ + /) where the global hotkeys and push-to-talk are set. Today's `renderer/shortcuts.ts`.
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyBinding,
    KeyDownEvent, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, Window, div, px, rgb,
};

use super::{ERROR, PANEL, Shell};
use crate::keys::{HOTKEYS, Mods, chord_of, combo_text, rank, step_channel};
use crate::widgets::{TextInput, list_picking};

#[allow(missing_docs)] // the macro writes the types
mod acts {
    gpui::actions!(
        shortcuts,
        [
            OpenSwitcher,
            OpenShortcuts,
            CloseDialog,
            SwitcherNext,
            SwitcherPrev,
            ChannelPrev,
            ChannelNext,
            UnreadPrev,
            UnreadNext,
            CancelRecord
        ]
    );
}
pub use acts::*;

const MAC: bool = cfg!(target_os = "macos");
const SWITCH: &str = if MAC { "cmd-k" } else { "ctrl-k" };
const HELP: &str = if MAC { "cmd-/" } else { "ctrl-/" };

/// Binds the keyboard shortcuts; call once at start-up.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(SWITCH, OpenSwitcher, None),
        KeyBinding::new(HELP, OpenShortcuts, None),
        KeyBinding::new("alt-up", ChannelPrev, None),
        KeyBinding::new("alt-down", ChannelNext, None),
        KeyBinding::new("alt-shift-up", UnreadPrev, None),
        KeyBinding::new("alt-shift-down", UnreadNext, None),
        KeyBinding::new("escape", CloseDialog, Some("Dialog")),
        KeyBinding::new("down", SwitcherNext, Some("Switcher")),
        KeyBinding::new("up", SwitcherPrev, Some("Switcher")),
        // while a key button waits for keys, Tab and Escape cancel it (they would otherwise move focus or close)
        KeyBinding::new("tab", CancelRecord, Some("Recording")),
        KeyBinding::new("escape", CancelRecord, Some("Recording")),
    ]);
}

/// A place the switcher can go.
#[derive(Clone)]
enum Place {
    Channel(usize),
    Room(usize),
}

struct Found {
    label: String,
    kind: &'static str,
    place: Place,
}

/// The open quick switcher.
pub(super) struct Switcher {
    input: Entity<TextInput>,
    pick: usize,
}

/// What a key button in the shortcuts dialog is waiting to set.
#[derive(Clone, PartialEq, Eq)]
enum Recording {
    Global(&'static str),
    Ptt,
}

/// The open Keyboard shortcuts dialog.
pub(super) struct Shortcuts {
    recording: Option<Recording>,
    status: String,
}

/// Dialog bookkeeping: where focus returns, and what gets it when the dialog opens.
pub(super) struct DialogFocus {
    restore: Option<FocusHandle>,
    first: FocusHandle,
    pending: bool,
}

impl DialogFocus {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            restore: None,
            first: cx.focus_handle().tab_stop(true),
            pending: false,
        }
    }
}

const SHORTCUTS: [(&str, &str); 8] = [
    ("CommandOrControl+K", "Quick switcher: rooms and channels"),
    ("Alt+Up", "Previous channel"),
    ("Alt+Down", "Next channel"),
    ("Alt+Shift+Up", "Previous channel with unread"),
    ("Alt+Shift+Down", "Next channel with unread"),
    ("CommandOrControl+/", "This list"),
    ("Tab", "Next control (Shift + Tab: back)"),
    ("Escape", "Close a dialog"),
];

impl Shell {
    fn open_dialog(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.dialog.restore.is_none() {
            self.dialog.restore = window.focused(cx);
        }
        self.dialog.pending = true;
        cx.notify();
    }

    /// Closes whatever dialog is open and gives focus back to what opened it.
    fn close_dialog(&mut self, cx: &mut Context<Self>) {
        self.switcher = None;
        self.shortcuts = None;
        self.dialog.pending = true; // render puts focus back on `restore`
        cx.notify();
    }

    pub(super) fn dialog_open(&self) -> bool {
        self.switcher.is_some() || self.shortcuts.is_some()
    }

    fn open_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = &self.switcher {
            let input = s.input.clone();
            window.focus(&input.focus_handle(cx), cx);
            return;
        }
        self.shortcuts = None;
        self.open_dialog(window, cx);
        let (t1, t2) = (cx.weak_entity(), cx.weak_entity());
        let input = cx.new(|cx| {
            TextInput::new("Quick switcher", "Where to?", cx)
                .on_change(move |_, _, cx| {
                    let t = t1.clone();
                    cx.defer(move |cx| {
                        t.update(cx, |s, cx| {
                            if let Some(s) = &mut s.switcher {
                                s.pick = 0;
                            }
                            cx.notify();
                        })
                        .ok();
                    });
                })
                .on_submit(move |_, _, cx| {
                    let t = t2.clone();
                    cx.defer(move |cx| {
                        t.update(cx, Self::go_picked).ok();
                    });
                })
        });
        self.switcher = Some(Switcher { input, pick: 0 });
    }

    fn found(&self, cx: &App) -> Vec<Found> {
        let Some(s) = &self.switcher else { return Vec::new() };
        let mut all: Vec<Found> = self
            .chat
            .iter()
            .enumerate()
            .map(|(i, c)| Found {
                label: c.name.clone(),
                kind: "Text channel",
                place: Place::Channel(i),
            })
            .collect();
        all.extend(self.saved.rooms.iter().enumerate().map(|(i, r)| Found {
            label: r.address.clone(),
            kind: "Room",
            place: Place::Room(i),
        }));
        let q = s.input.read(cx).text().to_string();
        let order: Vec<usize> = rank(&q, &all, |f| &f.label)
            .into_iter()
            .map(|f| all.iter().position(|a| std::ptr::eq(a, f)).unwrap_or(0))
            .collect();
        let mut slots: Vec<Option<Found>> = all.into_iter().map(Some).collect();
        order.into_iter().filter_map(|i| slots[i].take()).take(30).collect()
    }

    fn go_picked(&mut self, cx: &mut Context<Self>) {
        let found = self.found(cx);
        let Some(pick) = self.switcher.as_ref().map(|s| s.pick) else {
            return;
        };
        let Some(f) = found.get(pick) else { return };
        let place = f.place.clone();
        self.close_dialog(cx);
        match place {
            Place::Channel(i) => self.go_channel(i, cx),
            Place::Room(i) => {
                if let Some(r) = self.saved.rooms.get(i).cloned() {
                    let name = self.saved.name.clone();
                    self.join(&name, &r.address, &r.password, false, cx);
                }
            }
        }
    }

    pub(super) fn go_channel(&mut self, i: usize, cx: &mut Context<Self>) {
        self.channel = i;
        self.selected_key = None;
        if let Some(n) = self.chat.get(i).map(|c| c.keys.len()).filter(|n| *n > 0) {
            self.scroll.scroll_to_item(n - 1, gpui::ScrollStrategy::Bottom);
        }
        cx.notify();
    }

    /// Alt + ↑ ↓ (and with Shift, the next with unread): not under a dialog, and not while typing in a non-empty box.
    fn step(&mut self, by: isize, unread_only: bool, window: &Window, cx: &mut Context<Self>) {
        let typing = self.message.focus_handle(cx).is_focused(window) && !self.message.read(cx).text().is_empty();
        if self.dialog_open() || typing || !self.entered {
            return;
        }
        let unread: Vec<bool> = self.chat.iter().map(|c| c.unread > 0).collect();
        if let Some(i) = step_channel(&unread, self.channel, by, unread_only) {
            self.go_channel(i, cx);
        }
    }

    fn record(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(sc) = &mut self.shortcuts else { return };
        let Some(rec) = sc.recording.clone() else { return };
        let k = &ev.keystroke;
        let m = Mods {
            ctrl: k.modifiers.control,
            meta: k.modifiers.platform,
            alt: k.modifiers.alt,
            shift: k.modifiers.shift,
        };
        let Some(acc) = chord_of(&k.key, m, MAC) else {
            return; // a modifier alone: wait for the key
        };
        sc.recording = None;
        sc.status.clear();
        match rec {
            Recording::Ptt => self.keys.ptt = Some(acc),
            Recording::Global(action) => {
                if let Err(why) = self.keys.set_global(action, Some(acc))
                    && let Some(sc) = &mut self.shortcuts
                {
                    sc.status = why.into();
                }
            }
        }
        self.save_keys(cx);
    }

    fn save_keys(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = self.keys.save(&self.settings) {
            tracing::warn!("saving the keys: {e}");
        }
        let bad: Vec<String> = self
            .keys
            .status(MAC)
            .into_iter()
            .filter(|(_, why)| !why.is_empty())
            .map(|(a, why)| format!("{}: {why}", HOTKEYS.iter().find(|h| h.0 == a).map_or("", |h| h.1)))
            .collect();
        if let Some(sc) = &mut self.shortcuts
            && sc.status.is_empty()
        {
            sc.status = bad.join(" ");
        }
        cx.notify();
    }

    /// Wires the actions onto the window's root element.
    pub(super) fn on_shortcut_actions(root: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        root.on_action(cx.listener(|s, _: &OpenSwitcher, w, cx| s.open_switcher(w, cx)))
            .on_action(cx.listener(|s, _: &OpenShortcuts, w, cx| {
                s.switcher = None;
                s.shortcuts = Some(Shortcuts {
                    recording: None,
                    status: String::new(),
                });
                s.open_dialog(w, cx);
                s.save_keys(cx);
            }))
            .on_action(cx.listener(|s, _: &CloseDialog, _, cx| s.close_dialog(cx)))
            .on_action(cx.listener(|s, _: &SwitcherNext, _, cx| {
                let n = s.found(cx).len();
                if let Some(sw) = &mut s.switcher {
                    sw.pick = (sw.pick + 1).min(n.saturating_sub(1));
                }
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &SwitcherPrev, _, cx| {
                if let Some(sw) = &mut s.switcher {
                    sw.pick = sw.pick.saturating_sub(1);
                }
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &CancelRecord, _, cx| {
                if let Some(sc) = &mut s.shortcuts {
                    sc.recording = None;
                }
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &ChannelPrev, w, cx| s.step(-1, false, w, cx)))
            .on_action(cx.listener(|s, _: &ChannelNext, w, cx| s.step(1, false, w, cx)))
            .on_action(cx.listener(|s, _: &UnreadPrev, w, cx| s.step(-1, true, w, cx)))
            .on_action(cx.listener(|s, _: &UnreadNext, w, cx| s.step(1, true, w, cx)))
    }

    /// Moves focus into a dialog that just opened, or back to what had it when one closed.
    pub(super) fn settle_dialog_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.dialog.pending {
            return;
        }
        self.dialog.pending = false;
        if let Some(s) = &self.switcher {
            window.focus(&s.input.focus_handle(cx), cx);
        } else if self.shortcuts.is_some() {
            window.focus(&self.dialog.first, cx);
        } else if let Some(h) = self.dialog.restore.take() {
            window.focus(&h, cx);
        }
    }

    /// The dialog over the window, if one is open.
    pub(super) fn render_dialog(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let panel = if self.switcher.is_some() {
            self.render_switcher(cx)?
        } else {
            self.render_shortcuts(cx)?
        };
        let t = cx.weak_entity();
        Some(
            div()
                .id("dialog-backdrop")
                .absolute()
                .size_full()
                .flex()
                .justify_center()
                .pt(px(80.))
                .bg(gpui::rgba(0x0000_0088))
                .on_click(move |_, _, cx| {
                    t.update(cx, Self::close_dialog).ok();
                })
                .child(panel)
                .into_any_element(),
        )
    }

    fn render_switcher(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let found = self.found(cx);
        let labels: Vec<SharedString> = found
            .iter()
            .map(|f| format!("{} — {}", f.label, f.kind).into())
            .collect();
        let s = self.switcher.as_ref()?;
        let (input, pick) = (s.input.clone(), s.pick.min(found.len().saturating_sub(1)));
        let (t1, t2) = (cx.weak_entity(), cx.weak_entity());
        let results = list_picking(
            "switcher-results",
            "Results",
            &labels,
            (!found.is_empty()).then_some(pick),
            move |i, _, cx| {
                t1.update(cx, |s, cx| {
                    if let Some(sw) = &mut s.switcher {
                        sw.pick = i;
                    }
                    cx.notify();
                })
                .ok();
            },
            Some(move |_, _: &mut Window, cx: &mut App| {
                t2.update(cx, Self::go_picked).ok();
            }),
        );
        Some(
            div()
                .id("switcher")
                .role(Role::Dialog)
                .aria_label("Quick switcher")
                .key_context("Dialog Switcher")
                .on_click(|_, _, cx| cx.stop_propagation())
                .w(px(480.))
                .max_h(px(420.))
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .bg(rgb(PANEL))
                .child(input)
                .child(results)
                .into_any_element(),
        )
    }

    #[allow(clippy::needless_pass_by_value)] // the row owns what its click handlers capture
    fn key_row(
        &self,
        id: &'static str,
        label: &str,
        text: String,
        rec: Recording,
        on_clear: Option<Recording>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let recording = self.shortcuts.as_ref().and_then(|s| s.recording.as_ref()) == Some(&rec);
        let shown = if recording {
            "Press keys… (Esc cancels)".to_string()
        } else {
            text.clone()
        };
        let name = if recording {
            format!("{label}: press the new keys, Escape cancels")
        } else {
            format!("{label}: {text}. Change")
        };
        let t = cx.weak_entity();
        let rec2 = rec.clone();
        let set = div()
            .id(id)
            .role(Role::Button)
            .aria_label(name)
            .focusable()
            .tab_stop(true)
            .px_2()
            .bg(rgb(0x0045_475a))
            .child(shown)
            .on_click(move |_, w, cx| {
                t.update(cx, |s, cx| {
                    if let Some(sc) = &mut s.shortcuts {
                        sc.recording = Some(rec2.clone());
                    }
                    cx.notify();
                })
                .ok();
                let _ = w;
            });
        let mut row = div()
            .flex()
            .gap_2()
            .child(div().w(px(160.)).child(label.to_string()))
            .child(set);
        if let Some(clear) = on_clear {
            let t = cx.weak_entity();
            row = row.child(
                div()
                    .id(SharedString::from(format!("{id}-x")))
                    .role(Role::Button)
                    .aria_label(format!("No key for {label}"))
                    .focusable()
                    .tab_stop(true)
                    .px_2()
                    .child("×")
                    .on_click(move |_, _, cx| {
                        t.update(cx, |s, cx| {
                            match &clear {
                                Recording::Ptt => s.keys.ptt = None,
                                Recording::Global(a) => {
                                    let _ = s.keys.set_global(a, None);
                                }
                            }
                            if let Some(sc) = &mut s.shortcuts {
                                sc.status.clear();
                            }
                            s.save_keys(cx);
                        })
                        .ok();
                    }),
            );
        }
        row
    }

    fn render_shortcuts(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (recording, status) = self
            .shortcuts
            .as_ref()
            .map(|s| (s.recording.is_some(), s.status.clone()))?;
        let t = cx.weak_entity();
        let close = div()
            .id("shortcuts-close")
            .role(Role::Button)
            .aria_label("Close")
            .track_focus(&self.dialog.first)
            .tab_stop(true)
            .px_2()
            .child("×")
            .on_click(move |_, _, cx| {
                t.update(cx, Self::close_dialog).ok();
            });
        let mut body = div()
            .id("shortcuts")
            .role(Role::Dialog)
            .aria_label("Keyboard shortcuts")
            .key_context(if recording { "Dialog Recording" } else { "Dialog" })
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|s, ev: &KeyDownEvent, _, cx| s.record(ev, cx)))
            .w(px(520.))
            .max_h(px(480.))
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .bg(rgb(PANEL))
            .child(div().flex().justify_between().child("Keyboard shortcuts").child(close));
        for (acc, what) in SHORTCUTS {
            body = body.child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().w(px(160.)).child(combo_text(Some(acc), MAC)))
                    .child(what),
            );
        }
        body = body.child("Global hotkeys (work in every app; none until you set one)");
        let status_of = self.keys.status(MAC);
        for (action, label) in HOTKEYS {
            let acc = self.keys.global.get(action).map(String::as_str);
            let clear = acc.map(|_| Recording::Global(action));
            let mut row = self.key_row(
                action,
                label,
                combo_text(acc, MAC),
                Recording::Global(action),
                clear,
                cx,
            );
            if let Some(why) = status_of.get(action).filter(|w| !w.is_empty()) {
                row = row.child(div().text_color(rgb(ERROR)).child(*why));
            }
            body = body.child(row);
        }
        let ptt = self.keys.ptt.as_deref();
        let text = ptt.map_or_else(|| "Set key".to_string(), |a| combo_text(Some(a), MAC));
        body = body.child(self.key_row(
            "ptt",
            "Hold to talk",
            text,
            Recording::Ptt,
            ptt.map(|_| Recording::Ptt),
            cx,
        ));
        // shortcut: the MIDI pedal's rows wait for pf-capture's MIDI input (#985); keys.rs already has the message logic.
        body = body.child("MIDI pedal: needs MIDI input, which isn't in the app yet.");
        if !status.is_empty() {
            body = body.child(
                div()
                    .id("shortcuts-status")
                    .role(Role::Status)
                    .text_color(rgb(ERROR))
                    .child(status),
            );
        }
        Some(body.into_any_element())
    }
}
