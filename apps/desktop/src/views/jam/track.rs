//! A track's looks and sound for everyone (today's jam-rows.ts): its colour chip and Stereo or mono.

use std::time::{Duration, Instant};

use gpui::{ClickEvent, Context, CursorStyle, Role, SharedString, Styled, Window, div, prelude::*, rgb};
use pf_core::jam::state::JamCmd;
use pf_core::jam::vm::TrackSize;
use serde_json::{Value, json};

use super::model::{Song, Track, height_key, row_h};
use super::rec::ArmNext;
use super::{Ask, COLORS, JamView, color_of, u};
use crate::widgets::MenuItem;
use crate::widgets::rename::Rename;

/// Whose name is being typed.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Naming {
    Song,
    Track(Value),
    Group(Value),
}

/// What a typed name sends (none: it was left empty).
fn name_op(what: &Naming, text: &str) -> Option<Value> {
    let name = text.trim();
    (!name.is_empty()).then(|| match what {
        Naming::Song => json!({ "do": "edit", "name": name }),
        Naming::Track(id) => json!({ "do": "track", "track": id, "name": name }),
        Naming::Group(id) => json!({ "do": "group", "group": id, "name": name }),
    })
}

/// The colours' names, in `COLORS`' order (today's `COLOR_NAMES`).
pub(super) const COLOR_NAMES: [&str; 12] = [
    "Red", "Orange", "Yellow", "Lime", "Green", "Teal", "Sky", "Blue", "Violet", "Purple", "Pink", "Silver",
];

impl JamView {
    /// The colour bar; a click picks the track's colour for everyone from the 12 (today's chip).
    pub(super) fn track_chip(&self, t: &Track, i: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let bar = div()
            .id(("jam-chip", i))
            .flex_none()
            .w(u(5.))
            .h_full()
            .rounded_sm()
            .bg(rgb(color_of(t, i)));
        if self.read_only() {
            return bar.into_any_element();
        }
        let (track, name) = (t.clone(), t.name.clone());
        bar.role(Role::Button)
            .aria_label(format!("Color of {name} (for everyone)"))
            .focusable()
            .tab_stop(true)
            .cursor(CursorStyle::PointingHand)
            .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| s.color_menu(&track, e.position(), w, cx)))
            .into_any_element()
    }

    /// The 12 colours for track `t`, the one it has ticked.
    pub(super) fn color_menu(
        &mut self,
        t: &Track,
        at: gpui::Point<gpui::Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = (COLOR_NAMES.iter().zip(COLORS).enumerate())
            .map(|(k, (n, c))| {
                let (me, id) = (cx.weak_entity(), t.id.clone());
                MenuItem::new(*n, move |_, cx| {
                    let op = json!({ "do": "track", "track": id, "color": k });
                    me.update(cx, |s, _| s.send(JamCmd::Op(op))).ok();
                })
                .checked(t.color == Some(k))
                .swatch(c)
            })
            .collect();
        self.open_menu(format!("Color of {}", t.name), at, items, w, cx);
    }

    /// ST or MO: the track plays in stereo or mono, for everyone (today's toggle).
    pub(super) fn track_stereo(&self, t: &Track, i: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let op = json!({ "do": "track", "track": t.id, "stereo": !t.stereo });
        let ro = self.read_only();
        crate::widgets::lamp::lamp(
            ("jam-stereo", i),
            format!("Mono {} (for everyone)", t.name),
            if t.stereo { "ST" } else { "MO" },
            !t.stereo,
            super::pal().accent,
        )
        .flex_none()
        .w(u(24.))
        .h(u(22.))
        .when(!ro, |d| {
            d.on_click(cx.listener(move |s, _, _, _| s.send(JamCmd::Op(op.clone()))))
        })
        .into_any_element()
    }
}

