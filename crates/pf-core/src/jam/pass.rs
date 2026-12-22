//! renderer/jam-pass.ts ported: what a song plays (`playable`, the engine's song load), takes' passes, comps and MIDI
//! timing. Pure, and checked against the TypeScript by `tests/jam_rules.rs` like the rules.

// A line-for-line port of JavaScript: its exact float compares, its short names and its long switch stay as they are, so
// the two read side by side (and the fixtures hold them equal).
#![allow(
    clippy::float_cmp,
    clippy::many_single_char_names,
    clippy::too_many_lines,
    clippy::cast_possible_wrap
)]

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::js::{get, list, nan, num, round, same, str_of, truthy};

/// The overlap at a comp's seams: 5 ms of linear crossfade.
pub const SEAM: f64 = 240.0;
/// The most pieces the engine loads for a song.
pub const PIECES: usize = 512;
/// The most pieces a comp has (rules.ts JAM.COMP).
pub const COMP: usize = 32;

/// A window of a file on the timeline (samples).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Pass {
    pub start: f64,
    #[serde(rename = "in")]
    pub at: f64,
    pub length: f64,
}

/// `[start, end)` on the timeline.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Span {
    pub start: f64,
    pub end: f64,
}

/// One piece the engine plays: a file's window, its gain and fades.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Played {
    pub blob: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ext: Option<String>,
    pub start: f64,
    #[serde(rename = "in")]
    pub at: f64,
    pub length: f64,
    pub gain: f64,
    pub fade_in: f64,
    pub fade_out: f64,
    /// The dry take this piece plays where this computer has it (Mix: Dry).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dry_take: Option<String>,
}

fn string(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_owned)
}

/// What a song plays, per track: plain pieces for the engine. A comp becomes a piece per segment, its seams overlapping
/// SEAM samples with crossfades that sum to 1; a MIDI region plays its bounce and its decay; at most PIECES in all.
/// `dry`: the ids of the clips flipped to Dry.
pub fn playable(song: &Value, dry: &[Value]) -> Vec<Vec<Played>> {
    let mut left = PIECES;
    list(song, "tracks")
        .iter()
        .map(|t| {
            list(t, "clips")
                .iter()
                .flat_map(|c| clip_pieces(c, dry))
                .collect::<Vec<_>>()
        })
        .map(|clips| {
            let kept: Vec<Played> = clips.into_iter().take(left).collect();
            left -= kept.len();
            kept
        })
        .collect()
}

/// A comp segment's window on the timeline and the pass it plays.
struct Seg<'a> {
    from: f64,
    to: f64,
    src: &'a Value,
}

