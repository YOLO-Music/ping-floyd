//! Rebounce: a track's dry take through its rack again, as a new lane.
use super::super::JamView;
use super::{NOT_DRY, TAIL, in_time};
use crate::palette::pal;
use crate::widgets::button::tool_btn;
use gpui::{Context, IntoElement, Styled, prelude::*};
use pf_core::jam::files::bounce_dir;
use serde_json::Value;
use std::path::Path;

/// The dry take a piece of region `clip` plays, from its file (the core's plan for a Dry region): `dry/<take>.flac`
/// recorded here, or an uploaded one in the cache under its blob (#476).
pub(super) fn dry_take(path: &str, clip: &Value) -> Option<String> {
    let path = std::path::Path::new(path);
    let stem = path.file_stem()?.to_string_lossy();
    if path.parent()?.file_name()? == "dry" {
        return Some(stem.into_owned());
    }
    let lanes = clip.get("lanes").and_then(Value::as_array).into_iter().flatten();
    std::iter::once(clip)
        .chain(lanes)
        .filter_map(|x| x.get("dry"))
        .find(|d| d.get("blob").and_then(Value::as_str) == Some(&*stem))
        .and_then(|d| d.get("key")?.as_str().map(str::to_owned))
}

/// `length` frames of the 48 kHz file `source` from `from` through `rack` into `out`, a 24-bit stereo WAV, as an Export
/// runs it: in time, on until its tail is silent, and never before its plug-ins are ready (#1448). `None`: none is on.
fn render(source: &Path, from: u64, length: u64, rack: Option<&pf_engine::Rack>, out: &Path) -> Result<(), String> {
    if length as f64 > pf_core::jam::rules::HOUR {
        return Err("a rebounce is up to an hour".into());
    }
    let mut sides = pf_files::decode_48k_file(source, u32::MAX).map_err(|e| e.to_string())?;
    for s in &mut sides {
        s.drain(..s.len().min(from as usize));
        s.resize(length as usize, 0.0);
    }
    let left = sides.first().cloned().ok_or("its dry copy is empty")?;
    let right = sides.into_iter().nth(1).unwrap_or_else(|| left.clone());
    let mut audio = [left, right];
    if let Some(rack) = rack {
        let files = out.with_extension("tmp");
        std::fs::create_dir_all(&files).map_err(|e| e.to_string())?;
        let got = in_time(|cancel| rack.render(audio, TAIL, &files, cancel));
        let _ = std::fs::remove_dir_all(&files);
        audio = got?.ok_or("the render took too long")?;
    }
    let bytes = pf_files::wav_bytes(&audio, pf_files::Depth::Int24, 48_000, &mut || 0.0).map_err(|e| e.to_string())?;
    std::fs::write(out, bytes).map_err(|e| {
        let _ = std::fs::remove_file(out); // a half-written file
        e.to_string()
    })
}