impl JamView {
    pub(super) fn rename(&mut self, what: Naming, now: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only() {
            return;
        }
        if let Naming::Track(id) = &what {
            self.show_track(id);
        }
        // Enter and Escape hand the keys back to the room: Space, R and Ctrl+Z again
        window.focus(&self.focus, cx);
        let field = Rename::new("Name", now, window, cx, Self::end_rename);
        self.naming = Some((what, field));
        cx.notify();
    }

    /// The name box is done: Enter or a click elsewhere keeps the new name.
    fn end_rename(&mut self, keep: bool, _: &mut Window, cx: &mut Context<Self>) {
        let Some((what, field)) = self.naming.take() else {
            return;
        };
        if let Some(op) = field.value(cx).filter(|_| keep).and_then(|v| name_op(&what, &v)) {
            self.send(JamCmd::Op(op));
        }
        cx.notify();
    }

    /// Song settings' name box, on Enter, on leaving it and as the menu closes: sent only when you changed it.
    pub(super) fn name_apply(&mut self, cx: &mut Context<Self>) {
        let Some(b) = &self.bars else { return };
        let text = b.name.read(cx).text().trim().to_owned();
        let (seen, sent) = b.name_seen.borrow().clone();
        if text == seen.trim() || text == sent || self.read_only() {
            return;
        }
        match name_op(&Naming::Song, &text) {
            Some(op) => {
                b.name_seen.borrow_mut().1 = text;
                self.send(JamCmd::Op(op));
            }
            None => b.name.update(cx, |t, cx| t.set_text(&seen, cx)), // a song keeps a name
        }
    }

    /// The name box, where `what`'s name was.
    pub(super) fn name_box(&self, what: &Naming) -> Option<gpui::AnyElement> {
        let (_, field) = self.naming.as_ref().filter(|(n, _)| n == what)?;
        let wrap = div().flex().flex_1().min_w(u(120.));
        Some(wrap.child(field.element()).into_any_element())
    }

    /// The open song's name in the control bar; a click renames it for everyone.
    pub(super) fn song_name(&self, s: &Song, cx: &mut Context<Self>) -> gpui::AnyElement {
        if let Some(field) = self.name_box(&Naming::Song) {
            return field;
        }
        let name = s.name.clone();
        div()
            .id("jam-song-name")
            .role(Role::Button)
            .aria_label(SharedString::from(format!("Rename the song {name}")))
            .focusable()
            .tab_stop(true)
            .cursor(CursorStyle::IBeam)
            .child(name.clone())
            .on_click(cx.listener(move |s, _, w, cx| s.rename(Naming::Song, &name, w, cx)))
            .into_any_element()
    }

