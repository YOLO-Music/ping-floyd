//! "What's new since you were here" (jam-next.md §2.6): the song now against the song as it was when you last closed
//! it, by id. Local only: nothing in the song format.

use serde_json::Value;

use super::js::{deep_eq, get, list, nan, same, str_of};

/// A region (or a take folder's new pass) to point at.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Change {
    pub track: Value,
    pub clip: Value,
    /// Where it starts (samples): the "next change" button jumps there.
    pub at: f64,
    /// Who made it (a new one), or `None` (an edit: the song doesn't say who).
    pub by: Option<String>,
    /// New (a tag "new · Sam") or changed (a dot).
    pub new: bool,
    /// The new pass's lane, for a pass added to a take folder.
    pub lane: Option<usize>,
}

/// What changed, in timeline order, and what went ("Sam removed 2 takes": by name, with a count).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct News {
    pub changes: Vec<Change>,
    pub removed: Vec<(String, usize)>,
}

impl News {
    /// The status line for what went, or `None`.
    pub fn removed_line(&self) -> Option<String> {
        let parts: Vec<String> = self
            .removed
            .iter()
            .map(|(by, n)| format!("{by} removed {n} take{}", if *n == 1 { "" } else { "s" }))
            .collect();
        (!parts.is_empty()).then(|| parts.join(", ") + ".")
    }
}

fn clips(song: &Value) -> Vec<(&Value, &Value)> {
    list(song, "tracks")
        .iter()
        .flat_map(|t| list(t, "clips").iter().map(move |c| (t, c)))
        .collect()
}

/// A clip without what only moves with others' edits elsewhere (the room's MIDI staleness): an edit is anything else.
fn same_clip(a: &Value, b: &Value) -> bool {
    deep_eq(a, b)
}

/// The changes from `seen` (the song when you last closed it) to `now`. Nothing seen: nothing is news.
pub fn diff(seen: Option<&Value>, now: &Value) -> News {
    let Some(seen) = seen else { return News::default() };
    let (old, new) = (clips(seen), clips(now));
    let mut changes = Vec::new();
    for (t, c) in &new {
        let was = old.iter().find(|(_, o)| same(get(o, "id"), get(c, "id")));
        let change = |new, by: Option<&str>, lane| Change {
            track: t["id"].clone(),
            clip: c["id"].clone(),
            at: nan(c, "start"),
            by: by.map(str::to_owned),
            new,
            lane,
        };
        match was {
            None => changes.push(change(true, str_of(c, "by"), None)),
            Some((_, o)) => {
                let had = list(o, "lanes").len();
                let lanes = list(c, "lanes");
                if lanes.len() > had && had > 0 {
                    // a pass recorded over the take: the newest lane is the news
                    let k = lanes.len() - 1;
                    let by = str_of(&lanes[k], "by").or_else(|| str_of(c, "by"));
                    changes.push(change(true, by, Some(k)));
                } else if !same_clip(o, c) {
                    changes.push(change(false, None, None));
                }
            }
        }
    }
    changes.sort_by(|a, b| a.at.total_cmp(&b.at));
    let mut removed: Vec<(String, usize)> = Vec::new();
    for (_, o) in &old {
        if new.iter().any(|(_, c)| same(get(c, "id"), get(o, "id"))) {
            continue;
        }
        let by = str_of(o, "by").unwrap_or("Someone").to_owned();
        match removed.iter_mut().find(|(b, _)| *b == by) {
            Some((_, n)) => *n += 1,
            None => removed.push((by, 1)),
        }
    }
    News { changes, removed }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn new_moved_and_gone_regions() {
        let seen = json!({ "tracks": [{ "id": 1, "clips": [
            { "id": 2, "by": "ann", "start": 0, "lanes": [{ "start": 0 }] },
            { "id": 3, "by": "bob", "start": 10 },
            { "id": 4, "by": "bob", "start": 20 },
        ] }] });
        let now = json!({ "tracks": [{ "id": 1, "clips": [
            { "id": 2, "by": "ann", "start": 0, "lanes": [{ "start": 0 }, { "start": 0, "by": "cy" }] },
            { "id": 3, "by": "bob", "start": 50 },
            { "id": 5, "by": "dee", "start": 30 },
        ] }] });
        let n = diff(Some(&seen), &now);
        let got: Vec<(Value, bool, Option<&str>, Option<usize>)> = n
            .changes
            .iter()
            .map(|c| (c.clip.clone(), c.new, c.by.as_deref(), c.lane))
            .collect();
        assert_eq!(
            got,
            vec![
                (json!(2), true, Some("cy"), Some(1)),
                (json!(5), true, Some("dee"), None),
                (json!(3), false, None, None)
            ]
        );
        assert_eq!(n.removed_line().as_deref(), Some("bob removed 1 take."));
        assert_eq!(diff(None, &now), News::default());
    }
}
