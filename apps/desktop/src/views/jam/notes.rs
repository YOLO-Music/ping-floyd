//! The jam room's notes and markers (#1168): the Notes panel (Open / Resolved / Mine / @me), flags and shaded ranges on
//! the timeline, markers under the ruler, and "Share this spot" (a chat line `jam:<song>@<bar>` that opens at that bar).
//! A note is the song's `comment` op, a marker its `marker` op; the room's rules (limits, who may change what) are the
//! core's, so a refusal comes back as the status line.

use gpui::{
    AppContext as _, ClickEvent, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, anchored, deferred, div, prelude::*, rgb,
};
use pf_core::Command;
use pf_core::jam::state::JamCmd;
use serde_json::{Value, json};

use super::keymap::{self, Do};
use super::members::u_px;
use super::model::{Marker, Note, Row, Song};
use super::side::Side;
use super::{JamView, MARK_H, RATE, RULER_H, btn, focus_ring, u};
use crate::palette::pal;
use pf_core::people::color_of;

use crate::widgets::button::tool_btn;
use crate::widgets::popover::popover;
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
    song: Option<String>,
    pub filter: Filter,
    pub input: gpui::Entity<TextInput>,
    pub mode: Mode,
    /// The song's lyrics box, shown while `editing`.
    pub lyrics: gpui::Entity<Editor>,
    /// The song whose lyrics are being edited (another song opened: the box is closed).
    pub editing: Option<String>,
    /// The pin whose popover is open, and where.
    pub open: Option<(Value, gpui::Point<gpui::Pixels>)>,
    /// What takes the keyboard in the popover, and what had it before.
    pub focus: (gpui::FocusHandle, Option<gpui::FocusHandle>),
    /// A chat link just followed (song, bar): that bar's notes show although notes are hidden.
    pub peek: Option<(String, u32)>,
}

