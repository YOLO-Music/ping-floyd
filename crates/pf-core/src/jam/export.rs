//! The jam room's Export and drag out (#1007), today's `renderer/jam-export.ts` and `desktop/export-file.ts` ported:
//! the song mixed offline as it plays (`playable`, mute and your solo; a stem is one track at its gain and pan), Song
//! or Cycle, WAV 24/16 or MP3, Normalize to −1 dBFS, the clipped warning, and a region's own file. pf-files does the
//! mixing and encoding. The app decodes the cached files and runs this off the Store (heavy work: `spawn_blocking`).
// shortcut: the whole range is rendered in memory (~23 MB a stereo minute, as today); upgrade: render in windows.

use serde_json::{Value, json};

use super::js::{get, list, nan, num, or0, same, str_of, truthy};
use super::pass::{Played, playable};
use pf_files::{Depth, MixClip, MixTrack, RATE, clamp, dither, encode_mp3, flac_bytes_16, mixdown, wav_bytes};

pub use pf_files::MAX;

/// An Export's file format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Wav24,
    /// With TPDF dither.
    Wav16,
    /// CBR at 128, 192, 256 or 320 kbps.
    Mp3(u32),
    /// 16-bit with TPDF dither, for a bounce to a new track: a song twice as long fits what the room takes.
    Flac,
}

impl Format {
    /// The file's extension.
    pub fn ext(self) -> &'static str {
        match self {
            Format::Wav24 | Format::Wav16 => "wav",
            Format::Mp3(_) => "mp3",
            Format::Flac => "flac",
        }
    }
}

/// Why an Export doesn't happen, in the status line's words.
#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error("Nothing to export: no takes in that range.")]
    Nothing,
    #[error("Export is limited to 30 minutes: export the cycle instead.")]
    TooLong,
    /// A file the mix needs isn't in `audio` (not downloaded or not decoded).
    #[error("A take isn't loaded yet: open the song and try again.")]
    Missing(String),
    #[error("Export failed: {0}")]
    File(#[from] pf_files::Error),
}

/// One file of an Export.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    /// Its name, without the extension: the song's, or "<song> - <track>" for a stem.
    pub name: String,
    /// The track or group a stem plays (its id); `None`: the mixdown.
    pub only: Option<Value>,
    /// `only` is a track group: its tracks together, through its rack (#672).
    pub group: bool,
}

/// The song's name, or "Song".
fn song_name(song: &Value) -> &str {
    str_of(song, "name").filter(|s| !s.is_empty()).unwrap_or("Song")
}

/// A bar in samples (jam.ts `bar`).
fn bar(song: &Value) -> f64 {
    f64::from(RATE) * 60.0 / num(song, "bpm").unwrap_or(120.0) * num(song, "beats").unwrap_or(4.0)
}

/// Where the song ends (jam.ts `songEnd`): the last clip's end, in samples. Export's "Song" is 0 to here.
pub fn song_end(song: &Value) -> u64 {
    list(song, "tracks")
        .iter()
        .flat_map(|t| list(t, "clips"))
        .map(|c| nan(c, "start") + nan(c, "length"))
        .fold(0.0, f64::max)
        .round() as u64
}

/// Export's "Cycle" (jam.ts `loopRange`): loop bars `from` to `to` (1-based, a beat as a fraction) in samples.
pub fn cycle(song: &Value, from: f64, to: f64) -> (u64, u64) {
    let at = |b: f64| ((b - 1.0) * bar(song)).round().max(0.0) as u64;
    (at(from), at(to))
}

/// Pieces of `play` that sound in [from, to).
fn heard(play: &[Played], from: u64, to: u64) -> impl Iterator<Item = &Played> {
    play.iter()
        .filter(move |c| c.start < to as f64 && c.start + c.length > from as f64)
}

/// Whether `t` is one of the `live` tracks with a region in [from, to).
fn plays_live(t: &Value, live: &[Value], from: u64, to: u64) -> bool {
    let inside = |c: &Value| nan(c, "start") < to as f64 && nan(c, "start") + nan(c, "length") > from as f64;
    live.iter().any(|l| same(get(t, "id"), Some(l))) && list(t, "clips").iter().any(inside)
}

