//! Which settings follow an account and how two devices' copies are merged, as today's `renderer/sync.ts`,
//! `renderer/presets.ts` (`listUnion`) and `renderer/account.ts` (`applySettings`). Values stay today's JSON text, byte
//! for byte (ADR-040): lists are merged as raw items, never re-serialised.

use std::collections::{BTreeMap, BTreeSet};

use pf_proto::{Ms, SettingEntry};
use serde::Deserialize;
use serde_json::Value;
use serde_json::value::RawValue;

use super::kept::{ROOMS_GONE_MAX, ROOMS_MAX, fitting, rooms_cut};
use super::seal;
use crate::Storage;

const SYNC_KEYS: &[&str] = &[
    "name",
    "pic",
    "profile",
    "statusText",
    "statusEmoji",
    "statusUntil",
    "presence",
    "presenceUntil",
    "chatFont",
    "theme",
    "accent",
    "rooms",
    "roomsGone",
    "ownerKey",
    "notify",
    "notifyToast",
    "notifyBadge",
    "notifyFlash",
    "soundJoin",
    "soundMute",
    "soundBoard",
    "songLevel",
    "msgSound",
    "msgSoundKind",
    "jamVoice",
    "jamSongs",
    "jamTakes",
    "dnd",
    "people",
    "pttKey",
    "scenes",
    "stripPresets",
    "presetsGone",
    "saved",
    // Next's own: the effect racks saved to the account (#1093), sealed like the rooms
    "racks",
];
/// A room admin's key, a room's channel levels and default, mutes: per room URL.
const SYNC_PREFIXES: &[&str] = &["adminKey:", "notify:", "notifyRoom:", "mute:"];
/// Merged, never replaced: scenes and strip presets (minus the deleted ids) and Your rooms (minus the forgotten ones).
pub(crate) const UNITED: &[&str] = &["presetsGone", "scenes", "stripPresets", "roomsGone", "rooms"];

const SCENES_MAX: usize = 12;
const PRESETS_MAX: usize = 24;
const SCENES_CHARS: usize = 12_288;
const PRESETS_CHARS: usize = 6_144;
const GONE_MAX: usize = 100;

/// The saved scenes, strip presets and deleted ids: united both ways, and only a delete (`presetsGone`) removes.
pub(crate) const LISTS: &[&str] = &["scenes", "stripPresets", "presetsGone"];
/// Kept copies: a device that lost its own never removes the account's. Nothing removes one of these on purpose (a
/// forgotten room goes by `roomsGone`, a cleared Saved is an empty list), so a missing one is a damaged or unreadable
/// file.
fn never_removed(k: &str) -> bool {
    matches!(k, "racks" | "rooms" | "ownerKey" | "name" | "saved") || k.starts_with("adminKey:") || LISTS.contains(&k)
}

/// JavaScript's `length`: UTF-16 code units.
fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// A key the account keeps (`isSynced`).
pub(crate) fn is_synced(k: &str) -> bool {
    SYNC_KEYS.contains(&k)
        || SYNC_PREFIXES
            .iter()
            .any(|p| k.starts_with(p) && js_len(k) > js_len(p) && js_len(k) <= 200)
}

/// A short fingerprint (FNV-1a over UTF-16, as `syncHash`): what was last synced, so a change shows without a copy.
pub(crate) fn sync_hash(s: &str) -> String {
    let mut h: u32 = 0x811c_9dc5;
    for c in s.encode_utf16() {
        h = (h ^ u32::from(c)).wrapping_mul(0x0100_0193);
    }
    format!("{}{}", radix36(u64::from(h)), radix36(js_len(s) as u64))
}

