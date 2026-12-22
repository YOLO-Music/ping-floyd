//! Storage the friends can see (jam-next.md §2.9): the meter ("You: 61 of 100 MB · Room: 143 of 200 MB") from the
//! ported `jamUsed`, and "Free up space": your takes that nothing plays.

use serde_json::{Value, json};

use super::js::{get, list, nan, num, truthy};
use super::rules::{Caps, jam_used};

/// Bytes used against the caps.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Meter {
    pub mine: f64,
    pub member_max: f64,
    pub room: f64,
    pub room_max: f64,
}

impl Meter {
    /// Past 80% of either (#644's banner).
    pub fn nearly_full(&self) -> bool {
        self.mine >= 0.8 * self.member_max || self.room >= 0.8 * self.room_max
    }
}

/// The meter for `name` (riffs: the chat's, `{blob, size, by}`, as `jamUsed` counts them).
pub fn meter(songs: &[Value], name: &str, riffs: &[Value], caps: &Caps) -> Meter {
    Meter {
        mine: jam_used(songs, Some(name), riffs, false),
        member_max: caps.member_max,
        room: jam_used(songs, None, riffs, false),
        room_max: caps.room_max,
    }
}

/// One take nothing plays.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Unused {
    pub track: Value,
    pub clip: Value,
    pub lane: usize,
    pub bytes: f64,
}

/// Your passes in take folders that nothing plays: not the playing lane, in no comp, with a file of their own (a lane
/// on the folder's own file frees nothing). `mine`: the song's `mine` list (ids, a pass by its blob).
/// shortcut: clips on tracks muted for 30+ days aren't listed: the song keeps no mute time; add one if friends ask.
pub fn unused(song: &Value, mine: &[Value]) -> Vec<Unused> {
    let is_mine = |b: Option<&Value>| b.is_some_and(|b| mine.contains(b));
    let mut out = Vec::new();
    for t in list(song, "tracks") {
        for c in list(t, "clips") {
            let comp = list(c, "comp");
            for (k, l) in list(c, "lanes").iter().enumerate() {
                let kf = k as f64;
                let plays = num(c, "lane") == Some(kf) || comp.iter().any(|s| num(s, "lane") == Some(kf));
                if plays || !truthy(get(l, "blob")) || !is_mine(get(l, "blob")) {
                    continue;
                }
                out.push(Unused {
                    track: t["id"].clone(),
                    clip: c["id"].clone(),
                    lane: k,
                    // its uploaded dry take goes with it
                    bytes: nan(l, "size")
                        + get(l, "dry")
                            .and_then(|d| num(d, "size"))
                            .filter(|_| truthy(get(l, "dry").and_then(|d| get(d, "blob"))))
                            .unwrap_or(0.0),
                });
            }
        }
    }
    out
}

/// The ops that delete the ticked ones, as one batch: a folder's lanes from the last, so each index still holds.
pub fn delete_ops(picked: &[Unused]) -> Vec<Value> {
    let mut p: Vec<&Unused> = picked.iter().collect();
    p.sort_by_key(|u| std::cmp::Reverse(u.lane));
    p.iter()
        .map(|u| json!({ "do": "dellane", "track": u.track, "clip": u.clip, "lane": u.lane }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_my_unplayed_passes_with_their_own_file() {
        let song = json!({ "tracks": [{ "id": 1, "clips": [{
            "id": 2, "blob": "a", "lane": 3, "comp": [{ "lane": 3, "from": 0 }, { "lane": 1, "from": 9 }],
            "lanes": [{ "blob": "x", "size": 5, "dry": { "blob": "xd", "size": 100 } }, { "blob": "y", "size": 6 }, {}, { "blob": "z", "size": 7 }, { "blob": "w", "size": 8 }],
        }] }] });
        let mine = [json!("x"), json!("y"), json!("z")];
        let u = unused(&song, &mine);
        assert_eq!(u.iter().map(|u| u.lane).collect::<Vec<_>>(), vec![0]);
        assert_eq!(u[0].bytes, 105.0, "its uploaded dry take goes with it");
        let ops = delete_ops(&[
            Unused {
                track: json!(1),
                clip: json!(2),
                lane: 0,
                bytes: 5.0,
            },
            Unused {
                track: json!(1),
                clip: json!(2),
                lane: 4,
                bytes: 8.0,
            },
        ]);
        assert_eq!(ops[0]["lane"], 4);
        let m = meter(&[song], "ann", &[], &Caps::default());
        assert!(!m.nearly_full());
    }
}
