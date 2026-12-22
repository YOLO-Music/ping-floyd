//! `jamBatch` (rules.ts): several changes as one.

use super::{Me, Opts, err, error_of, jam_change, jam_files};
use crate::jam::js::{get, has, list, obj, put, same, str_of};
use serde_json::Value;

/// What a batch can't hold (rules.ts `BATCH_NOT`).
const BATCH_NOT: [&str; 11] = [
    "batch", "upload", "lock", "unlock", "new", "dupsong", "delsong", "open", "riff", "file", "uploaded",
];

/// Several edits of one song, all or none (the room's `do:'batch'`, #963; rules.ts jamBatch): each op sees the one
/// before; the first refusal refuses them all; the files the ops free, once, if nothing in the end plays them.
pub fn jam_batch(songs: &[Value], msg: &Value, me: &Me, o: &Opts) -> Value {
    let Some(ops) = get(msg, "ops")
        .and_then(Value::as_array)
        .filter(|a| (1..=16).contains(&a.len()))
    else {
        return err("A batch holds 1 to 16 changes.");
    };
    let no = || err("That change can't go in a batch.");
    let mut cur: Vec<Value> = songs.to_vec();
    let (mut gone, mut drive): (Vec<Value>, Vec<Value>) = (Vec::new(), Vec::new());
    for op in ops {
        let Some(d) = op.is_object().then(|| str_of(op, "do")).flatten() else {
            return no();
        };
        if BATCH_NOT.contains(&d) || (has(op, "song") && !same(get(op, "song"), get(msg, "song"))) {
            return no();
        }
        let mut op = op.clone();
        put(&mut op, "song", get(msg, "song").cloned());
        let r = jam_change(&cur, &op, me, o);
        if error_of(&r).is_some() {
            return r;
        }
        let Some(song) = get(&r, "song") else { return no() };
        for x in &mut cur {
            if same(get(x, "id"), get(song, "id")) {
                x.clone_from(song);
            }
        }
        gone.extend(list(&r, "freed").iter().chain(list(&r, "trash")).cloned());
        drive.extend(list(&r, "trash").iter().cloned());
    }
    let used: Vec<Value> = jam_files(&cur).iter().filter_map(|f| get(f, "blob").cloned()).collect();
    let mut free: Vec<Value> = Vec::new();
    for b in gone {
        if !used.iter().any(|u| same(Some(u), Some(&b))) && !free.iter().any(|x| same(Some(x), Some(&b))) {
            free.push(b);
        }
    }
    let on_drive = |b: &Value| drive.iter().any(|x| same(Some(x), Some(b)));
    let (trash, freed): (Vec<Value>, Vec<Value>) = free.into_iter().partition(|b| on_drive(b));
    let song = cur.iter().find(|s| same(get(s, "id"), get(msg, "song"))).cloned();
    obj([
        ("song", song),
        ("freed", (!freed.is_empty()).then_some(Value::Array(freed))),
        ("trash", (!trash.is_empty()).then_some(Value::Array(trash))),
    ])
}
