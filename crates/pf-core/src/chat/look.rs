//! How a channel's history is laid out (`drawHistory`, `breaksBefore` and `byline` in today's chat.ts): the welcome row
//! at its top, a date line before each day's first message, a New line over the first one not seen, and a message
//! grouped under the byline above it when the same person wrote it within 5 minutes.
use pf_proto::Ms;

use crate::MessageVm;

/// Messages a join brings per channel (shared/rules.ts `SEND`): fewer means the whole channel is here.
pub const SEND: usize = 200;
/// A message within this long of the one above it, by the same person, has no byline of its own.
pub const GROUP_MS: u64 = 5 * 60_000;
const DAY_MS: i64 = 86_400_000;

/// One row of a channel's list, top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// "Welcome to #name!": the channel's top, only when its whole history is here.
    Start,
    /// A date line: the day of the message under it.
    Day(Ms),
    /// The New line over the first message not seen.
    New,
    /// `messages[index]`; `cont` when it sits under the byline of the one above.
    Message { index: usize, cont: bool },
}

/// The local day a time falls on, `offset_ms` being the local zone's offset from UTC.
#[must_use]
pub fn day_of(ts: &Ms, offset_ms: i64) -> i64 {
    #[allow(clippy::cast_possible_wrap)] // room times are far below i64::MAX
    (ts.0 as i64 + offset_ms).div_euclid(DAY_MS)
}

/// The rows for `messages` (oldest first). `since` is the read time when the channel was opened (`None`: no New line);
/// `offset_ms` the local zone's offset.
#[must_use]
pub fn rows(messages: &[MessageVm], since: Option<&Ms>, offset_ms: i64) -> Vec<Row> {
    let mut out = Vec::with_capacity(messages.len() + 8);
    if messages.len() < SEND {
        out.push(Row::Start);
    }
    let mut new_done = false;
    let mut prev: Option<&MessageVm> = None;
    for (index, m) in messages.iter().enumerate() {
        let mut broke = false;
        if prev.is_none_or(|p| day_of(&p.ts, offset_ms) != day_of(&m.ts, offset_ms)) {
            out.push(Row::Day(m.ts.clone()));
            broke = true;
        }
        if !new_done && since.is_some_and(|s| m.ts > *s) && !m.mine {
            new_done = true;
            out.push(Row::New);
            broke = true;
        }
        let cont = !broke
            && prev.is_some_and(|p| p.from == m.from && p.name == m.name && m.ts.0.saturating_sub(p.ts.0) < GROUP_MS);
        out.push(Row::Message { index, cont });
        prev = Some(m);
    }
    out
}

/// The New bar's line: "3 new messages since 9:28 PM" (the caller formats the time; `today` drops the date).
#[must_use]
pub fn new_since(count: usize, at: &str) -> String {
    format!("{count} new message{} since {at}", if count == 1 { "" } else { "s" })
}

/// The jump pill's words: what arrived below the view, else Jump to present.
#[must_use]
pub fn jump_text(below: usize) -> String {
    match below {
        0 => "Jump to present".into(),
        1 => "1 new message".into(),
        n => format!("{n} new messages"),
    }
}

/// How many messages are new since `since` (from others), and the first one's time: the New bar says them.
#[must_use]
pub fn unseen(messages: &[MessageVm], since: &Ms) -> (usize, Option<Ms>) {
    let mut it = messages.iter().filter(|m| m.ts > *since && !m.mine);
    let first = it.next().map(|m| m.ts.clone());
    (first.as_ref().map_or(0, |_| 1 + it.count()), first)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use pf_proto::MemberId;

    use super::*;
    use crate::Delivery;

    fn msg(from: u32, ts: u64) -> MessageVm {
        MessageVm {
            key: ts.to_string(),
            id: None,
            from: Some(MemberId(from)),
            name: format!("p{from}"),
            text: "hi".into(),
            ts: Ms(ts),
            mine: from == 1,
            edited: false,
            delivery: Delivery::Sent,
            pinned: false,
            reply: None,
            image: None,
            poll: None,
            reactions: Vec::new(),
            fwd: None,
            mentions_me: false,
            file: None,
            riff: None,
            system: false,
        }
    }

    const MIN: u64 = 60_000;
    const T: u64 = 1_765_000_000_000; // a fixed day, not midnight

    #[test]
    fn groups_the_same_person_within_five_minutes_and_breaks_on_lines() {
        let ms = [
            msg(2, T),
            msg(2, T + MIN),
            msg(2, T + 7 * MIN),
            msg(3, T + 8 * MIN),
            msg(3, T + 9 * MIN),
        ];
        let r = rows(&ms, None, 0);
        assert_eq!(
            r,
            [
                Row::Start,
                Row::Day(Ms(T)),
                Row::Message { index: 0, cont: false },
                Row::Message { index: 1, cont: true },
                Row::Message { index: 2, cont: false },
                Row::Message { index: 3, cont: false },
                Row::Message { index: 4, cont: true },
            ]
        );
        // the New line before 4 breaks its grouping
        let r = rows(&ms, Some(&Ms(T + 8 * MIN)), 0);
        assert_eq!(r[r.len() - 2], Row::New);
        assert_eq!(r[r.len() - 1], Row::Message { index: 4, cont: false });
    }

    #[test]
    fn a_new_day_gets_a_line_and_the_zone_decides_the_day() {
        let midnight = (T / 86_400_000 + 1) * 86_400_000;
        let ms = [msg(2, midnight - MIN), msg(2, midnight + MIN)];
        let days = |off| rows(&ms, None, off).iter().filter(|r| matches!(r, Row::Day(_))).count();
        assert_eq!(days(0), 2);
        assert_eq!(days(3_600_000), 1, "an hour east, both are past midnight");
    }

    #[test]
    fn new_skips_our_own_and_the_top_needs_the_whole_history() {
        let ms = [msg(2, T), msg(1, T + MIN), msg(3, T + 2 * MIN)];
        let r = rows(&ms, Some(&Ms(T)), 0);
        let new = r.iter().position(|x| *x == Row::New).unwrap();
        assert_eq!(r[new + 1], Row::Message { index: 2, cont: false });
        assert_eq!(unseen(&ms, &Ms(T)), (1, Some(Ms(T + 2 * MIN))));
        let full: Vec<_> = (0..SEND as u64).map(|i| msg(2, T + i)).collect();
        assert_ne!(rows(&full, None, 0)[0], Row::Start);
        assert_eq!(jump_text(0), "Jump to present");
        assert_eq!(jump_text(1), "1 new message");
        assert_eq!(new_since(2, "9:28 PM"), "2 new messages since 9:28 PM");
    }
}
