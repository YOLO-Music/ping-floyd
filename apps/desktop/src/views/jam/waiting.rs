//! Takes held for an answer (#1515, Song settings > Upload takes: Ask each time): one box for every recording that
//! waits, in the song list and in a song. "Not now" (or Esc) folds it to a line that opens it again.
use std::collections::BTreeSet;

use gpui::{
    Context, InteractiveElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, div, rgb,
};
use pf_core::jam::state::JamCmd;
use pf_core::jam::vm::WaitingVm;

use super::bar::btn;
use super::model::{RATE, Song};
use super::questions::Gone;
use super::xfer::Ghost;
use super::{JamView, u};
use crate::palette::pal;
use crate::widgets::notice;

#[derive(Default)]
pub(super) struct Waits {
    /// The box is open: it opens by itself for a recording not seen yet.
    open: bool,
    seen: BTreeSet<String>,
}

impl Waits {
    pub(super) fn note(&mut self, waiting: &[WaitingVm]) {
        self.open |= waiting.iter().any(|w| !self.seen.contains(&w.id));
        self.seen = waiting.iter().map(|w| w.id.clone()).collect();
    }
}

/// Where each waiting take will land in `song`, drawn on the timeline.
pub(super) fn ghosts<'a>(waiting: &'a [WaitingVm], song: &'a Song) -> impl Iterator<Item = Ghost> + 'a {
    (waiting.iter())
        .filter(|w| w.song == song.id)
        .flat_map(|w| w.takes.iter().map(|t| (&w.id, t)))
        .map(|(id, t)| Ghost {
            id: format!("ask:{id}"),
            ti: (t.track.as_ref()).and_then(|id| song.tracks.iter().position(|k| &k.id == id)),
            start: t.start,
            len: t.length,
            wait: true,
            p: None,
            held: true,
        })
}

