//! Scheduled jams.

use super::{Obj, now_ms, shown};
use crate::rules::{Who, my_key, plain_str, put_by_key, str_of};
use serde_json::{Value, json};

/// Scheduled jams.
const EVENTS_MAX: usize = 20;
const EVENTS_GOING: usize = 50;
const EVENTS_PAST_MS: f64 = 864e5;
const EVENTS_AHEAD_MS: f64 = 366.0 * 864e5;

pub fn events_now(events: Option<&Value>, now: u64) -> Vec<Value> {
    events
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|e| {
                    e.get("when")
                        .and_then(Value::as_f64)
                        .is_some_and(|w| w > now as f64 - EVENTS_PAST_MS)
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn own_event(e: &Value, me: &Who) -> bool {
    match e.get("byKey").and_then(Value::as_str) {
        Some(k) => my_key(Some(k), me),
        None => e.get("by").and_then(Value::as_str) == Some(&me.name),
    }
}

pub struct EventOpts<'a> {
    pub admin: bool,
    pub voices: &'a [String],
}
pub fn event_change(
    events: Option<&Value>,
    msg: &Value,
    me: &Who,
    o: &EventOpts<'_>,
    now: u64,
) -> Result<Vec<Value>, String> {
    let events = events_now(events, now);
    let d = str_of(msg.get("do"));
    if d == "add" {
        let raw = msg.get("title").and_then(Value::as_str).unwrap_or("");
        let title = plain_str(&raw.split_whitespace().collect::<Vec<_>>().join(" "), 80);
        let when = msg
            .get("when")
            .and_then(Value::as_f64)
            .map(f64::round)
            .unwrap_or(f64::NAN);
        if title.is_empty() {
            return Err("Give the jam a title.".into());
        }
        let nowf = now as f64;
        if !(when >= nowf - 60_000.0 && when <= nowf + EVENTS_AHEAD_MS) {
            return Err("Pick a time in the coming year.".into());
        }
        if events.len() >= EVENTS_MAX {
            return Err(format!("A room holds {EVENTS_MAX} scheduled jams: delete one first."));
        }
        let mut e = Obj::new();
        e.insert("id".into(), uuid::Uuid::new_v4().to_string()[..8].into());
        e.insert("title".into(), title.into());
        e.insert("when".into(), (when as i64).into());
        if let Some(v) = msg
            .get("voice")
            .and_then(Value::as_str)
            .filter(|v| o.voices.iter().any(|x| x == v))
        {
            e.insert("voice".into(), v.into());
        }
        e.insert("by".into(), me.name.clone().into());
        put_by_key(&mut e, me);
        e.insert("going".into(), json!([me.name]));
        let mut all = events;
        all.push(Value::Object(e));
        all.sort_by(|a, b| {
            a.get("when")
                .and_then(Value::as_f64)
                .partial_cmp(&b.get("when").and_then(Value::as_f64))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        return Ok(all);
    }
    let Some(i) = events
        .iter()
        .position(|x| x.get("id") == msg.get("id") && msg.get("id").is_some())
    else {
        return Err("That scheduled jam is gone.".into());
    };
    if d == "rsvp"
        && let Some(going) = msg.get("going").and_then(Value::as_bool)
    {
        let mut e = events[i].clone();
        let mut names: Vec<Value> = e.get("going").and_then(Value::as_array).cloned().unwrap_or_default();
        names.retain(|n| n.as_str() != Some(&me.name));
        if going && names.len() >= EVENTS_GOING {
            return Err(format!("{EVENTS_GOING} people are going already."));
        }
        if going {
            names.push(me.name.clone().into());
        }
        if let Some(eo) = e.as_object_mut() {
            eo.insert("going".into(), Value::Array(names));
        }
        let mut all = events;
        all[i] = e;
        return Ok(all);
    }
    if d == "edit" {
        if !(o.admin || own_event(&events[i], me)) {
            return Err("Only whoever made it, or an admin, can change it.".into());
        }
        let raw = msg.get("title").and_then(Value::as_str).unwrap_or("");
        let title = plain_str(&raw.split_whitespace().collect::<Vec<_>>().join(" "), 80);
        let when = msg
            .get("when")
            .and_then(Value::as_f64)
            .map(f64::round)
            .unwrap_or(f64::NAN);
        if title.is_empty() {
            return Err("Give the jam a title.".into());
        }
        let nowf = now as f64;
        let same = events[i].get("when").and_then(Value::as_f64) == Some(when);
        if !(same || when >= nowf - 60_000.0 && when <= nowf + EVENTS_AHEAD_MS) {
            return Err("Pick a time in the coming year.".into());
        }
        let mut e = events[i].clone();
        if let Some(eo) = e.as_object_mut() {
            eo.insert("title".into(), title.into());
            eo.insert("when".into(), (when as i64).into());
            match msg
                .get("voice")
                .and_then(Value::as_str)
                .filter(|v| o.voices.iter().any(|x| x == v))
            {
                Some(v) => eo.insert("voice".into(), v.into()),
                None => eo.remove("voice"),
            };
        }
        let mut all = events;
        all[i] = e;
        all.sort_by(|a, b| {
            a.get("when")
                .and_then(Value::as_f64)
                .partial_cmp(&b.get("when").and_then(Value::as_f64))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        return Ok(all);
    }
    if d == "delete" {
        if o.admin || own_event(&events[i], me) {
            let mut all = events;
            all.remove(i);
            return Ok(all);
        }
        return Err("Only whoever made it, or an admin, can delete it.".into());
    }
    Err("Unknown change to a scheduled jam.".into())
}

/// `eventsFor`: `(events without byKey, mine ids)`.
pub fn events_for(events: Option<&Value>, me: &Who) -> (Vec<Value>, Vec<Value>) {
    let now = events_now(events, now_ms());
    let mine = now
        .iter()
        .filter(|e| own_event(e, me))
        .filter_map(|e| e.get("id").cloned())
        .collect();
    (now.iter().map(shown).collect(), mine)
}
