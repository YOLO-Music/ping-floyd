//! Sending what's due, and showing the open song: its view model and the engine's plan.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::Value;

use crate::jam::engine::{EngineCmd, patch, plan};
use crate::jam::files::{cache_file, dry_file};
use crate::jam::js::{list, same};

use crate::jam::pass::files_of;
use crate::jam::rules::Caps;
use crate::jam::storage::{self};

use super::{Effects, JamEvent, JamState, Open, PIPELINE, RATION, RATION_MS, forget, frame_of, transfer};
use crate::jam::vm::{DragVm, JamVm, LockVm, SongRowVm, SongVm};

impl JamState {
    /// Mix's Dry flips: the plan follows when they changed.
    pub(super) fn set_dry(&mut self, clips: Vec<Value>) {
        if let Some(o) = self.open.as_mut().filter(|o| o.dry != clips) {
            o.dry = clips;
            o.dirty = true;
        }
    }

    // ---- the pump: send, show, plan ----

    pub(super) fn pump(&mut self, now: u64, fx: &mut Effects) {
        while self.sent_at.front().is_some_and(|t| now >= t + RATION_MS) {
            self.sent_at.pop_front();
        }
        if !self.online || now < self.slow_until {
            return;
        }
        self.slow_until = 0;
        let room = if self.req_ok { PIPELINE } else { 1 };
        loop {
            let flying = self.pending.iter().filter(|p| p.sent).count();
            if flying >= room || self.sent_at.len() >= RATION {
                break;
            }
            let Some(i) = self.pending.iter().position(|p| !p.sent) else {
                break;
            };
            // on something an op before it makes: the room's answer says which id that has
            if self.waits_for_id(i) {
                break;
            }
            let p = &mut self.pending[i];
            p.sent = true;
            self.sent_at.push_back(now);
            fx.send.push(frame_of(&p.msg, &p.song, p.req));
        }
    }

    /// Send what may go, show `confirmed ⊕ pending` (an unsent op that no longer applies is dropped, with why), plan
    /// the engine, paint.
    pub(super) fn refresh(&mut self, now: u64, fx: &mut Effects) {
        if let Some(o) = self.open.take() {
            let o = self.reshow(o, now, fx);
            self.open = Some(o);
        }
        self.pump(now, fx);
        self.pump_out(now, fx);
        self.follow_tempo(now, fx);
        self.paint();
    }

    /// `song` is what's shown now, and what of it needs a bounce is asked for.
    fn show_and_bounce(&self, o: &mut Open, song: Value, fx: &mut Effects) {
        // a region the room hasn't answered for has no id to bounce under yet: it's asked for once it has
        let (wait, ready): (BTreeSet<u64>, BTreeSet<u64>) =
            (o.unbounced.iter()).partition(|id| self.is_guess(&o.id, &(**id).into()));
        o.unbounced = wait;
        let mut jobs: Vec<_> = (ready.into_iter())
            .filter_map(|id| crate::jam::pass::bounce_job(&song, &id.into()))
            .collect();
        if o.shown.as_deref() != Some(&song) {
            for j in crate::jam::pass::bounce_jobs(o.shown.as_deref(), &song, &self.name) {
                if self.is_guess(&o.id, &j.clip) || self.is_guess(&o.id, &j.track) {
                    o.unbounced.extend(j.clip.as_u64());
                } else if !jobs.iter().any(|x| x.clip == j.clip) {
                    jobs.push(j);
                }
            }
            o.shown = Some(Arc::new(song));
        }
        if !jobs.is_empty() {
            fx.events.push(JamEvent::Bounce(jobs));
        }
    }

    /// `confirmed ⊕ pending` and the plan again, only when something they depend on changed (`dirty`).
    fn reshow(&mut self, mut o: Open, now: u64, fx: &mut Effects) -> Open {
        if !o.dirty {
            return o;
        }
        o.dirty = false;
        #[cfg(test)]
        {
            self.reshows += 1;
        }
        let Some(mut song) = o.confirmed.clone() else { return o };
        let (mut made, mut dropped) = (Vec::new(), Vec::new());
        let mut pending = std::mem::take(&mut self.pending);
        pending.retain(|p| {
            if p.song != o.id {
                return true;
            }
            // its ids are the ones it was given (`settle`), also past one that doesn't apply here
            if !p.makes.is_empty() {
                song["next"] = p.makes.start.into();
            }
            let applied = self.apply_mine(&song, &p.msg, now, &mut made);
            match applied {
                Ok(s) => {
                    song = s;
                    true
                }
                // a sent one is the room's to answer; an unsent one won't apply now: someone's edit got there first
                Err(e) => {
                    if !p.makes.is_empty() {
                        song["next"] = p.makes.end.into();
                    }
                    if !p.sent {
                        dropped.push((e, p.req, p.makes.clone()));
                    }
                    p.sent
                }
            }
        });
        self.pending = pending;
        // the first one's words: the others may only have waited on it
        for (e, req, ids) in dropped.into_iter().rev() {
            forget(&mut o, req);
            let song = o.id.clone();
            self.unmake(Some(&mut o), &song, ids);
            self.status = Some(format!("Your edit was dropped: {e}"));
        }
        o.made = made;
        // a file not cached yet isn't loaded: the plan patches it in once the download lands
        // dry takes someone uploaded, asked for by a flip and not here yet: downloaded like any other file
        let stored = crate::jam::pass::uploaded_dry(&song);
        let asked = std::cell::RefCell::new(Vec::new());
        let next = plan(&song, &o.dry, |p| {
            let ext = p.ext.as_deref().unwrap_or("wav");
            // flipped to Dry: its dry copy, where this computer recorded one (else the take as everyone hears it)
            let dry = (p.dry_take.as_deref())
                .zip(self.dir.as_deref())
                .and_then(|(k, d)| dry_file(d, k, "flac"))
                .filter(|f| crate::jam::disk::exists(f));
            if let Some(f) = dry {
                return Some(f.to_string_lossy().into_owned());
            }
            let up = (p.dry_take.as_deref())
                .zip(self.dir.as_deref())
                .and_then(|(k, d)| stored.iter().find(|s| s.0 == k).map(|s| (&s.1, d)));
            if let Some((f, d)) = up {
                if self.have.contains(&f.blob) {
                    return cache_file(d, &f.blob, f.ext.as_deref().unwrap_or("flac"))
                        .map(|p| p.to_string_lossy().into_owned());
                }
                asked.borrow_mut().push(f.clone());
            }
            match &self.dir {
                Some(d) => self
                    .have
                    .contains(&p.blob)
                    .then(|| cache_file(d, &p.blob, ext))
                    .flatten()
                    .map(|p| p.to_string_lossy().into_owned()),
                None => Some(format!("cache/{}.{ext}", p.blob)),
            }
        });
        for f in asked.into_inner() {
            self.prefetch.add(f, &self.have);
        }
        self.fetch(&song, fx);
        let cmd = match &o.plan {
            None => Some(EngineCmd::SongLoad {
                key: o.id.clone(),
                tracks: next.clone(),
            }),
            Some(was) if *was == next => None,
            Some(was) => Some(patch(was, &next).unwrap_or_else(|| EngineCmd::SongLoad {
                key: o.id.clone(),
                tracks: next.clone(),
            })),
        };
        if let Some(c) = cmd {
            fx.events.push(JamEvent::Engine(c));
        }
        o.plan = Some(next);
        self.show_and_bounce(&mut o, song, fx);
        o
    }

