//! Files in and out: import, drop, export and what is still on its way.
use super::dragging::ghost_row;
use super::labels::SAVED_FOR;
use super::model::{Hit, RULER_H, Row, Song, hit, rows};
use super::xfer::Xfer;
use super::{JamView, alpha, side, u, xfer};
use crate::jam_export::{Bounced, ExportFor, ExportPopover};
use crate::palette::pal;
use gpui::{
    App, AppContext as _, Context, DismissEvent, ExternalPaths, ParentElement, PathPromptOptions, Styled, Window, div,
    point, rgb,
};
use pf_core::jam::rules::{DRIVE_MAX, EXTS};
use pf_core::jam::state::JamCmd;
use pf_core::jam::vm::TransferVm;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Instant;

/// Adds your uploads into `track` of `song` to `seen`, which keeps the ones that have landed since.
pub(super) fn note_uploads(seen: &mut BTreeSet<String>, transfers: &[TransferVm], song: &str, track: &Value) {
    let into = (transfers.iter()).filter(|t| t.up && t.song == song && t.track.as_ref() == Some(track));
    seen.extend(into.map(|t| t.id.clone()));
}

/// The file `path` as an import onto `song`, once it's known to be sound (it decodes all of it: off the UI thread).
pub(super) fn read_import(
    song: String,
    path: PathBuf,
    ext: String,
    name: String,
    start: f64,
    track: Option<Value>,
) -> Result<JamCmd, String> {
    let size = std::fs::metadata(&path).map_or(0, |m| m.len());
    #[allow(clippy::cast_precision_loss)] // a file size
    if size as f64 > DRIVE_MAX {
        return Err(format!("{name} is too big for the room."));
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("Couldn't read {name}: {e}"))?;
    let ch = pf_files::decode_48k(bytes, Some(&ext)).map_err(|e| format!("Couldn't read {name}: {e}"))?;
    #[allow(clippy::cast_precision_loss)] // samples
    let length = ch.first().map_or(0, Vec::len) as f64;
    if length < 1.0 {
        return Err(format!("{name} has no sound in it."));
    }
    Ok(JamCmd::Import {
        song,
        path,
        ext,
        name,
        start: start.max(0.0).round(),
        length,
        track,
    })
}

impl JamView {
    /// Closes the Export popover, but while it works: its Cancel and its result are there. Whether one was open.
    pub(super) fn close_export(&mut self, cx: &gpui::App) -> bool {
        let busy = self.export.as_ref().map(|p| p.read(cx).busy());
        if busy == Some(false) {
            self.export = None;
        }
        busy.is_some()
    }

    /// Export… opens its popover (#1007's view) under the control bar; again, or Escape, closes it.
    pub(in crate::views) fn toggle_export(&mut self, cx: &mut Context<Self>) {
        if self.close_export(cx) {
            return cx.notify();
        }
        let (Some(song), Some(dir), Some(s)) = (self.src.clone(), self.dir.clone(), self.song.clone()) else {
            return;
        };
        let bar = s.bar();
        let (a, b) = self.cycle.unwrap_or((0.0, 4.0 * bar));
        let me = cx.weak_entity();
        let room = me.clone();
        let of = ExportFor {
            room: Box::new(move |cx| room.read_with(cx, |s, _| s.takes_a_track()).unwrap_or(Ok(0.0))),
            heard: Box::new(move |cx| me.read_with(cx, |s, _| s.heard()).unwrap_or_default()),
            bounce: !self.read_only(),
            song,
            cycle: (a / bar + 1.0, b / bar + 1.0),
            loop_on: self.cycle_on && self.cycle.is_some(),
            dir,
        };
        let pop = cx.new(|cx| ExportPopover::new(of, cx));
        cx.subscribe(&pop, |s, _, _: &DismissEvent, cx| {
            s.export = None;
            cx.notify();
        })
        .detach();
        let id = self.song_id.clone().unwrap_or_default();
        cx.subscribe(&pop, move |_, _, b: &Bounced, cx| Self::bounced(id.clone(), b, cx))
            .detach();
        self.export = Some(pop);
        cx.notify();
    }

    /// The mixdown into song `id` as a new track, said only once the import has it.
    fn bounced(id: String, b: &Bounced, cx: &mut Context<Self>) {
        let (path, clipped, late, song) = (b.path.clone(), b.clipped, b.late.clone(), id.clone());
        #[allow(clippy::cast_precision_loss)] // samples
        let start = b.start as f64;
        Self::off_thread_then(
            move || read_import(song, path, "flac".into(), "Mixdown".into(), start, None),
            move |s, got| {
                let got = got.and_then(|c| {
                    if s.song_id.as_ref() == Some(&id) {
                        s.takes_a_track().map(|_| c)
                    } else {
                        Err("its song was closed first.".into())
                    }
                });
                s.status = Some(match got {
                    Ok(c) => {
                        s.send(c);
                        let clip = if clipped {
                            "The mixdown clipped: turn tracks down. "
                        } else {
                            ""
                        };
                        format!(
                            "{clip}{late}Bounced to a new track, Mixdown. Mute the others to hear it alone, or delete the track to undo."
                        )
                    }
                    Err(e) => format!("The mixdown wasn't added: {e}"),
                });
            },
            cx,
        );
    }

    /// Your racks, Dry flips and solo as they play now, for an Export (also a whole track dragged out).
    /// An export is running: quitting would lose it.
    pub(in crate::views) fn exporting(&self, cx: &gpui::App) -> bool {
        self.export.as_ref().is_some_and(|p| p.read(cx).busy())
    }

