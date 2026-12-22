//! Keyboard: the quick switcher (Ctrl/⌘ + K), Alt + ↑ ↓ through the channels, and the Keyboard shortcuts dialog
//! (Ctrl/⌘ + /) where the global hotkeys and push-to-talk are set. Today's `renderer/shortcuts.ts`.
use gpui::{
    App, AppContext as _, Context, Entity, Focusable, InteractiveElement, IntoElement, KeyBinding, KeyDownEvent,
    ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _,
    rgb,
};

use super::jam::keymap;
use super::{Pane, Shell, pal};
use crate::keys::{
    HOTKEYS, Mods, PEDAL, Ptt, Talker, combo_text, midi_action, midi_event, midi_text, ptt_ignored_while_typing,
    ptt_released, rank, step_channel,
};
use crate::platform::hotkeys::{HotEvent, Hotkeys};
use crate::widgets::TextInput;
use crate::widgets::button::{icon_btn, quiet, small};
use crate::widgets::keybind::{self, Capture, Pressed};
use crate::widgets::modal::{card, scrim};
use crate::widgets::picker::{Choice, Content, Face, Picked, Picker, Section};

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
            UnreadNext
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
    ]);
}

/// The global hotkeys' thread and what it said, and push-to-talk (held while its key is down).
#[derive(Default)]
pub(super) struct Hot {
    keys: Option<Hotkeys>,
    /// Actions whose key another app has.
    taken: std::collections::BTreeSet<String>,
    ptt: Ptt,
    /// The open MIDI pedal, its message channel, and the inputs listed when the dialog last looked.
    pedal: Option<pf_midi::Pedal>,
    midi_tx: Option<tokio::sync::mpsc::UnboundedSender<pf_midi::Msg>>,
    devices: Vec<String>,
    /// The input's picker (#1450's), made when the dialog first shows.
    midi_picker: Option<Entity<Picker>>,
    #[allow(dead_code)] // held so its observer lives
    blur: Option<gpui::Subscription>,
}

/// A place the switcher can go.
#[derive(Clone)]
pub(super) enum Place {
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
    /// A pedal message for this action (`mute` or `ptt`).
    Midi(&'static str),
}

/// The MIDI inputs as the picker's rows: None first, then what's plugged in (and the chosen one if it isn't).
fn midi_choices(current: Option<&str>, devices: &[String]) -> Content {
    let row = |key: &str, name: &str, picked: bool| Choice {
        key: key.into(),
        name: name.into(),
        label: name.into(),
        picked,
        ..Choice::default()
    };
    let mut rows = vec![row("", "None", current.is_none())];
    rows.extend(devices.iter().map(|d| row(d, d, current == Some(d))));
    let gone = current.filter(|c| !devices.iter().any(|d| d == c));
    Content {
        face: Face {
            lines: (current.unwrap_or("Choose an input").into(), String::new()),
            label: format!("MIDI input: {}. Change", current.unwrap_or("none")),
            selector: "midi-input".into(),
            warn: gone.map(|_| ("Unplugged".into(), false)),
            ..Face::default()
        },
        title: "MIDI input".into(),
        sections: vec![Section {
            rows,
            ..Section::default()
        }],
        ..Content::default()
    }
}

/// A section's title in the shortcuts list.
fn heading(text: &'static str) -> gpui::Div {
    div().pt_3().font_weight(gpui::FontWeight::SEMIBOLD).child(text)
}

/// The open Keyboard shortcuts dialog.
pub(super) struct Shortcuts {
    recording: Option<Recording>,
    status: String,
    /// Held while a button waits for a key.
    capture: Option<Capture>,
    /// A key something else has: the question before it is taken over.
    taking: Option<(Recording, String, String)>,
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
    pub(super) fn close_dialog(&mut self, cx: &mut Context<Self>) {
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
            label: self.saved.title_at(&r.address), // found by its address too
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
        // a take under way: no reload or voice move mid-take, so it only asks to stop recording first
        if self
            .jam_vm
            .borrow()
            .open
            .as_ref()
            .is_some_and(|o| o.locks.iter().any(|l| l.mine))
        {
            let ask = "Stop recording before leaving the song.";
            self.notice = Some(ask.into());
            self.announcer.say(ask);
            cx.notify();
            return;
        }
        self.go_place(place, cx);
    }