fn clip_pieces(c: &Value, dry: &[Value]) -> Vec<Played> {
    if !truthy(get(c, "blob")) {
        return Vec::new();
    }
    let mut length = nan(c, "length");
    if truthy(get(c, "tail")) {
        let end = num(c, "end").unwrap_or(f64::INFINITY);
        length = (length + nan(c, "tail")).min(end - nan(c, "in")).max(1.0);
    }
    let is_dry = dry.iter().any(|d| same(Some(d), get(c, "id")));
    // a lane without a file of its own plays the clip's (and its dry copy)
    let dry_of = |f: &Value| -> Option<String> {
        if !is_dry {
            return None;
        }
        let own = if truthy(get(f, "blob")) { f } else { c };
        string(
            get(f, "dryTake")
                .filter(|v| !v.is_null())
                .or_else(|| get(own, "dry").and_then(|d| get(d, "key"))),
        )
        .filter(|s| !s.is_empty())
    };
    let gain = num(c, "gain").unwrap_or(1.0);
    let plain = |start: f64, at: f64, length: f64, fade_in: f64, fade_out: f64, f: &Value| -> Played {
        let fade_in = fade_in.min(length).max(0.0);
        Played {
            blob: string(get(f, "blob").filter(|v| !v.is_null()).or_else(|| get(c, "blob"))).unwrap_or_default(),
            ext: string(get(f, "ext").filter(|v| !v.is_null()).or_else(|| get(c, "ext"))),
            start,
            at,
            length,
            gain,
            fade_in,
            fade_out: fade_out.min(length - fade_in).max(0.0),
            dry_take: dry_of(f),
        }
    };
    let (start, cin) = (nan(c, "start"), nan(c, "in"));
    let lanes = get(c, "lanes").and_then(Value::as_array);
    let comp = match (get(c, "comp").and_then(Value::as_array), lanes) {
        (Some(comp), Some(_)) => comp.as_slice(),
        _ => &[],
    };
    let (fade_in, fade_out) = (num(c, "fadeIn").unwrap_or(0.0), num(c, "fadeOut").unwrap_or(0.0));
    if comp.is_empty() {
        return vec![plain(start, cin, length, fade_in, fade_out, c)];
    }
    let end = start + length;
    let segs: Vec<Seg> = comp
        .iter()
        .enumerate()
        .map(|(i, s)| Seg {
            from: start + nan(s, "from"),
            to: comp.get(i + 1).map_or(end, |n| start + nan(n, "from")),
            src: num(s, "lane")
                .filter(|k| *k >= 0.0 && k.fract() == 0.0)
                .and_then(|k| lanes.and_then(|l| l.get(k as usize)))
                .filter(|l| !l.is_null())
                .unwrap_or(c),
        })
        .collect();
    // the seam before segs[i], widened by half a seam into both neighbours, at most half the shorter one
    let half = |i: usize| {
        (SEAM
            .min(segs[i - 1].to - segs[i - 1].from)
            .min(segs[i].to - segs[i].from)
            / 2.0)
            .floor()
    };
    let mut out: Vec<(Played, bool, bool)> = Vec::new();
    for (i, s) in segs.iter().enumerate() {
        let (ss, sl, si) = (nan(s.src, "start"), nan(s.src, "length"), nan(s.src, "in"));
        let a = (if i > 0 { s.from - half(i) } else { s.from }).max(ss).max(start);
        let b = (if i + 1 < segs.len() { s.to + half(i + 1) } else { s.to })
            .min(ss + sl)
            .min(end);
        if b > a {
            out.push((
                plain(a, si + (a - ss), b - a, 0.0, 0.0, s.src),
                i == 0,
                i + 1 == segs.len(),
            ));
        }
    }
    for i in 1..out.len() {
        let n = out[i - 1].0.start + out[i - 1].0.length - out[i].0.start;
        if n > 0.0 {
            out[i - 1].0.fade_out = n;
            out[i].0.fade_in = n;
        }
    }
    if let Some((p, true, _)) = out.first_mut() {
        p.fade_in = p.fade_in.max(fade_in).min(p.length - p.fade_out);
    }
    if let Some((p, _, true)) = out.last_mut() {
        p.fade_out = p.fade_out.max(fade_out).min(p.length - p.fade_in);
    }
    out.into_iter()
        .map(|(mut p, _, _)| {
            p.fade_in = p.fade_in.min(p.length).max(0.0);
            p.fade_out = p.fade_out.min(p.length - p.fade_in).max(0.0);
            p
        })
        .collect()
}

/// A take's place from the engine's passes, each cut to `punch`: a loop take keeps every pass as a lane and plays the
/// last of the longest. `place` `None`: no passes (stopped during the count-in).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TakePlace {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<Pass>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lanes: Option<Vec<Pass>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lane: Option<usize>,
}

pub fn take_place(passes: &[Pass], punch: Option<Span>) -> TakePlace {
    let cut = |p: &Pass| match punch {
        None => *p,
        Some(u) => {
            let a = p.start.max(u.start);
            let b = (p.start + p.length).min(u.end);
            Pass {
                start: a,
                at: p.at + a - p.start,
                length: b - a,
            }
        }
    };
    let all: Vec<Pass> = passes.iter().map(cut).filter(|p| p.length > 0.0).collect();
    if all.len() < 2 {
        return TakePlace {
            place: all.first().copied(),
            ..TakePlace::default()
        };
    }
    let longest = all.iter().map(|p| p.length).fold(f64::NEG_INFINITY, f64::max);
    let lane = all.iter().rposition(|p| p.length == longest).unwrap_or(0);
    TakePlace {
        place: Some(all[lane]),
        lanes: Some(all),
        lane: Some(lane),
    }
}

/// Whether a punched take ends itself at the punch-out: not when the punch overlaps a running loop.
pub fn punch_ends(punch: Span, lp: Option<Span>) -> bool {
    lp.is_none_or(|l| punch.end <= l.start || punch.start >= l.end)
}

