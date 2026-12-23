//! Room times in the computer's own zone, in today's words ("9:28 PM", "December 16, 2026").
use jiff::Timestamp;
use jiff::tz::TimeZone;
use pf_proto::Ms;

fn zoned(ts: &Ms) -> Option<jiff::ZonedDateTime> {
    let ms = i64::try_from(ts.0).ok()?;
    Some(
        Timestamp::from_millisecond(ms)
            .ok()?
            .to_zoned_datetime(TimeZone::system()),
    )
}

/// The local zone's offset from UTC now, in ms (the day lines' days).
// shortcut: one offset for the whole history, so a day line can sit an hour off across a DST change; per message if it matters.
pub(crate) fn offset_ms() -> i64 {
    i64::from(
        Timestamp::now()
            .to_zoned_datetime(TimeZone::system())
            .offset()
            .seconds(),
    ) * 1000
}

/// A message's time of day.
pub(crate) fn clock(ts: &Ms) -> String {
    zoned(ts).map_or_else(String::new, |z| z.strftime("%-I:%M %p").to_string())
}

/// A search hit's "Dec 23, 9:28 PM"; with `year`, a pin's "Dec 23, 2026, 9:28 PM".
pub(crate) fn dated(ts: &Ms, year: bool) -> String {
    let form = if year {
        "%b %-d, %Y, %-I:%M %p"
    } else {
        "%b %-d, %-I:%M %p"
    };
    zoned(ts).map_or_else(String::new, |z| z.strftime(form).to_string())
}

/// A date line.
pub(crate) fn long_date(ts: &Ms) -> String {
    zoned(ts).map_or_else(String::new, |z| z.strftime("%B %-d, %Y").to_string())
}

/// A message's full date and time (its time's tooltip, and the New bar for another day).
pub(crate) fn full(ts: &Ms) -> String {
    zoned(ts).map_or_else(String::new, |z| z.strftime("%A, %B %-d, %Y at %-I:%M %p").to_string())
}

/// Where a forwarded message was first said, to the second (`toLocaleString()`).
pub(crate) fn exact(ts: &Ms) -> String {
    zoned(ts).map_or_else(String::new, |z| z.strftime("%-m/%-d/%Y, %-I:%M:%S %p").to_string())
}

/// A date alone (`toLocaleDateString()`): a device's last use.
pub(crate) fn date(ts: &Ms) -> String {
    zoned(ts).map_or_else(String::new, |z| z.strftime("%-m/%-d/%Y").to_string())
}

/// A short date and time (a poll's closing).
pub(crate) fn short(ts: &Ms) -> String {
    zoned(ts).map_or_else(String::new, |z| z.strftime("%-m/%-d/%y, %-I:%M %p").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_without_padding() {
        let t = Ms(1_765_000_000_000);
        assert!(clock(&t).ends_with('M'), "{}", clock(&t));
        assert!(!clock(&t).starts_with('0'));
        assert!(long_date(&t).contains("2025"));
        assert!(dated(&t, true).contains("2025") && !dated(&t, false).contains("2025"));
        assert!(full(&t).contains(" at "));
        assert!(offset_ms().abs() <= 14 * 3_600_000);
    }
}
