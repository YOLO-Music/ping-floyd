//! Rebounce: a track's dry take through its rack again, as a new lane.
use super::super::JamView;
use super::{NOT_DRY, RENDER_MAX, TAIL};
use crate::palette::pal;
use crate::widgets::button::tool_btn;
use gpui::{Context, IntoElement, Styled, prelude::*};
use pf_core::jam::files::bounce_dir;
use serde_json::Value;
use std::time::{Duration, Instant};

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

impl JamView {
    /// Rebounce (today's #514): the region through its track's rack, offline, into a new take of its folder. It
    /// plays one take's file as is; its gain and fades stay the region's, after the rack.
    pub(in crate::views::jam) fn rebounce(&mut self, track: &Value, clip: &Value, cx: &mut Context<Self>) {
        if self.mix.rebouncing.is_some() {
            self.status = Some("A rebounce is under way: one at a time.".into());
            cx.notify();
            return;
        }
        if self.id_waits() {
            self.status = Some("Saving your last edit: try again in a moment.".into());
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
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // samples, whole and positive
        self.player.render(pf_engine::JamRender {
            strip: self.mix.first + k,
            source: p.path.clone().into(),
            from: p.at.max(0.0) as u64,
            length: p.len.max(1.0) as u64,
            tail: TAIL,
            out: out.clone(),
        });
        let (track, into, start, length) = (track.clone(), clip.clone(), p.start, p.len);
        let dry = Some(dry);
        let song = self.player.song().to_owned();
        self.mix.rebouncing = Some(into.clone());
        self.status = Some("Rebouncing…".into());
        cx.notify();
        let err = {
            let mut e = out.clone().into_os_string();
            e.push(".err");
            std::path::PathBuf::from(e)
        };
        cx.spawn(async move |this, cx| {
            let until = Instant::now() + RENDER_MAX;
            let said = loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                if out.exists() {
                    break None;
                }
                if let Ok(why) = std::fs::read_to_string(&err) {
                    let _ = std::fs::remove_file(&err);
                    break Some(format!("Couldn't rebounce: {why}"));
                }
                if Instant::now() > until {
                    break Some("Couldn't rebounce: the render took too long.".into());
                }
            };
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
