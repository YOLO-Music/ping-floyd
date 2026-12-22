//! "Upload the dry take" (#476) in a region's menu: your own dry copies on this computer, not uploaded yet.
use super::super::JamView;
use super::super::model::{Clip, lane_mine};
use crate::widgets::MenuItem;
use gpui::Context;
use pf_core::jam::state::JamCmd;
use serde_json::Value;

/// The dry takes of region `c` its maker may upload, one per key: `(lane, key, bytes)`. Yours, not uploaded, and
/// `size` finds the file here.
fn to_upload(src: &Value, c: &Clip, size: impl Fn(&str) -> Option<u64>) -> Vec<(Option<usize>, String, u64)> {
    // the clip or lane that names the dry take: a lane without a file of its own is the clip's
    let holder = |k: usize| {
        Some(&c.raw["lanes"][k])
            .filter(|l| l.get("blob").is_some())
            .unwrap_or(&c.raw)
    };
    let takes: Vec<(Option<usize>, &Value, bool)> = if c.lanes.is_empty() {
        let mine = src["mine"].as_array().is_some_and(|m| m.contains(&c.id));
        vec![(None, &c.raw, mine)]
    } else {
        (0..c.lanes.len())
            .map(|k| (Some(k), holder(k), lane_mine(src, c, k, false)))
            .collect()
    };
    let mut out: Vec<(Option<usize>, String, u64)> = Vec::new();
    for (lane, x, mine) in takes {
        let Some(key) = x.pointer("/dry/key").and_then(Value::as_str) else {
            continue;
        };
        if mine
            && x.pointer("/dry/blob").is_none()
            && !out.iter().any(|o| o.1 == key)
            && let Some(bytes) = size(key)
        {
            out.push((lane, key.to_owned(), bytes));
        }
    }
    out
}

#[allow(clippy::cast_precision_loss)] // a file's size
fn mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_048_576.0)
}

impl JamView {
    /// The menu entry for the one selected region: a single dry take, or a submenu naming each take of its folder.
    pub(in crate::views::jam) fn upload_dry_item(&self, cx: &mut Context<Self>) -> Option<MenuItem> {
        let (dir, src, song) = (self.dir.as_deref()?, self.src.as_deref()?, self.song.as_deref()?);
        let mut sel = self.sel.iter();
        let (t, c) = song.find(sel.next().filter(|_| sel.next().is_none())?)?;
        let c = &song.tracks[t].clips[c];
        let found = to_upload(src, c, |key| {
            let file = pf_core::jam::files::dry_file(dir, key, "flac")?;
            std::fs::metadata(file)
                .ok()
                .filter(std::fs::Metadata::is_file)
                .map(|m| m.len())
        });
        let me = cx.weak_entity();
        let item = |label: String, key: String| {
            let me = me.clone();
            MenuItem::new(label, move |_, cx| {
                me.update(cx, |s, _| s.send(JamCmd::UploadDry(key.clone()))).ok();
            })
        };
        match &found[..] {
            [] => None,
            [(_, key, bytes)] => Some(item(format!("Upload the dry take ({})", mb(*bytes)), key.clone())),
            many => Some(MenuItem::sub(
                "Upload a dry take",
                many.iter()
                    .map(|(lane, key, bytes)| {
                        let name = lane.map_or_else(String::new, |k| c.lane_label(k));
                        item(format!("{name} ({})", mb(*bytes)), key.clone())
                    })
                    .collect(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::jam::model::Song;
    use serde_json::json;

    #[test]
    fn only_my_dry_takes_that_are_here_and_not_uploaded() {
        let src = json!({ "mine": [1, "w2", "w3"], "tracks": [{ "id": 1, "clips": [
            { "id": 1, "blob": "w", "start": 0, "length": 9, "by": "ann", "dry": { "key": "a" } },
            { "id": 2, "blob": "w2", "start": 0, "length": 9, "by": "ann", "lanes": [
                { "blob": "w2", "by": "ann", "dry": { "key": "b" } },
                { "blob": "w3", "by": "ann", "dry": { "key": "c", "blob": "up" } },
                { "blob": "w4", "by": "bob", "dry": { "key": "d" } },
            ] },
            { "id": 3, "blob": "x", "start": 0, "length": 9, "by": "bob", "dry": { "key": "e" } },
        ] }] });
        let s = Song::from_json(&src);
        let got = |k: usize| to_upload(&src, &s.tracks[0].clips[k], |_| Some(5));
        assert_eq!(got(0), [(None, "a".to_owned(), 5)]);
        assert_eq!(
            got(1),
            [(Some(0), "b".to_owned(), 5)],
            "not the uploaded one, not Bob's"
        );
        assert!(got(2).is_empty(), "someone else's");
        assert!(
            to_upload(&src, &s.tracks[0].clips[0], |_| None).is_empty(),
            "no file here"
        );
    }
}
