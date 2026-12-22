//! An empty MIDI region on an instrument track (#1387), to draw notes on: a double-click in the lane, its right-click
//! menu, or a key at the playhead. The roll opens on it once the room has made it.
use std::time::{Duration, Instant};

use gpui::{Context, Window};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::{JamView, model};

/// How long the room has to make it for the roll to open by itself.
const ARRIVES: Duration = Duration::from_secs(15);

/// A region asked for: the regions there were, and who opens the roll on it.
pub(super) struct Making {
    track: Value,
    start: f64,
    had: Vec<Value>,
    until: Instant,
    open: oneshot::Sender<String>,
}

impl Making {
    /// The ids it holds.
    pub(super) fn ids(&mut self) -> impl Iterator<Item = &mut Value> {
        std::iter::once(&mut self.track).chain(&mut self.had)
    }
}

impl JamView {
    /// One empty bar on track `id` at sample `at`, on the beat with Snap, as a dragged region lands.
    pub(super) fn new_region(&mut self, id: &Value, at: f64, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let Some(s) = self.song.clone() else { return };
        if self.read_only() {
            self.status = Some("Offline: read-only until the room is back.".into());
            return;
        }
        let Some(t) = s.tracks.iter().find(|t| t.id == *id && t.instrument) else {
            self.status = Some("MIDI goes on an instrument track: pick one, or add one with + Track.".into());
            return;
        };
        if self.mix.on {
            self.status = Some("Switch to Jam to make a MIDI region: Mix has no piano roll.".into());
            return;
        }
        let start = model::snap(&s, at.max(0.0), !self.snap);
        let op = json!({ "do": "midi", "track": id, "start": start, "length": s.bar().round(), "notes": [] });
        if let Some(why) = self.held(&s, std::slice::from_ref(&op)) {
            self.status = Some(why);
            return;
        }
        let (open, opened) = oneshot::channel();
        self.making = Some(Making {
            track: id.clone(),
            start,
            had: t.clips.iter().map(|c| c.id.clone()).collect(),
            until: Instant::now() + ARRIVES,
            open,
        });
        self.ops(vec![op]);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(key) = opened.await else { return }; // refused, or another was asked for
            let _ = this.update_in(cx, |s, w, cx| {
                s.sel = [key.clone()].into();
                s.open_roll(key, w, cx);
            });
        })
        .detach();
    }

    /// The same at the playhead, on the picked track.
    pub(super) fn new_region_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = (self.song.as_ref()).and_then(|s| s.tracks.get(self.picked_track(s)));
        let id = picked.map_or(Value::Null, |t| t.id.clone());
        self.new_region(&id, self.now(), window, cx);
    }

    /// Opens the region asked for, once `v` has it from the room (until then its id is a guess).
    pub(super) fn region_made(&mut self, v: &pf_core::jam::vm::JamVm) {
        let Some(m) = &self.making else { return };
        if Instant::now() > m.until {
            self.making = None;
            return;
        }
        let (Some(s), Some(o)) = (&self.song, &v.open) else {
            return;
        };
        let made = (s.tracks.iter().filter(|t| t.id == m.track).flat_map(|t| &t.clips))
            .find(|c| c.midi && c.by == v.me && (c.start - m.start).abs() < 1.0 && !m.had.contains(&c.id));
        if let Some(key) = made.filter(|_| o.pending == 0).map(|c| c.key.clone())
            && let Some(m) = self.making.take()
        {
            let _ = m.open.send(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, MouseButton, MouseDownEvent, TestAppContext, VisualTestContext, point, px};
    use pf_core::jam::vm::LockVm;

    use super::super::RULER_H;
    use super::super::window_tests::{draw, jam, jam_ops, jam_window, open, press, set};
    use super::*;
    use crate::views::harness::Harness;

    const BAR: f64 = 96_000.0;

    /// A keys track with `clips`, and an audio one under it.
    fn tracks(clips: &Value) -> Value {
        json!([
            { "id": 1, "name": "Keys", "sound": { "kind": "keys" }, "clips": clips },
            { "id": 2, "name": "Guitar", "clips": [] },
        ])
    }

    fn empty(id: u32, start: f64) -> Value {
        json!({ "id": id, "by": "", "start": start, "length": BAR, "v": 1, "stale": true, "notes": [] })
    }

    fn room(name: &str, clips: &Value, cx: &mut TestAppContext) -> (Harness, VisualTestContext) {
        let (mut h, mut v) = jam_window(name, &tracks(clips), cx);
        jam(&h, &mut v, |j, w, cx| w.focus(&j.focus, cx));
        draw(&mut v);
        jam_ops(&mut h, &mut v);
        (h, v)
    }

    fn double_click(h: &Harness, v: &mut VisualTestContext, at: f64, track: usize) {
        let position = jam(h, v, |j, _, _| {
            let s = j.song.clone().unwrap();
            let row = model::rows(&s, j.size(), j.own_heights(), &j.folders)[track];
            #[allow(clippy::cast_possible_truncation)]
            let x = j.geo.x(at) as f32;
            j.bounds.get().origin + point(px(x), px(RULER_H + row.y + row.h / 2.0))
        });
        for click_count in [1, 2] {
            v.simulate_event(MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::none(),
                click_count,
                first_mouse: false,
            });
            v.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
        }
        draw(v);
    }

    fn made(start: f64) -> Value {
        json!({ "do": "midi", "track": 1, "start": start, "length": BAR, "notes": [] })
    }

    fn rolled(h: &Harness, v: &mut VisualTestContext) -> Option<String> {
        jam(h, v, |j, _, _| j.roll.open.as_ref().map(|o| o.clip.clone()))
    }

    #[gpui::test]
    fn a_double_click_makes_a_bar_on_the_beat_and_the_roll_opens_once_the_room_has_it(cx: &mut TestAppContext) {
        let (mut h, mut v) = room("jam-new-region", &json!([]), cx);
        double_click(&h, &mut v, 50_000.0, 0);
        assert_eq!(jam_ops(&mut h, &mut v), [made(48_000.0)], "one change: one undo step");
        // shown at once with a guessed id: a friend's region may turn out to have it
        let mut guess = open(&tracks(&json!([empty(9, 48_000.0)])));
        guess.open.as_mut().unwrap().pending = 1;
        set(&h, guess, &mut v);
        assert_eq!(rolled(&h, &mut v), None);
        let mut bobs = empty(9, 48_000.0);
        bobs["by"] = json!("Bob");
        set(&h, open(&tracks(&json!([bobs, empty(10, 48_000.0)]))), &mut v);
        draw(&mut v);
        assert_eq!(rolled(&h, &mut v).as_deref(), Some("10"));
        assert!(jam(&h, &mut v, |j, w, _| j.roll.focus.is_focused(w)));
        // once only: closed, it stays closed
        v.simulate_keystrokes("escape");
        set(&h, open(&tracks(&json!([empty(10, 48_000.0)]))), &mut v);
        assert_eq!(rolled(&h, &mut v), None);
        // an audio track takes none
        double_click(&h, &mut v, 50_000.0, 1);
        assert_eq!(jam_ops(&mut h, &mut v), Vec::<Value>::new());
    }

    #[gpui::test]
    fn the_key_and_the_right_click_menu_make_one_too(cx: &mut TestAppContext) {
        let (mut h, mut v) = room("jam-new-region-key", &json!([]), cx);
        jam(&h, &mut v, |j, _, _| {
            j.track = Some("1".into());
            j.seek(BAR);
        });
        v.simulate_keystrokes("shift-e");
        assert_eq!(jam_ops(&mut h, &mut v), [made(BAR)]);
        jam(&h, &mut v, |j, _, _| j.track = Some("2".into()));
        v.simulate_keystrokes("shift-e");
        assert_eq!(jam_ops(&mut h, &mut v), Vec::<Value>::new());
        let said = jam(&h, &mut v, |j, _, _| j.status.take()).unwrap();
        assert!(said.contains("instrument track"), "{said}");
        // the right-click menu's row, on an instrument track only
        for (y, listed) in [(30.0, true), (120.0, false)] {
            let at = jam(&h, &mut v, |j, _, _| {
                j.bounds.get().origin + point(px(0.), px(RULER_H + y))
            });
            v.simulate_mouse_down(at + point(px(1.), px(0.)), MouseButton::Right, Modifiers::none());
            draw(&mut v);
            assert_eq!(v.debug_bounds("menu-row-New MIDI region here").is_some(), listed);
            if listed {
                press(&mut v, "menu-row-New MIDI region here");
                assert_eq!(jam_ops(&mut h, &mut v), [made(0.0)]);
            }
        }
    }

    #[gpui::test]
    fn someone_recording_on_the_track_is_waited_for(cx: &mut TestAppContext) {
        let (mut h, mut v) = room("jam-new-region-held", &json!([]), cx);
        jam(&h, &mut v, |j, _, _| {
            j.vm.open.as_mut().unwrap().locks = vec![LockVm {
                name: "Robin".into(),
                tracks: Some(vec![json!(1)]),
                mine: false,
            }];
        });
        double_click(&h, &mut v, 50_000.0, 0);
        assert_eq!(jam_ops(&mut h, &mut v), Vec::<Value>::new());
        assert_eq!(
            jam(&h, &mut v, |j, _, _| j.status.clone()).as_deref(),
            Some("Robin is recording on “Keys”: wait for the take.")
        );
    }
}