impl JamView {
    /// Rebounce (today's #514): the region through its track's rack, offline, into a new take of its folder. It
    /// plays one take's file as is; its gain and fades stay the region's, after the rack.
    pub(in crate::views::jam) fn rebounce(&mut self, track: &Value, clip: &Value, cx: &mut Context<Self>) {
        if self.no_rebounce_yet() {
            return cx.notify();
        }
        let (Some(dir), Some(song)) = (self.dir.clone(), self.song.as_ref()) else {
            return;
        };
        let Some(c) = (song.tracks.iter())
            .find(|t| t.id == *track)
            .and_then(|t| t.clips.iter().find(|c| c.id == *clip))
        else {
            return;
        };
        let (start, end) = (c.start, c.end());
        let key = track.to_string();
        let Some(k) = self.mix.racks.iter().position(|r| r.track == key) else {
            self.status = Some("That track has no rack yet: Mix gives it one once it has a region.".into());
            return cx.notify();
        };
        let plan = self.player.tracks().iter().find(|t| t.id == *track);
        let pieces: Vec<_> = plan
            .into_iter()
            .flat_map(|t| &t.pieces)
            .filter(|p| p.start >= start && p.start < end)
            .collect();
        let [p] = pieces[..] else {
            self.status = Some("A rebounce plays one take as is: pick a region with a single take, not a comp.".into());
            return cx.notify();
        };
        // only a Dry region rebounces (today's), and the new take names the dry take it played
        if !self.mix.dry.contains(clip) {
            self.status = Some(NOT_DRY.into());
            return cx.notify();
        }
        let Some(dry) = dry_take(&p.path, &c.raw) else {
            self.status = Some("Its dry copy isn't playing yet: try again in a moment.".into());
            return cx.notify();
        };
        let folder = bounce_dir(&dir, &self.vm.room, self.player.song());
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let out = folder.join(format!("rb-{k}-{stamp}.wav"));
        if let Err(e) = std::fs::create_dir_all(&folder) {
            self.status = Some(format!("Couldn't rebounce: {e}"));
            return cx.notify();
        }
        // audio goes through the effects alone; `None`: none is on, and the dry copy comes back as it is
        let racks = self.player.racks(self.mix.first);
        let rack = racks.into_iter().find(|r| r.0 == key).and_then(|r| r.1.only(false));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // samples, whole and positive
        let (source, from, frames) = (p.path.clone(), p.at.max(0.0) as u64, p.len.max(1.0) as u64);
        let (tx, rx) = tokio::sync::oneshot::channel();
        let to = out.clone();
        std::thread::spawn(move || {
            let _ = tx.send(render(source.as_ref(), from, frames, rack.as_ref(), &to));
        });
        let (track, into, start, length) = (track.clone(), clip.clone(), p.start, p.len);
        let dry = Some(dry);
        let song = self.player.song().to_owned();
        self.mix.rebouncing = Some(into.clone());
        self.status = Some("Rebouncing…".into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            // dropped unsent: the thread panicked (a decoder on a bad file)
            let got = rx.await.unwrap_or_else(|_| Err("its dry copy can't be read".into()));
            let said = got.err().map(|why| format!("Couldn't rebounce: {why}"));
            let _ = this.update(cx, |s, cx| {
                s.mix.rebouncing = None;
                if said.is_none() {
                    s.send(pf_core::jam::state::JamCmd::Rebounce {
                        song,
                        path: out,
                        track,
                        into,
                        start,
                        length,
                        dry,
                    });
                }
                s.status = said;
                cx.notify();
            });
        })
        .detach();
    }

    /// Rebounce on the region bar: one audio region with a dry copy here, while Mix is on; off on a Wet one.
    /// Whether "Rebounce through the rack" is on region `c`'s menu (today's: Mix, flipped to Dry, none running).
    pub(in crate::views::jam) fn offers_rebounce(&self, c: &super::super::model::Clip) -> bool {
        self.mix.on && !c.midi && self.has_dry(c) && self.mix.dry.contains(&c.id) && self.mix.rebouncing.is_none()
    }

    pub(in crate::views::jam) fn rebounce_button(
        &self,
        t: &super::super::model::Track,
        c: &super::super::model::Clip,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        if !self.mix.on || c.midi || !self.has_dry(c) {
            return None;
        }
        let dry = self.mix.dry.contains(&c.id);
        let (t, c) = (t.id.clone(), c.id.clone());
        let tip = if dry {
            "Rebounce: its dry copy through its track's rack, into a new take of its folder"
        } else {
            NOT_DRY
        };
        Some(
            tool_btn(
                "jam-rebounce",
                "refresh-cw",
                tip,
                self.mix.rebouncing.as_ref() == Some(&c),
                pal().accent,
            )
            .when(!dry, |d| d.opacity(0.45))
            .on_click(cx.listener(move |s, _, _, cx| s.rebounce(&t, &c, cx))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::render;
    use crate::views::harness::stand_in;

    /// #1448: a rebounce through a plug-in still loading its sounds was silence, and nobody was told.
    #[test]
    fn a_rebounce_waits_for_a_plug_ins_sounds_and_lands_in_time() {
        let dir = std::env::temp_dir().join(format!("pf-rebounce-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (dry, out) = (dir.join("dry.flac"), dir.join("rb.wav"));
        let mut audio = vec![0.0; 9_600];
        audio[4_800..].fill(0.5);
        std::fs::write(&dry, pf_files::flac_bytes(&[audio], 48_000).unwrap()).unwrap();
        let load = || pf_files::decode_48k(std::fs::read(&out).unwrap(), Some("wav")).unwrap();
        let near = |got: f32, want: f32| assert!((got - want).abs() < 1e-3, "{got} for {want}");

        let (_model, rack) = stand_in(&dir.join("model"), "model", false);
        render(&dry, 2_400, 4_800, Some(&rack), &out).unwrap();
        let got = load();
        assert_eq!(got.len(), 2);
        for side in &got {
            near(side[2_399], 0.0);
            assert!(side[2_400..4_800].iter().all(|s| s.abs() > 0.1), "in time, and heard");
        }

        render(&dry, 7_200, 4_800, None, &out).unwrap(); // nothing on: as it is, silent past its end
        let got = load();
        assert_eq!((got.len(), got[0].len()), (2, 4_800));
        near(got[1][2_399], 0.5);
        near(got[1][2_400], 0.0);

        std::fs::remove_file(&out).unwrap();
        let (_fails, rack) = stand_in(&dir.join("fails"), "fails", false);
        let why = render(&dry, 0, 4_800, Some(&rack), &out).unwrap_err();
        assert!(!why.is_empty() && !out.exists(), "{why}");
        assert!(!dir.join("rb.tmp").exists());
        std::fs::remove_dir_all(&dir).ok();
    }
}