/// The files an Export of [from, to) makes, or why none: one mixdown, or a stem per track with audio there (mute and
/// solo aside) and a mix-down per group of those. `live`: the tracks (ids) whose instrument plays their notes here,
/// bounced or not.
pub fn jobs(song: &Value, stems: bool, from: u64, to: u64, live: &[Value]) -> Result<Vec<Job>, ExportError> {
    let play = playable(song, &[]);
    let filled: Vec<&Value> = list(song, "tracks")
        .iter()
        .zip(&play)
        .filter(|(t, p)| heard(p, from, to).next().is_some() || plays_live(t, live, from, to))
        .map(|(t, _)| t)
        .collect();
    if filled.is_empty() {
        return Err(ExportError::Nothing);
    }
    if to.saturating_sub(from) > MAX {
        return Err(ExportError::TooLong);
    }
    let name = song_name(song);
    let stem = |x: &Value, group| Job {
        name: format!("{name} - {}", str_of(x, "name").unwrap_or("")),
        only: get(x, "id").cloned(),
        group,
    };
    Ok(if stems {
        let groups = list(song, "groups").iter().filter(|g| {
            filled
                .iter()
                .any(|t| list(g, "tracks").iter().any(|id| same(get(t, "id"), Some(id))))
        });
        filled
            .iter()
            .map(|t| stem(t, false))
            .chain(groups.map(|g| stem(g, true)))
            .collect()
    } else {
        vec![Job {
            name: name.to_owned(),
            only: None,
            group: false,
        }]
    })
}

/// What a job mixes: per track that plays (an index into the song's tracks), its pieces in [from, to). The mixdown
/// plays as you hear it (mute, and your `solo`: track ids); a stem only its track.
pub fn parts(song: &Value, only: Option<&Value>, solo: &[Value], from: u64, to: u64) -> Vec<(usize, Vec<Played>)> {
    parts_dry(song, only, solo, (&[], &[]), from, to)
}

/// [`parts`] with the clips in `dry` (ids) flipped to Dry: their pieces say which dry take they play (`dry_take`).
/// A track in `live` (ids) is there with a region and no piece too.
pub fn parts_dry(
    song: &Value,
    only: Option<&Value>,
    solo: &[Value],
    (dry, live): (&[Value], &[Value]),
    from: u64,
    to: u64,
) -> Vec<(usize, Vec<Played>)> {
    let on = |t: &Value| match only {
        Some(id) => same(get(t, "id"), Some(id)),
        None => !truthy(get(t, "mute")) && (solo.is_empty() || solo.iter().any(|s| same(get(t, "id"), Some(s)))),
    };
    let play = playable(song, dry);
    list(song, "tracks")
        .iter()
        .zip(&play)
        .enumerate()
        .filter(|(_, (t, _))| on(t))
        .map(|(i, (t, p))| (i, t, heard(p, from, to).cloned().collect::<Vec<_>>()))
        .filter(|(_, t, p)| !p.is_empty() || plays_live(t, live, from, to))
        .map(|(i, _, p)| (i, p))
        .collect()
}

/// A sample position in the mixer's terms.
fn at(x: f64) -> u64 {
    x.round().max(0.0) as u64
}

/// [left, right] of [from, to) from `parts`, each piece's file from `audio` (decoded at 48 kHz, 1 or 2 channels).
pub fn render<'a>(
    song: &Value,
    parts: &[(usize, Vec<Played>)],
    from: u64,
    to: u64,
    audio: impl Fn(&Played) -> Option<&'a [Vec<f32>]>,
) -> Result<[Vec<f32>; 2], ExportError> {
    let tracks = list(song, "tracks");
    let mut mix = Vec::with_capacity(parts.len());
    for (i, pieces) in parts {
        let Some(t) = tracks.get(*i) else { continue };
        let mut clips = Vec::with_capacity(pieces.len());
        for p in pieces {
            // the end rounded, not the length: pieces split at a fraction still meet
            let (s, e) = (at(p.start), at(p.start + p.length));
            clips.push(MixClip {
                audio: audio(p).ok_or_else(|| ExportError::Missing(p.blob.clone()))?,
                start: s,
                in_: at(p.at),
                length: e.saturating_sub(s),
                gain: p.gain,
                fade_in: at(p.fade_in),
                fade_out: at(p.fade_out),
            });
        }
        mix.push(MixTrack {
            gain: num(t, "gain").unwrap_or(1.0),
            pan: or0(t, "pan"),
            stereo: truthy(get(t, "stereo")),
            clips,
        });
    }
    Ok(mixdown(&mix, from, to)?)
}

/// The highest |sample|.
pub fn peak(channels: &[Vec<f32>]) -> f32 {
    channels.iter().flatten().fold(0.0, |m, x| m.max(x.abs()))
}

/// Export's Normalize: scaled in place so the peak is at `db` dBFS; silence and near-silence (under −100 dBFS) stay
/// as they are, so no hiss is boosted to full scale.
pub fn normalize(channels: &mut [Vec<f32>], db: f64) {
    let p = peak(channels);
    if p > 1e-5 && p.is_finite() {
        let k = 10f64.powf(db / 20.0) / f64::from(p);
        for x in channels.iter_mut().flatten() {
            *x = (f64::from(*x) * k) as f32;
        }
    }
}

