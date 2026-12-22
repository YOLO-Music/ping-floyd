//! A test copy's (`--features smoke`) view of the effects: `{"do":"fx",…}` holds them at one moment, to set beside
//! today's app, and with `bench` times their frames (`views/drive.rs`).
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