/// The passes of a take recorded here (a browser strip's): sample k recorded with the playhead at `at + k` (wrapping at
/// the loop), answering what was played `latency` earlier; the first `head` samples are the count-in.
pub fn passes_of(at: f64, recorded: f64, latency: f64, lp: Option<Span>, head: f64) -> Vec<Pass> {
    let looped = lp.filter(|l| l.end > l.start && at < l.end);
    let len = looped.map_or(0.0, |l| l.end - l.start);
    let start = at - latency;
    let mut passes: Vec<Pass> = Vec::new();
    let mut pass = |from: f64, s: f64, to: f64| {
        let (mut from, mut s, to) = (from + head, s, to + head);
        if from < 0.0 {
            s -= from;
            from = 0.0;
        }
        if to > from {
            passes.push(Pass {
                at: from,
                start: s,
                length: to - from,
            });
        }
    };
    let in0 = (looped.filter(|l| at >= l.start).map_or(0.0, |l| l.start) - start).max(0.0);
    let mut b = looped.map_or(recorded, |l| l.end - at + latency);
    pass(in0, start + in0, b.min(recorded));
    if let Some(l) = looped {
        while b < recorded {
            pass(b, l.start, (b + len).min(recorded));
            b += len;
        }
    }
    if passes.len() > 1 && passes.last().is_some_and(|p| p.length < 12000.0) {
        passes.pop();
    }
    passes
}

/// A file dropped `x` px into the lanes at `pps` px a second, as a sample (with snap: the nearest beat).
pub fn drop_start(x: f64, pps: f64, beat: f64, snap: bool) -> f64 {
    let at = (x / pps * 48000.0).max(0.0);
    round(if snap { round(at / beat) * beat } else { at })
}

/// A MIDI region's tick (PPQ 480) in samples at `bpm`.
pub fn tick_samples(bpm: f64, t: f64) -> f64 {
    round(t * 6000.0 / bpm)
}

/// The notes a MIDI region plays: those starting in its window, each cut at its end.
pub fn notes_heard(c: &Value, bpm: f64) -> Vec<f64> {
    let l = round(nan(c, "length") * bpm / 6000.0);
    let notes: Vec<f64> = list(c, "notes")
        .iter()
        .map(|x| x.as_f64().unwrap_or(f64::NAN))
        .collect();
    let mut o = Vec::new();
    for q in notes.as_chunks::<4>().0 {
        if q[0] >= 0.0 && q[0] < l {
            o.extend([q[0], q[1].min(l - q[0]), q[2], q[3]]);
        }
    }
    o
}

/// What the engine renders for a MIDI region: [on, length, key, velocity, …] in samples from its start.
pub fn render_notes(c: &Value, bpm: f64) -> Vec<f64> {
    notes_heard(c, bpm)
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|q| {
            let on = tick_samples(bpm, q[0]);
            [on, tick_samples(bpm, q[0] + q[1]) - on, q[2], q[3]]
        })
        .collect()
}

/// The MIDI regions a change made due for a bounce: new or changed since `was` (its `v`), and stale or never bounced.
pub fn bounce_due(was: Option<&Value>, song: Option<&Value>) -> Vec<Value> {
    let (Some(was), Some(song)) = (was, song) else {
        return Vec::new();
    };
    if !same(get(was, "id"), get(song, "id")) {
        return Vec::new();
    }
    let old: Vec<&Value> = list(was, "tracks").iter().flat_map(|t| list(t, "clips")).collect();
    list(song, "tracks")
        .iter()
        .flat_map(|t| list(t, "clips"))
        .filter(|c| {
            let v = old
                .iter()
                .rev()
                .find(|o| same(get(o, "id"), get(c, "id")))
                .and_then(|o| get(o, "v"));
            truthy(get(c, "notes")) && (truthy(get(c, "stale")) || !truthy(get(c, "blob"))) && !same(v, get(c, "v"))
        })
        .filter_map(|c| get(c, "id").cloned())
        .collect()
}

