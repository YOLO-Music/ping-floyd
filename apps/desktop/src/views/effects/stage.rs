//! A test copy's (`--features smoke`) view of the effects: `{"do":"fx",…}` holds them at one moment, to set beside
//! today's app, and playing ones report what their frames cost.
use std::cell::{Cell, RefCell};
use std::time::Instant;

use pf_core::chat::beth::Effect;
use serde_json::Value;

use super::RoomFx;
use super::scene::{Draw, View};

/// Every effect `at` seconds in, reduced motion as asked, over a plain ground or over the app.
#[derive(Clone, Copy)]
pub(super) struct Stage {
    pub at: f32,
    pub still: bool,
    plain: bool,
}

/// Today's dark colours, whatever this computer's theme.
pub(super) fn dark(v: &mut View) {
    (v.accent, v.muted, v.wash) = (0x58_65f2, 0x94_9ba4, 0xffff_ff17);
}

impl Stage {
    pub fn ground(self, v: &View, draws: &mut Vec<Draw>) {
        if self.plain {
            let ground = Draw::Rect {
                x: 0.0,
                y: 0.0,
                w: v.w,
                h: v.h,
                radius: 0.0,
                from: 0x3133_38ff,
                to: None,
                angle: 0.0,
                o: 1.0,
            };
            draws.insert(0, ground);
        }
    }
}

impl RoomFx {
    /// Moves a still picture on, for timing frames one after another.
    pub(crate) fn seek(&mut self, at: f32) {
        if let Some(s) = &mut self.stage {
            s.at = at;
        }
    }

    /// `{"at_s":1.5,"seed":1,"still":false,"plain":true,"words":[marker,…],"party":"text"|true,"choco":true,
    /// "baby":true|false}`; with no `at_s`, back to live with nothing playing.
    pub(crate) fn stage(&mut self, st: &Value) {
        self.timings.report();
        self.playing.clear();
        self.shakes.clear();
        self.last.clear();
        self.ripple = None;
        #[allow(clippy::cast_possible_truncation)] // seconds
        let at = st["at_s"].as_f64().map(|t| t as f32);
        self.stage = at.map(|at| Stage {
            at,
            still: st["still"].as_bool() == Some(true),
            plain: st["plain"].as_bool() != Some(false),
        });
        #[allow(clippy::cast_possible_truncation)] // a seed
        self.seed.set(st["seed"].as_u64().unwrap_or(1) as u32);
        if let Some(on) = st["baby"].as_bool() {
            self.baby(on);
        }
        let mut effects = Vec::new();
        if st["party"].is_string() || st["party"].as_bool() == Some(true) {
            let text = st["party"].as_str().map(str::to_owned);
            effects.push(Effect::Beth { text, msg: None });
        }
        if st["choco"].as_bool() == Some(true) {
            effects.push(Effect::Choco);
        }
        for marker in st["words"].as_array().into_iter().flatten() {
            effects.push(Effect::Magic { fx: marker.to_string() });
        }
        self.play(&effects);
    }
}

thread_local! {
    static PAINTED: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
    static LAST: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Times one paint, from here to its drop.
pub(super) struct PaintClock(pub Instant);

impl Drop for PaintClock {
    fn drop(&mut self) {
        PAINTED.with_borrow_mut(|p| p.push(self.0.elapsed().as_secs_f32() * 1000.0));
    }
}

/// What a run of frames cost, in ms: between frames, to make each list, to paint it.
#[derive(Default)]
pub(super) struct Timings {
    between: Vec<f32>,
    built: Vec<f32>,
}

impl Timings {
    pub fn built(&mut self, started: Instant) {
        self.built.push(started.elapsed().as_secs_f32() * 1000.0);
        if let Some(last) = LAST.with(|l| l.replace(Some(started))) {
            self.between.push(started.duration_since(last).as_secs_f32() * 1000.0);
        }
    }

    pub fn report(&mut self) {
        if self.built.is_empty() {
            return;
        }
        let painted = PAINTED.with_borrow_mut(std::mem::take);
        let said = |name: &str, v: &mut Vec<f32>| {
            v.sort_by(f32::total_cmp);
            let at = |q: usize| {
                v.get((v.len().saturating_sub(1)) * q / 100)
                    .copied()
                    .unwrap_or_default()
            };
            format!("{name} median {:.2} p95 {:.2} max {:.2}", at(50), at(95), at(100))
        };
        eprintln!(
            "fx: {} frames; {}; {}; {} (ms)",
            self.built.len(),
            said("between", &mut self.between),
            said("build", &mut self.built),
            said("paint", &mut { painted }),
        );
        self.built.clear();
        self.between.clear();
        LAST.with(|l| l.set(None));
    }
}