fn radix36(mut n: u64) -> String {
    let mut out = Vec::new();
    loop {
        out.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// A JSON array's items as they are, or none (`list`).
fn items(s: Option<&str>) -> Vec<Box<RawValue>> {
    s.and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default()
}

fn join(items: &[&RawValue]) -> String {
    let parts: Vec<&str> = items.iter().map(|r| r.get()).collect();
    format!("[{}]", parts.join(","))
}

#[derive(Deserialize)]
struct Dated {
    address: String,
    #[serde(default)]
    t: Option<f64>,
    /// When its password was saved, if before `t` (the desktop's `SavedRoom`).
    #[serde(default)]
    p: Option<f64>,
}

fn dated(r: &RawValue) -> Option<Dated> {
    serde_json::from_str(r.get()).ok()
}

/// Two devices' forgotten rooms (`[{address, t}]`): the newest forget per room, newest first (`roomsGoneUnion`).
pub(crate) fn rooms_gone_union(remote: Option<&str>, local: Option<&str>) -> String {
    let mut by: Vec<(String, f64)> = Vec::new();
    for g in items(local).iter().chain(items(remote).iter()).filter_map(|r| dated(r)) {
        let Some(t) = g.t.filter(|t| t.is_finite()) else {
            continue;
        };
        match by.iter_mut().find(|(a, _)| *a == g.address) {
            Some(had) if had.1 < t => had.1 = t,
            Some(_) => {}
            None => by.push((g.address, t)),
        }
    }
    by.sort_by(|a, b| b.1.total_cmp(&a.1));
    by.truncate(ROOMS_GONE_MAX);
    let out: Vec<serde_json::Value> = by
        .into_iter()
        .map(|(address, t)| serde_json::json!({ "address": address, "t": js_number(t) }))
        .collect();
    serde_json::to_string(&out).unwrap_or_else(|_| "[]".into())
}

/// A whole number as an integer, as `JSON.stringify` writes it.
fn js_number(t: f64) -> serde_json::Value {
    if t.fract() == 0.0 && t.abs() < 9e15 {
        #[allow(clippy::cast_possible_truncation)]
        serde_json::Value::from(t as i64)
    } else {
        serde_json::Value::from(t)
    }
}

/// Two devices' saved rooms united (`roomsUnion`): per room the later join, with the password saved later (joining again
/// proves nothing about it), minus the rooms forgotten since; newest first, the account's first among equal ones.
/// As many as are kept (`ROOMS_MAX`), and the addresses of the rest.
pub(crate) fn rooms_union(remote: Option<&str>, local: Option<&str>, gone: &str) -> (String, Vec<String>) {
    let forgot: Vec<Dated> = items(Some(gone)).iter().filter_map(|r| dated(r)).collect();
    // address, last joined, password saved, the item
    let mut by: Vec<(String, f64, f64, Box<RawValue>)> = Vec::new();
    for r in items(remote).into_iter().chain(items(local)) {
        let Some(d) = dated(&r) else { continue };
        let t = d.t.unwrap_or(0.0);
        let p = d.p.unwrap_or(t);
        let Some((_, t0, p0, r0)) = by.iter_mut().find(|(a, ..)| *a == d.address) else {
            by.push((d.address, t, p, r));
            continue;
        };
        // whose password: its item, joined when the later one was
        let theirs = (p, t) > (*p0, *t0);
        let (newer, at) = if theirs { (r, t) } else { (r0.clone(), *t0) };
        let last = t.max(*t0);
        (*t0, *p0) = (last, p.max(*p0));
        *r0 = if at < last { joined_at(&newer, last, *p0) } else { newer };
    }
    by.retain(|(a, t, ..)| !forgot.iter().any(|g| &g.address == a && g.t.is_some_and(|gt| gt >= *t)));
    // stable, as Array.prototype.sort
    by.sort_by(|a, b| b.1.total_cmp(&a.1));
    let all: Vec<&RawValue> = by.iter().map(|(.., r)| &**r).collect();
    let n = all.len().min(ROOMS_MAX);
    let kept = join(&all[..n]);
    (kept, by.drain(n..).map(|(a, ..)| a).collect())
}

/// A value as the account holds it: of Your rooms and the forgotten ones, what it has room for. The rest stays here, as
/// the ones today's app cuts do (`unite_rooms`). Also the addresses of the rest.
pub(crate) fn as_sent(k: &str, v: String) -> (String, Vec<String>) {
    if !matches!(k, "rooms" | "roomsGone") {
        return (v, Vec::new());
    }
    let all = items(Some(&v));
    let (fit, left) = fitting(&all);
    if left.is_empty() {
        return (v, Vec::new());
    }
    let left = left.iter().filter_map(|r| dated(r)).map(|r| r.address).collect();
    (join(&fit), left)
}

/// A saved room with its last join at `t`, its password saved at `p`.
fn joined_at(r: &RawValue, t: f64, p: f64) -> Box<RawValue> {
    let mut v = value_of(r);
    v["t"] = js_number(t);
    v["p"] = js_number(p);
    serde_json::value::to_raw_value(&v).unwrap_or_else(|_| r.to_owned())
}

fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *c == b'-'
            } else {
                c.is_ascii_digit() || (b'a'..=b'f').contains(c)
            }
        })
}

/// The deleted scene and preset ids in a `presetsGone` (`goneFrom`).
fn gone_from(s: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for r in items(s) {
        if let Ok(id) = serde_json::from_str::<String>(r.get())
            && is_uuid(&id)
            && !out.contains(&id)
        {
            out.push(id);
        }
    }
    out.truncate(GONE_MAX);
    out
}

/// Two devices' deleted ids, all of them: those only the account has (deleted elsewhere since) before this device's, so
/// the cut to what's kept (`GONE_MAX`) drops the oldest. Filter with all of them.
pub(crate) fn gone_union(remote: Option<&str>, local: Option<&str>) -> Vec<String> {
    let local = gone_from(local);
    let mut all = gone_from(remote);
    all.retain(|id| !local.contains(id));
    all.extend(local);
    all
}

/// A list as the server keeps it: without `arm` and `cable`, which only Next reads.
pub(crate) fn as_kept(text: &str) -> String {
    let items: Vec<Box<RawValue>> = (items(Some(text)).into_iter())
        .map(|r| {
            let mut v = value_of(&r);
            let mut dropped = false;
            let mut strip = |x: &mut Value| {
                if let Some(o) = x.as_object_mut() {
                    dropped |= o.remove("arm").is_some();
                    dropped |= o.remove("cable").is_some();
                }
            };
            if let Some(inputs) = v.get_mut("inputs").and_then(Value::as_array_mut) {
                inputs.iter_mut().for_each(&mut strip);
            }
            if let Some(s) = v.get_mut("strip") {
                strip(s);
            }
            match serde_json::value::to_raw_value(&v) {
                Ok(new) if dropped => new,
                _ => r,
            }
        })
        .collect();
    join(&items.iter().map(|r| &**r).collect::<Vec<_>>())
}