    #[allow(clippy::cast_precision_loss)] // ms since 1970 fit an f64 exactly
    #[allow(clippy::too_many_lines)] // one view model, field by field
    pub(super) fn paint(&mut self) {
        let me = self.me.as_ref().and_then(|m| serde_json::to_value(m).ok());
        let songs = self
            .list
            .iter()
            .map(|j| SongRowVm {
                id: j.id.0.clone(),
                name: j.name.clone(),
                by: j.by.clone(),
                changed: j.changed.0 as f64,
                tracks: j.track_count,
                bpm: j.bpm,
                // shortcut: the web keeps no seen marks past a reload, so there a never-opened song isn't news
                news: self.open.as_ref().is_none_or(|o| o.id != j.id.0)
                    && (self.kept.get(&j.id.0).copied().flatten())
                        .map_or(cfg!(not(target_arch = "wasm32")), |seen| seen < j.changed.0 as f64),
                recording: (self.locks.iter())
                    .filter(|l| l.song.as_str() == Some(j.id.0.as_str()))
                    .map(|l| {
                        let mine = same(Some(&l.id), me.as_ref());
                        if mine { "You".to_owned() } else { l.name.clone() }
                    })
                    .collect(),
                kept: self.kept.contains_key(&j.id.0),
            })
            .collect();
        let open = self.open.as_ref().map(|o| {
            let locks = self
                .locks
                .iter()
                .filter(|l| l.song.as_str() == Some(o.id.as_str()))
                .map(|l| LockVm {
                    name: l.name.clone(),
                    tracks: l.tracks.clone(),
                    mine: same(Some(&l.id), me.as_ref()),
                })
                .collect();
            let mine = o.confirmed.as_ref().map_or(&[][..], |c| list(c, "mine"));
            let (meter, unused) = o.shown.as_deref().map_or_else(Default::default, |s| {
                (
                    storage::meter(std::slice::from_ref(s), &self.name, &[], &Caps::default()),
                    storage::unused(s, mine),
                )
            });
            let clips = (o.shown.iter())
                .flat_map(|s| list(s, "tracks"))
                .flat_map(|t| list(t, "clips"));
            let coming = (clips.filter(|_| self.dir.is_some()))
                .flat_map(files_of)
                .map(|f| f.blob)
                .filter(|b| !self.have.contains(b))
                .collect();
            SongVm {
                coming,
                id: o.id.clone(),
                song: o.shown.clone(),
                moves: o.moves.clone(),
                since: o.since,
                next: o.confirmed.as_ref().map_or(0, super::ids::next_of),
                offline: !self.online,
                pending: self.pending.iter().filter(|p| p.song == o.id).count(),
                can_undo: !o.undo.is_empty(),
                can_redo: !o.redo.is_empty(),
                locks,
                news: o.news.changes.clone(),
                meter,
                unused,
                movable: self.movable_here(),
            }
        });
        let revision = self.vm.revision;
        self.vm = JamVm {
            revision,
            room: self.room.clone(),
            blob_url: self.http(&format!("jam/blob/{{blob}}?key={}", transfer::esc(&self.key))),
            songs,
            open,
            layout: self.layout.clone(),
            transfers: self.transfers(),
            waiting: self.waiting(),
            sent: self.sent.clone(),
            status: self.status.clone(),
            drive: self.drive_linked,
            moving: self.moving_vm(),
            drags: (self.drags.iter().filter(|_| self.open.is_some()))
                .filter_map(|(id, (_, at))| {
                    Some(DragVm {
                        name: self.names.get(id)?.clone(),
                        at: at.clone(),
                    })
                })
                .collect(),
            voices: self.voices.clone(),
            me: self.name.clone(),
            rec_muted: self.rec_muted,
            admin: self.admin,
            voice: self
                .voice
                .as_deref()
                .and_then(|v| v.strip_prefix("jam:"))
                .map(str::to_owned),
            together: self.together_vm(),
        };
    }
}