impl NotesState {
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

/// A pin's face, in design pixels.
const PIN: f32 = 16.;

/// Lane pins as drawn: each group's row, x, and which of `s.notes` it holds. Pins that would overlap are one.
fn pin_groups(mut pins: Vec<(usize, f64, usize)>) -> Vec<(usize, f64, Vec<usize>)> {
    pins.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut out: Vec<(usize, f64, Vec<usize>)> = Vec::new();
    for (t, x, i) in pins {
        match out.last_mut() {
            Some(g) if g.0 == t && x - g.1 < f64::from(PIN) => g.2.push(i),
            _ => out.push((t, x, vec![i])),
        }
    }
    out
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

    /// A note with its actions, in the panel (`of` "jam-note") or a pin's popover.
    fn note_row(of: &str, n: &Note, i: usize, s: &Song, cx: &mut Context<Self>) -> gpui::AnyElement {
        let bar = bar_of(s, n.at);
        let mut head = format!("Bar {bar} · {}", n.by);
        if let Some((t, _)) = s.pin_of(n) {
            head = format!("{head} · {}", s.tracks[t].name);
        }
        if n.edited {
            head.push_str(" (edited)");
        }
        if let Some(by) = &n.done {
            head = format!("{head} · resolved by {by}");
        }
        let mut row = div()
            .id(format!("{of}-{i}"))
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!("{head}: {}", n.text)))
            .flex()
            .flex_col()
            .gap(u(2.))
            .px_2()
            .py_1()
            .rounded_sm()
            .hover(|d| d.bg(rgb(pal().hover)))
            .child(div().text_size(u(11.)).text_color(rgb(pal().muted)).child(head))
            .child(
                div()
                    .text_size(u(13.))
                    .when(n.done.is_some(), |d| d.text_color(rgb(pal().muted)))
                    .child(n.text.clone()),
            );
        for (by, text) in &n.replies {
            row = row.child(
                div()
                    .text_size(u(12.))
                    .text_color(rgb(pal().muted))
                    .border_l_2()
                    .border_color(rgb(pal().muted))
                    .pl_1()
                    .child(format!("{by}: {text}")),
            );
        }
        let (id, at, text, done, mine) = (n.id.clone(), n.at, n.text.clone(), n.done.is_some(), n.mine);
        let mut tools = div().flex().flex_wrap().gap_1();
        tools = tools.child(
            btn(format!("{of}-{i}-go"), "Jump", "Jump to this note").on_click(cx.listener(move |s, _, _, cx| {
                s.seek(at.max(0.0));
                cx.notify();
            })),
        );
        let rid = id.clone();
        tools = tools.child(
            btn(format!("{of}-{i}-reply"), "Reply", "Reply to this note")
                .on_click(cx.listener(move |s, _, window, cx| s.set_mode(Mode::Reply(rid.clone()), "", window, cx))),
        );
        let did = id.clone();
        tools = tools.child(
            btn(
                format!("{of}-{i}-done"),
                if done { "Reopen" } else { "Resolve" },
                "Resolve or reopen this note",
            )
            .on_click(cx.listener(move |s, _, _, _| {
                s.send(JamCmd::Op(json!({ "do": "comment", "comment": did, "done": !done })));
            })),
        );
        let spot = format!("{}…", text.chars().take(24).collect::<String>());
        tools = tools.child(
            btn(format!("{of}-{i}-share"), "Share", "Share this spot in the song's chat").on_click(cx.listener(
                move |s, _, _, cx| {
                    s.share_spot(bar, &spot);
                    cx.notify();
                },
            )),
        );
        if mine {
            let (eid, etext) = (id.clone(), text);
            tools = tools.child(btn(format!("{of}-{i}-edit"), "Edit", "Edit your note").on_click(
                cx.listener(move |s, _, window, cx| s.set_mode(Mode::Edit(eid.clone()), &etext, window, cx)),
            ));
            let xid = id;
            tools = tools.child(
                btn(format!("{of}-{i}-del"), "Delete", "Delete your note").on_click(cx.listener(
                    move |s, _, window, cx| {
                        // the question is outside a pin's popover, which would take the click on it
                        s.close_pin(window, cx);
                        s.ask = Some(super::Ask::Note(
                            s.asked(json!({ "do": "comment", "comment": xid.clone(), "del": true })),
                        ));
                        cx.notify();
                    },
                )),
            );
        }
        row.child(tools).into_any_element()
    }

    fn marker_row(&self, m: &Marker, i: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(s) = self.song.clone() else {
            return div().into_any_element();
        };
        let bar = bar_of(&s, f64::from(m.at) * s.beat());
        let at = f64::from(m.at) * s.beat();
        let (id, name) = (m.id.clone(), m.name.clone());
        div()
            .id(format!("jam-mark-{i}"))
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!("Marker {}, bar {bar}", m.name)))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .px_2()
            .child(div().w_full().child(format!("⚑ {} · bar {bar}", m.name)))
            .child(
                btn(format!("jam-mark-{i}-go"), "Go", "Jump to this marker").on_click(cx.listener(
                    move |s, _, _, cx| {
                        s.seek(at);
                        cx.notify();
                    },
                )),
            )
            .child({
                let (rid, rname) = (id.clone(), name.clone());
                btn(format!("jam-mark-{i}-rename"), "Rename", "Rename this marker").on_click(
                    cx.listener(move |s, _, window, cx| s.set_mode(Mode::Rename(rid.clone()), &rname, window, cx)),
                )
            })
            .child(
                btn(
                    format!("jam-mark-{i}-share"),
                    "Share",
                    "Share this marker in the song's chat",
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.share_spot(bar, &name);
                    cx.notify();
                })),
            )
            .child(
                btn(format!("jam-mark-{i}-del"), "×", "Delete this marker").on_click(cx.listener(move |s, _, _, _| {
                    s.send(JamCmd::Op(json!({ "do": "marker", "marker": id, "del": true })));
                })),
            )
            .into_any_element()
    }

    /// The Notes panel beside the tracks.
    #[allow(clippy::too_many_lines)] // one panel: filters, markers, notes, the box
    pub(super) fn render_notes(&mut self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let s = self.song.clone().unwrap_or_default();
        let shown: Vec<(usize, Note)> = s
            .notes
            .iter()
            .enumerate()
            .filter(|(_, n)| self.note_visible(n))
            .map(|(i, n)| (i, n.clone()))
            .collect();
        let filters = [
            (Filter::Open, "Open"),
            (Filter::Resolved, "Resolved"),
            (Filter::Mine, "Mine"),
            (Filter::AtMe, "@me"),
        ];
        let mut bar = div().flex().gap_1().px_2().pb_1();
        for (f, label) in filters {
            let on = self.nt.filter == f;
            bar = bar.child(
                btn(format!("jam-notes-f-{label}"), label, label)
                    .when(on, |d| d.bg(rgb(pal().accent)).text_color(rgb(pal().on_accent)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.nt.filter = f;
                        cx.notify();
                    })),
            );
        }
        let mut list = div()
            .id("jam-notes-list")
            .role(Role::List)
            .aria_label("Notes")
            .flex_1()
            .min_h(u(0.))
            .overflow_y_scroll();
        for (i, m) in s.marks.iter().enumerate() {
            list = list.child(self.marker_row(m, i, cx));
        }
        for (i, n) in &shown {
            list = list.child(Self::note_row("jam-note", n, *i, &s, cx));
        }
        if shown.is_empty() && s.marks.is_empty() {
            list = list.child(div().p_2().text_color(rgb(pal().muted)).child("No notes here yet."));
        }
        let what: Option<SharedString> = match &self.nt.mode {
            Mode::New if self.anchor().is_some() => Some("On the selected region".into()),
            Mode::New => self.noted_track().map(|t| format!("On “{}”", t.name).into()),
            Mode::At(_, _, Some((id, _))) => (s.tracks.iter().find(|t| t.id == *id))
                .map(|t| format!("At the spot you picked on “{}”", t.name).into()),
            Mode::At(..) => Some("At the spot you picked, for the whole song".into()),
            Mode::Reply(_) => Some("Replying to a note".into()),
            Mode::Edit(_) => Some("Editing your note".into()),
            Mode::Rename(_) => Some("Naming the marker".into()),
        };
        div()
            .id("jam-notes-panel")
            .role(Role::Group)
            .aria_label("Notes")
            .w(u(300.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(rgb(pal().row))
            .bg(rgb(pal().panel))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .h(u(34.))
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child("Notes"))
                    .child(
                        div().flex().child(
                            tool_btn(
                                "jam-notes-x",
                                "x",
                                "Close the notes",
                                false,
                                crate::palette::pal().accent,
                            )
                            .on_click(cx.listener(|s, _, window, cx| s.toggle_notes(window, cx))),
                        ),
                    ),
            )
            .child(bar)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .px_2()
                    .pb_1()
                    .child(
                        btn(
                            "jam-add-marker",
                            super::keymap::tip(cx, "+ Marker", Do::Marker),
                            "Add a marker at the playhead",
                        )
                        .on_click(cx.listener(|s, _, _, cx| s.add_marker(cx))),
                    )
                    .child(
                        btn(
                            "jam-share-spot",
                            "Share this spot",
                            "Share the playhead's bar in the song's chat",
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            let bar = bar_of(&s.song.clone().unwrap_or_default(), s.now());
                            s.share_spot(bar, &format!("Bar {bar}"));
                            cx.notify();
                        })),
                    )
                    .children(self.text_channel.clone().map(|ch| {
                        btn(
                            "jam-share-channel",
                            format!("Share to #{ch}"),
                            "Share the playhead's bar in the text channel",
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            let bar = bar_of(&s.song.clone().unwrap_or_default(), s.now());
                            s.share_spot_to(Some(ch.clone()), bar, &format!("Bar {bar}"));
                            s.status = Some(format!("Shared in #{ch}."));
                            cx.notify();
                        }))
                    })),
            )
            .child(self.lyrics_block(&s.text, cx))
            .child(crate::widgets::scroll("jam-notes-bar", list))
            .children(what.map(|w| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .text_size(u(11.))
                    .text_color(rgb(pal().muted))
                    .child(w)
                    .child(
                        btn("jam-note-cancel", "×", "Cancel").on_click(cx.listener(|s, _, _, cx| {
                            // off a track or region first: the same words for the whole song
                            s.nt.mode = match s.nt.mode {
                                Mode::New if s.anchor().is_some() || s.noted_track().is_some() => {
                                    Mode::At(s.now(), 0.0, None)
                                }
                                _ => Mode::New,
                            };
                            s.nt.input.update(cx, |t, cx| t.set_text("", cx));
                            cx.notify();
                        })),
                    )
            }))
            .child(div().p_2().child(self.nt.input.clone()))
    }

    /// The song's lyrics: the text with an Edit chip, or the box with Save and Cancel (plain text, no markup).
    fn lyrics_block(&self, text: &str, cx: &mut Context<Self>) -> gpui::Div {
        let head = div().flex().items_center().gap_1().px_2().pb_1();
        if self.nt.editing.is_some() && self.nt.editing.as_deref() == self.song.as_ref().map(|s| s.id.as_str()) {
            return div()
                .flex()
                .flex_col()
                .px_2()
                .pb_1()
                .child(self.nt.lyrics.clone())
                .child(
                    head.child(btn("jam-lyrics-save", "Save", "Save the lyrics").on_click(cx.listener(
                        |s, _, _, cx| {
                            let t = s.nt.lyrics.read(cx).text().to_owned();
                            s.lyrics_save(&t, cx);
                        },
                    )))
                    .child(
                        btn("jam-lyrics-cancel", "Cancel", "Keep the old lyrics").on_click(cx.listener(
                            |s, _, _, cx| {
                                s.nt.editing = None;
                                cx.notify();
                            },
                        )),
                    ),
                );
        }
        let (text, ro) = (text.to_owned(), self.read_only());
        let shown = text.clone();
        div()
            .flex()
            .flex_col()
            .child(
                head.child(div().font_weight(gpui::FontWeight::SEMIBOLD).child("Lyrics"))
                    .when(!ro, |d| {
                        d.child(
                            btn("jam-lyrics-edit", "Edit", "Edit the song's lyrics").on_click(cx.listener(
                                move |s, _, window, cx| {
                                    let t = text.clone();
                                    s.nt.editing = s.song.as_ref().map(|x| x.id.clone());
                                    s.nt.lyrics.update(cx, |e, cx| e.set_text(&t, cx));
                                    let h = gpui::Focusable::focus_handle(s.nt.lyrics.read(cx), cx);
                                    window.focus(&h, cx);
                                    cx.notify();
                                },
                            )),
                        )
                    }),
            )
            .when(!shown.is_empty(), |d| {
                d.child(crate::widgets::scroll(
                    "jam-lyrics-bar",
                    div()
                        .id("jam-lyrics-text")
                        .px_2()
                        .pb_1()
                        .max_h(u(120.))
                        .overflow_y_scroll()
                        .child(shown),
                ))
            })
    }

    /// The Notes button for the control bar, with the open count.
    pub(super) fn notes_button(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let open = self
            .song
            .as_ref()
            .map_or(0, |s| s.notes.iter().filter(|n| n.done.is_none()).count());
        let on = self.side == Side::Notes;
        let tip = if open == 0 {
            "Notes and markers".to_owned()
        } else {
            format!("Notes and markers, {open} open")
        };
        tool_btn("jam-notes", "flag", &tip, on, crate::palette::pal().accent)
            .when(open > 0, |d| {
                d.w_auto()
                    .px_1()
                    .gap(u(3.))
                    .child(div().text_size(u(11.)).child(open.to_string()))
            })
            .on_click(cx.listener(|s, _, window, cx| s.toggle_notes(window, cx)))
    }

    /// Flags for the notes (in the ruler) and the markers (just under it), over the tracks' canvas.
    pub(super) fn render_flags(&self, s: &Song, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let g = self.geo;
        let mut out = Vec::new();
        for (i, m) in s.marks.iter().enumerate() {
            // a marker being dragged follows the pointer, a beat at a time
            let shown = self.mark_drag.as_ref().filter(|d| d.0 == m.id).map_or(m.at, |d| d.1);
            let x = g.x(f64::from(shown) * s.beat()) as f32;
            if x < -80.0 || f64::from(x) > g.width {
                continue;
            }
            let at = f64::from(m.at) * s.beat();
            let (mid, beat) = (m.id.clone(), m.at);
            out.push(
                div()
                    .id(format!("jam-flag-m{i}"))
                    .debug_selector(move || format!("jam-flag-m{i}"))
                    .role(Role::Button)
                    .focusable()
                    .tab_stop(true)
                    // Enter and Space (the mouse's press is below)
                    .on_click(cx.listener(move |s, e: &gpui::ClickEvent, _, cx| {
                        if e.is_keyboard() {
                            s.seek(at);
                            cx.notify();
                        }
                    }))
                    .focus_visible(|d| d.shadow(vec![crate::mixer::look::ring()]))
                    .aria_label(SharedString::from(format!("Marker {}, bar {}", m.name, bar_of(s, at))))
                    .absolute()
                    .left(u(x))
                    .top(u(RULER_H - MARK_H + 5.)) // its row's middle, clear of the time above
                    .h(u(14.))
                    .px_1()
                    .text_size(u(10.))
                    .line_height(u(14.))
                    .rounded_r_sm()
                    .bg(rgb(pal().accent))
                    .text_color(rgb(pal().on_accent))
                    .child(m.name.clone())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, _, _, cx| {
                            s.seek(at);
                            s.mark_drag = (!s.read_only()).then(|| (mid.clone(), beat));
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            );
        }
        // a note with a lane is a pin there, not a flag
        for (i, n) in (s.notes.iter().enumerate()).filter(|(_, n)| s.pin_of(n).is_none() && self.note_drawn(s, n)) {
            let shown = self.note_drag.as_ref().filter(|d| d.0 == n.id).map_or(n.at, |d| d.1);
            let x = g.x(shown) as f32;
            if x < -10.0 || f64::from(x) > g.width {
                continue;
            }
            let (nid, n_at, n_mine) = (n.id.clone(), n.at, n.mine);
            out.push(
                div()
                    .id(format!("jam-flag-n{i}"))
                    .debug_selector(move || format!("jam-flag-n{i}"))
                    .role(Role::Button)
                    .focusable()
                    .tab_stop(true)
                    // Enter and Space (the mouse's press is below)
                    .on_click(cx.listener(|s, e: &gpui::ClickEvent, _, cx| {
                        if e.is_keyboard() {
                            s.side = Side::Notes;
                            cx.notify();
                        }
                    }))
                    .focus_visible(|d| d.shadow(vec![crate::mixer::look::ring()]))
                    .aria_label(SharedString::from(format!(
                        "Note by {} at bar {}",
                        n.by,
                        bar_of(s, n.at)
                    )))
                    .absolute()
                    .left(u(x))
                    .top(u(RULER_H - 8.))
                    .w(u(7.))
                    .h(u(8.))
                    .rounded_t_sm()
                    .bg(rgb(if n.done.is_some() { pal().muted } else { pal().link }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, _, _, cx| {
                            // the writer's own flag drags (the room refuses anyone else's); a plain press opens the panel
                            if n_mine && !s.read_only() {
                                s.note_drag = Some((nid.clone(), n_at, false));
                            } else {
                                s.side = Side::Notes;
                            }
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            );
        }
        out
    }

    /// The shaded ranges of the drawn notes with a length, for the canvas: samples `(from, to)` and the row of the
    /// note's lane (none: every track).
    pub(super) fn note_bands(&self, s: &Song) -> Vec<(f64, f64, Option<usize>)> {
        s.notes
            .iter()
            .filter(|n| n.len > 0.0 && n.done.is_none() && self.note_drawn(s, n))
            .map(|n| {
                let (row, at) = s.pin_of(n).map_or((None, n.at), |(t, at)| (Some(t), at));
                (at, at + n.len, row)
            })
            .filter(|(a, b, _)| b > a && b - a <= RATE * 3600.0)
            .collect()
    }

    /// The pins in the tracks' lanes: the writer's face at the note's time, at the foot of the track's own row (under
    /// its take folder's name, above its lanes). `tops`: each row's place now (a lifted track takes its pins along).
    pub(super) fn render_pins(
        &self,
        s: &Song,
        rows: &[Row],
        tops: &[f32],
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let g = self.geo;
        let pins = s
            .notes
            .iter()
            .enumerate()
            .filter(|(_, n)| self.note_drawn(s, n))
            .filter_map(|(i, n)| {
                let (t, at) = s.pin_of(n)?;
                let at = self.note_drag.as_ref().filter(|d| d.0 == n.id).map_or(at, |d| d.1);
                let x = g.x(at);
                (-f64::from(PIN)..=g.width).contains(&x).then_some((t, x, i))
            })
            .collect();
        pin_groups(pins)
            .into_iter()
            .filter_map(|(t, x, of)| {
                let (row, top) = (rows.get(t)?, *tops.get(t)?);
                let y = RULER_H + top - self.y0 + row.base - PIN - 6.;
                // scrolled under the ruler: gone, like the lane
                (y >= RULER_H - 2.).then(|| Self::pin(s, t, x as f32, y, &of, cx))
            })
            .collect()
    }

    /// One pin, or a stack of them (`of`: indices into the song's notes).
    fn pin(s: &Song, t: usize, x: f32, y: f32, of: &[usize], cx: &mut Context<Self>) -> gpui::AnyElement {
        let n = &s.notes[of[0]];
        let track = &s.tracks[t].name;
        let color = n
            .color
            .map_or_else(|| color_of(&n.by), |c| super::COLORS[c % super::COLORS.len()]);
        let color = if of.iter().all(|i| s.notes[*i].done.is_some()) {
            pal().muted
        } else {
            color
        };
        let bar = bar_of(s, n.at);
        let label = if of.len() > 1 {
            format!("{} notes on {track} at bar {bar}", of.len())
        } else {
            let replies = match n.replies.len() {
                0 => String::new(),
                1 => ", 1 reply".to_owned(),
                k => format!(", {k} replies"),
            };
            let done = if n.done.is_some() { ", resolved" } else { "" };
            format!("Note by {} on {track} at bar {bar}: {}{replies}{done}", n.by, n.text)
        };
        let (id, at, mine) = (n.id.clone(), n.at, n.mine);
        let one = of.len() == 1;
        let ids: Vec<(Value, String)> = of
            .iter()
            .map(|i| {
                let n = &s.notes[*i];
                (
                    n.id.clone(),
                    format!("{}: {}", n.by, n.text.chars().take(40).collect::<String>()),
                )
            })
            .collect();
        let first = of[0];
        focus_ring(div().id(format!("jam-pin-n{first}")))
            .debug_selector(move || format!("jam-pin-n{first}"))
            .role(Role::Button)
            .aria_label(SharedString::from(label))
            .focusable()
            .tab_stop(true)
            .absolute()
            .left(u(x - PIN / 2. - 2.))
            .top(u(y))
            .flex()
            .items_center()
            .rounded_full()
            .border_2()
            .border_color(rgb(color))
            .bg(rgb(pal().panel))
            .cursor_pointer()
            .child(crate::views::people::avatar(&n.by, None, None, u_px(PIN)))
            .when(!one, |d| {
                d.child(div().px(u(3.)).text_size(u(10.)).child(of.len().to_string()))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, _, _, cx| {
                    // the writer's own single pin drags in time, like their flag
                    if one && mine && !s.read_only() {
                        s.note_drag = Some((id.clone(), at, false));
                    }
                    cx.stop_propagation();
                }),
            )
            .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                // a drag that moved is sent by the mouse-up after this
                if s.note_drag.as_ref().is_some_and(|d| d.2) {
                    return;
                }
                s.note_drag = None;
                s.pin_pressed(&ids, e.position(), w, cx);
            }))
            .into_any_element()
    }

    /// A pin was chosen: its popover, or for a stack the list to choose from.
    fn pin_pressed(
        &mut self,
        ids: &[(Value, String)],
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let [(id, _)] = ids {
            return self.open_pin(id.clone(), at, window, cx);
        }
        let me = cx.weak_entity();
        let items = (ids.iter().cloned())
            .map(|(id, text)| {
                let me = me.clone();
                MenuItem::new(text, move |w, cx| {
                    me.update(cx, |s, cx| s.open_pin(id.clone(), at, w, cx)).ok();
                })
            })
            .collect();
        self.open_menu("Notes here", at, items, window, cx);
    }

    fn open_pin(&mut self, id: Value, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.nt.song.clone_from(&self.song_id); // Reply and Edit are about this song's note
        self.nt.open = Some((id, at));
        self.nt.focus.1 = window.focused(cx);
        window.focus(&self.nt.focus.0, cx);
        cx.notify();
    }

    /// Closes a pin's popover, giving the keyboard back. Whether one was open.
    pub(super) fn close_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let open = self.nt.open.take().is_some();
        if open {
            let back = self.nt.focus.1.take().unwrap_or_else(|| self.focus.clone());
            window.focus(&back, cx);
        }
        open
    }

    pub(super) fn render_pin_popover(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (id, at) = self.nt.open.as_ref()?;
        let s = self.song.clone()?;
        let (i, n) = s.notes.iter().enumerate().find(|(_, n)| n.id == *id)?;
        let me = cx.weak_entity();
        let panel = popover("jam-pin-popover", format!("Note by {}", n.by), move |w, cx| {
            me.update(cx, |s, cx| {
                s.close_pin(w, cx);
                cx.notify();
            })
            .ok();
        })
        .debug_selector(|| "jam-pin-popover".into())
        .track_focus(&self.nt.focus.0)
        // the room's own keys stay out (they bind with `!Menu`): Enter and Space press the focused button
        .key_context("Menu")
        .w(u(300.))
        .p_1()
        .border_1()
        .border_color(rgb(pal().row))
        .child(Self::note_row("jam-pin", n, i, &s, cx));
        Some(deferred(anchored().position(*at).snap_to_window().child(panel)).with_priority(1))
    }
}

impl JamView {
    /// The ⋯ button: only what the bar and the strip have no room for at this width.
    pub(super) fn more_button(cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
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