/// The same value as last sent, and the account not written since: a key it had no room for, or one it cleaned its own
/// way. Sending it again would only use up the account's daily writes.
fn already_sent(stamps: &Stamps, k: &str, value: &str, remote: Option<&SettingEntry>) -> bool {
    (stamps.get(k)).is_some_and(|s| {
        !s.up && s.hash.as_deref() == Some(sync_hash(value).as_str()) && remote.is_none_or(|e| e.t.0 <= s.t)
    })
}

#[derive(Deserialize)]
struct Listed {
    id: String,
    name: String,
    #[serde(default)]
    inputs: Option<Vec<serde::de::IgnoredAny>>,
    #[serde(default)]
    strip: Option<serde::de::IgnoredAny>,
}

/// A saved list's good items, ids unique, capped (`savedList`). shortcut: the item is checked by id, name and its inputs
/// or strip being there, not re-cleaned field by field as presets.ts does; the mixer's loader cleans it when used.
fn listed(s: Option<&str>, scenes: bool, max: usize) -> Vec<(String, Box<RawValue>)> {
    let mut out: Vec<(String, Box<RawValue>)> = Vec::new();
    for r in items(s) {
        let Ok(x) = serde_json::from_str::<Listed>(r.get()) else {
            continue;
        };
        let shape = if scenes {
            x.inputs.is_some_and(|i| !i.is_empty())
        } else {
            x.strip.is_some()
        };
        if is_uuid(&x.id) && !x.name.trim().is_empty() && shape && !out.iter().any(|(id, _)| *id == x.id) {
            out.push((x.id, r));
        }
    }
    out.truncate(max);
    out
}

/// An item without its name and without what only Next keeps (the server drops `arm` and `cable`), numbers alike.
fn content(v: &Value) -> Value {
    match v {
        Value::Object(o) => Value::Object(
            (o.iter())
                .filter(|(k, _)| !matches!(k.as_str(), "name" | "arm" | "cable"))
                .map(|(k, v)| (k.clone(), content(v)))
                .collect(),
        ),
        Value::Array(a) => a.iter().map(content).collect(),
        Value::Number(n) => n.as_f64().into(),
        other => other.clone(),
    }
}

fn value_of(r: &RawValue) -> Value {
    serde_json::from_str(r.get()).unwrap_or_default()
}

/// Whether the account holds what's here, so nothing needs to go up.
fn same_list(a: &str, b: Option<&str>) -> bool {
    let of = |s: &str| -> Vec<(Value, Value)> {
        items(Some(s))
            .iter()
            .map(|r| value_of(r))
            .map(|v| (v["name"].clone(), content(&v)))
            .collect()
    };
    b.is_some_and(|b| of(a) == of(b))
}

/// The same scene or preset on both sides: the device's copy (it has what the server drops), under the device's name
/// only if it was renamed here since the account last had it (`base`), else the account's.
fn one_of(account: &RawValue, device: &RawValue, base: Option<&RawValue>) -> Box<RawValue> {
    let (a, mut d) = (value_of(account), value_of(device));
    if content(&a) != content(&d) {
        return account.to_owned();
    }
    let renamed_here = base.is_some_and(|b| value_of(b)["name"] != d["name"]);
    if renamed_here || a["name"] == d["name"] {
        return device.to_owned();
    }
    d["name"] = a["name"].clone();
    serde_json::value::to_raw_value(&d).unwrap_or_else(|_| account.to_owned())
}

/// The account's scenes (or strip presets) and this device's united: the account's first, then this device's it lacks,
/// minus the deleted ids. What passes the account's caps is returned apart, to be kept on this device (`more`) and
/// united again once there's room: nothing is dropped.
fn list_union(
    account: Option<&str>,
    device: Option<&str>,
    more: Option<&str>,
    base: Option<&str>,
    scenes: bool,
    gone: &[String],
) -> (String, Option<String>) {
    let (max, chars) = if scenes {
        (SCENES_MAX, SCENES_CHARS)
    } else {
        (PRESETS_MAX, PRESETS_CHARS)
    };
    let of = |s| listed(s, scenes, usize::MAX);
    let find = |l: &[(String, Box<RawValue>)], id: &str| l.iter().find(|(x, _)| x == id).map(|(_, r)| r.clone());
    let mut here = of(device);
    for x in of(more) {
        if find(&here, &x.0).is_none() {
            here.push(x);
        }
    }
    let base = of(base);
    let mut all: Vec<(String, Box<RawValue>)> = (of(account).into_iter())
        .map(|(id, a)| match find(&here, &id) {
            Some(d) => {
                let one = one_of(&a, &d, find(&base, &id).as_deref());
                (id, one)
            }
            None => (id, a),
        })
        .collect();
    for x in here {
        if find(&all, &x.0).is_none() {
            all.push(x);
        }
    }
    let (mut list, mut over): (Vec<&RawValue>, Vec<&RawValue>) = (vec![], vec![]);
    for (_, r) in all.iter().filter(|(id, _)| !gone.contains(id)) {
        list.push(r);
        if list.len() > max || js_len(&as_kept(&join(&list))) > chars {
            list.pop();
            over.push(r);
        }
    }
    (join(&list), (!over.is_empty()).then(|| join(&over)))
}

