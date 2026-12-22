//! The Notes panel: notes, markers and lyrics.
use super::super::keymap::Do;
use super::super::model::{Marker, Note, Song};
use super::super::questions::Gone;
use super::super::side::Side;
use super::super::{JamView, btn, u};
use super::{Filter, Mode, bar_of};
use crate::palette::pal;
use crate::widgets::button::tool_btn;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled,
    div, prelude::*, rgb,
};
use pf_core::jam::state::JamCmd;
use serde_json::json;

impl JamView {
    /// A note with its actions, in the panel (`of` "jam-note") or a pin's popover.
    pub(super) fn note_row(of: &str, n: &Note, i: usize, s: &Song, cx: &mut Context<Self>) -> gpui::AnyElement {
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
                        s.ask = Some(super::super::Ask::Note(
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
                btn(format!("jam-mark-{i}-del"), "×", "Delete this marker").on_click(cx.listener(
                    move |s, _, _, cx| {
                        cx.emit(Gone::Marker(
                            s.asked(json!({ "do": "marker", "marker": id, "del": true })),
                        ));
                    },
                )),
            )
            .into_any_element()
    }

    /// The Notes panel beside the tracks.
    #[allow(clippy::too_many_lines)] // one panel: filters, markers, notes, the box
    pub(in crate::views::jam) fn render_notes(&mut self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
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
                            super::super::keymap::tip(cx, "+ Marker", Do::Marker),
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
    pub(in crate::views::jam) fn notes_button(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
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
}
