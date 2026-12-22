//! The songs of the room, when none is open.
use super::bar::{btn, tracks_label};
use super::{Ask, JamView, u};
use crate::palette::pal;
use gpui::{
    App, Context, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, rgb,
};
use pf_core::jam::state::JamCmd;

impl JamView {
    pub(super) fn render_list(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let labels: Vec<SharedString> = self
            .vm
            .songs
            .iter()
            .map(|r| {
                let tracks = tracks_label(r.tracks as usize);
                let new = if r.news { " · ● new" } else { "" };
                let kept = if r.kept { " · on this device" } else { "" };
                let voice = match self.vm.voices.get(&r.id).map_or(0, Vec::len) {
                    0 => String::new(),
                    n => format!(" · {n} in jam voice"),
                };
                let chat = match self.song_chat_look(&r.id) {
                    (0, _) => String::new(),
                    (n, 0) => format!(" · {n} new in chat"),
                    (n, m) => format!(" · {n} new in chat, {m} mentioning you"),
                };
                format!("{} — {} · {tracks}{new}{kept}{voice}{chat}", r.name, r.by).into()
            })
            .collect();
        let row = self.row.filter(|r| *r < labels.len());
        let (t1, t2) = (cx.weak_entity(), cx.weak_entity());
        let look = self.song_row_look(row, cx);
        let songs = crate::widgets::list_picking_with(
            "jam-songs",
            "Songs",
            &labels,
            row,
            move |i, _, cx| {
                t1.update(cx, |s, cx| {
                    s.row = Some(i);
                    cx.notify();
                })
                .ok();
            },
            Some(move |i: usize, _: &mut Window, cx: &mut App| {
                t2.update(cx, |s, cx| {
                    if let Some(id) = s.vm.songs.get(i).map(|r| r.id.clone()) {
                        s.open_asked(&id, cx);
                    }
                })
                .ok();
            }),
            look,
        );
        let picked = row.and_then(|r| self.vm.songs.get(r)).map(|r| r.id.clone());
        let mut bar = div()
            .flex()
            .gap_2()
            .child(
                btn("jam-new", "+ New song", "New song").on_click(cx.listener(|s, _, _, cx| {
                    s.show(None, cx);
                    s.send(JamCmd::New {
                        name: None,
                        bpm: None,
                        beats: None,
                    });
                })),
            );
        if let Some(id) = picked {
            let (a, b, c) = (id.clone(), id.clone(), id);
            if self.song_chat_unread(&c) {
                bar = bar.child(
                    btn("jam-song-read", "Mark as read", "Mark the song's chat as read")
                        .on_click(cx.listener(move |s, _, _, _| s.song_read(&c))),
                );
            }
            bar = bar
                .child(
                    btn("jam-dup", "Duplicate", "Duplicate song").on_click(cx.listener(move |s, _, _, cx| {
                        s.show(None, cx);
                        s.send(JamCmd::Dup(a.clone()));
                    })),
                )
                .child(
                    btn("jam-del-song", "Delete…", "Delete song").on_click(cx.listener(move |s, _, _, cx| {
                        s.ask = Some(Ask::Song(b.clone()));
                        cx.notify();
                    })),
                );
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .size_full()
            .child(div().text_size(u(18.)).child("Jam room"))
            .child(bar)
            .children(self.space.clone())
            .child(if labels.is_empty() {
                div()
                    .text_color(rgb(pal().muted))
                    .child("No songs yet. + New song starts one.")
                    .into_any_element()
            } else {
                songs.into_any_element()
            })
            .children(self.render_ask(cx))
            .children(self.render_waiting(cx))
            // a take the room refused once it was answered: Retry, Save to a file, Discard
            .children(self.render_transfers(cx))
            .children(self.render_status())
    }
}