/// The account's scenes, presets and deleted ids united into this device's (`UNITED`): safe to run at any time, and
/// run before any of them goes up, so a write never replaces what it hasn't seen. True when anything here changed.
pub(crate) fn unite(st: &impl Storage, stamps: &mut Stamps, remote: &Doc, now: u64) -> bool {
    let scope = Scope::of(st);
    let v = |k: &str| remote.get(k).and_then(|e| e.v.as_deref());
    let gone = gone_union(v("presetsGone"), st.get("presetsGone").as_deref());
    let mut changed = false;
    for &k in LISTS {
        // again if the mixer saved between the read and the write: its save must not be written over
        loop {
            let r = remote.get(k);
            let rv = v(k).filter(|s| !s.is_empty());
            let (more_key, base_key) = (format!("{k}:more"), format!("{k}:base"));
            let (local, more) = (st.get(k), st.get(&more_key));
            if !scope.synced(k) || (rv.is_none() && local.is_none() && more.is_none()) {
                break;
            }
            let (value, over) = if k == "presetsGone" {
                let kept = &gone[..gone.len().min(GONE_MAX)];
                (serde_json::to_string(kept).unwrap_or_default(), None)
            } else {
                let base = st.get(&base_key);
                list_union(
                    rv,
                    local.as_deref(),
                    more.as_deref(),
                    base.as_deref(),
                    k == "scenes",
                    &gone,
                )
            };
            if st.get(k) != local || st.get(&more_key) != more {
                continue;
            }
            if local.as_deref() != Some(value.as_str()) {
                st.set(k, &value);
                changed = true;
            }
            match over {
                Some(o) => st.set(&more_key, &o),
                None => st.remove(&more_key),
            }
            if k != "presetsGone"
                && let Some(rv) = rv
            {
                st.set(&base_key, rv);
            }
            let held = if k == "presetsGone" {
                let sorted = |s: &str| {
                    let mut ids = gone_from(Some(s));
                    ids.sort();
                    ids
                };
                rv.is_some_and(|rv| sorted(rv) == sorted(&value))
            } else {
                same_list(&value, rv)
            };
            // past the account's own time, so a slower clock here still counts as newer
            if !held && already_sent(stamps, k, &value, r) {
                break;
            }
            let s = match r {
                Some(e) if held => stamp(e.t.0, Some(&value), false),
                _ => stamp(now.max(r.map_or(0, |e| e.t.0 + 1)), Some(&value), true),
            };
            stamps.insert(k.to_owned(), s);
            break;
        }
    }
    changed
}

/// A synced key's `[changed (ms), fingerprint of its value, waiting to go up]` (`localStorage.accountSync`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Stamp {
    pub t: u64,
    pub hash: Option<String>,
    pub up: bool,
}

pub(crate) type Stamps = BTreeMap<String, Stamp>;

/// The stamps as stored: `{key: [t, hash|null]}` or `[t, hash, true]`.
pub(crate) fn stamps_of(s: Option<&str>) -> Stamps {
    let raw: BTreeMap<String, Vec<serde_json::Value>> =
        s.and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
    raw.into_iter()
        .filter_map(|(k, a)| {
            let t = a.first()?.as_f64()?;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let t = t.max(0.0) as u64;
            let hash = a.get(1).and_then(|h| h.as_str()).map(str::to_owned);
            let up = a.get(2).and_then(serde_json::Value::as_bool) == Some(true);
            Some((k, Stamp { t, hash, up }))
        })
        .collect()
}

pub(crate) fn stamps_text(s: &Stamps) -> String {
    let raw: BTreeMap<&String, serde_json::Value> = s
        .iter()
        .map(|(k, st)| {
            let mut a = vec![
                serde_json::Value::from(st.t),
                serde_json::to_value(&st.hash).unwrap_or_default(),
            ];
            if st.up {
                a.push(true.into());
            }
            (k, a.into())
        })
        .collect();
    serde_json::to_string(&raw).unwrap_or_else(|_| "{}".into())
}

/// The account's doc as the server sends it: each key's value and time.
pub(crate) type Doc = BTreeMap<String, SettingEntry>;

/// What this device syncs: the keys it keeps to itself (`syncSkip`) and whether it has the sync key.
pub(crate) struct Scope {
    pub skip: Vec<String>,
    pub keyless: bool,
}

impl Scope {
    pub(crate) fn of(st: &impl Storage) -> Self {
        Self {
            skip: st
                .get("syncSkip")
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default(),
            keyless: st.get("accountKey").is_none(),
        }
    }

    /// `synced`: roomsGone only where rooms sync; a secret never without the key here.
    pub(crate) fn synced(&self, k: &str) -> bool {
        if k == "roomsGone" {
            return self.synced("rooms");
        }
        is_synced(k) && !self.skip.iter().any(|s| s == k) && !(seal::is_secret(k) && self.keyless)
    }
}

