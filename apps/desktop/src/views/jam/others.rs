//! Friends' drags (#697): where our moved regions would land goes to the others in the song, and theirs are drawn as
//! faint outlines with their names. They appear and go with no animation.
use std::time::Duration;

use gpui::{Context, IntoElement as _, ParentElement as _, Styled as _, div, rgb};
use pf_core::jam::state::JamCmd;
use pf_proto::JamDragAt;

use super::model::{Drag, RULER_H, Song};
use super::{JamView, u};

/// At most 8 sends a second while it moves (the room takes 10, and the end needs one), and one a second held still
/// (the others drop an outline after 2 s of silence).
const GAP: Duration = Duration::from_millis(125);
const HELD: Duration = Duration::from_secs(1);
/// The room's most outlines in one message.
const MOST: usize = 16;

/// A friend's outline on the timeline: their track's row, where in samples, their colour and name.
#[derive(Debug, Clone)]
pub(super) struct Other {
    pub row: usize,
    pub start: f64,
    pub end: f64,
    pub color: u32,
    /// Where the name goes: past a region already there, so it never sits on one.
    pub label: f64,
    pub name: String,
}

impl JamView {
    /// Called each frame of a drag and once after it: sends the outline when it changed or is due.
    pub(super) fn share_drag(&mut self, cx: &mut Context<Self>) {
        let at = self.outline();
        let now = cx.background_executor().now();
        let send = match &self.shared_drag {
            None => !at.is_empty(),
            // the end goes at once: nothing follows it to carry it later
            Some((was, t)) => at.is_empty() || now - *t >= if *was == at { HELD } else { GAP },
        };
        if send {
            self.shared_drag = (!at.is_empty()).then(|| (at.clone(), now));
            self.send(JamCmd::Drag(at));
        }
    }

    /// Where a move (or Alt copy) under way would put its regions; none when it can't go there.
    // shortcut: past 16 regions the rest have no outline
    fn outline(&self) -> Vec<JamDragAt> {
        let (Some(s), Some(d @ Drag::Move { .. })) = (&self.song, &self.drag) else {
            return Vec::new();
        };
        let ops = self
            .moved
            .then(|| self.drag_ops(s, d).ok())
            .flatten()
            .unwrap_or_default();
        ops.iter().filter_map(|o| landing(s, o)).take(MOST).collect()
    }

    /// The others' outlines that have a row here.
    pub(super) fn others(&self, s: &Song) -> Vec<Other> {
        let drags = self.vm.drags.iter();
        drags
            .flat_map(|d| d.at.iter().map(move |r| (d, r)))
            .filter_map(|(d, r)| {
                let row = s.tracks.iter().position(|t| t.id.as_u64() == Some(r.track.into()))?;
                let (start, end) = (f64::from(r.start), f64::from(r.start) + f64::from(r.length));
                let under = s.tracks[row]
                    .clips
                    .iter()
                    .filter(|c| c.start <= start && c.end() > start);
                let label = under.map(super::model::Clip::end).fold(start, f64::max);
                Some(Other {
                    row,
                    start,
                    end,
                    label: if label < end { label } else { start },
                    color: pf_core::people::color_of(&d.name),
                    name: d.name.clone(),
                })
            })
            .collect()
    }

    /// Each outline's name, along its bottom (a region's own name is at the top).
    pub(super) fn other_names(&self, others: &[Other], tops: &[f32], heights: &[f32]) -> Vec<gpui::AnyElement> {
        others
            .iter()
            .filter_map(|o| {
                let top = RULER_H + tops.get(o.row)? - self.y0;
                let x = self.geo.x(o.label).max(0.0);
                let h = *heights.get(o.row)?;
                (h > 0. && x < self.geo.width && top + h - 14. >= RULER_H).then(|| {
                    div()
                        .absolute()
                        .left(u(x as f32 + 4.))
                        .top(u(top + h - 15.))
                        .text_size(u(10.))
                        .whitespace_nowrap()
                        .text_color(rgb(o.color))
                        .child(o.name.clone())
                        .into_any_element()
                })
            })
            .collect()
    }
}

/// An op of the move (`clip` or `copy`) as an outline: the lane, the start and the region's own length.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // samples within the song's hour
fn landing(s: &Song, o: &serde_json::Value) -> Option<JamDragAt> {
    let (_, _, c) = s.clips().find(|(_, _, c)| Some(&c.id) == o.get("clip"))?;
    Some(JamDragAt {
        track: u32::try_from(o.get("to").or_else(|| o.get("track"))?.as_u64()?).ok()?,
        start: o.get("start")?.as_f64()?.max(0.0) as u32,
        length: c.length.max(1.0) as u32,
    })
}
