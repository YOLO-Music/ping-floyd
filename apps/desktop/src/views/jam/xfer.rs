//! Transfers in place (#643) as plain data: a region whose file is still coming shimmers, your take on its way up is a
//! ghost with a ring where it lands, a track's header has a ring while either moves, and a take that landed gets a tick.

use std::collections::{BTreeMap, BTreeSet};

use pf_core::jam::vm::TransferVm;
use serde_json::Value;

use super::model::Song;

#[derive(Default)]
pub(super) struct Xfer {
    /// The regions whose file isn't here yet: key → how far it is (0–1; none: not known).
    pub loading: BTreeMap<String, Option<f32>>,
    /// The same as the chip's list: (key, "track · maker", progress, where the region starts).
    pub chip: Vec<(String, String, Option<f32>, f64)>,
    /// Your uploading takes: where each lands.
    pub ghosts: Vec<Ghost>,
    /// Tracks with a download or an upload.
    pub busy: BTreeSet<usize>,
    /// Regions that are your takes landing just now.
    pub landed: Vec<String>,
}

/// Your take on its way up: the track row it lands on (none: a new one), start and length in samples, queued (Waiting),
/// and how far it is.
#[derive(Clone)]
pub(super) struct Ghost {
    /// The transfer's id.
    pub id: String,
    pub track: Option<Value>,
    pub ti: Option<usize>,
    pub start: f64,
    pub len: f64,
    pub wait: bool,
    pub p: Option<f32>,
    /// The regions already at its start when it first showed: not it.
    before: BTreeSet<String>,
}

/// The keys of the regions starting at `start`, on `track` (none: any track).
fn at_start(song: &Song, track: Option<&Value>, start: f64) -> BTreeSet<String> {
    (song.tracks.iter())
        .filter(|t| track.is_none_or(|id| &t.id == id))
        .flat_map(|t| &t.clips)
        .filter(|c| (c.start - start).abs() < 1.)
        .map(|c| c.key.clone())
        .collect()
}

