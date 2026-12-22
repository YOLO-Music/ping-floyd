//! An upload's ticket and Drive session, kept in its outbox row: a retry, a relaunch or a room switch sends with them
//! again, so an upload whose answer was lost lands once (the room answers a used ticket's blob; Google says how much a
//! session has).

use serde_json::{Value, json};

use super::{JamState, ask, str_of};
use crate::jam::db::OutRow;

/// The ticket (and Drive session) `r` last went with; a row from before they were kept has none.
pub(super) fn of(r: &OutRow) -> Option<(String, Option<String>)> {
    let ticket = str_of(&r.payload, "ticket")?.to_owned();
    Some((ticket, str_of(&r.payload, "drive").map(str::to_owned)))
}

pub(super) fn forget(payload: &mut Value) {
    if let Some(p) = payload.as_object_mut() {
        p.remove("ticket");
        p.remove("drive");
    }
}

impl JamState {
    pub(super) fn keep_ticket(&mut self, out: i64, ticket: &str, drive: Option<&str>) {
        let Some(mut r) = self.row(out) else { return };
        forget(&mut r.payload);
        r.payload["ticket"] = json!(ticket);
        if let Some(d) = drive {
            r.payload["drive"] = json!(d);
        }
        self.keep_payload(&r);
    }

    pub(super) fn drop_ticket(&mut self, out: i64) {
        let Some(mut r) = self.row(out) else { return };
        forget(&mut r.payload);
        self.keep_payload(&r);
    }

    fn keep_payload(&mut self, r: &OutRow) {
        let d = self.db.0.as_ref().map(|d| d.set_out(r.id, &r.payload, r.next_at));
        self.db_ok(d);
    }

    /// An upload ended that isn't the one under way (we looked at another room, or reconnected, meanwhile). A direct
    /// one is in its room now. A Drive file still has to be confirmed there, so its row stays: the next try there asks
    /// Google, which says it has it all.
    pub(super) fn landed_meanwhile(&mut self, out: i64, result: Result<String, String>) {
        let direct = self
            .row(out)
            .and_then(|r| of(&r))
            .is_some_and(|(_, drive)| drive.is_none());
        if let (Ok(blob), true) = (result, direct) {
            self.landed(out, &blob);
        }
    }

    /// The user's Retry: due now.
    pub(in crate::jam::state) fn retry(&mut self, out: i64) {
        self.stuck.remove(&out);
        self.trying.remove(&out);
        if let Some(r) = self.row(out).filter(|r| ask::held(r).is_none()) {
            let d = self.db.0.as_ref().map(|d| d.retry_out(out, r.tries, 0));
            self.db_ok(d);
        }
    }
}
