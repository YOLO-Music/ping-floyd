//! `{do:'duptrack'}` (#667, shared/rules.ts): a copy right after the track, the maker's, its regions on the same files.
use super::*;

pub(super) fn change(cx: &Cx<'_>) -> Value {
    let Some(track) = cx.ti.and_then(|i| tracks_of(cx.song).get(i)) else {
        return err("That track is gone.".to_string());
    };
    let clips = clips_arr(track);
    let alone = json!({ "tracks": [track] });
    if let Some(e) = cx
        .tracks_full(1)
        .or_else(|| cx.clips_full(clips.len()))
        .or_else(|| cx.notes_full(notes_in(&alone)))
        .or_else(|| cx.pieces_full(segments_of(&alone) as usize))
    {
        return e;
    }
    let next = fnum(cx.song, "next");
    let mut copy = track.clone();
    del(&mut copy, "byKey");
    set(&mut copy, "id", numv(next));
    set(
        &mut copy,
        "name",
        format!("{} copy", plain(track.get("name"), 35)).into(),
    );
    set(&mut copy, "by", cx.me.name.clone().into());
    by_key_into(&mut copy, cx.me);
    let mine: Vec<Value> = clips
        .iter()
        .zip(1..)
        .map(|(c, i)| {
            let mut c = c.clone();
            set(&mut c, "id", numv(next + f64::from(i)));
            c
        })
        .collect();
    let used = next + 1.0 + mine.len() as f64;
    set(&mut copy, "clips", Value::Array(mine));
    let mut tracks = tracks_of(cx.song).to_vec();
    tracks.insert(cx.ti.map_or(tracks.len(), |i| i + 1), copy);
    let mut extra = vec![("next", Some(numv(used)))];
    // the copy joins its source's group
    if let Some(groups) = cx.song.get("groups").and_then(Value::as_array) {
        let mut groups = groups.clone();
        for g in &mut groups {
            let mut ids = arr(g, "tracks").to_vec();
            if ids.iter().any(|id| eqv(Some(id), track.get("id"))) {
                ids.push(numv(next));
                set(g, "tracks", Value::Array(ids));
            }
        }
        extra.push(("groups", Some(Value::Array(groups))));
    }
    cx.changed(tracks, extra)
}