/// What is moving now. `coming` are the blobs the cache doesn't have (the core's), `transfers` the core's outbox and
/// failed downloads, `progress` how far the transfer of a key is (none: not running now), `prev` the last answer.
pub(super) fn now(
    song: &Song,
    coming: &BTreeSet<String>,
    transfers: &[TransferVm],
    progress: impl Fn(&str) -> Option<Option<f32>>,
    prev: &Xfer,
) -> Xfer {
    let mut x = Xfer::default();
    let failed: BTreeSet<&str> = (transfers.iter()).filter_map(|t| t.id.strip_prefix("fetch:")).collect();
    // a region whose file failed isn't loading; peaks merely missing don't count (a take just recorded has its file)
    for (ti, t) in song.tracks.iter().enumerate() {
        for c in t.clips.iter().filter(|c| !c.midi) {
            let missing: BTreeSet<&String> = (c.segs.iter().map(|s| &s.blob))
                .chain(c.lanes.iter().map(|l| &l.blob))
                .filter(|b| coming.contains(*b) && !failed.contains(b.as_str()))
                .collect();
            if missing.is_empty() {
                continue;
            }
            let ps: Vec<Option<f32>> = missing.iter().map(|b| progress(b).flatten()).collect();
            #[allow(clippy::cast_precision_loss)] // a few files
            let p = (ps.iter().any(Option::is_some))
                .then(|| ps.iter().map(|p| p.unwrap_or(0.)).sum::<f32>() / ps.len() as f32);
            x.loading.insert(c.key.clone(), p);
            x.chip
                .push((c.key.clone(), format!("{} · {}", t.name, c.by), p, c.start));
            x.busy.insert(ti);
        }
    }
    // an upload of yours with its place is a ghost, unless its track already shows a region there
    for t in transfers.iter().filter(|t| t.up && t.error.is_none()) {
        let Some((start, len)) = t.span else { continue };
        let ti = (t.track.as_ref()).and_then(|id| song.tracks.iter().position(|k| &k.id == id));
        if ti.is_some_and(|i| song.tracks[i].clips.iter().any(|c| (c.start - start).abs() < 1.)) {
            continue;
        }
        let moving = t.path.as_ref().and_then(|p| progress(&p.to_string_lossy()));
        let before = (prev.ghosts.iter().find(|g| g.id == t.id))
            .map_or_else(|| at_start(song, t.track.as_ref(), start), |g| g.before.clone());
        x.ghosts.push(Ghost {
            id: t.id.clone(),
            track: t.track.clone(),
            ti,
            start,
            len,
            wait: moving.is_none(),
            p: moving.flatten(),
            before,
        });
        x.busy.extend(ti);
    }
    // saved: a ghost that is gone, not because it was refused, and a region of its own that wasn't there before
    for g in &prev.ghosts {
        let still = x.ghosts.iter().any(|n| n.id == g.id);
        let refused = transfers.iter().any(|t| t.id == g.id && t.error.is_some());
        if !still && !refused {
            let new = at_start(song, g.track.as_ref(), g.start);
            x.landed.extend(new.difference(&g.before).cloned());
        }
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Two tracks; track 1 has a region at 0 from `a`; `second` puts one from `b` on track 2.
    fn song(second: bool) -> Song {
        let clip = |id: u32, blob: &str| json!({ "id": id, "start": 0, "length": 48000, "blob": blob, "by": "ann" });
        Song::from_json(&json!({ "id": "s", "bpm": 120, "beats": 4, "tracks": [
            { "id": 1, "name": "Gtr", "clips": [clip(1, "a")] },
            { "id": 2, "name": "Vox", "clips": if second { vec![clip(2, "b")] } else { vec![] } },
        ] }))
    }

    fn up(track: Option<u32>, error: Option<&str>) -> TransferVm {
        TransferVm {
            id: "7".into(),
            name: "take".into(),
            up: true,
            error: error.map(str::to_owned),
            track: track.map(|t| json!(t)),
            span: Some((0.0, 48000.0)),
            path: Some("t.flac".into()),
        }
    }

    #[test]
    fn a_missing_file_shimmers_with_its_progress_until_it_fails() {
        let coming = BTreeSet::from(["a".to_owned()]);
        let x = now(&song(true), &coming, &[], |_| Some(Some(0.5)), &Xfer::default());
        assert_eq!(x.loading.values().collect::<Vec<_>>(), [&Some(0.5)]);
        assert_eq!(x.chip[0].1, "Gtr · ann");
        assert_eq!(x.busy, BTreeSet::from([0]));
        let failed = TransferVm {
            id: "fetch:a".into(),
            up: false,
            ..up(None, Some("no"))
        };
        let x = now(&song(true), &coming, &[failed], |_| None, &Xfer::default());
        assert!(x.loading.is_empty());
    }

    #[test]
    fn a_queued_take_waits_and_a_running_one_shows_how_far() {
        let queued = now(
            &song(false),
            &BTreeSet::new(),
            &[up(Some(2), None)],
            |_| None,
            &Xfer::default(),
        );
        assert!(queued.ghosts[0].wait);
        let running = now(
            &song(false),
            &BTreeSet::new(),
            &[up(Some(2), None)],
            |_| Some(Some(0.25)),
            &queued,
        );
        assert_eq!((running.ghosts[0].wait, running.ghosts[0].p), (false, Some(0.25)));
        assert_eq!(running.busy, BTreeSet::from([1]));
    }

    #[test]
    fn only_the_region_the_take_made_gets_the_tick() {
        let none = BTreeSet::new();
        for track in [Some(2), None] {
            let going = now(&song(false), &none, &[up(track, None)], |_| None, &Xfer::default());
            // landed: only the new region, not track 1's at the same start
            let done = now(&song(true), &none, &[], |_| None, &going);
            assert_eq!(done.landed, [song(true).tracks[1].clips[0].key.clone()]);
            // refused, or discarded: nothing
            let refused = now(
                &song(false),
                &none,
                &[up(track, Some("The room is full"))],
                |_| None,
                &going,
            );
            assert_eq!(refused.landed, Vec::<String>::new());
            let discarded = now(&song(false), &none, &[], |_| None, &going);
            assert_eq!(discarded.landed, Vec::<String>::new());
        }
    }
}
