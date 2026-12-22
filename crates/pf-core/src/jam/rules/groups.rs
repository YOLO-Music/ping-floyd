//! Track groups (#672, shared/rules.ts `group` and `grouped`): a song's `groups`, `[{id, name, color, tracks}]`.
use super::{COLORS, Changed, TRACKS, Value, err, get, int_in, json, list, n, nan, num, plain, put, same, set, str_of};

/// The tracks in `ids`' order, when it names exactly them.
pub(super) fn reordered(tracks: &[Value], ids: Option<&Value>) -> Option<Vec<Value>> {
    let ids = ids?.as_array()?;
    let exact = ids.len() == tracks.len()
        && ids
            .iter()
            .enumerate()
            .all(|(i, x)| !ids.iter().take(i).any(|y| same(Some(x), Some(y))))
        && tracks.iter().all(|t| has(ids, get(t, "id")));
    exact.then(|| {
        ids.iter()
            .filter_map(|id| tracks.iter().find(|t| same(get(t, "id"), Some(id))).cloned())
            .collect()
    })
}

fn has(ids: &[Value], id: Option<&Value>) -> bool {
    ids.iter().any(|x| same(Some(x), id))
}

/// Each group's tracks sit together, where its first one is; a group left with none is gone.
pub(super) fn grouped(song: &mut Value) {
    if get(song, "groups").is_none() {
        return;
    }
    let tracks = list(song, "tracks").to_vec();
    let groups: Vec<Value> = list(song, "groups")
        .iter()
        .filter_map(|g| {
            let mine: Vec<Value> = list(g, "tracks")
                .iter()
                .filter(|id| tracks.iter().any(|t| same(get(t, "id"), Some(id))))
                .cloned()
                .collect();
            let some = !mine.is_empty();
            let mut g = g.clone();
            set(&mut g, "tracks", mine);
            some.then_some(g)
        })
        .collect();
    let of = |t: &Value| groups.iter().position(|g| has(list(g, "tracks"), get(t, "id")));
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
    set(song, "tracks", out);
    put(song, "groups", (!groups.is_empty()).then_some(Value::Array(groups)));
}

/// `{do:'group'}`: no `group` makes one of `tracks`; else renames, recolours or sets its tracks (`[]`: ungroup). A gone
/// group's number brings it back (an undo). `order` reorders the tracks in the same step.
pub(super) fn change(song: &Value, msg: &Value, changed: &Changed<'_>) -> Value {
    let groups = list(song, "groups");
    let asked = get(msg, "group");
    let old = asked.and_then(|id| groups.iter().position(|g| same(get(g, "id"), Some(id))));
    let next = nan(song, "next");
    let wants = get(msg, "tracks").and_then(Value::as_array);
    let make = asked.is_none();
    let back = int_in(asked, 1.0, next - 1.0).is_some() && wants.is_some_and(|t| !t.is_empty());
    if !make && old.is_none() && !back {
        return err("That group is gone.");
    }
    let old_g = old.and_then(|i| groups.get(i));
    let tracks = list(song, "tracks");
    let mut members = old_g.map_or_else(Vec::new, |g| list(g, "tracks").to_vec());
    if make || get(msg, "tracks").is_some() {
        #[allow(clippy::cast_precision_loss)] // a list's length
        let fits = |t: &&Vec<Value>| t.len() as f64 <= TRACKS && !(make && t.is_empty());
        let Some(ids) = wants.filter(fits) else {
            return err("Which tracks?");
        };
        if !ids.iter().all(|id| tracks.iter().any(|t| same(get(t, "id"), Some(id)))) {
            return err("That track is gone.");
        }
        members.clear();
        for id in ids {
            if !has(&members, Some(id)) {
                members.push(id.clone());
            }
        }
    }
    let tracks = match get(msg, "order") {
        None => tracks.to_vec(),
        Some(ids) => match reordered(tracks, Some(ids)) {
            Some(t) => t,
            None => return err("The tracks changed meanwhile: try again."),
        },
    };
    members.sort_by(|a, b| a.as_f64().unwrap_or(0.0).total_cmp(&b.as_f64().unwrap_or(0.0)));
    let mut g = old_g.cloned().unwrap_or_else(|| json!({}));
    let id = old_g.and_then(|g| get(g, "id")).or(asked).cloned();
    set(&mut g, "id", id.unwrap_or_else(|| n(next)));
    let mut name = plain(get(msg, "name"), 40);
    if name.is_empty() {
        old_g
            .and_then(|g| str_of(g, "name"))
            .unwrap_or("Group")
            .clone_into(&mut name);
    }
    set(&mut g, "name", name);
    let color = int_in(get(msg, "color"), 0.0, COLORS - 1.0)
        .or_else(|| old_g.and_then(|g| num(g, "color")))
        .unwrap_or(0.0);
    set(&mut g, "color", n(color));
    set(&mut g, "tracks", members.clone());
    let mut all: Vec<Value> = (groups.iter().enumerate())
        .map(|(i, x)| {
            if old == Some(i) {
                return g.clone();
            }
            let left: Vec<Value> = list(x, "tracks")
                .iter()
                .filter(|id| !has(&members, Some(id)))
                .cloned()
                .collect();
            let mut x = x.clone();
            set(&mut x, "tracks", left);
            x
        })
        .collect();
    if old.is_none() {
        all.push(g);
    }
    let mut extra = vec![("groups", Some(Value::Array(all)))];
    if make {
        extra.push(("next", Some(n(next + 1.0))));
    }
    changed(tracks, extra)
}