    /// A track's name on its header; a double click renames it (as its menu does).
    pub(super) fn track_name(&self, t: &Track, cx: &mut Context<Self>) -> gpui::AnyElement {
        if let Some(field) = self.name_box(&Naming::Track(t.id.clone())) {
            return field;
        }
        let (id, name) = (t.id.clone(), t.name.clone());
        div()
            .id(SharedString::from(format!("jam-name-{}", t.id)))
            .min_w(u(0.))
            .truncate()
            .text_size(u(13.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child(name.clone())
            .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                if e.click_count() >= 2 {
                    s.rename(Naming::Track(id.clone()), &name, w, cx);
                }
            }))
            .into_any_element()
    }

    /// The track menu past its moves: Rename, Height and Delete.
    pub(super) fn track_items(&self, t: &Track, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let me = cx.weak_entity();
        let rename = {
            let (me, id, name) = (me.clone(), t.id.clone(), t.name.clone());
            MenuItem::new("Rename…", move |w, cx| {
                me.update(cx, |s, cx| s.rename(Naming::Track(id.clone()), &name, w, cx))
                    .ok();
            })
        };
        let key = height_key(t);
        let own = self.own_heights().get(&key).copied();
        let height = |label: &'static str, h: Option<u32>| {
            let (me, key) = (me.clone(), key.clone());
            MenuItem::new(label, move |_, cx| {
                me.update(cx, |s, cx| {
                    s.set_track_h(&key, h);
                    cx.notify();
                })
                .ok();
            })
            .checked(own == h)
        };
        let heights = [
            ("Small", TrackSize::S),
            ("Medium", TrackSize::M),
            ("Large", TrackSize::L),
            ("Extra large", TrackSize::Xl),
        ]
        .map(|(label, size)| height(label, Some(row_h(size) as u32)));
        let heights = std::iter::once(height("The song's", None)).chain(heights).collect();
        let duplicate = (!self.read_only()).then(|| {
            let (me, id) = (me.clone(), t.id.clone());
            MenuItem::new("Duplicate track", move |_, cx| {
                me.update(cx, |s, _| s.send(JamCmd::DupTrack(id.clone()))).ok();
            })
        });
        // not while anyone records on it, you included (today's `held`)
        let delete = (!self.track_recording(t)).then(|| {
            let id = t.id.clone();
            MenuItem::new("Delete track…", move |_, cx| {
                me.update(cx, |s, cx| {
                    let op = s.asked(json!({ "do": "deltrack", "track": id }));
                    let mut seen = std::collections::BTreeSet::new();
                    if let Some(song) = &s.song_id {
                        super::note_uploads(&mut seen, &s.vm.transfers, song, &id);
                    }
                    s.ask = Some(Ask::Track(op, seen));
                    cx.notify();
                })
                .ok();
            })
            .danger()
        });
        [Some(rename), duplicate, Some(MenuItem::sub("Height", heights)), delete]
            .into_iter()
            .flatten()
            .collect()
    }

    pub(super) fn add_armed_track(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.rec.busy() {
            self.status = Some("The arms wait for the take.".into());
            return cx.notify();
        }
        let had = (self.song.iter().flat_map(|s| &s.tracks))
            .map(|t| t.id.clone())
            .collect();
        let until = Instant::now() + Duration::from_secs(15);
        self.rec.arm_next = Some(ArmNext {
            key: key.to_owned(),
            had,
            until,
        });
        self.send(JamCmd::Op(json!({ "do": "addtrack" })));
    }

    /// + Track (today's addTrackItems): an audio track, or an instrument track playing a built-in sound.
    // shortcut: no VST3 instruments yet (the engine plays no plug-in sound); add with it.
    pub(super) fn add_track_menu(&mut self, e: &ClickEvent, w: &mut gpui::Window, cx: &mut Context<Self>) {
        let me = cx.weak_entity();
        let add = |label: &'static str, sound: Option<&'static str>| {
            let me = me.clone();
            MenuItem::new(label, move |_, cx| {
                let op = match sound {
                    Some(kind) => json!({ "do": "addtrack", "sound": { "kind": kind } }),
                    None => json!({ "do": "addtrack" }),
                };
                me.update(cx, |s, _| {
                    s.rec.arm_next = None; // this track is a plain one
                    s.send(JamCmd::Op(op));
                })
                .ok();
            })
        };
        let mut items = vec![
            add("Audio track", None),
            add("Keys", Some("keys")),
            add("Bass", Some("bass")),
            add("Pad", Some("pad")),
            add("Drums", Some("drums")),
        ];
        // an audio track with its input picked and armed
        for (key, name) in self.player.strips() {
            let me = cx.weak_entity();
            items.push(MenuItem::new(format!("Audio track, record {name}"), move |_, cx| {
                me.update(cx, |s, cx| s.add_armed_track(&key, cx)).ok();
            }));
        }
        self.open_menu("Add a track", e.position(), items, w, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_name_renames_the_song_or_the_track() {
        assert_eq!(
            name_op(&Naming::Song, " Blue "),
            Some(json!({ "do": "edit", "name": "Blue" }))
        );
        assert_eq!(
            name_op(&Naming::Track(json!(2)), "Bass"),
            Some(json!({ "do": "track", "track": 2, "name": "Bass" }))
        );
        assert_eq!(name_op(&Naming::Song, "  "), None);
    }
}
