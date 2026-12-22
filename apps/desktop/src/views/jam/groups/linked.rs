//! Linked editing (#672): a region picked on one member picks the same span on the others, so whatever is done to the
//! selection is done to them all, in one batch.
use std::collections::BTreeSet;

use super::super::model::{Clip, Drag, RATE, Song};

/// How far two regions' edges may differ and still be one take across tracks: 50 ms.
const NEAR: f64 = RATE / 20.0;

/// The regions on the other members of `t`'s group that cover `c`'s span (none while the group isn't linked).
fn peers(song: &Song, t: usize, c: &Clip) -> Vec<(usize, usize)> {
    let Some(k) = song.group_at(t).filter(|k| song.groups[*k].linked) else {
        return Vec::new();
    };
    let near = |d: &Clip| (d.start - c.start).abs() <= NEAR && (d.end() - c.end()).abs() <= NEAR;
    song.clips()
        .filter(|(i, _, d)| *i != t && song.group_at(*i) == Some(k) && near(d))
        .map(|(i, j, _)| (i, j))
        .collect()
}

/// `sel` with every picked region's peers.
pub fn linked(song: &Song, sel: &BTreeSet<String>) -> BTreeSet<String> {
    let mut out = sel.clone();
    for (t, _, c) in song.clips().filter(|x| sel.contains(&x.2.key)) {
        let keys = peers(song, t, c)
            .into_iter()
            .map(|(i, j)| song.tracks[i].clips[j].key.clone());
        out.extend(keys);
    }
    out
}

/// A trim or fade of one region as the same drag on each of its peers.
pub fn peer_drags(song: &Song, d: &Drag) -> Vec<Drag> {
    let (t, c) = match d {
        Drag::Trim { t, c, .. } | Drag::Fade { t, c, .. } => (*t, *c),
        _ => return Vec::new(),
    };
    let Some(clip) = song.tracks.get(t).and_then(|tr| tr.clips.get(c)) else {
        return Vec::new();
    };
    (peers(song, t, clip).into_iter())
        .filter_map(|(i, j)| match *d {
            Drag::Trim { edge, to, .. } => Some(Drag::Trim { t: i, c: j, edge, to }),
            Drag::Fade { out, to, .. } => Some(Drag::Fade { t: i, c: j, out, to }),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use pf_core::jam::edit::Edge;

    use crate::views::jam::model::{delete_ops, ops_of, split_ops};

    /// Three tracks with a take each at the same place (B's starts 10 ms late), the first two grouped.
    fn song() -> Song {
        let clip = |id: u32, start: u32| json!({ "id": id, "start": start, "len": 96000, "offset": 0, "blob": "x", "length": 96000, "by": "" });
        Song::from_json(&json!({
            "tracks": [
                { "id": 1, "name": "A", "clips": [clip(11, 48000), clip(14, 480_000)] },
                { "id": 2, "name": "B", "clips": [clip(12, 48480)] },
                { "id": 3, "name": "C", "clips": [clip(13, 48000)] },
            ],
            "groups": [{ "id": 9, "name": "G", "color": 0, "tracks": [1, 2] }],
        }))
    }

    fn key(s: &Song, t: usize, c: usize) -> String {
        s.tracks[t].clips[c].key.clone()
    }

    #[test]
    fn a_pick_takes_the_same_span_on_the_other_members_only() {
        let mut s = song();
        let one = BTreeSet::from([key(&s, 0, 0)]);
        let both = linked(&s, &one);
        assert_eq!(both, BTreeSet::from([key(&s, 0, 0), key(&s, 1, 0)]));
        assert_eq!(delete_ops(&s, &both).len(), 2);
        assert_eq!(split_ops(&s, &both, 96000.0).len(), 2);
        // a region elsewhere on the timeline has no peers, and unlinked neither has any
        let far = BTreeSet::from([key(&s, 0, 1)]);
        assert_eq!(linked(&s, &far), far);
        s.groups[0].linked = false;
        assert_eq!(linked(&s, &one), one);
    }

    #[test]
    fn a_trim_is_dragged_on_the_peers_too() {
        let s = song();
        let d = Drag::Trim {
            t: 0,
            c: 0,
            edge: Edge::End,
            to: 120_000.0,
        };
        let others = peer_drags(&s, &d);
        assert_eq!(others.len(), 1);
        let ops = ops_of(&s, &others[0], true).unwrap();
        assert_eq!(ops[0]["track"], json!(2));
    }
}
