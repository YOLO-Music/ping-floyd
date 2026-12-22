//! The jam room's Export popover (#1007), a view of its own: Mixdown or Stems, Song or Cycle, WAV 24/16 or MP3
//! 320/256/192/128, Normalize to −1 dBFS, then the save dialog (a folder for stems), its progress with Cancel, the
//! result with Show in folder, and a clipping warning; or "Bounce to a new track": the mixdown back into the song.
//! Every track goes through its inserts, as you hear it. The jam UI's transport opens it:
//!
//! ```ignore
//! let pop = cx.new(|cx| ExportPopover::new(ExportFor { song, cycle, loop_on, dir, heard, bounce, room }, cx));
//! cx.subscribe(&pop, |_, _, _: &DismissEvent, cx| { /* close it */ }).detach();
//! ```
//!
//! and draws it under its button (e.g. in `anchored()`). Escape or the × dismisses it. `set_song` keeps it current.
mod decode;
pub mod drag;
mod run;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use gpui::{
    App, Context, DismissEvent, ElementId, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, PathPromptOptions, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Toggled, Window, div, rgb,
};
use pf_core::jam::export::{Format, cycle, file_name, jobs, song_end};
use serde_json::Value;
use tokio::sync::mpsc;

pub use run::Heard;
pub(crate) use run::downloads;
use run::{Ask, Dest, Note, done_text};

use crate::palette::pal;
use crate::widgets::a11y::focus_ring;

/// Asks how many bytes a new track may have, or why there can't be one.
type Room = Box<dyn Fn(&App) -> Result<f64, String>>;

/// What the popover exports from.
pub struct ExportFor {
    /// The open song (`SongVm::song`).
    pub song: Arc<Value>,
    /// The loop bars (1-based, a beat as a fraction), for Cycle.
    pub cycle: (f64, f64),
    /// Loop is on: Cycle is picked when it opens.
    pub loop_on: bool,
    /// The jam folder (the file cache is under it).
    pub dir: PathBuf,
    /// Your racks, Dry flips and solo, asked for when an Export starts.
    pub heard: Box<dyn Fn(&App) -> Heard>,
    /// The song takes a new track (not read-only): "Bounce to a new track" shows.
    pub bounce: bool,
    /// The most bytes a new track's file may have now, or why the song takes none.
    pub room: Room,
}

