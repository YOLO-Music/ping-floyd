//! A group's band across the lanes; folded, its tracks' regions drawn over each other, dimmed.
use gpui::{Rgba, rgb};

use super::super::model::{Geo, Row, Song};
use super::super::{alpha, color_of};
use crate::palette::pal;

/// Draws each group's band: `top` turns a height in the tracks into one on screen, `q` paints a rectangle.
pub(in crate::views::jam) fn paint_groups(
    song: &Song,
    rows: &[Row],
    g: &Geo,
    top: impl Fn(f32) -> f32,
    rect: &mut dyn FnMut((f32, f32, f32, f32), Rgba),
) {
    for (k, y, h) in song.group_heads(rows) {
        let group = &song.groups[k];
        let y = top(y);
        rect((0., y, g.width as f32, h), alpha(group.hex(), 0.12));
        rect((0., y + h - 1., g.width as f32, 1.), rgb(pal().row));
        if !group.folded {
            continue;
        }
        for (i, t) in song
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| group.tracks.contains(&t.id))
        {
            for c in &t.clips {
                let (x0, x1) = (g.x(c.start), g.x(c.end()));
                if x1 < 0.0 || x0 > g.width {
                    continue;
                }
                let (a, b) = (x0.max(0.0) as f32, x1.min(g.width) as f32);
                rect((a, y + 6., b - a, h - 12.), alpha(color_of(t, i), 0.35));
            }
        }
    }
}
