//! The jam room's notes and markers (#1168): the Notes panel (Open / Resolved / Mine / @me), flags and shaded ranges on
//! the timeline, markers under the ruler, and "Share this spot" (a chat line `jam:<song>@<bar>` that opens at that bar).
//! A note is the song's `comment` op, a marker its `marker` op; the room's rules (limits, who may change what) are the
//! core's, so a refusal comes back as the status line.

mod panel;
mod pins;

use gpui::{AppContext as _, Context, StatefulInteractiveElement, Window};
use pf_core::Command;
use pf_core::jam::state::JamCmd;
use serde_json::{Value, json};

use super::JamView;
use super::keymap::{self, Do};
use super::model::{Note, Song};
use super::side::Side;

use crate::widgets::button::tool_btn;
use crate::widgets::{Editor, MenuItem, TextInput};

/// Which notes the panel lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Filter {
    #[default]
    Open,
    Resolved,
    Mine,
    AtMe,
}

/// What the note box is doing.
#[derive(Debug, Clone, Default)]
pub(super) enum Mode {
    /// A new note at the playhead (or the cycle's range).
    #[default]
    New,
    /// A new note where the ruler or a lane was asked for one: song samples, length, and the lane's track with the
    /// region under the pointer (none: the whole song).
    At(f64, f64, Option<(Value, Option<Value>)>),
    Reply(Value),
    Edit(Value),
    /// A marker's new name.
    Rename(Value),
}

/// The Notes panel's state in the view.
pub(super) struct NotesState {
    /// The song the box's mode was set in.
    pub(super) song: Option<String>,
    pub filter: Filter,
    pub input: gpui::Entity<TextInput>,
    pub mode: Mode,
    /// The song's lyrics box, shown while `editing`.
    pub lyrics: gpui::Entity<Editor>,
    /// The song whose lyrics are being edited (another song opened: the box is closed).
    pub editing: Option<String>,
    /// The pin whose popover is open, and where.
    pub open: Option<(Value, gpui::Point<gpui::Pixels>)>,
    /// The popover just closed, fading out.
    pub left: crate::widgets::motion::Presence<(Value, gpui::Point<gpui::Pixels>)>,
    /// What takes the keyboard in the popover, and what had it before.
    pub focus: (gpui::FocusHandle, Option<gpui::FocusHandle>),
    /// A chat link just followed (song, bar): that bar's notes show although notes are hidden.
    pub peek: Option<(String, u32)>,
}

impl NotesState {
    /// What the box is about follows when guessed ids move. Gone with a refused edit, the box is a new note's: what was
    /// typed stays.
    pub(super) fn renumber(&mut self, map: &pf_core::jam::state::Renumber) {
        let new = |v: &Value| v.as_u64().and_then(|id| map.get(&id)).copied();
        let gone = |id: u64| id >= pf_core::jam::state::GONE;
        match &mut self.mode {
            Mode::Reply(v) | Mode::Edit(v) | Mode::Rename(v) => match new(v) {
                Some(id) if gone(id) => self.mode = Mode::New,
                Some(id) => *v = json!(id),
                None => {}
            },
            Mode::At(_, _, on) => {
                let Some((track, clip)) = on else { return };
                if let Some(id) = clip.as_ref().and_then(new) {
                    *clip = (!gone(id)).then(|| json!(id));
                }
                match new(track) {
                    Some(id) if gone(id) => *on = None,
                    Some(id) => *track = json!(id),
                    None => {}
                }
            }
            Mode::New => {}
        }
    }

    pub fn new(cx: &mut Context<JamView>) -> Self {
        let me = cx.weak_entity();
        let input = cx.new(|cx| {
            TextInput::new("Note text", "Add a note at the playhead", cx).on_submit(move |t, _, cx| {
                let t = t.to_owned();
                me.update(cx, |s, cx| s.note_submit(&t, cx)).ok();
            })
        });
        let me = cx.weak_entity();
        let lyrics = cx.new(|cx| {
            Editor::new("Song lyrics", "Lyrics, chords, structure", cx).on_submit(move |t, _, _, cx| {
                let t = t.to_owned();
                me.update(cx, |s, cx| s.lyrics_save(&t, cx)).ok();
            })
        });
        Self {
            filter: Filter::Open,
            input,
            mode: Mode::New,
            song: None,
            lyrics,
            editing: None,
            open: None,
            left: crate::widgets::motion::Presence::default(),
            focus: (cx.focus_handle(), None),
            peek: None,
        }
    }
}