/// A MIDI region to bounce with the built-in synth or its track's plug-in: its notes in samples from its start, its sound, and where the
/// bounce goes (`JamCmd::Bounce`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BounceJob {
    pub track: Value,
    pub clip: Value,
    /// The region's version the bounce is of.
    pub v: f64,
    pub name: String,
    /// `keys`, `bass`, `pad`, `drums`, or `plugin`: only an app that has it can.
    pub kind: String,
    pub notes: Vec<f64>,
    /// The region's length in samples (the synth's tail rings past it).
    pub length: f64,
}

/// The bounces `me` owes after a change from `was` (`None`: the song just opened, so every unbounced or stale region
/// of `me`'s): its regions due (`bounce_due`) on instrument tracks.
pub fn bounce_jobs(was: Option<&Value>, song: &Value, me: &str) -> Vec<BounceJob> {
    let empty = json!({ "id": get(song, "id").cloned(), "tracks": [] });
    let due = bounce_due(Some(was.unwrap_or(&empty)), Some(song));
    jobs_where(song, |c| {
        str_of(c, "by") == Some(me) && due.iter().any(|d| same(Some(d), get(c, "id")))
    })
}

/// Bounce now and Retry: region `clip`'s bounce, whoever's it is.
pub fn bounce_job(song: &Value, clip: &Value) -> Option<BounceJob> {
    jobs_where(song, |c| same(get(c, "id"), Some(clip))).pop()
}

/// The jobs for the regions `keep` picks, on instrument tracks.
fn jobs_where(song: &Value, keep: impl Fn(&Value) -> bool) -> Vec<BounceJob> {
    let bpm = num(song, "bpm").unwrap_or(120.0);
    let mut jobs = Vec::new();
    for t in list(song, "tracks") {
        let Some(kind) = get(t, "sound").and_then(|s| str_of(s, "kind")) else {
            continue;
        };
        for c in list(t, "clips") {
            let v = nan(c, "v");
            // the room places a bounce by its region's version: a region without one can't take it
            if !v.is_finite() || !keep(c) {
                continue;
            }
            let notes = render_notes(c, bpm);
            // a region with nothing to play needs no file, unless an old one still plays what was there: then silence,
            // which no plug-in has to make
            let silent = notes.is_empty();
            if silent && !truthy(get(c, "blob")) {
                continue;
            }
            jobs.push(BounceJob {
                track: get(t, "id").cloned().unwrap_or(Value::Null),
                clip: get(c, "id").cloned().unwrap_or(Value::Null),
                v,
                name: str_of(t, "name").unwrap_or("MIDI").to_owned(),
                kind: if silent { "keys" } else { kind }.to_owned(),
                notes,
                length: nan(c, "length"),
            });
        }
    }
    jobs
}

/// A swipe made more than COMP pieces: the room would refuse it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooManyPieces;

/// A take folder's comp after a swipe over lane `k` from x0 to x1 (Quick Swipe Comping, as Logic's), its edges on `grid`:
/// `None` plays the take's own lane whole.
pub fn swipe_comp(c: &Value, k: usize, x0: f64, x1: f64, grid: f64) -> Result<Option<Value>, TooManyPieces> {
    let start = nan(c, "start");
    let len = nan(c, "length");
    let own = list(c, "comp");
    let kept = || {
        if own.is_empty() {
            None
        } else {
            Some(Value::Array(own.to_vec()))
        }
    };
    let Some(l) = get(c, "lanes").and_then(|l| l.get(k)).filter(|l| truthy(Some(l))) else {
        return Ok(kept());
    };
    let on = |x: f64| round(round(x / grid) * grid) - start;
    let base: Vec<Value> = if own.is_empty() {
        vec![json!({ "lane": get(c, "lane").filter(|v| !v.is_null()).cloned().unwrap_or(json!(0)), "from": 0 })]
    } else {
        own.to_vec()
    };
    let a = on(x0.min(x1)).max(0.0).max(nan(l, "start") - start);
    let b = on(x0.max(x1)).min(len).min(nan(l, "start") + nan(l, "length") - start);
    if b <= a || b.is_nan() || a.is_nan() {
        return Ok(kept());
    }
    let lane_at = |x: f64| {
        base.iter()
            .rev()
            .find(|s| nan(s, "from") <= x)
            .and_then(|s| get(s, "lane"))
            .cloned()
    };
    let mut all: Vec<Value> = base.iter().filter(|s| nan(s, "from") < a).cloned().collect();
    all.push(json!({ "lane": k, "from": super::js::n(a) }));
    if b < len {
        all.push(json!({ "lane": lane_at(b).unwrap_or(Value::Null), "from": super::js::n(b) }));
    }
    all.extend(base.iter().filter(|s| nan(s, "from") > b).cloned());
    let mut out: Vec<Value> = Vec::new();
    for s in all {
        if !out.last().is_some_and(|o| same(get(o, "lane"), get(&s, "lane"))) {
            out.push(s);
        }
    }
    if out.len() > COMP {
        return Err(TooManyPieces);
    }
    if out.len() == 1 && same(get(&out[0], "lane"), get(c, "lane")) {
        return Ok(None);
    }
    Ok(Some(Value::Array(out)))
}

