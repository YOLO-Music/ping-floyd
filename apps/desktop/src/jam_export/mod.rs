//! The jam room's Export popover (#1007), a view of its own: Mixdown or Stems, Song or Cycle, WAV 24/16 or MP3
//! 320/256/192/128, Normalize to −1 dBFS, then the save dialog (a folder for stems), its progress, the result with
//! Show in folder, and a clipping warning. The jam UI's transport opens it:
//!
//! ```ignore
//! let pop = cx.new(|cx| ExportPopover::new(ExportFor { song, cycle, loop_on, solo, dir }, cx));
//! cx.subscribe(&pop, |_, _, _: &DismissEvent, cx| { /* close it */ }).detach();
//! ```
//!
//! and draws it under its button (e.g. in `anchored()`). Escape or the × dismisses it. `set_song` keeps it current.
mod decode;
pub mod drag;
mod run;

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    App, Context, DismissEvent, ElementId, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, PathPromptOptions, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Toggled, Window, div, px, rgb,
};
use pf_core::jam::export::{Format, cycle, file_name, jobs, song_end};
use serde_json::Value;
use tokio::sync::mpsc;

use run::{Ask, Dest, Note, done_text, downloads};

const TEXT: u32 = 0x00cd_d6f4;
const PANEL: u32 = 0x0031_3244;
const ERROR: u32 = 0x00f3_8ba8;
const ACCENT: u32 = 0x0089_b4fa;
const OFF: u32 = 0x0045_475a;

/// What the popover exports from.
pub struct ExportFor {
    /// The open song (`SongVm::song`).
    pub song: Arc<Value>,
    /// The loop bars (1-based, a beat as a fraction), for Cycle.
    pub cycle: (f64, f64),
    /// Loop is on: Cycle is picked when it opens.
    pub loop_on: bool,
    /// Your solo (track ids): the mixdown plays as you hear it.
    pub solo: Vec<Value>,
    /// The jam folder (the file cache is under it).
    pub dir: PathBuf,
}

/// The formats offered, in order.
const FORMATS: [(Format, &str); 6] = [
    (Format::Wav24, "WAV 24"),
    (Format::Wav16, "WAV 16"),
    (Format::Mp3(320), "MP3 320"),
    (Format::Mp3(256), "MP3 256"),
    (Format::Mp3(192), "MP3 192"),
    (Format::Mp3(128), "MP3 128"),
];

/// The popover's line under its controls.
#[derive(Debug, Clone, PartialEq)]
enum Status {
    Idle,
    Busy(String),
    Saved { text: String, last: PathBuf },
    Failed(String),
}

/// The Export popover.
pub struct ExportPopover {
    of: ExportFor,
    stems: bool,
    use_cycle: bool,
    format: Format,
    normalize: bool,
    status: Status,
    focus: FocusHandle,
}

impl EventEmitter<DismissEvent> for ExportPopover {}

impl Focusable for ExportPopover {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ExportPopover {
    /// The popover for `of`: Mixdown, Cycle when Loop is on (else Song), WAV 24, no Normalize (today's defaults).
    pub fn new(of: ExportFor, cx: &mut Context<Self>) -> Self {
        Self {
            use_cycle: of.loop_on,
            of,
            stems: false,
            format: Format::Wav24,
            normalize: false,
            status: Status::Idle,
            focus: cx.focus_handle(),
        }
    }

    /// The song changed while it's open (an edit, someone's take).
    pub fn set_song(&mut self, song: Arc<Value>, cx: &mut Context<Self>) {
        self.of.song = song;
        cx.notify();
    }

    fn busy(&self) -> bool {
        matches!(self.status, Status::Busy(_))
    }

    /// The range picked, in samples.
    fn range(&self) -> (u64, u64) {
        if self.use_cycle {
            cycle(&self.of.song, self.of.cycle.0, self.of.cycle.1)
        } else {
            (0, song_end(&self.of.song))
        }
    }