/// Whether `text` pings `me` (an `@name`, any case).
fn pings(text: &str, me: &str) -> bool {
    !me.is_empty() && text.to_lowercase().contains(&format!("@{}", me.to_lowercase()))
}

fn bar_of(s: &Song, at: f64) -> u32 {
    s.bar_beat(at).0
}

impl JamView {
    fn note_visible(&self, n: &Note) -> bool {
        match self.nt.filter {
            Filter::Open => n.done.is_none(),
            Filter::Resolved => n.done.is_some(),
            Filter::Mine => n.mine,
            Filter::AtMe => self.note_pings(n),
        }
    }

    /// Whether the timeline draws `n`. Hidden notes still show when one is open and names you, or a chat link just
    /// led to its bar.
    fn note_drawn(&self, s: &Song, n: &Note) -> bool {
        !self.vm.layout.hide_notes
            || (n.done.is_none() && self.note_pings(n))
            || (self.nt.peek.as_ref()).is_some_and(|(id, bar)| *id == s.id && bar_of(s, n.at) == *bar)
    }

    fn note_pings(&self, n: &Note) -> bool {
        let me = &self.vm.me;
        pings(&n.text, me) || n.replies.iter().any(|(_, t)| pings(t, me))
    }

    /// Show notes: this device's, never the room's.
    pub(super) fn toggle_show_notes(&mut self, cx: &mut Context<Self>) {
        self.vm.layout.hide_notes = !self.vm.layout.hide_notes;
        self.nt.peek = None;
        self.nt.open = None;
        self.send(JamCmd::Layout(self.vm.layout.clone()));
        cx.notify();
    }

