//! Telling audio files by their first bytes.

#![allow(
    missing_docs,
    clippy::too_many_lines,
    clippy::float_cmp,
    clippy::similar_names,
    clippy::many_single_char_names,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::type_complexity,
    clippy::too_many_arguments,
    clippy::unnecessary_wraps,
    clippy::collapsible_if,
    clippy::collapsible_else_if,
    clippy::manual_clamp,
    clippy::cast_possible_wrap,
    clippy::option_option,
    clippy::chunks_exact_to_as_chunks,
    clippy::doc_markdown,
    clippy::map_unwrap_or,
    clippy::single_match_else
)]

use super::JAM_CHUNK;

// ---------- upload content checks

fn has_at(b: &[u8], at: usize, t: &str) -> bool {
    t.bytes()
        .enumerate()
        .all(|(i, c)| b.get(at.saturating_add(i)) == Some(&c))
}

/// An upload's first bytes match its extension (pf-host picks its decoder by extension). Lenient where real files vary.
/// `partial`: `b` is only the upload's start; `wide`: a file already in a room (the MP3 frame may come within its first MB).
pub fn audio_ok(ext: &str, b: &[u8], partial: bool, wide: bool) -> bool {
    if b.len() < 12 {
        return false;
    }
    match ext {
        "flac" => has_at(b, 0, "fLaC") || has_at(b, 0, "ID3"),
        "wav" => ["RIFF", "RF64", "BW64"].iter().any(|t| has_at(b, 0, t)) && has_at(b, 8, "WAVE"),
        "aif" | "aiff" => has_at(b, 0, "FORM") && (has_at(b, 8, "AIFF") || has_at(b, 8, "AIFC")),
        "ogg" => has_at(b, 0, "OggS"),
        "mp3" => mp3_ok(b, partial, wide),
        _ => false,
    }
}

/// A plausible MPEG audio frame header in the first 4 KB after any ID3v2 tag (skipped by its size).
fn mp3_ok(b: &[u8], partial: bool, wide: bool) -> bool {
    let g = |i: usize| usize::from(b.get(i).copied().unwrap_or(0));
    let mut at = 0usize;
    if has_at(b, 0, "ID3") {
        if g(3) < 2 || g(3) > 4 || [6, 7, 8, 9].iter().any(|&i| g(i) > 0x7f) {
            return false; // a tag's header: version 2.2-2.4, syncsafe size
        }
        at = 10 + if g(5) & 0x10 != 0 { 10 } else { 0 } + ((g(6) << 21) | (g(7) << 14) | (g(8) << 7) | g(9));
        if partial && at + 4 > b.len() {
            return true;
        }
    }
    let end = (at + if wide { JAM_CHUNK } else { 4096 }).min(b.len().saturating_sub(4));
    while at <= end {
        let (x, y) = (g(at + 1), g(at + 2));
        if g(at) == 0xff
            && (x & 0xe0) == 0xe0
            && (x & 0x18) != 0x08
            && (x & 0x06) != 0
            && (y >> 4) != 15
            && (y & 0x0c) != 0x0c
        {
            return true;
        }
        at += 1;
    }
    false
}