/// The account's doc into the device's settings (`applySettings`): a newer value wins and a removal removes. `first`:
/// this device's first sign-in, so the account's values win, nothing is removed here, an admin key here stays (only here),
/// and this device's other keys go up. True when anything here changed; `None`, with the stamps as they were, when
/// something here couldn't be read or written meanwhile.
pub(crate) fn apply(st: &impl Storage, stamps: &mut Stamps, remote: &Doc, first: bool, now: u64) -> Option<bool> {
    let was = stamps.clone();
    let scope = Scope::of(st);
    let mut changed = false;
    // a value that couldn't be written here: this device's own stays, not counted as a change, and the next launch tries
    let mut put = |stamps: &mut Stamps, k: &str, v: Option<&str>, t: u64| {
        let had = st.get(k);
        // the account's jam key replaces this install's: the old one is kept (≤ 2, never synced), so what it made stays ours
        if let (true, Some(v), Some(old)) = (k == "ownerKey", v, st.get("ownerKey"))
            && old != v
        {
            let was: Vec<String> = st
                .get("ownerKeysOld")
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default();
            let mut keep = vec![old.clone()];
            keep.extend(was.into_iter().filter(|x| *x != old && x != v));
            keep.truncate(2);
            st.set("ownerKeysOld", &serde_json::to_string(&keep).unwrap_or_default());
        }
        match v {
            None if had.is_some() => {
                st.remove(k);
                changed = true;
            }
            Some(v) if had.as_deref() != Some(v) => {
                st.set(k, v);
                changed = true;
            }
            _ => {}
        }
        let here = st.get(k);
        let failed = here == had && here.as_deref() != v;
        let s = if failed {
            stamp(stamps.get(k).map_or(0, |s| s.t), here.as_deref(), false)
        } else {
            stamp(t, v, false)
        };
        stamps.insert(k.to_owned(), s);
    };
    for (k, e) in remote {
        if !scope.synced(k) || UNITED.contains(&k.as_str()) {
            continue;
        }
        let v = e.v.as_deref();
        if first {
            let Some(v) = v else { continue };
            // two keys, and only the room knows which still works: each side keeps its own
            if k.starts_with("adminKey:")
                && let Some(here) = st.get(k)
            {
                stamps.insert(k.clone(), stamp(e.t.0, Some(&here), false));
                continue;
            }
            put(stamps, k, Some(v), e.t.0);
        } else if e.t.0 > stamps.get(k).map_or(0, |s| s.t) {
            put(stamps, k, v, e.t.0);
        }
    }
    let lists = unite(st, stamps, remote, now);
    let rooms = unite_rooms(st, stamps, remote, first, now);
    if first {
        for k in st.keys() {
            if scope.synced(&k)
                && !stamps.contains_key(&k)
                && let Some(v) = st.get(&k)
            {
                stamps.insert(k, stamp(now, Some(&v), true));
            }
        }
    }
    if st.unsure() {
        *stamps = was;
        return None;
    }
    Some(changed || lists || rooms)
}

/// The account's forgotten rooms and saved rooms (opened) united into this device's, as the lists are (`unite`). True
/// when anything here changed. A room the account's list lacks with no forget was cut by today's app, which keeps 10: it
/// stays, and goes up again. One dropped here for the limit is told (`roomsCut`), but not one only the account had, unless
/// this is the `first` time they meet: today's app may send an old one back again and again.
pub(crate) fn unite_rooms(st: &impl Storage, stamps: &mut Stamps, remote: &Doc, first: bool, now: u64) -> bool {
    let scope = Scope::of(st);
    let v = |k: &str| remote.get(k).and_then(|e| e.v.as_deref());
    let rooms_gone = rooms_gone_union(v("roomsGone"), st.get("roomsGone").as_deref());
    let mut changed = false;
    for k in ["roomsGone", "rooms"] {
        // again if the app saved between the read and the write, as for the lists
        loop {
            let r = remote.get(k);
            let rv = r.and_then(|e| e.v.as_deref());
            let local = st.get(k);
            if !scope.synced(k) || (rv.is_none_or(str::is_empty) && local.is_none()) {
                break;
            }
            // none the account holds that this device can open: its own go up as a change (the scan)
            if k == "rooms" && rv.is_none_or(str::is_empty) {
                break;
            }
            let (value, mut cut) = match k {
                "roomsGone" => (rooms_gone.clone(), Vec::new()),
                _ => rooms_union(rv, local.as_deref(), &rooms_gone),
            };
            if st.get(k) != local {
                continue;
            }
            if local.as_deref() != Some(value.as_str()) {
                st.set(k, &value);
                changed = true;
            }
            if !cut.is_empty() && st.get(k).as_deref() == Some(value.as_str()) {
                let had: Vec<Dated> = items(local.as_deref()).iter().filter_map(|r| dated(r)).collect();
                cut.retain(|a| first || had.iter().any(|r| r.address == *a));
                if let Some(said) = rooms_cut(&cut) {
                    st.set("roomsCut", &said);
                }
            }
            let held = rv == Some(as_sent(k, value.clone()).0.as_str());
            if !held && already_sent(stamps, k, &value, r) {
                break;
            }
            let s = match r {
                Some(e) if held => stamp(e.t.0, Some(&value), false),
                _ => stamp(now.max(r.map_or(0, |e| e.t.0 + 1)), Some(&value), true),
            };
            stamps.insert(k.to_owned(), s);
            break;
        }
    }
    changed
}

fn stamp(t: u64, v: Option<&str>, up: bool) -> Stamp {
    Stamp {
        t,
        hash: v.map(sync_hash),
        up,
    }
}