/// The file under clip sample `u`, for drawing: its blob, file sample = u + off, recorded in [lo, hi).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Source {
    pub blob: Value,
    pub off: f64,
    pub lo: f64,
    pub hi: f64,
}

pub fn source_at(c: &Value, u: f64) -> Source {
    let lanes = get(c, "lanes").filter(|l| truthy(Some(l)));
    let s = match (get(c, "comp").and_then(Value::as_array), lanes) {
        (Some(comp), Some(_)) => comp.iter().rev().find(|x| nan(x, "from") <= u),
        _ => None,
    };
    let l = s
        .and_then(|s| num(s, "lane"))
        .filter(|k| *k >= 0.0 && k.fract() == 0.0)
        .and_then(|k| lanes.and_then(|l| l.get(k as usize)))
        .filter(|l| truthy(Some(l)));
    match l {
        Some(l) => Source {
            blob: get(l, "blob")
                .filter(|b| !b.is_null())
                .or_else(|| get(c, "blob"))
                .cloned()
                .unwrap_or(Value::Null),
            off: nan(l, "in") - nan(l, "start") + nan(c, "start"),
            lo: nan(l, "in"),
            hi: nan(l, "in") + nan(l, "length"),
        },
        None => Source {
            blob: get(c, "blob").cloned().unwrap_or(Value::Null),
            off: nan(c, "in"),
            lo: nan(c, "in"),
            hi: nan(c, "in") + nan(c, "length"),
        },
    }
}

/// A file a clip plays (downloads, the cache, waveforms, moves).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileRef {
    pub blob: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ext: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    pub start: f64,
    pub drive: bool,
}

/// A song's dry takes uploaded to the room (#476), each with its key. `files_of` leaves them out: they download only when
/// someone asks for one (Mix: Dry).
pub fn uploaded_dry(song: &Value) -> Vec<(String, FileRef)> {
    super::rules::clips_of(song).flat_map(dry_files).collect()
}

/// The uploaded dry takes clip `c` names (its own and its lanes'), each with its key.
pub fn dry_files(c: &Value) -> Vec<(String, FileRef)> {
    std::iter::once(c)
        .chain(list(c, "lanes"))
        .filter_map(|x| {
            let d = get(x, "dry")?;
            Some((
                str_of(d, "key")?.to_owned(),
                FileRef {
                    blob: str_of(d, "blob").filter(|b| !b.is_empty())?.to_owned(),
                    ext: string(get(d, "ext")),
                    by: string(get(d, "by")),
                    start: nan(x, "start"),
                    drive: truthy(get(d, "drive")),
                },
            ))
        })
        .collect()
}

/// Every file a clip plays, one per blob: its window's, and a take folder's retake lanes' own.
pub fn files_of(c: &Value) -> Vec<FileRef> {
    let mut out: Vec<FileRef> = Vec::new();
    for x in std::iter::once(c).chain(list(c, "lanes")) {
        let Some(blob) = str_of(x, "blob").filter(|b| !b.is_empty()) else {
            continue;
        };
        let f = FileRef {
            blob: blob.to_owned(),
            ext: string(get(x, "ext")),
            by: string(get(x, "by").filter(|v| !v.is_null()).or_else(|| get(c, "by"))),
            start: nan(x, "start"),
            drive: truthy(get(x, "drive")),
        };
        match out.iter_mut().find(|o| o.blob == f.blob) {
            Some(o) => *o = f,
            None => out.push(f),
        }
    }
    out
}