fn clock(samples: f64) -> String {
    let s = (samples / RATE).round().max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Which take a row asks about: its song, how long it is and from where.
pub(super) fn words(w: &WaitingVm, name: Option<&str>) -> String {
    let song = name.map_or_else(|| "a song that isn't listed".to_owned(), |n| format!("“{n}”"));
    let from = w.takes.iter().map(|t| t.start).fold(f64::INFINITY, f64::min);
    let to = w.takes.iter().map(|t| t.start + t.length).fold(0.0, f64::max);
    let tracks = match w.takes.len() {
        1 => String::new(),
        n => format!(", in {n} parts"),
    };
    format!(
        "Upload your take in {song} ({} from {}{tracks})? It's only on this computer: friends can't hear it yet.",
        clock(to - from),
        clock(from),
    )
}

impl JamView {
    /// Esc is "Not now": true when it folded the box.
    pub(super) fn put_off(&mut self) -> bool {
        !self.vm.waiting.is_empty() && std::mem::take(&mut self.waits.open)
    }

    pub(super) fn render_waiting(&self, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let n = self.vm.waiting.len();
        // not over a take under way: its own files are still landing
        if n == 0 || self.rec.busy() {
            return None;
        }
        let line = |id: &'static str| div().id(id).flex().flex_wrap().items_center().gap_2();
        let flip = |open: bool| {
            move |s: &mut Self, _: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut Context<Self>| {
                s.waits.open = open;
                cx.notify();
            }
        };
        let panel = div()
            .id("jam-waiting")
            .role(Role::Group)
            .aria_label("Takes waiting to upload")
            .debug_selector(|| "jam-waiting".into())
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .max_h(u(160.))
            .overflow_y_scroll()
            .accessibility_id(crate::widgets::SCROLLS)
            .bg(rgb(pal().panel));
        if !self.waits.open {
            let text = match n {
                1 => "A take is waiting to upload: only on this computer.".to_owned(),
                n => format!("{n} takes are waiting to upload: only on this computer."),
            };
            let review = btn("jam-waiting-review", "Answer…", "Answer the takes waiting to upload")
                .debug_selector(|| "jam-waiting-review".into())
                .on_click(cx.listener(flip(true)));
            return Some(
                panel.child(
                    line("jam-waiting-fold")
                        .child(notice::line("jam-waiting-line", text))
                        .child(review),
                ),
            );
        }
        let rows = self.vm.waiting.iter().enumerate().map(|(i, w)| {
            let name = self.vm.songs.iter().find(|s| s.id == w.song).map(|s| s.name.as_str());
            let (yes, no) = (w.id.clone(), w.id.clone());
            let upload = btn(("jam-upload", i), "Upload", "Upload this take for everyone")
                .debug_selector(move || format!("jam-upload-{i}"))
                .on_click(cx.listener(move |s, _, _, cx| {
                    let recording = yes.clone();
                    s.send(JamCmd::Answer {
                        recording,
                        upload: true,
                    });
                    cx.notify();
                }));
            let discard = btn(("jam-discard-held", i), "Discard…", "Discard this take: asks first")
                .debug_selector(move || format!("jam-discard-held-{i}"))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(Gone::Take(no.clone()))));
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(notice::line(("jam-waiting-row", i), words(w, name)))
                .child(upload)
                .child(discard)
        });
        let later = btn(
            "jam-waiting-later",
            "Not now",
            "Keep the takes waiting on this computer",
        )
        .debug_selector(|| "jam-waiting-later".into())
        .on_click(cx.listener(flip(false)));
        Some(panel.children(rows).child(div().flex().child(later)))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use pf_core::Command;
    use pf_core::jam::state::JamCmd;
    use pf_core::jam::vm::{JamVm, WaitingTake, WaitingVm};
    use serde_json::json;

    use super::super::window_tests::{draw, jam, jam_window, open};
    use crate::views::harness::Harness;

    fn waiting(id: &str) -> WaitingVm {
        WaitingVm {
            id: id.into(),
            song: "s1".into(),
            takes: vec![WaitingTake {
                track: Some(json!(1)),
                start: 48_000.0,
                length: 96_000.0,
            }],
        }
    }

    fn with(ids: &[&str]) -> JamVm {
        let mut vm = open(&json!([{ "id": 1, "name": "Gtr", "clips": [] }]));
        vm.waiting = ids.iter().map(|id| waiting(id)).collect();
        vm
    }

    fn room(name: &str, cx: &mut TestAppContext) -> (Harness, VisualTestContext) {
        let (mut h, mut v) = jam_window(name, &json!([]), cx);
        jam(&h, &mut v, |j, _, cx| j.set_vm(with(&["r1", "r2"]), cx));
        draw(&mut v);
        answers(&mut h);
        (h, v)
    }

    fn click(v: &mut VisualTestContext, what: &'static str) {
        let at = v.debug_bounds(what).unwrap_or_else(|| panic!("no {what}")).center();
        v.simulate_click(at, Modifiers::none());
        draw(v);
    }

    fn answers(h: &mut Harness) -> Vec<(String, bool)> {
        std::iter::from_fn(|| h.commands.try_recv().ok())
            .filter_map(|c| match c {
                Command::Jam(JamCmd::Answer { recording, upload }) => Some((recording, upload)),
                _ => None,
            })
            .collect()
    }

    #[gpui::test]
    fn not_now_and_escape_keep_the_takes_and_a_line_opens_the_box_again(cx: &mut TestAppContext) {
        let (mut h, mut v) = room("ask-later", cx);
        assert!(v.debug_bounds("jam-upload-1").is_some(), "one box for both");
        click(&mut v, "jam-waiting-later");
        assert!(v.debug_bounds("jam-upload-0").is_none());
        // a repaint of the same takes leaves it folded
        jam(&h, &mut v, |j, _, cx| j.set_vm(with(&["r1", "r2"]), cx));
        draw(&mut v);
        assert!(v.debug_bounds("jam-upload-0").is_none());
        click(&mut v, "jam-waiting-review");
        jam(&h, &mut v, |j, w, cx| w.focus(&j.focus, cx));
        v.simulate_keystrokes("escape");
        draw(&mut v);
        assert!(v.debug_bounds("jam-upload-0").is_none() && v.debug_bounds("jam-waiting-review").is_some());
        assert_eq!(answers(&mut h), [], "nothing is uploaded or discarded");
        // a new recording opens it again
        jam(&h, &mut v, |j, _, cx| j.set_vm(with(&["r1", "r2", "r3"]), cx));
        draw(&mut v);
        click(&mut v, "jam-upload-2");
        assert_eq!(answers(&mut h), [("r3".to_owned(), true)]);
    }

    #[gpui::test]
    fn discard_asks_first_and_only_its_yes_discards(cx: &mut TestAppContext) {
        let (mut h, mut v) = room("ask-discard", cx);
        click(&mut v, "jam-discard-held-0");
        click(&mut v, "confirm-no");
        assert_eq!(answers(&mut h), []);
        click(&mut v, "jam-discard-held-1");
        v.simulate_keystrokes("escape");
        draw(&mut v);
        assert!(v.debug_bounds("confirm-yes").is_none(), "Esc closes it");
        assert_eq!(answers(&mut h), []);
        click(&mut v, "jam-discard-held-1");
        click(&mut v, "confirm-yes");
        assert_eq!(answers(&mut h), [("r2".to_owned(), false)]);
    }

    #[gpui::test]
    fn the_song_list_asks_too(cx: &mut TestAppContext) {
        let (h, mut v) = room("ask-list", cx);
        let vm = JamVm {
            waiting: vec![waiting("r1")],
            ..JamVm::default()
        };
        jam(&h, &mut v, |j, _, cx| j.set_vm(vm, cx));
        draw(&mut v);
        assert!(v.debug_bounds("jam-upload-0").is_some());
    }

    #[gpui::test]
    fn upload_takes_is_picked_in_song_settings(cx: &mut TestAppContext) {
        let (h, mut v) = jam_window("ask-setting", &json!([]), cx);
        jam(&h, &mut v, |j, w, cx| j.toggle_bars(w, cx));
        draw(&mut v);
        assert!(!jam(&h, &mut v, |j, _, _| j.rec.ask_upload), "right away unless asked");
        click(&mut v, "jam-set-upload-1");
        assert!(jam(&h, &mut v, |j, _, _| j.rec.ask_upload));
        click(&mut v, "jam-set-upload-0");
        assert!(!jam(&h, &mut v, |j, _, _| j.rec.ask_upload));
    }

    #[test]
    fn a_row_says_which_take_and_that_friends_cant_hear_it() {
        assert_eq!(
            super::words(&waiting("r1"), Some("Blue")),
            "Upload your take in “Blue” (0:02 from 0:01)? It's only on this computer: friends can't hear it yet."
        );
    }
}