    /// Export: the save dialog (a folder for stems), then the work on its own thread.
    fn go(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let (from, to) = self.range();
        let jobs = match jobs(&self.of.song, self.stems, from, to) {
            Ok(j) => j,
            Err(e) => return self.say(Status::Failed(e.to_string()), cx),
        };
        let ask = Ask {
            song: self.of.song.clone(),
            jobs,
            from,
            to,
            solo: self.of.solo.clone(),
            format: self.format,
            normalize: self.normalize,
            dir: self.of.dir.clone(),
        };
        let (stems, name) = (
            self.stems,
            format!("{}.{}", file_name(&ask.jobs[0].name), self.format.ext()),
        );
        self.say(Status::Busy("Exporting…".into()), cx);
        cx.spawn(async move |this, cx| {
            let dest = if stems {
                let opts = PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some("Export stems to".into()),
                };
                let rx = cx.update(|cx| cx.prompt_for_paths(opts));
                rx.await
                    .ok()
                    .and_then(Result::ok)
                    .flatten()
                    .and_then(|mut v| v.pop())
                    .map(Dest::Folder)
            } else {
                let rx = cx.update(|cx| cx.prompt_for_new_path(&downloads(), Some(&name)));
                rx.await.ok().and_then(Result::ok).flatten().map(Dest::File)
            };
            let Some(dest) = dest else {
                this.update(cx, |p, cx| p.say(Status::Idle, cx)).ok(); // canceled
                return;
            };
            let (tx, mut notes) = mpsc::unbounded_channel();
            run::start(ask, dest, tx);
            while let Some(n) = notes.recv().await {
                let s = match n {
                    Note::Doing(t) => Status::Busy(t),
                    Note::Done { saved, clipped } => Status::Saved {
                        text: done_text(&saved, clipped),
                        last: saved.last().cloned().unwrap_or_default(),
                    },
                    Note::Failed(e) => Status::Failed(e),
                };
                if this.update(cx, |p, cx| p.say(s, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// The line under the controls: progress, the result with Show in folder, or what went wrong.
    fn status_line(&self) -> Option<gpui::Stateful<gpui::Div>> {
        match &self.status {
            Status::Idle => None,
            Status::Busy(t) => Some(div().id("export-status").role(Role::Status).child(t.clone())),
            Status::Failed(t) => Some(
                div()
                    .id("export-status")
                    .role(Role::Alert)
                    .text_color(rgb(ERROR))
                    .child(t.clone()),
            ),
            Status::Saved { text, last } => {
                let last = last.clone();
                Some(
                    div()
                        .id("export-status")
                        .role(Role::Status)
                        .flex()
                        .gap_2()
                        .child(SharedString::from(text.clone()))
                        .child(
                            div()
                                .id("export-reveal")
                                .role(Role::Link)
                                .aria_label("Show in folder")
                                .focusable()
                                .tab_stop(true)
                                .text_color(rgb(ACCENT))
                                .child("Show in folder")
                                .on_click(move |_, _, cx| cx.reveal_path(&last)),
                        ),
                )
            }
        }
    }

    fn say(&mut self, s: Status, cx: &mut Context<Self>) {
        self.status = s;
        cx.notify();
    }

    /// A segment of one of the popover's choices.
    fn choice(
        id: &'static str,
        label: &'static str,
        on: bool,
        pick: impl Fn(&mut Self) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(ElementId::Name(id.into()))
            .role(Role::RadioButton)
            .aria_label(label)
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .focusable()
            .tab_stop(true)
            .px_3()
            .py_1()
            .rounded_md()
            .bg(rgb(if on { ACCENT } else { OFF }))
            .text_color(rgb(if on { 0x001e_1e2e } else { TEXT }))
            .child(label)
            .on_click(cx.listener(move |p, _, _, cx| {
                if !p.busy() {
                    pick(p);
                    cx.notify();
                }
            }))
    }
}

/// A labelled row of segments.
fn row(label: &'static str, items: Vec<gpui::Stateful<gpui::Div>>) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().w(px(64.)).child(label))
        .child(
            div()
                .id(label)
                .flex()
                .flex_wrap()
                .gap_1()
                .role(Role::RadioGroup)
                .aria_label(label)
                .children(items),
        )
}

impl Render for ExportPopover {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let what = vec![
            Self::choice("export-mixdown", "Mixdown", !self.stems, |p| p.stems = false, cx),
            Self::choice("export-stems", "Stems", self.stems, |p| p.stems = true, cx),
        ];
        let range = vec![
            Self::choice("export-song", "Song", !self.use_cycle, |p| p.use_cycle = false, cx),
            Self::choice("export-cycle", "Cycle", self.use_cycle, |p| p.use_cycle = true, cx),
        ];
        let formats = FORMATS
            .iter()
            .map(|&(f, label)| Self::choice(label, label, self.format == f, move |p| p.format = f, cx))
            .collect();
        let norm = div()
            .id("export-normalize")
            .role(Role::Switch)
            .aria_label("Normalize to −1 dBFS")
            .aria_toggled(if self.normalize { Toggled::True } else { Toggled::False })
            .focusable()
            .tab_stop(true)
            .flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .w(px(28.))
                    .h(px(16.))
                    .rounded_full()
                    .bg(rgb(if self.normalize { ACCENT } else { OFF })),
            )
            .child("Normalize to −1 dBFS")
            .on_click(cx.listener(|p, _, _, cx| {
                p.normalize = !p.normalize;
                cx.notify();
            }));
        let go = div()
            .id("export-go")
            .role(Role::Button)
            .aria_label("Export")
            .aria_disabled(self.busy())
            .focusable()
            .tab_stop(true)
            .px_3()
            .py_1()
            .rounded_md()
            .bg(rgb(if self.busy() { OFF } else { ACCENT }))
            .text_color(rgb(0x001e_1e2e))
            .child(if self.stems { "Export stems…" } else { "Export…" })
            .on_click(cx.listener(|p, _, _, cx| p.go(cx)));
        let close = div()
            .id("export-close")
            .role(Role::Button)
            .aria_label("Close")
            .focusable()
            .tab_stop(true)
            .px_2()
            .child("×")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)));
        let status = self.status_line();
        div()
            .id("export-pop")
            .track_focus(&self.focus)
            .role(Role::Dialog)
            .aria_label("Export")
            .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    cx.emit(DismissEvent);
                }
            }))
            .w(px(420.))
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .bg(rgb(PANEL))
            .text_color(rgb(TEXT))
            .rounded_md()
            .child(div().flex().justify_between().child("Export").child(close))
            .child(row("What", what))
            .child(row("Range", range))
            .child(row("Format", formats))
            .child(norm)
            .child(go)
            .children(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_format_is_one_the_encoders_make() {
        for (f, label) in FORMATS {
            assert!(label.starts_with(&f.ext().to_uppercase()));
            if let Format::Mp3(k) = f {
                assert!(
                    pf_files::encode_mp3(&[vec![0f32; 10]], 48_000, k, &mut |_| {}).is_ok(),
                    "{k}"
                );
            }
        }
    }
}
