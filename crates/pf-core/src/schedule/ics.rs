//! The .ics of a scheduled jam (RFC 5545): UTC times, text escaped, lines folded at 75 octets, CRLF between lines.

use super::JamEventVm;

/// How long the calendar entry lasts (today's 2 hours).
const LENGTH_MS: u64 = 2 * 3_600_000;

/// `yyyymmddThhmmssZ` of a time in ms since the epoch (Hinnant's days-to-civil: no time zone database needed).
fn utc(ms: u64) -> String {
    let secs = ms / 1000;
    let (days, rest) = ((secs / 86_400).cast_signed(), secs % 86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// TEXT: `\`, `;` and `,` escaped, a line break one space (no line of theirs can add a property).
fn text(s: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in s.chars() {
        if c == '\r' || c == '\n' {
            gap = true;
            continue;
        }
        if std::mem::take(&mut gap) {
            out.push(' ');
        }
        if matches!(c, '\\' | ';' | ',') {
            out.push('\\');
        }
        out.push(c);
    }
    if gap {
        out.push(' ');
    }
    out
}

/// A content line folded at 75 octets: the rest follows after CRLF and a space, never inside a character.
fn fold(line: &str, out: &mut String) {
    let mut used = 0;
    for c in line.chars() {
        let n = c.len_utf8();
        // a continuation line starts with the space that counts as an octet
        if used + n > 75 {
            out.push_str("\r\n ");
            used = 1;
        }
        out.push(c);
        used += n;
    }
    out.push_str("\r\n");
}

/// The calendar file for `e` in the room `room` (its name as the room shows it), made at `now`.
#[must_use]
pub fn ics(e: &JamEventVm, room: &str, now: u64) -> String {
    let place = format!(
        "Ping Floyd: {room}{}",
        e.voice.as_ref().map_or_else(String::new, |v| format!(", {v}"))
    );
    let lines = [
        "BEGIN:VCALENDAR".to_owned(),
        "VERSION:2.0".to_owned(),
        "PRODID:-//Ping Floyd//Scheduled jams//EN".to_owned(),
        "BEGIN:VEVENT".to_owned(),
        format!("UID:{}@ping-floyd", text(&e.id)),
        format!("DTSTAMP:{}", utc(now)),
        format!("DTSTART:{}", utc(e.when.0)),
        format!("DTEND:{}", utc(e.when.0 + LENGTH_MS)),
        format!("SUMMARY:{}", text(&e.title)),
        format!("LOCATION:{}", text(&place)),
        "BEGIN:VALARM".to_owned(),
        "ACTION:DISPLAY".to_owned(),
        "DESCRIPTION:Jam starts soon".to_owned(),
        "TRIGGER:-PT10M".to_owned(),
        "END:VALARM".to_owned(),
        "END:VEVENT".to_owned(),
        "END:VCALENDAR".to_owned(),
    ];
    let mut out = String::new();
    for l in &lines {
        fold(l, &mut out);
    }
    out
}

/// A file name for it: the title's letters, digits, spaces and dashes, else `jam`.
#[must_use]
pub fn file_name(title: &str) -> String {
    let t: String = title
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '_' | ' ' | '-'))
        .collect();
    format!("{}.ics", if t.trim().is_empty() { "jam" } else { t.trim() })
}

#[cfg(test)]
pub(super) fn utc_for_test(ms: u64) -> String {
    utc(ms)
}