    pub(super) fn go_place(&mut self, place: Place, cx: &mut Context<Self>) {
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
                    self.switch_to(&r.address, cx); // asks first, as the rail does
                }
            }
        }
    }

    pub(super) fn go_channel(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(c) = self.chat.channels.get(i) {
            let said = format!("{}, {} unread", c.name, c.unread);
            self.announcer.say(if c.unread > 0 { &said } else { &c.name });
        }
        self.show_channel(i, cx);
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

    /// A key button was chosen: it waits for the key (or the pedal), Escape or Tab cancels.
    fn start_recording(&mut self, rec: Recording, window: &Window, cx: &mut Context<Self>) {
        let me = cx.weak_entity();
        let capture = keybind::capture(window, cx, move |p, _, cx| {
            me.update(cx, |s, cx| s.recorded(p, cx)).ok();
        });
        if let Some(sc) = &mut self.shortcuts {
            (sc.recording, sc.capture, sc.taking) = (Some(rec), Some(capture), None);
            sc.status.clear();
        }
        cx.notify();
    }

    fn recorded(&mut self, pressed: Pressed, cx: &mut Context<Self>) {
        let Some(sc) = &mut self.shortcuts else { return };
        let Some(rec) = sc.recording.clone() else { return };
        let acc = match pressed {
            Pressed::Key(acc) if !matches!(rec, Recording::Midi(_)) => Some(acc),
            Pressed::Cancel => None,
            // the pedal answers this one; a key with no name: go on waiting
            _ => return,
        };
        (sc.recording, sc.capture) = (None, None);
        let Some(acc) = acc else { return cx.notify() };
        let others = self.others_with(&rec, &acc, cx);
        if others.is_empty() {
            return self.set_key(&rec, acc, cx);
        }
        if let Some(sc) = &mut self.shortcuts {
            let text = format!(
                "{} is {}. Use it here instead?",
                combo_text(Some(&acc), MAC),
                others.join(" and ")
            );
            sc.taking = Some((rec, acc, text));
        }
        cx.notify();
    }

    /// What else has `acc`, in words.
    fn others_with(&self, rec: &Recording, acc: &str, cx: &App) -> Vec<String> {
        let mut out: Vec<String> = HOTKEYS
            .iter()
            .filter(|(a, _)| *rec != Recording::Global(a) && self.keys.global.get(*a).is_some_and(|k| k == acc))
            .map(|(_, label)| (*label).to_owned())
            .collect();
        if *rec != Recording::Ptt && self.keys.ptt.as_deref() == Some(acc) {
            out.push("Hold to talk".into());
        }
        out.extend(
            keymap::users(cx, acc)
                .into_iter()
                .map(|w| format!("{w} in the jam room")),
        );
        out
    }

    /// Sets the key, taking it from whatever hotkey had it. A jam room key stays: the app's wins over it.
    fn set_key(&mut self, rec: &Recording, acc: String, cx: &mut Context<Self>) {
        let before = self.keys.clone();
        self.keys.global.retain(|_, k| *k != acc);
        if self.keys.ptt.as_ref() == Some(&acc) {
            self.keys.ptt = None;
        }
        match rec {
            Recording::Ptt => self.keys.ptt = Some(acc),
            Recording::Midi(_) => {}
            Recording::Global(action) => {
                if let Err(why) = self.keys.set_global(action, Some(acc)) {
                    self.keys = before;
                    if let Some(sc) = &mut self.shortcuts {
                        sc.status = why.into();
                    }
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
        keymap::set_app_keys(cx, &self.keys);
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
        let (mtx, mut mrx) = tokio::sync::mpsc::unbounded_channel();
        let weak = shell.downgrade();
        cx.spawn(async move |cx| {
            while let Some(m) = mrx.recv().await {
                if weak.update(cx, |s, cx| s.midi_msg(&m, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let follow = cx.observe(shell, |shell, cx| shell.update(cx, Self::sync_ingame));
        shell.update(cx, |s, cx| {
            s.hot.keys = Hotkeys::start(tx);
            s.hot.midi_tx = Some(mtx);
            s.sync_midi();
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

    /// Opens (or closes) the pedal the user chose, once the app can hear it.
    fn sync_midi(&mut self) {
        let want = self.keys.midi_device.clone();
        if self.hot.pedal.is_none()
            && let (Some(name), Some(tx)) = (want, self.hot.midi_tx.clone())
        {
            match pf_midi::Pedal::open(&name, move |m| {
                let _ = tx.send(m);
            }) {
                Ok(p) => self.hot.pedal = Some(p),
                Err(e) => self.say_midi(&e),
            }
        } else if self.keys.midi_device.is_none() {
            self.hot.pedal = None;
        }
    }

    /// A MIDI status line for the dialog and the screen reader.
    fn say_midi(&mut self, what: &str) {
        self.announcer.say(what);
        if let Some(sc) = &mut self.shortcuts {
            sc.status = what.into();
        }
    }

    /// A message from the pedal: learn it, or do what it is bound to (Mute toggles, push-to-talk holds).
    fn midi_msg(&mut self, m: &pf_midi::Msg, cx: &mut Context<Self>) {
        let pf_midi::Msg::Data(data) = m else {
            // unplugged: a held talk ends with it
            self.hot.pedal = None;
            self.let_go(Talker::Pedal, cx);
            let name = self.keys.midi_device.clone().unwrap_or_default();
            self.say_midi(&format!("MIDI pedal {name} was unplugged."));
            cx.notify();
            return;
        };
        if let Some(Recording::Midi(action)) = self.shortcuts.as_ref().and_then(|s| s.recording.clone()) {
            if let Some((id, true)) = midi_event(data) {
                self.keys.bind_midi(action, id);
                if let Some(sc) = &mut self.shortcuts {
                    (sc.recording, sc.capture) = (None, None);
                    sc.status.clear();
                }
                self.save_keys(cx);
            }
            return;
        }
        match midi_action(data, &self.keys.midi) {
            Some(("mute", true)) => self.toggle_mic(false, cx),
            Some(("ptt", true)) => self.talk(Talker::Pedal),
            Some(("ptt", false)) => self.let_go(Talker::Pedal, cx),
            _ => {}
        }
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
        let Some(acc) = self.keys.ptt.clone().filter(|_| !keybind::recording()) else {
            return;
        };
        if e.is_held || keybind::combo(&e.keystroke, MAC).as_deref() != Some(&acc) {
            return;
        }
        if typing && ptt_ignored_while_typing(&acc) {
            return;
        }
        self.talk(Talker::Key);
    }

    /// Push-to-talk starts, held by the key or the pedal: while muted in a call, the microphone opens.
    fn talk(&mut self, by: Talker) {
        use super::call_model::{my_channel, my_mic};
        if my_channel(&self.people).is_none() {
            return;
        }
        let Some((muted, deafened)) = my_mic(&self.people, &self.voice_ui.feed) else {
            return;
        };
        if self.hot.ptt.down(by, muted, deafened, self.jam_vm.borrow().rec_muted) {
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
        self.let_go(Talker::Key, cx);
    }

    /// Mutes again when whoever held the talk (the key or the pedal) lets go.
    fn let_go(&mut self, by: Talker, cx: &mut Context<Self>) {
        if self.hot.ptt.up(by) {
            let deafened = super::call_model::my_mic(&self.people, &self.voice_ui.feed).is_some_and(|m| m.1);
            self.send_command(pf_core::Command::SetMic { muted: true, deafened });
            cx.notify();
        }
    }

    /// The dialog's "Jam room keys": the room's key map, in the song's window when it is out in one.
    fn open_jam_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dialog(cx);
        if let Some(song) = self.jam_window {
            let jam = self.jam.clone();
            song.update(cx, |_, w, cx| {
                w.activate_window();
                jam.update(cx, |j, cx| j.open_keys(w, cx));
            })
            .ok();
        } else {
            self.pane = Pane::Jam;
            self.jam.update(cx, |j, cx| j.open_keys(window, cx));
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
                    capture: None,
                    taking: None,
                });
                s.hot.devices = pf_midi::inputs();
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
            scrim()
                .id("dialog-backdrop")
                .items_start()
                .pt(gpui::rems(80. / 16.))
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
        let pedal = matches!(rec, Recording::Midi(_));
        let t = cx.weak_entity();
        let rec2 = rec.clone();
        let mut set = keybind::key_button(id, label, &text, recording && !pedal);
        if recording && pedal {
            set = keybind::key_button(id, label, "Press the pedal… (Esc cancels)", false)
                .aria_label(SharedString::from(format!("{label}: press the pedal, Escape cancels")));
        }
        let set = set.on_click(move |_, w, cx| {
            t.update(cx, |s, cx| {
                if pedal && s.keys.midi_device.is_none() {
                    s.say_midi("Choose a MIDI input first.");
                    cx.notify();
                } else {
                    s.start_recording(rec2.clone(), w, cx);
                }
            })
            .ok();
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
                                Recording::Midi(a) => {
                                    s.keys.midi.remove(*a);
                                }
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

    /// The MIDI pedal's section: the input, and Learn for Mute and push-to-talk.
    fn midi_rows(&mut self, body: gpui::Stateful<gpui::Div>, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let picker = self.hot.midi_picker.get_or_insert_with(|| {
            let t = cx.weak_entity();
            cx.new(|cx| {
                Picker::new(
                    move |picked, _, cx| {
                        let Picked::Row(name) = picked else { return };
                        t.update(cx, |s, cx| s.use_midi(Some(name).filter(|n| !n.is_empty()), cx))
                            .ok();
                    },
                    cx,
                )
            })
        });
        let picker = picker.clone();
        let content = midi_choices(self.keys.midi_device.as_deref(), &self.hot.devices);
        picker.update(cx, |p, _| p.set(content));
        // a pedal plugged in since the dialog opened is in the list by the time it opens
        let t = cx.weak_entity();
        let pick = div()
            .id("midi-device")
            .flex_1()
            .min_w(gpui::px(0.))
            .capture_any_mouse_down(move |_, _, cx| {
                t.update(cx, |s, cx| {
                    s.hot.devices = pf_midi::inputs();
                    cx.notify();
                })
                .ok();
            })
            .child(picker);
        let mut body = body
            .child(heading("MIDI pedal (works with the app in the background)"))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().w(gpui::rems(160. / 16.)).child("Input"))
                    .child(pick),
            );
        for (action, label) in PEDAL {
            let id = self.keys.midi.get(action).map(String::as_str);
            let text = if id.is_some() { midi_text(id) } else { "Learn".into() };
            let clear = id.map(|_| Recording::Midi(action));
            body = body.child(self.key_row(
                match action {
                    "mute" => "midi-mute",
                    _ => "midi-ptt",
                },
                label,
                text,
                Recording::Midi(action),
                clear,
                cx,
            ));
        }
        body
    }

    /// The pedal listens to this input from now on; `None`: to none.
    fn use_midi(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        self.keys.midi_device = name;
        self.hot.pedal = None;
        self.sync_midi();
        self.save_keys(cx);
    }

    #[allow(clippy::too_many_lines)] // the dialog, row by row
    fn render_shortcuts(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (status, taking) = self.shortcuts.as_ref().map(|s| (s.status.clone(), s.taking.clone()))?;
        let t = cx.weak_entity();
        let close = icon_btn("shortcuts-close", "x", "Close", None)
            .track_focus(&self.dialog.first)
            .on_click(move |_, _, cx| {
                t.update(cx, Self::close_dialog).ok();
            });
        let mut body = card(520.)
            .id("shortcuts")
            .role(Role::Dialog)
            .aria_label("Keyboard shortcuts")
            .key_context("Dialog")
            .on_click(|_, _, cx| cx.stop_propagation())
            // the MIDI pedal rows made it taller than 480 px: scroll inside the window, never spill out of the panel
            .max_h(gpui::relative(0.85))
            .overflow_y_scroll()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child("Keyboard shortcuts")
                    .child(close),
            );
        for (acc, what) in SHORTCUTS {
            body = body.child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .w(gpui::rems(160. / 16.))
                            .child(combo_text(Some(acc), MAC)),
                    )
                    .child(div().flex_1().min_w_0().child(what)),
            );
        }
        let t = cx.weak_entity();
        body = body.child(
            div()
                .flex()
                .gap_2()
                .child(div().flex_none().w(gpui::rems(160. / 16.)).child("In a song"))
                .child(
                    small(quiet("jam-room-keys", "Jam room keys…")).on_click(move |_, w, cx| {
                        t.update(cx, |s, cx| s.open_jam_keys(w, cx)).ok();
                    }),
                ),
        );
        body = body.child(heading("Global hotkeys (work in every app; none until you set one)"));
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
        body = self.midi_rows(body, cx);
        if let Some((rec, acc, text)) = taking {
            let (yes, no) = (cx.weak_entity(), cx.weak_entity());
            body = body.child(keybind::ask(
                text,
                move |_, cx| {
                    yes.update(cx, |s, cx| {
                        if let Some(sc) = &mut s.shortcuts {
                            sc.taking = None;
                        }
                        s.set_key(&rec, acc.clone(), cx);
                    })
                    .ok();
                },
                move |_, cx| {
                    no.update(cx, |s, cx| {
                        if let Some(sc) = &mut s.shortcuts {
                            sc.taking = None;
                        }
                        cx.notify();
                    })
                    .ok();
                },
            ));
        }
        if !status.is_empty() {
            body = body.child(
                div()
                    .id("shortcuts-status")
                    .role(Role::Status)
                    .text_color(rgb(pal().error))
                    .child(status),
            );
        }
        Some(crate::widgets::scroll("shortcuts-bar", body).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use gpui::TestAppContext;
    use pf_core::jam::vm::JamVm;
    use pf_core::{Command, PeopleVm, PersonVm};
    use pf_proto::{MemberId, Voice};

    use super::*;

    /// #1445: Settings records a key as the jam room does: nothing runs while it waits, and a taken key asks first.
    #[gpui::test]
    fn a_hotkey_someone_has_asks_before_it_is_taken(cx: &mut TestAppContext) {
        let h = super::super::harness::shell("hotkey-taken", false, cx);
        cx.update(crate::views::bind_keys);
        cx.update(bind_keys);
        let mut v = gpui::VisualTestContext::from_window(h.window.into(), cx);
        h.window
            .update(cx, |s, w, cx| {
                s.keys.set_global("mute", Some("Alt+M".into())).unwrap();
                s.shortcuts = Some(Shortcuts {
                    recording: None,
                    status: String::new(),
                    capture: None,
                    taking: None,
                });
                s.start_recording(Recording::Global("deafen"), w, cx);
            })
            .unwrap();
        v.run_until_parked();
        v.simulate_keystrokes("alt-m");
        v.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                let sc = s.shortcuts.as_ref().unwrap();
                let (rec, acc, ask) = sc.taking.clone().expect("asks");
                assert!(ask.contains("Mute"), "{ask}");
                assert!(!s.keys.global.contains_key("deafen"), "not before you say so");
                s.set_key(&rec, acc, cx);
                assert_eq!(s.keys.global.get("deafen").map(String::as_str), Some("Alt+M"));
                assert!(!s.keys.global.contains_key("mute"));
            })
            .unwrap();
    }

    #[gpui::test]
    fn push_to_talk_stays_shut_during_a_take(cx: &mut TestAppContext) {
        let mut h = super::super::harness::shell("ptt-take", false, cx);
        let me = PersonVm {
            id: MemberId(1),
            name: "alice".into(),
            is_me: true,
            admin: false,
            voice: Voice::In("lounge".into()),
            muted: true,
            deafened: false,
            status: None,
            emoji: None,
            presence: None,
            activity: None,
            ghost: false,
            pic: None,
            profile: None,
            guest: false,
            ears: pf_core::Ears::default(),
            devices: Vec::new(),
            who: None,
            lite: false,
        };
        let take = JamVm {
            rec_muted: true,
            ..JamVm::default()
        };
        let sent = |h: &mut super::super::harness::Harness, cx: &mut TestAppContext, jam: JamVm| {
            let me = me.clone();
            h.window
                .update(cx, |s, _, _| {
                    s.people = Rc::new(PeopleVm {
                        members: vec![me],
                        ..PeopleVm::default()
                    });
                    s.jam_vm = tokio::sync::watch::channel(jam).1;
                    s.talk(Talker::Key);
                })
                .unwrap();
            std::iter::from_fn(|| h.commands.try_recv().ok()).any(|c| matches!(c, Command::SetMic { muted: false, .. }))
        };
        assert!(!sent(&mut h, cx, take), "a take's mute holds");
        assert!(sent(&mut h, cx, JamVm::default()));
    }
}