    /// Opens or closes the Notes panel.
    pub(super) fn toggle_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.side == Side::Notes {
            self.side = Side::None;
            window.focus(&self.focus, cx);
        } else {
            self.side = Side::Notes;
        }
        cx.notify();
    }

    fn set_mode(&mut self, mode: Mode, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.nt.mode = mode;
        self.side = Side::Notes;
        self.nt.open = None;
        self.nt.song.clone_from(&self.song_id);
        self.nt.input.update(cx, |t, cx| t.set_text(text, cx));
        let h = gpui::Focusable::focus_handle(self.nt.input.read(cx), cx);
        window.focus(&h, cx);
        cx.notify();
    }

    /// Another song: the box forgets what it was editing, and its text.
    pub(super) fn reset_note_box(&mut self, cx: &mut Context<Self>) {
        self.nt.open = None;
        if !matches!(std::mem::take(&mut self.nt.mode), Mode::New) {
            self.nt.input.update(cx, |t, cx| t.set_text("", cx));
        }
    }

    /// N or a menu's "Add note": the Notes panel with its box focused, for `mode`.
    pub(super) fn compose_note(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only() {
            return;
        }
        self.set_mode(mode, "", window, cx);
    }

    /// The track N notes: the one picked (a click on its lane or head), while the song has it.
    fn noted_track(&self) -> Option<&super::model::Track> {
        let id = self.track.as_ref()?;
        self.song
            .as_ref()?
            .tracks
            .iter()
            .find(|t| t.id.to_string().as_str() == id.as_str())
    }

    /// Enter in the note box.
    pub(super) fn note_submit(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.trim();
        if text.is_empty() || self.read_only() {
            return;
        }
        let op = match std::mem::take(&mut self.nt.mode) {
            mode @ (Mode::New | Mode::At(..)) => {
                // where it was asked for, else the cycle's range when it is on, else the playhead
                let (at, len) = match (&mode, self.cycle.filter(|_| self.cycle_on)) {
                    (Mode::At(at, len, _), _) => (*at, *len),
                    (_, Some((a, b))) => (a, (b - a).max(0.0)),
                    _ => (self.now(), 0.0),
                };
                let at = at.max(0.0).round();
                let mut op = json!({ "do": "comment", "at": at, "text": text });
                // a spot picked with the pointer is on its lane (and the region there); N and the box are on the one
                // selected region, else the picked track, else the whole song
                let on = match mode {
                    Mode::At(_, _, on) => on,
                    _ => (self.anchor().map(|(t, c)| (t, Some(c))))
                        .or_else(|| self.noted_track().map(|t| (t.id.clone(), None))),
                };
                if let Some((track, clip)) = on {
                    op["track"] = track;
                    // on a region it travels with it: the op still says where on the timeline (the room takes the
                    // region's start off), inside the region
                    let region = clip.and_then(|id| {
                        let s = self.song.as_ref()?;
                        s.clips()
                            .find(|(.., c)| c.id == id)
                            .map(|(.., c)| (id, c.start, c.length))
                    });
                    if let Some((id, start, length)) = region {
                        let at = if (start..start + length).contains(&at) {
                            at
                        } else {
                            start
                        };
                        op["clip"] = id;
                        op["at"] = json!(at.round());
                    }
                }
                if len > 0.0 {
                    op["len"] = json!(len.round());
                }
                if self.vm.layout.hide_notes {
                    self.status = Some("Note added. Notes are hidden: turn on Show notes to see it.".into());
                }
                op
            }
            // these name a note or marker by an id every song counts from 1: the op names its song
            Mode::Reply(id) => json!({ "do": "comment", "song": self.nt.song, "comment": id, "reply": text }),
            Mode::Edit(id) => json!({ "do": "comment", "song": self.nt.song, "comment": id, "text": text }),
            Mode::Rename(id) => json!({ "do": "marker", "song": self.nt.song, "marker": id, "name": text }),
        };
        self.send(JamCmd::Op(op));
        // deferred: the box is still inside its own submit
        let input = self.nt.input.clone();
        cx.defer(move |cx| input.update(cx, |t, cx| t.set_text("", cx)));
        cx.notify();
    }

    /// Saves the song's lyrics (the room trims, limits to 4000 characters and clears on empty).
    pub(super) fn lyrics_save(&mut self, text: &str, cx: &mut Context<Self>) {
        if !self.read_only() {
            self.send(JamCmd::Op(json!({ "do": "edit", "text": text })));
        }
        self.nt.editing = None;
        cx.notify();
    }

    /// The one selected region a new note is anchored to: its track and region ids.
    fn anchor(&self) -> Option<(Value, Value)> {
        let s = self.song.as_ref()?;
        let picked = super::model::picked(s, &self.sel);
        let [(t, c)] = picked.as_slice() else { return None };
        Some((t.id.clone(), c.id.clone()))
    }

    /// A marker at the playhead's nearest beat, named "Marker N" (rename it in the Notes panel).
    pub(super) fn add_marker(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        if self.read_only() {
            return;
        }
        let at = (self.now() / s.beat()).round().max(0.0);
        self.send(JamCmd::Op(json!({
            "do": "marker",
            "at": at,
            "name": format!("Marker {}", s.marks.len() + 1),
        })));
        cx.notify();
    }

    /// "Share this spot": a chat line that opens the song at this bar for whoever clicks it.
    pub(super) fn share_spot(&mut self, bar: u32, what: &str) {
        self.share_spot_to(self.chan_name(), bar, what);
        self.status = Some("Shared in the song's chat.".to_owned());
    }

    /// The same line into `channel` (the song's chat, or the room's text channel).
    pub(super) fn share_spot_to(&mut self, channel: Option<String>, bar: u32, what: &str) {
        let (Some(channel), Some(s)) = (channel, self.song.clone()) else {
            return;
        };
        let text = format!("📍 {what} in “{}” jam:{}@{bar}", s.name, s.id);
        let _ = self.commands.send(Command::SendChat {
            channel,
            text,
            reply: None,
        });
    }
}

