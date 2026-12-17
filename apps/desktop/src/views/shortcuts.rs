//! Keyboard: the quick switcher (Ctrl/⌘ + K), Alt + ↑ ↓ through the channels, and the Keyboard shortcuts dialog
//! (Ctrl/⌘ + /) where the global hotkeys and push-to-talk are set. Today's `renderer/shortcuts.ts`.
use gpui::{
    App, AppContext as _, Context, Entity, Focusable, InteractiveElement, IntoElement, KeyBinding, KeyDownEvent,
    ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _,
    rgb,
};

use super::{Shell, pal};
use crate::keys::{
    HOTKEYS, Mods, Ptt, Talker, chord_of, combo_text, ptt_ignored_while_typing, ptt_released, rank, step_channel,
};
use crate::platform::hotkeys::{HotEvent, Hotkeys};
use crate::widgets::TextInput;

#[allow(missing_docs)] // the macro writes the types
mod acts {
    gpui::actions!(
        shortcuts,
        [
            OpenSwitcher,
            OpenShortcuts,
            OpenSettings,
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
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-,", OpenSettings, None),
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

/// The global hotkeys' thread and what it said, and push-to-talk (held while its key is down).
#[derive(Default)]
pub(super) struct Hot {
    keys: Option<Hotkeys>,
    /// Actions whose key another app has.
    taken: std::collections::BTreeSet<String>,
    ptt: Ptt,
    #[allow(dead_code)] // held so its observer lives
    blur: Option<gpui::Subscription>,
}

/// A place the switcher can go.
#[derive(Clone)]
enum Place {
    Channel(usize),
    Room(usize),
    /// A voice channel, by name: Enter joins it.
    Voice(String),
    /// Someone here: Enter opens the conversation.
    Person(pf_proto::MemberId),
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

const SHORTCUTS: [(&str, &str); 8] = [
    (
        "CommandOrControl+K",
        "Quick switcher: channels, voice, people and rooms",
    ),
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
        self.dialog.opening(window, cx);
        cx.notify();
    }

    /// Closes whatever dialog is open and gives focus back to what opened it.
    fn close_dialog(&mut self, cx: &mut Context<Self>) {
        self.switcher = None;
        self.shortcuts = None;
        self.dialog.closing();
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
            .channels
            .iter()
            .enumerate()
            .map(|(i, c)| Found {
                label: c.name.clone(),
                kind: "Text channel",
                place: Place::Channel(i),
            })
            .collect();
        all.extend(self.room.voice_channels.iter().map(|c| Found {
            label: pf_core::people::voice_title(c),
            kind: "Voice channel",
            place: Place::Voice(c.clone()),
        }));
        all.extend(
            self.people
                .members
                .iter()
                .filter(|p| !p.is_me && !p.ghost)
                .map(|p| Found {
                    label: p.name.clone(),
                    kind: "Person",
                    place: Place::Person(p.id.clone()),
                }),
        );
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
            Place::Voice(name) => {
                self.voice_ui.show_chat = false;
                self.send_command(pf_core::Command::SetVoice(Some(name)));
                cx.notify();
            }
            Place::Person(id) => self.open_dm(&id, cx),
            Place::Room(i) => {
                if let Some(r) = self.saved.rooms.get(i).cloned() {
                    let name = self.saved.name.clone();
                    self.join(&name, &r.address, &r.password, false, cx);
                }
            }
        }
    }

    pub(super) fn go_channel(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(c) = self.chat.channels.get(i) {
            let said = format!("{}, {} unread", c.name, c.unread);
            self.announcer.say(if c.unread > 0 { &said } else { &c.name });
        }
        self.open_channel(i, cx);
    }

    /// Alt + ↑ ↓ (and with Shift, the next with unread): not under a dialog, and not while typing in a non-empty box.
    fn step(&mut self, by: isize, unread_only: bool, window: &Window, cx: &mut Context<Self>) {
        let typing = self.message.focus_handle(cx).is_focused(window) && !self.message.read(cx).text().is_empty();
        if self.dialog_open() || typing || !self.entered {
            return;
        }
        let unread: Vec<bool> = self.chat.channels.iter().map(|c| c.unread > 0).collect();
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
        self.sync_hotkeys();
        self.show_key_problems();
        cx.notify();
    }

    /// Says in the dialog which keys won't work: macOS's, a clash, another app's.
    fn show_key_problems(&mut self) {
        let mut bad: Vec<(String, &str)> = self
            .keys
            .status(MAC)
            .into_iter()
            .filter(|(_, why)| !why.is_empty())
            .collect();
        for a in &self.hot.taken {
            if self.keys.global.contains_key(a) && !bad.iter().any(|(b, _)| b == a) {
                bad.push((a.clone(), "Another app has this key. Pick another."));
            }
        }
        let text: Vec<String> = bad
            .into_iter()
            .map(|(a, why)| format!("{}: {why}", HOTKEYS.iter().find(|h| h.0 == a).map_or("", |h| h.1)))
            .collect();
        if let Some(sc) = &mut self.shortcuts
            && sc.status.is_empty()
        {
            sc.status = text.join(" ");
        }
    }

    /// Registers the global hotkeys the user set (and the overlay's while it shows) with the OS.
    pub(super) fn sync_hotkeys(&mut self) {
        let Some(hk) = &self.hot.keys else { return };
        let mut binds: Vec<(String, String)> = ["mute", "deafen"]
            .into_iter()
            .filter_map(|a| self.keys.global.get(a).map(|k| (a.to_string(), k.clone())))
            .collect();
        if self.ingame.shows() {
            let k = self
                .keys
                .global
                .get("overlay")
                .map_or(crate::ingame::DEFAULT_HOTKEY, String::as_str);
            binds.push(("overlay".into(), k.into()));
        }
        self.hot.taken.clear();
        hk.set(binds);
    }

    fn hot_event(&mut self, e: HotEvent, cx: &mut Context<Self>) {
        match e {
            HotEvent::Fired(a) => match a.as_str() {
                "mute" => self.toggle_mic(false, cx),
                "deafen" => self.toggle_mic(true, cx),
                "overlay" => self.toggle_live(cx),
                _ => {}
            },
            HotEvent::Taken(actions) => {
                self.hot.taken = actions.into_iter().collect();
                self.show_key_problems();
                cx.notify();
            }
        }
    }

    /// Starts the global hotkeys (none until the user sets one; a test copy registers no OS key) and the overlay's
    /// follow of the shell, and lets push-to-talk go when the window loses the focus. Call once the window exists.
    pub fn attach_keys(shell: &Entity<Self>, window: &mut Window, cx: &mut App) {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let weak = shell.downgrade();
        cx.spawn(async move |cx| {
            while let Some(e) = rx.recv().await {
                if weak.update(cx, |s, cx| s.hot_event(e, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let follow = cx.observe(shell, |shell, cx| shell.update(cx, Self::sync_ingame));
        shell.update(cx, |s, cx| {
            s.hot.keys = Hotkeys::start(tx);
            s.hot.blur = Some(cx.observe_window_activation(window, |s, w, cx| {
                if !w.is_window_active() {
                    s.ptt_release(cx);
                }
            }));
            s.sync_hotkeys();
        });
        follow.detach();
        // the keys go back to the OS as the app quits
        let weak = shell.downgrade();
        cx.on_app_quit(move |cx| {
            weak.update(cx, |s, _| s.hot.keys = None).ok();
            async {}
        })
        .detach();
    }

    pub(super) fn typing(&self, window: &Window, cx: &App) -> bool {
        let Some(f) = window.focused(cx) else { return false };
        let fields = [
            self.message.focus_handle(cx),
            self.name.focus_handle(cx),
            self.address.focus_handle(cx),
            self.password.focus_handle(cx),
        ];
        fields.contains(&f) || self.switcher.as_ref().is_some_and(|s| s.input.focus_handle(cx) == f)
    }

    /// Push-to-talk's key goes down: while muted, the microphone opens until it is let go. Only while the app has the
    /// focus, and a plain key is ignored while typing.
    /// `typing`: a text field has the focus (the main window's or the mixer's).
    pub(crate) fn ptt_down(&mut self, e: &KeyDownEvent, typing: bool) {
        use super::call_model::{my_channel, my_mic};
        let Some(acc) = self.keys.ptt.clone() else { return };
        let k = &e.keystroke;
        let m = Mods {
            ctrl: k.modifiers.control,
            meta: k.modifiers.platform,
            alt: k.modifiers.alt,
            shift: k.modifiers.shift,
        };
        if e.is_held || chord_of(&k.key, m, MAC).as_deref() != Some(&acc) {
            return;
        }
        if typing && ptt_ignored_while_typing(&acc) {
            return;
        }
        if my_channel(&self.people).is_none() {
            return;
        }
        let Some((muted, deafened)) = my_mic(&self.people, &self.voice_ui.feed) else {
            return;
        };
        if self.hot.ptt.down(Talker::Key, muted, deafened, false) {
            self.send_command(pf_core::Command::SetMic { muted: false, deafened });
        }
    }

    pub(crate) fn ptt_up(&mut self, e: &gpui::KeyUpEvent, cx: &mut Context<Self>) {
        let Some(acc) = self.keys.ptt.as_deref() else { return };
        let k = &e.keystroke;
        let m = Mods {
            ctrl: k.modifiers.control,
            meta: k.modifiers.platform,
            alt: k.modifiers.alt,
            shift: k.modifiers.shift,
        };
        if ptt_released(acc, &k.key, m, MAC) {
            self.ptt_release(cx);
        }
    }

    /// Mutes again after a push-to-talk (the key came up, or the window lost the focus).
    pub(crate) fn ptt_release(&mut self, cx: &mut Context<Self>) {
        if self.hot.ptt.up(Talker::Key) {
            let deafened = super::call_model::my_mic(&self.people, &self.voice_ui.feed).is_some_and(|m| m.1);
            self.send_command(pf_core::Command::SetMic { muted: true, deafened });
            cx.notify();
        }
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
            .on_action(
                cx.listener(|s, _: &OpenSettings, _, cx| s.open_settings(crate::settings_nav::Section::Appearance, cx)),
            )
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
        let target = self.switcher.as_ref().map(|s| s.input.focus_handle(cx));
        let open = self.dialog_open();
        self.dialog.settle(window, cx, open, target.as_ref());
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
                .pt(gpui::rems(80. / 16.))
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
        let t1 = cx.weak_entity();
        // today's rows: a hash or link icon, the name in bold, its kind muted at the right
        let results = div()
            .id("switcher-results")
            .role(Role::ListBox)
            .aria_label("Results")
            .flex()
            .flex_col()
            .children(found.iter().enumerate().map(|(i, f)| {
                let (on, t1) = (i == pick, t1.clone());
                let p = pal();
                div()
                    .id(("switcher-row", i))
                    .role(Role::ListBoxOption)
                    .aria_label(labels[i].clone())
                    .aria_position_in_set(i + 1)
                    .aria_size_of_set(found.len())
                    .aria_selected(on)
                    .px_2()
                    .h(gpui::rems(32. / 16.))
                    .gap_2()
                    .flex()
                    .items_center()
                    .rounded(gpui::rems(6. / 16.))
                    .when(on, |d| d.bg(rgb(p.row)))
                    .child(match &f.place {
                        Place::Person(id) => {
                            let who = self.people.members.iter().find(|m| &m.id == id);
                            super::people::avatar(
                                &f.label,
                                who.and_then(|m| m.pic.as_deref()),
                                who.map(|m| pf_core::people::presence_of(m.presence.as_ref())),
                                20.,
                            )
                            .into_any_element()
                        }
                        place => crate::widgets::icon(
                            match place {
                                Place::Room(_) => "link",
                                Place::Voice(_) => "volume-2",
                                _ => "hash",
                            },
                            16.,
                            rgb(p.muted),
                        )
                        .into_any_element(),
                    })
                    .child(
                        div()
                            .flex_1()
                            .font_weight(gpui::FontWeight::BOLD)
                            .child(f.label.clone()),
                    )
                    .child(div().text_color(rgb(p.muted)).child(f.kind))
                    .on_click(move |_, _, cx| {
                        t1.update(cx, |s, cx| {
                            if let Some(sw) = &mut s.switcher {
                                sw.pick = i;
                            }
                            s.go_picked(cx);
                        })
                        .ok();
                    })
            }));
        Some(
            div()
                .id("switcher")
                .role(Role::Dialog)
                .aria_label("Quick switcher")
                .key_context("Dialog Switcher")
                .on_click(|_, _, cx| cx.stop_propagation())
                .w(gpui::rems(480. / 16.))
                .max_h(gpui::rems(420. / 16.))
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded(gpui::rems(12. / 16.))
                .shadow_lg()
                .bg(rgb(pal().panel))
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
            .focus_visible(|s| s.border_2().border_color(rgb(pal().focus)))
            .px_2()
            .bg(rgb(pal().row))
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
            .child(div().w(gpui::rems(160. / 16.)).child(label.to_string()))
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
                    .focus_visible(|s| s.border_2().border_color(rgb(pal().focus)))
                    .px_2()
                    .child(crate::widgets::icon("x", 14., gpui::rgb(super::pal().muted)))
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
            .focus_visible(|s| s.border_2().border_color(rgb(pal().focus)))
            .px_2()
            .child(crate::widgets::icon("x", 14., gpui::rgb(super::pal().muted)))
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
            .w(gpui::rems(520. / 16.))
            .max_h(gpui::rems(480. / 16.))
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .bg(rgb(pal().panel))
            .child(div().flex().justify_between().child("Keyboard shortcuts").child(close));
        for (acc, what) in SHORTCUTS {
            body = body.child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().w(gpui::rems(160. / 16.)).child(combo_text(Some(acc), MAC)))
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
                row = row.child(div().text_color(rgb(pal().error)).child(*why));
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
                    .text_color(rgb(pal().error))
                    .child(status),
            );
        }
        Some(body.into_any_element())
    }
}
