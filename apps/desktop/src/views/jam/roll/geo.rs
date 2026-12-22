//! Where the piano roll's things are: design px in the panel's one canvas (keyboard down the left, ruler on top, the
//! notes, the velocity lane below), and what a press there takes hold of.

use pf_core::jam::roll::{Id, Note};

pub(super) const KEYS_W: f32 = 44.;
pub(super) const RULER_H: f32 = 18.;
pub(super) const ROW: f32 = 14.;
pub(super) const VEL_H: f32 = 56.;
/// How near a note's end the pointer takes the end, not the note.
const EDGE: f32 = 5.;

#[derive(Clone, Copy, Debug)]
pub(super) struct Geo {
    /// The canvas, width and height.
    pub w: f32,
    pub h: f32,
    /// The first tick at the grid's left edge.
    pub x0: f64,
    /// Px a tick.
    pub ppt: f64,
    /// Px scrolled down from key 127's top.
    pub y0: f32,
    /// The velocity lane shows.
    pub vel: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::views::jam) enum Part {
    Body,
    Start,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Hit {
    Key(u8),
    /// The ruler, at this tick.
    Ruler(i64),
    Note(Id, Part),
    Empty {
        at: i64,
        key: u8,
    },
    /// The velocity lane: the stalk under the pointer, if any, and the velocity its height says.
    Velocity(Option<Id>, u8),
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // px and ticks, clamped where it matters
impl Geo {
    /// The notes' area's height.
    pub fn grid_h(&self) -> f32 {
        (self.h - RULER_H - if self.vel { VEL_H } else { 0. }).max(ROW)
    }

    pub fn x(&self, t: i64) -> f32 {
        KEYS_W + ((t as f64 - self.x0) * self.ppt) as f32
    }

    pub fn tick(&self, x: f32) -> i64 {
        (self.x0 + f64::from(x - KEYS_W) / self.ppt).floor() as i64
    }

    /// Key `k`'s row's top.
    pub fn y(&self, k: u8) -> f32 {
        RULER_H + f32::from(127 - k) * ROW - self.y0
    }

    pub fn key(&self, y: f32) -> u8 {
        (127 - ((y - RULER_H + self.y0) / ROW).floor() as i32).clamp(0, 127) as u8
    }

    /// `y0` within the keyboard.
    pub fn clamp_y(&self, y0: f32) -> f32 {
        y0.clamp(0., (128. * ROW - self.grid_h()).max(0.))
    }

    /// The velocity a height in the lane says.
    pub fn velocity(&self, y: f32) -> u8 {
        let top = self.h - VEL_H + 4.;
        ((1. - (y - top) / (VEL_H - 8.)) * 127.).round().clamp(1., 127.) as u8
    }

    pub fn hit(&self, notes: &[Note], x: f32, y: f32) -> Hit {
        if self.vel && y >= self.h - VEL_H {
            // the nearest stalk within a few px (stalks stand at their notes' starts)
            let near = notes
                .iter()
                .filter(|n| (self.x(n.at) - x).abs() <= 6.)
                .min_by(|a, b| (self.x(a.at) - x).abs().total_cmp(&(self.x(b.at) - x).abs()));
            return Hit::Velocity(near.map(Note::id), self.velocity(y));
        }
        if y < RULER_H {
            return Hit::Ruler(self.tick(x.max(KEYS_W)));
        }
        let key = self.key(y);
        if x < KEYS_W {
            return Hit::Key(key);
        }
        // the last drawn lies on top
        for n in notes.iter().rev().filter(|n| n.key == key) {
            let (a, b) = (self.x(n.at), self.x(n.end()));
            if x >= a && x <= b.max(a + 3.) {
                let edge = EDGE.min((b - a) / 3.);
                let part = if x >= b - edge {
                    Part::End
                } else if x <= a + edge {
                    Part::Start
                } else {
                    Part::Body
                };
                return Hit::Note(n.id(), part);
            }
        }
        Hit::Empty { at: self.tick(x), key }
    }

    /// The notes a marquee from corner to corner (tick, y in the canvas) touches.
    pub fn inside(&self, notes: &[Note], (t0, y0): (i64, f32), (t1, y1): (i64, f32)) -> Vec<Id> {
        let (t0, t1) = (t0.min(t1), t0.max(t1));
        let (y0, y1) = (y0.min(y1), y0.max(y1));
        notes
            .iter()
            .filter(|n| n.at <= t1 && n.end() > t0 && self.y(n.key) <= y1 && self.y(n.key) + ROW > y0)
            .map(Note::id)
            .collect()
    }
}

/// "C4" for 60.
pub(super) fn name(key: u8) -> String {
    const NAMES: [&str; 12] = ["C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B"];
    format!("{}{}", NAMES[usize::from(key % 12)], i32::from(key / 12) - 1)
}

pub(super) fn black(key: u8) -> bool {
    matches!(key % 12, 1 | 3 | 6 | 8 | 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geo() -> Geo {
        // middle C's row is the grid's first; a beat is 48 px
        Geo {
            w: 600.,
            h: 300.,
            x0: 0.,
            ppt: 0.1,
            y0: 67. * ROW,
            vel: true,
        }
    }

    #[test]
    fn a_press_finds_what_is_under_it() {
        let g = geo();
        let notes = [Note {
            at: 480,
            len: 480,
            key: 60,
            vel: 64,
        }];
        let y = g.y(60) + 3.;
        assert_eq!(y, RULER_H + 3.);
        assert_eq!(g.hit(&notes, g.x(600), y), Hit::Note((480, 60), Part::Body));
        assert_eq!(g.hit(&notes, g.x(480) + 1., y), Hit::Note((480, 60), Part::Start));
        assert_eq!(g.hit(&notes, g.x(960) - 1., y), Hit::Note((480, 60), Part::End));
        assert_eq!(g.hit(&notes, g.x(100), y), Hit::Empty { at: 100, key: 60 });
        assert_eq!(g.hit(&notes, 10., y), Hit::Key(60));
        assert_eq!(g.hit(&notes, g.x(480), 3.), Hit::Ruler(480));
        assert!(matches!(
            g.hit(&notes, g.x(480) + 2., g.h - 30.),
            Hit::Velocity(Some((480, 60)), _)
        ));
        assert!(matches!(g.hit(&notes, g.x(900), g.h - 30.), Hit::Velocity(None, _)));
    }

    #[test]
    fn the_lane_reads_1_to_127_and_a_marquee_takes_what_it_touches() {
        let g = geo();
        assert_eq!((g.velocity(g.h), g.velocity(g.h - VEL_H)), (1, 127));
        let notes = [
            Note {
                at: 0,
                len: 480,
                key: 60,
                vel: 1,
            },
            Note {
                at: 960,
                len: 480,
                key: 55,
                vel: 1,
            },
        ];
        assert_eq!(g.inside(&notes, (400, g.y(60)), (500, g.y(60))), [(0, 60)]);
        assert_eq!(g.inside(&notes, (1000, g.y(55) + 2.), (100, g.y(60) + 2.)).len(), 2);
        assert_eq!(g.clamp_y(-5.), 0.);
        assert_eq!(name(60), "C4");
    }
}