impl JamView {
    /// The ⋯ button: only what the bar and the strip have no room for at this width.
    pub(super) fn more_button(cx: &mut Context<Self>) -> crate::widgets::motion::Eased {
        tool_btn("jam-more", "ellipsis", "More", false, crate::palette::pal().accent).on_click(cx.listener(
            |s, e: &gpui::ClickEvent, window, cx| {
                let me = cx.weak_entity();
                let act = |f: fn(&mut JamView, &mut Window, &mut Context<JamView>)| {
                    let me = me.clone();
                    move |w: &mut Window, cx: &mut gpui::App| {
                        me.update(cx, |s, cx| f(s, w, cx)).ok();
                    }
                };
                let on = |b: bool, label: &str| format!("{label}{}", if b { ": on" } else { "" });
                let (wide, compact) = s.room();
                let mut items = Vec::new();
                if s.bar_width() < 760. {
                    items.push(MenuItem::new("Song settings…", act(JamView::toggle_bars)));
                }
                if s.bar_width() < super::FOLD_W {
                    items.extend([
                        MenuItem::new("Metronome", act(|s, _, cx| s.toggle_metronome(cx)))
                            .hint(keymap::hint(cx, Do::Click))
                            .checked(s.rec.click),
                        MenuItem::new("Mix view", act(|s, _, cx| s.set_mix(!s.mix.on, cx)))
                            .hint(keymap::hint(cx, Do::Mix))
                            .checked(s.mix.on),
                    ]);
                }
                if let Some((label, _, _)) = s.voice_choice().filter(|_| s.room_width() < super::FOLD_W) {
                    items.push(MenuItem::new(label, act(|s, _, cx| s.toggle_jam_voice(cx))));
                }
                if compact {
                    items.extend([
                        MenuItem::new(on(s.follow, "Follow the playhead"), act(|s, _, cx| s.toggle_follow(cx))),
                        MenuItem::new(
                            on(s.snap, "Snap to beats"),
                            act(|s, _, cx| {
                                s.snap = !s.snap;
                                cx.notify();
                            }),
                        ),
                        MenuItem::new(
                            on(s.rec.punch, "Punch"),
                            act(|s, _, cx| {
                                s.rec.punch = !s.rec.punch;
                                s.punch_default();
                                cx.notify();
                            }),
                        ),
                        MenuItem::new("Zoom in", act(|s, _, cx| s.zoom(1.5, cx))),
                        MenuItem::new("Zoom out", act(|s, _, cx| s.zoom(1.0 / 1.5, cx))),
                        MenuItem::new("Zoom to fit", act(|s, _, cx| s.fit(cx))).hint(keymap::hint(cx, Do::Fit)),
                    ]);
                }
                if compact {
                    items.push(MenuItem::new("Keys…", act(JamView::toggle_keys)).hint(keymap::hint(cx, Do::KeyMap)));
                }
                if !wide {
                    let open = s
                        .song
                        .as_ref()
                        .map_or(0, |s| s.notes.iter().filter(|n| n.done.is_none()).count());
                    let label = if open == 0 {
                        "Notes and markers".to_owned()
                    } else {
                        format!("Notes and markers ({open} open)")
                    };
                    items.push(MenuItem::new(label, act(JamView::toggle_notes)));
                    items.push(
                        MenuItem::new("Show notes", act(|s, _, cx| s.toggle_show_notes(cx)))
                            .checked(!s.vm.layout.hide_notes),
                    );
                    let heights = [
                        ("S", pf_core::jam::vm::TrackSize::S),
                        ("M", pf_core::jam::vm::TrackSize::M),
                        ("L", pf_core::jam::vm::TrackSize::L),
                        ("XL", pf_core::jam::vm::TrackSize::Xl),
                    ]
                    .map(|(label, z)| {
                        let me = me.clone();
                        MenuItem::new(label, move |_, cx| {
                            me.update(cx, |s, _| s.set_size_to(z)).ok();
                        })
                        .checked(s.size() == z)
                    });
                    items.push(MenuItem::sub("Track height", heights.into()));
                }
                if !s.popped {
                    items.push(MenuItem::new(
                        "Open the song in its own window",
                        act(|_, _, cx| cx.emit(super::popout::PopOut)),
                    ));
                }
                s.open_menu("More", e.position(), items, window, cx);
            },
        ))
    }
}