/// "Bounce to a new track" is done: the mixdown's file, to import at sample `start`.
pub struct Bounced {
    /// "Mixdown.flac", in a folder of its own.
    pub path: PathBuf,
    /// Where its first sample goes.
    pub start: u64,
    /// It went over full scale and was cut there.
    pub clipped: bool,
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
#[allow(clippy::struct_excessive_bools, reason = "independent choices, each on the surface")]
pub struct ExportPopover {
    of: ExportFor,
    stems: bool,
    use_cycle: bool,
    format: Format,
    normalize: bool,
    status: Status,
    /// Stops the work under way.
    cancel: Arc<AtomicBool>,
    focus: FocusHandle,
    /// Not drawn yet: it takes focus on the first draw.
    opened: bool,
}

/// Gone (another song, the song or its window closed): the work ends, and with it its plug-ins' process.
impl Drop for ExportPopover {
    fn drop(&mut self) {
        self.cancel.store(true, Relaxed);
    }
}

impl EventEmitter<DismissEvent> for ExportPopover {}
impl EventEmitter<Bounced> for ExportPopover {}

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
            cancel: Arc::default(),
            focus: cx.focus_handle(),
            opened: true,
        }
    }

    /// The song changed while it's open (an edit, someone's take).
    pub fn set_song(&mut self, song: Arc<Value>, cx: &mut Context<Self>) {
        self.of.song = song;
        cx.notify();
    }

    /// Exporting (or its save dialog is up): it stays open.
    pub fn busy(&self) -> bool {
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

    /// Export: the save dialog (a folder for stems), then the work on its own thread. `bounce`: the mixdown as a FLAC
    /// for a new track instead, no dialog.
    fn go(&mut self, bounce: bool, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if bounce && let Err(e) = (self.of.room)(cx) {
            return self.say(Status::Failed(e), cx); // before the work, not after
        }
        let (from, to) = self.range();
        let stems = self.stems && !bounce;
        let mut jobs = match jobs(&self.of.song, stems, from, to) {
            Ok(j) => j,
            Err(e) => return self.say(Status::Failed(e.to_string()), cx),
        };
        if bounce {
            jobs[0].name = "Mixdown".into(); // the new track's name
        }
        self.cancel = Arc::default();
        let ask = Ask {
            song: self.of.song.clone(),
            jobs,
            from,
            to,
            heard: (self.of.heard)(cx),
            tail: !self.use_cycle,
            format: if bounce { Format::Flac } else { self.format },
            normalize: self.normalize,
            dir: self.of.dir.clone(),
            cancel: self.cancel.clone(),
        };
        let name = format!("{}.{}", file_name(&ask.jobs[0].name), ask.format.ext());
        // the import reads it from here until it's in the room; pruned with the pasted regions
        let keep = bounce.then(|| {
            let ms = std::time::UNIX_EPOCH.elapsed().map_or(0, |t| t.as_millis());
            ask.dir.join("paste").join(format!("bounce-{ms}"))
        });
        self.say(Status::Busy("Exporting…".into()), cx);
        cx.spawn(async move |this, cx| {
            let dest = if let Some(dir) = keep {
                (std::fs::create_dir_all(&dir).map_err(|e| format!("Export failed: {e}")))
                    .map(|()| Some(Dest::Folder(dir)))
            } else if stems {
                let opts = PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some("Export stems to".into()),
                };
                let rx = cx.update(|cx| cx.prompt_for_paths(opts));
                picked(rx.await).map(|d| d.and_then(|mut v| v.pop()).map(Dest::Folder))
            } else {
                let rx = cx.update(|cx| cx.prompt_for_new_path(&downloads(), Some(&name)));
                picked(rx.await).map(|d| d.map(Dest::File))
            };
            let dest = match dest {
                Ok(Some(d)) => d,
                Ok(None) => return this.update(cx, |p, cx| p.say(Status::Idle, cx)).unwrap_or(()), // canceled
                Err(e) => return this.update(cx, |p, cx| p.say(Status::Failed(e), cx)).unwrap_or(()),
            };
            let (tx, mut notes) = mpsc::unbounded_channel();
            run::start(ask, dest, tx);
            while let Some(n) = notes.recv().await {
                let s = match n {
                    Note::Done { saved, clipped } if bounce => {
                        let path = saved.into_iter().next_back().unwrap_or_default();
                        this.update(cx, |p, cx| p.bounced(path, from, clipped, cx)).ok();
                        return;
                    }
                    Note::Canceled { saved: 0 } => Status::Idle,
                    Note::Canceled { saved } => Status::Failed(format!("Canceled: {saved} of the stems are saved.")),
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
            // the work died without a word (a panic): never left on "Exporting…"
            this.update(cx, |p, cx| {
                if p.busy() {
                    p.say(Status::Failed("Export failed.".into()), cx);
                }
            })
            .ok();
            // the result stays up a while (Show in folder), then the popover closes as today's does
            cx.background_executor().timer(std::time::Duration::from_secs(8)).await;
            this.update(cx, |p, cx| {
                if matches!(p.status, Status::Saved { .. }) {
                    p.dismiss(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Export…, and beside it Bounce to a new track, or Cancel while it works.
    fn buttons(&self, cx: &mut Context<Self>) -> gpui::Div {
        let go = focus_ring(div().id("export-go"))
            .role(Role::Button)
            .aria_label("Export")
            .aria_disabled(self.busy())
            .focusable()
            .tab_stop(true)
            .px_3()
            .py_1()
            .rounded_md()
            .bg(rgb(if self.busy() { pal().row } else { pal().accent }))
            .text_color(rgb(pal().on_accent))
            .child(if self.stems { "Export stems…" } else { "Export…" })
            .on_click(cx.listener(|p, _, _, cx| p.go(false, cx)));
        let second = |id: &'static str, label: &'static str| {
            focus_ring(div().id(id))
                .role(Role::Button)
                .aria_label(label)
                .focusable()
                .tab_stop(true)
                .px_3()
                .py_1()
                .rounded_md()
                .bg(rgb(pal().row))
                .child(label)
        };
        let other = if self.busy() {
            // the save dialog may still be up: its own Cancel is there
            Some(second("export-cancel", "Cancel").on_click(cx.listener(|p, _, _, cx| {
                p.cancel.store(true, Relaxed);
                p.say(Status::Busy("Canceling…".into()), cx);
            })))
        } else {
            (self.of.bounce).then(|| {
                second("export-bounce", "Bounce to a new track").on_click(cx.listener(|p, _, _, cx| p.go(true, cx)))
            })
        };
        div().flex().gap_2().child(go).children(other)
    }

    /// The line under the controls: progress, the result with Show in folder, or what went wrong.
    fn status_line(&self, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        match &self.status {
            Status::Idle => None,
            Status::Busy(t) => Some(div().id("export-status").role(Role::Status).child(t.clone())),
            Status::Failed(t) => Some(
                div()
                    .id("export-status")
                    .role(Role::Alert)
                    .text_color(rgb(pal().error))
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
                            focus_ring(div().id("export-reveal"))
                                .role(Role::Link)
                                .aria_label("Show in folder")
                                .focusable()
                                .tab_stop(true)
                                .text_color(rgb(pal().accent))
                                .child("Show in folder")
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if !crate::platform::TEST_COPY.load(std::sync::atomic::Ordering::Relaxed) {
                                        cx.reveal_path(&last);
                                    }
                                    s.dismiss(cx); // today's popover closes once it is done
                                })),
                        ),
                )
            }
        }
    }

    /// The mixdown is made: to the song, if it still takes a file of that size.
    fn bounced(&mut self, path: PathBuf, start: u64, clipped: bool, cx: &mut Context<Self>) {
        if self.cancel.load(Relaxed) {
            // pressed once the file was already being written
            let _ = std::fs::remove_file(&path);
            return self.say(Status::Idle, cx);
        }
        let size = std::fs::metadata(&path).map_or(0, |m| m.len());
        if let Err(e) = (self.of.room)(cx).and_then(|most| fits(size, most)) {
            let _ = std::fs::remove_file(&path);
            return self.say(Status::Failed(e), cx);
        }
        self.status = Status::Idle;
        cx.emit(Bounced { path, start, clipped });
        cx.emit(DismissEvent);
    }

    /// Escape or ×: not while exporting, whose result (where it went, whether it clipped) must be seen.
    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if !self.busy() {
            cx.emit(DismissEvent);
        }
    }

    fn say(&mut self, s: Status, cx: &mut Context<Self>) {
        self.status = s;
        cx.notify();
    }

    /// A segment of one of the popover's choices.
    fn choice(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        pick: impl Fn(&mut Self) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let busy = self.busy();
        focus_ring(div().id(ElementId::Name(id.into())))
            .role(Role::RadioButton)
            .aria_label(label)
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .aria_disabled(busy)
            .focusable()
            .tab_stop(true)
            .px_3()
            .py_1()
            .rounded_md()
            .bg(rgb(if on { pal().accent } else { pal().row }))
            .text_color(rgb(if on { pal().on_accent } else { pal().text }))
            .child(label)
            .on_click(cx.listener(move |p, _, _, cx| {
                if !p.busy() {
                    pick(p);
                    cx.notify();
                }
            }))
    }
}

/// Whether a bounce of `size` bytes goes into the song, where a file may have `most`; else what to do instead.
#[allow(clippy::cast_precision_loss)] // a file size
fn fits(size: u64, most: f64) -> Result<(), String> {
    let mb = |b: f64| b / 1_048_576.0;
    if size as f64 <= most {
        return Ok(());
    }
    Err(format!(
        "The mixdown is {:.0} MB and the room has space for {:.0} MB: Export… saves it to a file instead.",
        mb(size as f64).ceil(),
        mb(most).floor()
    ))
}

/// A dialog's answer: the pick, `None` if canceled, or why the dialog couldn't open (no portal on Linux).
fn picked<T>(r: Result<anyhow::Result<Option<T>>, impl std::fmt::Debug>) -> Result<Option<T>, String> {
    match r {
        Ok(Ok(p)) => Ok(p),
        Ok(Err(e)) => Err(format!("The save dialog couldn't open: {e}")),
        Err(_) => Ok(None),
    }
}

/// Save to a file (a take the room won't take, or whose song is gone): a copy of `from` where the save dialog says,
/// by default `Downloads/<name>.<its ext>`. The file saved; `None` if canceled. Then `JamCmd::Discard` drops the take
/// if the user wants it gone from the outbox.
pub async fn save_file(from: PathBuf, name: &str, cx: &mut gpui::AsyncApp) -> Result<Option<PathBuf>, String> {
    let ext = from.extension().map_or_default(|e| e.to_string_lossy().into_owned());
    let suggested = format!("{}.{ext}", file_name(name));
    let rx = cx.update(|cx| cx.prompt_for_new_path(&downloads(), Some(&suggested)));
    let Some(to) = picked(rx.await)? else { return Ok(None) };
    let copy = move || run::replace(&to, &ext, |part| std::fs::copy(&from, part).map(drop));
    // a take is up to 1 GB: copied off the UI thread
    let done = cx.background_executor().spawn(async move { copy() }).await;
    done.map(Some).map_err(|e| format!("Couldn't save the take: {e}"))
}

/// A labelled row of segments.
fn row(label: &'static str, items: Vec<gpui::Stateful<gpui::Div>>) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().w(gpui::rems(64. / 16.)).child(label))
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.opened) {
            window.focus(&self.focus, cx); // Escape and Tab reach it at once, wherever the host draws it
        }
        let what = vec![
            self.choice("export-mixdown", "Mixdown", !self.stems, |p| p.stems = false, cx),
            self.choice("export-stems", "Stems", self.stems, |p| p.stems = true, cx),
        ];
        let range = vec![
            self.choice("export-song", "Song", !self.use_cycle, |p| p.use_cycle = false, cx),
            self.choice("export-cycle", "Cycle", self.use_cycle, |p| p.use_cycle = true, cx),
        ];
        let formats = FORMATS
            .iter()
            .map(|&(f, label)| self.choice(label, label, self.format == f, move |p| p.format = f, cx))
            .collect();
        let norm = focus_ring(div().id("export-normalize"))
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
                    .w(gpui::rems(28. / 16.))
                    .h(gpui::rems(1.))
                    .rounded_full()
                    .bg(rgb(if self.normalize { pal().accent } else { pal().row })),
            )
            .child("Normalize to −1 dBFS")
            .on_click(cx.listener(|p, _, _, cx| {
                if !p.busy() {
                    p.normalize = !p.normalize;
                    cx.notify();
                }
            }));
        let close = focus_ring(div().id("export-close"))
            .role(Role::Button)
            .aria_label("Close")
            .focusable()
            .tab_stop(true)
            .px_2()
            .child(crate::widgets::icon("x", 14., gpui::rgb(pal().muted)))
            .on_click(cx.listener(|p, _, _, cx| p.dismiss(cx)));
        let status = self.status_line(cx);
        div()
            .id("export-pop")
            .occlude() // a click on it is never the timeline's behind it
            .track_focus(&self.focus)
            .role(Role::Dialog)
            .aria_label("Export")
            .on_key_down(cx.listener(|p, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    p.dismiss(cx);
                }
            }))
            .w(gpui::rems(420. / 16.))
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .bg(rgb(pal().panel))
            .text_color(rgb(pal().text))
            .rounded_md()
            .child(div().flex().justify_between().child("Export").child(close))
            .child(row("What", what))
            .child(row("Range", range))
            .child(row("Format", formats))
            .child(norm)
            .child(self.buttons(cx))
            .children(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bounce_too_big_for_the_room_says_so() {
        assert_eq!(fits(1_048_576, 1_048_576.0), Ok(()));
        assert_eq!(
            fits(62 * 1_048_576, 50.0 * 1_048_576.0).unwrap_err(),
            "The mixdown is 62 MB and the room has space for 50 MB: Export… saves it to a file instead."
        );
    }

    #[gpui::test]
    fn leaving_the_song_stops_its_export(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let of = ExportFor {
            song: Arc::default(),
            cycle: (1.0, 5.0),
            loop_on: false,
            dir: PathBuf::new(),
            heard: Box::new(|_| Heard::default()),
            bounce: true,
            room: Box::new(|_| Ok(0.0)),
        };
        let pop = cx.new(|cx| ExportPopover::new(of, cx));
        let cancel = pop.read_with(cx, |p, _| p.cancel.clone());
        assert!(!cancel.load(Relaxed));
        cx.update(|_| drop(pop));
        cx.run_until_parked();
        assert!(cancel.load(Relaxed));
    }

    #[gpui::test]
    fn cancel_at_the_very_end_adds_no_track(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let of = ExportFor {
            song: Arc::default(),
            cycle: (1.0, 5.0),
            loop_on: false,
            dir: PathBuf::new(),
            heard: Box::new(|_| Heard::default()),
            bounce: true,
            room: Box::new(|_| Ok(1e9)),
        };
        let pop = cx.new(|cx| ExportPopover::new(of, cx));
        let added = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = added.clone();
        let _sub = cx.update(|cx| cx.subscribe(&pop, move |_, _: &Bounced, _| count.set(count.get() + 1)));
        let file = std::env::temp_dir().join(format!("pf-bounce-cancel-{}", std::process::id()));
        for (cancel, tracks) in [(true, 0), (false, 1)] {
            std::fs::write(&file, b"x").unwrap();
            pop.update(cx, |p, cx| {
                p.cancel.store(cancel, Relaxed);
                p.bounced(file.clone(), 0, false, cx);
            });
            cx.run_until_parked();
            assert_eq!((added.get(), file.exists()), (tracks, !cancel));
        }
        std::fs::remove_file(&file).unwrap();
    }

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