    pub(in crate::views) fn heard(&self) -> crate::jam_export::Heard {
        let racks = self.instrument_racks();
        crate::jam_export::Heard {
            racks,
            dry: self.mix.dry_sent.clone(),
            solo: self.solo_ids(),
        }
    }

    /// What is moving now, and your takes that just landed (their tick).
    pub(super) fn transfers_now(&mut self, song: &Song) -> Xfer {
        let none = BTreeSet::new();
        let coming = (self.vm.open.as_ref())
            .filter(|_| !self.read_only())
            .map_or(&none, |o| &o.coming);
        let progress = |key: &str| self.moving.get(key).map(|p| p.get());
        let mut x = xfer::now(song, coming, &self.vm.transfers, &self.vm.sent, progress, &self.xfer);
        x.ghosts.extend(super::waiting::ghosts(&self.vm.waiting, song));
        self.saved
            .extend(x.landed.iter().map(|key| (key.clone(), Instant::now())));
        self.saved.retain(|(_, at)| at.elapsed() < SAVED_FOR);
        x
    }

    /// Test copies only (`--open-jam`): these files on new tracks, and the mode asked for.
    pub(in crate::views) fn demo_load(&mut self, files: &[PathBuf], mode: Option<&str>, cx: &mut Context<Self>) {
        self.import(files, 0.0, None, cx);
        match mode {
            Some("mix") => self.set_mix(true, cx),
            Some("chat") => self.side = side::Side::Chat,
            Some("notes") => self.side = side::Side::Notes,
            _ => {}
        }
    }

    /// Audio files onto the song at `start`: onto `track`, or each onto a new track named after it.
    fn import(&mut self, paths: &[PathBuf], start: f64, track: Option<&Value>, cx: &mut Context<Self>) {
        if self.read_only() {
            return;
        }
        for path in paths {
            let path = path.clone();
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map_or_else(String::new, str::to_ascii_lowercase);
            let name = path.file_stem().and_then(|n| n.to_str()).unwrap_or("Import").to_owned();
            if matches!(ext.as_str(), "mid" | "midi") {
                self.import_midi(&path, &name, start);
                continue;
            }
            if !EXTS.contains(&ext.as_str()) {
                self.status = Some(format!(
                    "{name}: only audio files go on a song (WAV, FLAC, MP3, Ogg, AIFF) or MIDI (.mid)."
                ));
                continue;
            }
            let (track, song) = (track.cloned(), self.song_id.clone().unwrap_or_default());
            Self::off_thread(move || read_import(song, path, ext, name, start, track), cx);
        }
        cx.notify();
    }

    /// Import…: the file dialog, then onto new tracks at the playhead (its nearest beat with Snap).
    pub(super) fn import_picked(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import".into()),
        });
        let at = self.drop_at(self.now());
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let _ = this.update(cx, |s, cx| s.import(&paths, at, None, cx));
        })
        .detach();
    }

    /// Where a dropped or imported file lands: the nearest beat with Snap (today's).
    fn drop_at(&self, p: f64) -> f64 {
        match &self.song {
            Some(s) if self.snap => (p.max(0.0) / s.beat()).round() * s.beat(),
            _ => p.max(0.0),
        }
    }

    /// Files dropped on the lanes: on a track's lane onto it, below the tracks onto new ones, where they fell.
    pub(super) fn dropped(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        let (x, y) = self.local(window.mouse_position());
        let rows = rows(&s, self.size(), self.own_heights(), &self.folders);
        let track = match hit(&s, &self.geo, &rows, &self.folders, x, y, self.y0) {
            Hit::Region { t, .. } | Hit::Lane { t, .. } | Hit::Empty { t } => {
                s.tracks.get(t).filter(|t| !t.instrument).map(|t| t.id.clone())
            }
            _ => None,
        };
        let at = self.drop_at(self.geo.at(x.max(0.0)));
        // reading them takes a while: only onto a track whose id is the room's
        if track.is_some() && self.id_waits() {
            return cx.notify();
        }
        self.import(paths.paths(), at, track.as_ref(), cx);
    }

    /// Where files being dragged in would land: a bar on their track's row (below the tracks: a new one).
    pub(super) fn file_ghost(&self, rows: &[Row], cx: &App) -> Option<gpui::Div> {
        if !cx.has_active_drag() {
            return None;
        }
        let s = self.song.as_ref()?;
        let (x, y) = self.pointer?;
        let (x, y) = self.local(point(x, y));
        if x < 0.0 || x > self.geo.width || y < RULER_H {
            return None;
        }
        let track = match hit(s, &self.geo, rows, &self.folders, x, y, self.y0) {
            Hit::Region { t, .. } | Hit::Lane { t, .. } | Hit::Empty { t } => {
                Some(t).filter(|t| s.tracks.get(*t).is_some_and(|t| !t.instrument))
            }
            _ => None,
        };
        let (top, h) = ghost_row(rows, track);
        let left = self.geo.x(self.drop_at(self.geo.at(x.max(0.0)))) as f32;
        Some(
            div()
                .absolute()
                .left(u(left))
                .top(u(RULER_H + top - self.y0))
                .w(u(120.))
                .h(u(h))
                .rounded_sm()
                .bg(alpha(pal().accent, 0.25))
                .border_l_2()
                .border_color(rgb(pal().accent))
                .p_1()
                .text_size(u(11.))
                .text_color(rgb(pal().text))
                .child(if track.is_some() {
                    "Drop here"
                } else {
                    "Drop: a new track"
                }),
        )
    }
}