/// At launch, before the first scan. Racks that aren't the ones last synced, with no save waiting (`racksSaving`), are an
/// older file's (a write that failed): the account's are taken again, never replaced. And a list the account had no room
/// for (`already_sent`) is tried once more.
pub(crate) fn relaunched(st: &impl Storage, stamps: &mut Stamps) {
    let saving = st.get("racksSaving").is_some_and(|s| !racks_settled(&s));
    if let (false, Some(v), Some(s)) = (saving, st.get("racks"), stamps.get_mut("racks"))
        && !s.up
        && s.hash.as_deref() != Some(sync_hash(&v).as_str())
    {
        *s = stamp(0, Some(&v), false);
    }
    for (_, s) in stamps.iter_mut().filter(|(k, _)| UNITED.contains(&k.as_str())) {
        s.hash = None;
    }
}

/// A `racksSaving` that says how a save ended.
pub(crate) fn racks_settled(said: &str) -> bool {
    matches!(said, "saved" | "lost" | "full")
}

/// What changed since the last scan, stamped `now` and marked to go up (`scanSettings`). True when any did. Nothing
/// does while something can't be read (`Storage::unsure`).
pub(crate) fn scan(st: &impl Storage, stamps: &mut Stamps, now: u64) -> bool {
    let was = stamps.clone();
    let changed = scan_all(st, stamps, now);
    if st.unsure() {
        *stamps = was;
        return false;
    }
    changed
}

fn scan_all(st: &impl Storage, stamps: &mut Stamps, now: u64) -> bool {
    let scope = Scope::of(st);
    let keys: BTreeSet<String> = st.keys().into_iter().chain(stamps.keys().cloned()).collect();
    let mut changed = false;
    for k in keys {
        if !scope.synced(&k) {
            continue;
        }
        let h = st.get(&k).as_deref().map(sync_hash);
        // a computer that lost its copy of a backup never removes the account's, and takes it again
        if h.is_none() && (never_removed(&k) || st.lost(&k)) {
            stamps.remove(&k);
            continue;
        }
        if stamps.get(&k).and_then(|s| s.hash.clone()) == h {
            continue;
        }
        // past the value it replaces, so a slow clock here still counts as newer
        let t = match stamps.get(&k) {
            Some(s) => now.max(s.t + 1),
            // made here because this device had none: the account's, if it has one, stays
            None if k == "ownerKey" => 1,
            None => now,
        };
        stamps.insert(k, Stamp { t, hash: h, up: true });
        changed = true;
    }
    changed
}

/// What waits to go up, the secrets sealed; without a key here they don't go (`waiting`). A value that isn't the one
/// stamped stays for the next scan: a list whose union couldn't be written here would replace the account's. True when
/// that held back a list.
pub(crate) fn waiting(st: &impl Storage, stamps: &Stamps) -> (BTreeMap<String, SettingEntry>, bool) {
    let key = st.get("accountKey");
    let mut set = BTreeMap::new();
    let mut held_back = false;
    for (k, s) in stamps.iter().filter(|(_, s)| s.up) {
        let secret = seal::is_secret(k);
        let v = st.get(k);
        if v.is_none() && (never_removed(k) || st.lost(k)) {
            continue;
        }
        if v.as_deref().map(sync_hash) != s.hash {
            held_back |= UNITED.contains(&k.as_str());
            continue;
        }
        let v = match k.as_str() {
            "scenes" | "stripPresets" => v.map(|v| as_kept(&v)),
            _ => v.map(|v| as_sent(k, v).0),
        };
        let v = match (&key, v, secret) {
            (Some(key), Some(v), true) => match seal::seal(key, k, &v) {
                Some(sealed) => Some(sealed),
                None => continue, // never sent in plain text
            },
            (None, _, true) => continue,
            (_, v, _) => v,
        };
        set.insert(k.clone(), SettingEntry { v, t: Ms(s.t) });
    }
    (set, held_back)
}

