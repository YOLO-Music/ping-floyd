//! Track groups (#672, shared/rules.ts `group` and `grouped`): a song's `groups`, `[{id, name, color, tracks}]`.
use super::*;

/// The tracks in `ids`' order, when it names exactly them.
pub(super) fn reordered(tracks: &[Value], ids: Option<&Value>) -> Option<Vec<Value>> {
    let ids = ids?.as_array()?;
    let exact = ids.len() == tracks.len()
        && ids
            .iter()
            .enumerate()
            .all(|(i, x)| !ids.iter().take(i).any(|y| eqv(Some(x), Some(y))))
        && tracks.iter().all(|t| ids.iter().any(|x| eqv(Some(x), t.get("id"))));
    exact.then(|| {
        ids.iter()
            .filter_map(|id| tracks.iter().find(|t| eqv(t.get("id"), Some(id))).cloned())
            .collect()
    })
}

fn has(ids: &[Value], id: Option<&Value>) -> bool {
    ids.iter().any(|x| eqv(Some(x), id))
}

/// Each group's tracks sit together, where its first one is; a group left with none is gone.
pub(super) fn grouped(song: &mut Value) {
    if song.get("groups").is_none() {
        return;
    }
    let tracks = tracks_of(song).to_vec();
    let groups: Vec<Value> = arr(song, "groups")
        .iter()
        .filter_map(|g| {
            let mut g = g.clone();
            let mine: Vec<Value> = arr(&g, "tracks")
                .iter()
                .filter(|id| tracks.iter().any(|t| eqv(t.get("id"), Some(id))))
                .cloned()
                .collect();
            let some = !mine.is_empty();
            set(&mut g, "tracks", Value::Array(mine));
            some.then_some(g)
        })
        .collect();
    let of = |t: &Value| groups.iter().position(|g| has(arr(g, "tracks"), t.get("id")));
    let mut out: Vec<Value> = Vec::new();
    for t in &tracks {
        match of(t) {
            None => out.push(t.clone()),
            Some(g) if !out.iter().any(|x| of(x) == Some(g)) => {
                out.extend(tracks.iter().filter(|x| of(x) == Some(g)).cloned());
            }
            Some(_) => {}
        }
    }
    set(song, "tracks", Value::Array(out));
    set_opt(song, "groups", (!groups.is_empty()).then_some(Value::Array(groups)));
}

/// `{do:'group'}`: no `group` makes one of `tracks`; else renames, recolours or sets its tracks (`[]`: ungroup). A gone
/// group's number brings it back (an undo). `order` reorders the tracks in the same step.
pub(super) fn change(cx: &Cx<'_>, msg: &Value) -> Value {
    let groups = arr(cx.song, "groups");
    let asked = msg.get("group");
    let old = asked.and_then(|id| groups.iter().find(|g| eqv(g.get("id"), Some(id))));
    let next = fnum(cx.song, "next");
    let wants = msg.get("tracks").and_then(Value::as_array);
    let make = asked.is_none();
    let back = jam_int(asked, 1.0, next - 1.0).is_some() && wants.is_some_and(|t| !t.is_empty());
    if !make && old.is_none() && !back {
        return err("That group is gone.".to_string());
    }
    let tracks = tracks_of(cx.song);
    let mut members = old.map_or_else(Vec::new, |g| arr(g, "tracks").to_vec());
    if make || msg.get("tracks").is_some() {
        let Some(ids) = wants.filter(|t| t.len() <= JAM_TRACKS && !(make && t.is_empty())) else {
            return err("Which tracks?".to_string());
        };
        if !ids.iter().all(|id| tracks.iter().any(|t| eqv(t.get("id"), Some(id)))) {
            return err("That track is gone.".to_string());
        }
        members.clear();
        for id in ids {
            if !has(&members, Some(id)) {
                members.push(id.clone());
            }
        }
    }
    let tracks = match msg.get("order") {
        None => tracks.to_vec(),
        Some(ids) => match reordered(tracks, Some(ids)) {
            Some(t) => t,
            None => return err("The tracks changed meanwhile: try again.".to_string()),
        },
    };
    members.sort_by(|a, b| a.as_f64().unwrap_or(0.0).total_cmp(&b.as_f64().unwrap_or(0.0)));
    let mut g = old.cloned().unwrap_or_else(|| json!({}));
    let id = old.and_then(|g| g.get("id")).or(asked).cloned();
    set(&mut g, "id", id.unwrap_or_else(|| numv(next)));
    let mut name = plain(msg.get("name"), 40);
    if name.is_empty() {
        name = old.and_then(|g| g.get("name")?.as_str()).unwrap_or("Group").to_string();
    }
    set(&mut g, "name", name.into());
    let color = jam_int(msg.get("color"), 0.0, JAM_COLORS as f64 - 1.0)
        .or_else(|| old.and_then(|g| g.get("color")?.as_f64()))
        .unwrap_or(0.0);
    set(&mut g, "color", numv(color));
    set(&mut g, "tracks", Value::Array(members.clone()));
    let mut all: Vec<Value> = groups
        .iter()
        .map(|x| {
            if old.is_some_and(|o| std::ptr::eq(o, x)) {
                return g.clone();
            }
            let mut x = x.clone();
            let left = arr(&x, "tracks")
                .iter()
                .filter(|id| !has(&members, Some(id)))
                .cloned()
                .collect();
            set(&mut x, "tracks", Value::Array(left));
            x
        })
        .collect();
    if old.is_none() {
        all.push(g);
    }
    let mut extra = vec![("groups", Some(Value::Array(all)))];
    if make {
        extra.push(("next", Some(numv(next + 1.0))));
    }
    cx.changed(tracks, extra)
}
