//! A track's looks and sound for everyone (today's jam-rows.ts): its colour chip and Stereo or mono.

use gpui::{ClickEvent, Context, CursorStyle, Role, Styled, div, prelude::*, rgb};
use pf_core::jam::state::JamCmd;
use serde_json::json;

use super::model::Track;
use super::{COLORS, JamView, LIT, color_of, lamp, u};
use crate::widgets::MenuItem;

/// The colours' names, in `COLORS`' order (today's `COLOR_NAMES`).
const COLOR_NAMES: [&str; 12] = [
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
        let (id, name, now) = (t.id.clone(), t.name.clone(), t.color);
        bar.role(Role::Button)
            .aria_label(format!("Color of {name} (for everyone)"))
            .focusable()
            .tab_stop(true)
            .cursor(CursorStyle::PointingHand)
            .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                let items = (COLOR_NAMES.iter().zip(COLORS).enumerate())
                    .map(|(k, (n, c))| {
                        let (me, id) = (cx.weak_entity(), id.clone());
                        MenuItem::new(*n, move |_, cx| {
                            let op = json!({ "do": "track", "track": id, "color": k });
                            me.update(cx, |s, _| s.send(JamCmd::Op(op))).ok();
                        })
                        .checked(now == Some(k))
                        .swatch(c)
                    })
                    .collect();
                s.open_menu(format!("Color of {name}"), e.position(), items, w, cx);
            }))
            .into_any_element()
    }

    /// ST or MO: the track plays in stereo or mono, for everyone (today's toggle).
    pub(super) fn track_stereo(&self, t: &Track, i: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let op = json!({ "do": "track", "track": t.id, "stereo": !t.stereo });
        let ro = self.read_only();
        lamp(
            ("jam-stereo", i),
            if t.stereo { "ST" } else { "MO" },
            &format!("Mono {} (for everyone)", t.name),
            !t.stereo,
            LIT,
        )
        .w(u(26.))
        .h(u(22.))
        .flex()
        .items_center()
        .justify_center()
        .when(!ro, |d| {
            d.on_click(cx.listener(move |s, _, _, _| s.send(JamCmd::Op(op.clone()))))
        })
        .into_any_element()
    }
}

impl JamView {
    /// + Track (today's addTrackItems): an audio track, or an instrument track playing a built-in sound.
    // shortcut: no VST3 instruments yet (the engine plays no plug-in sound) and no input choice; add with it.
    pub(super) fn add_track_menu(&mut self, e: &ClickEvent, w: &mut gpui::Window, cx: &mut Context<Self>) {
        let me = cx.weak_entity();
        let add = |label: &'static str, sound: Option<&'static str>| {
            let me = me.clone();
            MenuItem::new(label, move |_, cx| {
                let op = match sound {
                    Some(kind) => json!({ "do": "addtrack", "sound": { "kind": kind } }),
                    None => json!({ "do": "addtrack" }),
                };
                me.update(cx, |s, _| s.send(JamCmd::Op(op))).ok();
            })
        };
        let items = vec![
            add("Audio track", None),
            add("Keys", Some("keys")),
            add("Bass", Some("bass")),
            add("Pad", Some("pad")),
            add("Drums", Some("drums")),
        ];
        self.open_menu("Add a track", e.position(), items, w, cx);
    }
}