/// The doc with its secrets opened by this device's key; one it can't open (no key yet, another password's) is left out,
/// so the device keeps its own (`openSecrets`). Also the secrets the account still holds in plain text (an older app's),
/// sent up again sealed once applied.
pub(crate) fn open_secrets(key: Option<&str>, remote: &Doc) -> (Doc, Vec<String>) {
    let mut doc = remote.clone();
    let mut plain = Vec::new();
    for (k, e) in remote {
        let Some(v) = e.v.as_deref().filter(|_| seal::is_secret(k)) else {
            continue;
        };
        if !seal::is_envelope(k, v) {
            if key.is_some() {
                plain.push(k.clone());
            }
            continue;
        }
        match key.and_then(|key| seal::open(key, k, v)) {
            Some(v) => {
                doc.insert(
                    k.clone(),
                    SettingEntry {
                        v: Some(v),
                        t: e.t.clone(),
                    },
                );
            }
            None => {
                doc.remove(k);
            }
        }
    }
    (doc, plain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::MemStorage;

    #[test]
    fn fingerprints_match_todays_sync_hash() {
        // renderer/sync.ts syncHash in Node
        assert_eq!(sync_hash(r#"[{"address":"jam","password":"pw 🎸"}]"#), "mnmf8z12");
        assert_eq!(sync_hash(""), "ztntfp0");
    }

    #[test]
    fn what_syncs_and_what_stays_on_the_device() {
        for k in [
            "name",
            "theme",
            "accent",
            "pttKey",
            "people",
            "dnd",
            "saved",
            "notify:wss://x/room/a",
            "mute:x",
        ] {
            assert!(is_synced(k), "{k}");
        }
        for k in [
            "inputs",
            "mixer",
            "output",
            "camera",
            "speaker",
            "zoom",
            "jamOffset:x",
            "takes",
            "midi",
            "adminKey:",
        ] {
            assert!(!is_synced(k), "{k}");
        }
        assert!(!is_synced(&format!("adminKey:{}", "x".repeat(200))));
    }

    #[test]
    fn rooms_are_united_newer_save_wins_minus_forgotten_and_the_oldest_past_the_limit() {
        let remote = r#"[{"address":"a","password":"old","t":1},{"address":"b","password":"b","t":5}]"#;
        let local = r#"[{"address":"a","password":"new","t":3},{"address":"c","password":"c"}]"#;
        let gone = r#"[{"address":"b","t":6}]"#;
        assert_eq!(
            rooms_union(Some(remote), Some(local), gone).0,
            r#"[{"address":"a","password":"new","t":3},{"address":"c","password":"c"}]"#
        );
        // a forget older than the save keeps the room
        assert!(
            rooms_union(Some(remote), None, r#"[{"address":"b","t":4}]"#)
                .0
                .contains(r#""address":"b""#)
        );
        let many: Vec<String> = (0..ROOMS_MAX + 2)
            .map(|i| format!(r#"{{"address":"r{i}","t":{i}}}"#))
            .collect();
        let all = format!("[{}]", many.join(","));
        let (kept, cut) = rooms_union(Some(&all), None, "[]");
        let out: Vec<serde_json::Value> = serde_json::from_str(&kept).unwrap_or_default();
        assert_eq!(out.len(), ROOMS_MAX);
        assert_eq!(out[0]["address"], format!("r{}", ROOMS_MAX + 1));
        assert_eq!(cut, ["r1", "r0"]);
        assert_eq!(
            rooms_gone_union(
                Some(r#"[{"address":"a","t":2}]"#),
                Some(r#"[{"address":"a","t":1},{"address":"b","t":3}]"#)
            ),
            r#"[{"address":"b","t":3},{"address":"a","t":2}]"#
        );
    }

    const S1: &str = "11111111-1111-4111-8111-111111111111";
    const S2: &str = "22222222-2222-4222-8222-222222222222";
    const S3: &str = "33333333-3333-4333-8333-333333333333";

    fn scene(id: &str) -> String {
        format!(r#"{{"id":"{id}","name":"Scene","at":1,"inputs":[{{"gain":1}}]}}"#)
    }

    #[test]
    fn scenes_are_united_the_accounts_first_minus_deleted() {
        let remote = format!("[{},{}]", scene(S1), scene(S2));
        let local = format!("[{},{}]", scene(S3), scene(S1));
        let gone = gone_union(Some(&format!(r#"["{S2}"]"#)), None);
        assert_eq!(
            list_union(Some(&remote), Some(&local), None, None, true, &gone).0,
            format!("[{},{}]", scene(S1), scene(S3))
        );
    }

    fn doc(entries: &[(&str, Option<&str>, u64)]) -> Doc {
        entries
            .iter()
            .map(|(k, v, t)| {
                (
                    (*k).to_owned(),
                    SettingEntry {
                        v: v.map(str::to_owned),
                        t: Ms(*t),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn a_first_sign_in_takes_the_accounts_values_and_sends_this_devices_own() {
        let st = MemStorage::default();
        st.set("accountKey", "k");
        st.set("name", "here");
        st.set("theme", "dark");
        st.set("adminKey:wss://x/room/a", "mine");
        st.set("ownerKey", "install");
        st.set("inputs", "[device-only]");
        let mut stamps = Stamps::new();
        let remote = doc(&[
            ("name", Some("there"), 5),
            ("pttKey", None, 6),
            ("adminKey:wss://x/room/a", Some("theirs"), 5),
            ("ownerKey", Some("account"), 5),
        ]);
        assert_eq!(apply(&st, &mut stamps, &remote, true, 100), Some(true));
        assert_eq!(st.get("name").as_deref(), Some("there"));
        assert_eq!(
            st.get("adminKey:wss://x/room/a").as_deref(),
            Some("mine"),
            "an admin key here stays"
        );
        assert_eq!(st.get("ownerKey").as_deref(), Some("account"));
        assert_eq!(
            st.get("ownerKeysOld").as_deref(),
            Some(r#"["install"]"#),
            "what this install made stays its own"
        );
        assert!(stamps["theme"].up, "this device's own go up");
        assert!(
            !stamps["adminKey:wss://x/room/a"].up,
            "never over the account's, which may be the one that works"
        );
        assert!(!stamps["name"].up);
        assert!(!stamps.contains_key("inputs"));
    }

    #[test]
    fn later_only_a_newer_value_wins_and_a_removal_removes() {
        let st = MemStorage::default();
        st.set("accountKey", "k");
        st.set("name", "here");
        st.set("theme", "dark");
        let mut stamps = Stamps::new();
        stamps.insert("name".into(), stamp(10, Some("here"), false));
        stamps.insert("theme".into(), stamp(10, Some("dark"), false));
        let remote = doc(&[("name", Some("older"), 5), ("theme", None, 20)]);
        assert_eq!(apply(&st, &mut stamps, &remote, false, 100), Some(true));
        assert_eq!(st.get("name").as_deref(), Some("here"));
        assert_eq!(st.get("theme"), None);
    }

    #[test]
    fn a_jam_key_made_while_the_accounts_was_out_of_reach_gives_way_to_it() {
        let st = MemStorage::default();
        st.set("accountKey", &seal::sync_key("pw", "c2FsdA"));
        let mut stamps = Stamps::new();
        st.set("ownerKey", "made-here");
        assert!(scan(&st, &mut stamps, 100));
        assert!(stamps["ownerKey"].up, "it goes up, for an account with none");
        assert_eq!(
            apply(&st, &mut stamps, &doc(&[("ownerKey", Some("account"), 5)]), false, 200),
            Some(true)
        );
        assert_eq!(st.get("ownerKey").as_deref(), Some("account"));
        assert_eq!(st.get("ownerKeysOld").as_deref(), Some(r#"["made-here"]"#));
    }

    #[test]
    fn a_scan_stamps_changes_and_waiting_seals_secrets_or_holds_them_back() {
        let st = MemStorage::default();
        st.set("name", "me");
        st.set("rooms", r#"[{"address":"a","password":"pw"}]"#);
        st.set("mixer", "{}");
        let mut stamps = Stamps::new();
        // keyless (signed in with Discord): the rooms never go up, not even in plain text
        assert!(scan(&st, &mut stamps, 7));
        assert!(stamps.contains_key("name") && !stamps.contains_key("rooms") && !stamps.contains_key("mixer"));
        assert!(!scan(&st, &mut stamps, 8), "nothing new");
        let key = seal::sync_key("pw pw pw pw", "salt");
        st.set("accountKey", &key);
        assert!(scan(&st, &mut stamps, 9));
        let (set, _) = waiting(&st, &stamps);
        let rooms = set["rooms"].v.as_deref().unwrap_or_default();
        assert!(seal::sealed_of(rooms).is_some(), "only ciphertext goes up");
        assert_eq!(seal::open(&key, "rooms", rooms), st.get("rooms"));
        assert_eq!(set["name"].v.as_deref(), Some("me"));
        assert_eq!(stamps_of(Some(&stamps_text(&stamps))), stamps);
    }

    #[test]
    fn the_racks_go_up_sealed_and_a_lost_copy_never_removes_the_accounts() {
        let st = MemStorage::default();
        st.set("accountKey", &seal::sync_key("pw pw pw pw", "salt"));
        st.set("racks", "{}");
        let mut stamps = Stamps::new();
        assert!(scan(&st, &mut stamps, 7));
        let (sent, _) = waiting(&st, &stamps);
        assert!(seal::sealed_of(sent["racks"].v.as_deref().unwrap_or_default()).is_some());
        st.remove("racks");
        scan(&st, &mut stamps, 8);
        assert!(!stamps.contains_key("racks") && !waiting(&st, &stamps).0.contains_key("racks"));
    }

    #[test]
    fn secrets_open_with_this_key_another_is_left_out_plain_ones_go_up_again() {
        let key = seal::sync_key("pw pw pw pw", "salt");
        let other = seal::sync_key("not the same", "salt");
        let remote = doc(&[
            ("rooms", seal::seal(&key, "rooms", "[]").as_deref(), 1),
            ("ownerKey", seal::seal(&other, "ownerKey", "x").as_deref(), 1),
            ("adminKey:a", Some("plain"), 1),
            ("name", Some("n"), 1),
        ]);
        let (doc, plain) = open_secrets(Some(&key), &remote);
        assert_eq!(doc["rooms"].v.as_deref(), Some("[]"));
        assert!(!doc.contains_key("ownerKey"));
        assert_eq!(plain, vec!["adminKey:a".to_owned()]);
        let (keyless, plain) = open_secrets(None, &remote);
        assert!(!keyless.contains_key("rooms") && plain.is_empty());
    }

    /// The mixer saves on its own thread: one that lands while the account unites must not be written over.
    #[test]
    fn a_scene_saved_while_uniting_is_kept() {
        #[derive(Clone)]
        struct Saving(MemStorage, std::sync::Arc<std::sync::atomic::AtomicBool>);
        impl crate::Storage for Saving {
            fn get(&self, key: &str) -> Option<String> {
                let was = self.0.get(key);
                if key == "scenes" && !self.1.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    let id = "22222222-2222-4222-8222-222222222222";
                    let new = format!(r#"[{{"id":"{id}","name":"Just saved","inputs":[{{}}]}}]"#);
                    self.0.set(key, &new);
                }
                was
            }
            fn set(&self, key: &str, value: &str) {
                self.0.set(key, value);
            }
            fn remove(&self, key: &str) {
                self.0.remove(key);
            }
            fn keys(&self) -> Vec<String> {
                self.0.keys()
            }
        }
        let st = Saving(MemStorage::default(), std::sync::Arc::default());
        let id = "11111111-1111-4111-8111-111111111111";
        let theirs = format!(r#"[{{"id":"{id}","name":"Theirs","inputs":[{{}}]}}]"#);
        let doc = Doc::from([(
            "scenes".to_owned(),
            SettingEntry {
                v: Some(theirs),
                t: Ms(5),
            },
        )]);
        unite(&st, &mut Stamps::new(), &doc, 10);
        let now = st.0.get("scenes").unwrap();
        assert!(now.contains("Just saved") && now.contains("Theirs"), "{now}");
    }
}