/// A rendered job as its file: normalized to −1 dBFS if asked, clamped to ±1, encoded. `true` with it: it clipped
/// (over 0 dBFS, not normalized: "Export clipped: turn tracks down"). `progress`: the MP3's encoding, 0..=1.
pub fn encode(
    mut channels: [Vec<f32>; 2],
    format: Format,
    norm: bool,
    progress: &mut dyn FnMut(f64),
) -> Result<(Vec<u8>, bool), ExportError> {
    let clipped = !norm && peak(&channels) > 1.0;
    if norm {
        normalize(&mut channels, -1.0);
    }
    clamp(&mut channels);
    let bytes = match format {
        Format::Wav24 => wav_bytes(&channels, Depth::Int24, RATE, &mut || 0.0)?,
        Format::Wav16 => wav_bytes(&channels, Depth::Int16, RATE, &mut dither())?,
        Format::Mp3(kbps) => encode_mp3(&channels, RATE, kbps, progress)?,
        Format::Flac => flac_bytes_16(&channels, RATE, &mut dither())?,
    };
    Ok((bytes, clipped))
}

/// A region that plays its whole file untouched (jam-export.ts `plainClip`, e.g. a dropped import): dragged out as a
/// copy of its cached file, in its own format. Any other is rendered as a WAV 24 ([`region`]); a MIDI region is not
/// plain (today it drags out as a .mid).
#[allow(clippy::float_cmp, reason = "today's exact `=== 1`: any other gain is an edit")]
pub fn plain_clip(c: &Value) -> bool {
    or0(c, "in") == 0.0
        && get(c, "end").is_none()
        && !truthy(get(c, "lanes"))
        && !truthy(get(c, "comp"))
        && num(c, "gain").unwrap_or(1.0) == 1.0
        && or0(c, "fadeIn") == 0.0
        && or0(c, "fadeOut") == 0.0
        && !truthy(get(c, "notes"))
}

/// A region dragged out: its file's name ("<song> - <track> - bar N"), a song of just it (its window, gain, fades
/// and comp, at unity and centre, stereo) and the range to [`render`] ([`parts`] of it, no `only` or solo).
pub fn region(song: &Value, track: &Value, clip: &Value) -> (String, Value, u64, u64) {
    let start = or0(clip, "start");
    let name = format!(
        "{} - {} - bar {}",
        song_name(song),
        str_of(track, "name").unwrap_or(""),
        (start / bar(song)).floor() as i64 + 1
    );
    let mut t = track.clone();
    if let Some(o) = t.as_object_mut() {
        o.extend([
            ("gain".into(), json!(1)),
            ("pan".into(), json!(0)),
            ("stereo".into(), json!(true)),
            ("mute".into(), json!(false)),
            ("clips".into(), json!([clip])),
        ]);
    }
    let one = json!({ "bpm": get(song, "bpm"), "beats": get(song, "beats"), "tracks": [t] });
    (name, one, at(start), at(start + or0(clip, "length")))
}

/// A file name from a song's or track's text (export-file.ts `safeName`): no `/ \ : * ? " < > |` or control
/// characters, no leading or trailing dots or spaces (Windows drops them), not a Windows device name, at most 80
/// characters; "Song" if nothing is left.
pub fn file_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if "/\\:*?\"<>|".contains(c) || c.is_control() && (c as u32) < 0x80 {
                '_'
            } else {
                c
            }
        })
        .scan(0, |n, c| {
            *n += c.len_utf16(); // today's 80 UTF-16 units: 40 emoji, not 80 (a name over 255 bytes)
            (*n <= 80).then_some(c)
        })
        .collect();
    let s = s.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let stem = s.split('.').next().unwrap_or("").trim_end().to_ascii_lowercase();
    let device = ["con", "prn", "aux", "nul", "conin$", "conout$"].contains(&stem.as_str())
        || (stem.starts_with("com") || stem.starts_with("lpt"))
            && matches!(&stem.chars().skip(3).collect::<Vec<_>>()[..], [c] if c.is_ascii_digit() || "¹²³".contains(*c));
    match (s.is_empty(), device) {
        (true, _) => "Song".into(),
        (false, true) => format!("_{s}"),
        (false, false) => s.into(),
    }
}

/// Writes `bytes` as `dir/<base>.<ext>`, never over a file: "<base> (2).<ext>" and so on. Its path.
#[cfg(not(target_arch = "wasm32"))]
pub fn write_new(dir: &std::path::Path, base: &str, ext: &str, bytes: &[u8]) -> std::io::Result<std::path::PathBuf> {
    use std::io::{ErrorKind, Write};
    for i in 1..1000 {
        let n = if i > 1 { format!(" ({i})") } else { String::new() };
        let file = dir.join(format!("{base}{n}.{ext}"));
        match std::fs::File::create_new(&file) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
            Ok(mut f) => {
                if let Err(e) = f.write_all(bytes).and_then(|()| f.sync_all()) {
                    let _ = std::fs::remove_file(&file); // ours, cut short (a full disk); create_new never opened another's
                    return Err(e);
                }
                return Ok(file);
            }
        }
    }
    Err(std::io::Error::new(
        ErrorKind::AlreadyExists,
        "Too many files with that name.",
    ))
}
