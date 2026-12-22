//! The timeline's zoom and the tracks' heights, by button, wheel and pinch.
use super::model::{RULER_H, rows, size_step};
use super::{JamView, model, un};
use gpui::{Context, PinchEvent, ScrollEvent, Window, px};
use pf_core::jam::state::JamCmd;
use pf_core::jam::vm::TrackSize;
use std::collections::BTreeMap;

impl JamView {
    /// This song's track height: the one chosen here, else the default.
    pub(super) fn size(&self) -> TrackSize {
        let l = &self.vm.layout;
        (self.song.as_ref())
            .and_then(|s| l.sizes.get(&s.id))
            .copied()
            .unwrap_or(l.size)
    }

    /// The tracks' own heights in this song (their bottom edge dragged), over its size.
    pub(super) fn own_heights(&self) -> &BTreeMap<String, u32> {
        static NONE: BTreeMap<String, u32> = BTreeMap::new();
        if self.size_drag.is_some() {
            return &self.live;
        }
        (self.song.as_ref())
            .and_then(|s| self.vm.layout.tracks.get(&s.id))
            .unwrap_or(&NONE)
    }

    /// Every track this height (dragged ones too), kept for this song on this device.
    pub(super) fn set_size_to(&self, size: TrackSize) {
        let Some(s) = self.song.as_ref() else { return };
        let mut layout = self.vm.layout.clone();
        layout.sizes.insert(s.id.clone(), size);
        layout.tracks.remove(&s.id);
        self.send(JamCmd::Layout(layout));
    }

    /// Settings > Default track height: for songs you haven't sized on this device.
    pub fn set_default_size(&mut self, size: TrackSize) {
        self.vm.layout.size = size;
        self.send(JamCmd::Layout(self.vm.layout.clone()));
    }

    /// The default height now.
    pub fn default_size(&self) -> TrackSize {
        self.vm.layout.size
    }

    /// A track's own height kept for this song on this device (none: back to the song's size).
    pub(super) fn set_track_h(&mut self, key: &str, h: Option<u32>) {
        let Some(s) = self.song.as_ref() else { return };
        let mut layout = self.vm.layout.clone();
        let own = layout.tracks.entry(s.id.clone()).or_default();
        match h {
            Some(h) => own.insert(key.to_owned(), h),
            None => own.remove(key),
        };
        if own.is_empty() {
            layout.tracks.remove(&s.id);
        }
        self.vm.layout = layout.clone();
        self.send(JamCmd::Layout(layout));
    }

    pub(super) fn set_size(&self, up: bool) {
        if let Some(size) = size_step(self.size(), up) {
            self.set_size_to(size);
        }
    }

    /// Shift+Z: the tallest size that shows every track (open take folders counted) in the view, else S.
    pub(super) fn fit_tracks(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        let view = un(self.bounds.get().size.height) - RULER_H;
        let fits = |size| {
            rows(&s, size, &BTreeMap::new(), &self.folders)
                .last()
                .is_none_or(|r| r.y + r.h <= view)
        };
        let best = [TrackSize::Xl, TrackSize::L, TrackSize::M]
            .into_iter()
            .find(|z| fits(*z));
        self.set_size_to(best.unwrap_or(TrackSize::S));
        self.y0 = 0.0;
        cx.notify();
    }

    pub(super) fn zoom(&mut self, k: f64, cx: &mut Context<Self>) {
        // around the playhead when it's in view, else the middle
        let x = self.geo.x(self.now());
        let ax = if (0.0..=self.geo.width).contains(&x) {
            x
        } else {
            self.geo.width / 2.0
        };
        self.geo.zoom(k, ax);
        cx.notify();
    }

    /// Z: the selection, or the whole song, fills the view.
    pub(super) fn fit(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        let picked = model::picked(&s, &self.sel);
        let (a, b) = if picked.is_empty() {
            (0.0, s.end().max(s.bar() * 8.0))
        } else {
            (
                picked.iter().map(|(_, c)| c.start).fold(f64::INFINITY, f64::min),
                picked.iter().map(|(_, c)| c.end()).fold(0.0, f64::max),
            )
        };
        self.geo.fit(a, b);
        cx.notify();
    }

    pub(super) fn wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let d = e.delta.pixel_delta(px(20.));
        let (dx, dy) = (f64::from(f32::from(d.x)), f32::from(d.y));
        let (x, _) = self.local(e.position);
        if e.modifiers.secondary(cx) || e.modifiers.control {
            // Ctrl/⌘ + wheel (Windows' trackpad pinch) zooms around the pointer
            self.geo.zoom((f64::from(dy) * 0.004).exp(), x);
        } else if e.modifiers.alt {
            if dy.abs() > 0.5 {
                self.set_size(dy > 0.0);
            }
        } else if e.modifiers.shift && dx == 0.0 {
            self.geo.scroll(-f64::from(dy));
        } else {
            self.geo.scroll(-dx);
            let total = self.song.as_ref().map_or(0.0, |s| {
                rows(s, self.size(), self.own_heights(), &self.folders)
                    .last()
                    .map_or(0.0, |r| r.y + r.h)
            });
            let view = un(self.bounds.get().size.height) - RULER_H;
            self.y0 = (self.y0 - dy).clamp(0.0, (total - view + 40.0).max(0.0));
        }
        cx.notify();
    }

    /// A trackpad's pinch (macOS) zooms around its centre.
    pub(super) fn pinch(&mut self, e: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (x, _) = self.local(e.position);
        self.geo.zoom(f64::from(1.0 + e.delta).max(0.1), x);
        cx.notify();
    }
}
