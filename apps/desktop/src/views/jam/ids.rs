//! What the view holds by id follows when the core's guesses move (#1448): what an edit of ours makes has a guessed id
//! until the room answers, and a friend's take may get that number first.

use std::collections::BTreeSet;

use pf_core::jam::state::{JamCmd, Renumber, renumber};
use pf_core::jam::vm::JamVm;
use serde_json::{Value, json};

use super::{Ask, JamView};

/// A key: an id as JSON text (others, a group's, stay).
fn key(k: &mut String, map: &Renumber) {
    if let Some(new) = k.parse().ok().and_then(|id: u64| map.get(&id)) {
        *k = new.to_string();
    }
}

fn keys(set: &mut BTreeSet<String>, map: &Renumber) {
    *set = std::mem::take(set)
        .into_iter()
        .map(|mut k| {
            key(&mut k, map);
            k
        })
        .collect();
}

fn id(v: &mut Value, map: &Renumber) {
    if let Some(new) = v.as_u64().and_then(|id| map.get(&id)) {
        *v = json!(new);
    }
}

impl JamView {
    /// Before `v` shows: the moves this view hasn't seen.
    pub(super) fn follow_ids(&mut self, v: &JamVm) {
        for (n, map) in v.open.iter().flat_map(|o| &o.moves) {
            if *n > self.ids_seen {
                self.ids_seen = *n;
                self.renumber(map);
            }
        }
    }

    fn renumber(&mut self, map: &Renumber) {
        for set in [&mut self.sel, &mut self.folders, &mut self.solo, &mut self.heads] {
            keys(set, map);
        }
        self.track.iter_mut().for_each(|k| key(k, map));
        if let Some(o) = &mut self.roll.open {
            key(&mut o.clip, map);
        }
        self.roll.touched = std::mem::take(&mut self.roll.touched)
            .into_iter()
            .map(|(mut k, v)| {
                key(&mut k, map);
                (k, v)
            })
            .collect();
        self.mix
            .dry
            .iter_mut()
            .chain(&mut self.mix.dry_sent)
            .for_each(|v| id(v, map));
        for (track, clip) in &mut self.copied {
            id(track, map);
            if let Some(c) = clip.get_mut("id") {
                id(c, map);
            }
        }
        for j in &mut self.bounces.due {
            id(&mut j.track, map);
            id(&mut j.clip, map);
        }
        match &mut self.ask {
            Some(Ask::Marker(op) | Ask::Note(op) | Ask::Track(op, _) | Ask::Lane(op, _)) => renumber(op, map),
            Some(Ask::Takes(ops)) => ops.iter_mut().for_each(|op| renumber(op, map)),
            _ => {}
        }
        self.rec.arms.iter_mut().filter_map(|a| a.1.as_mut()).for_each(|t| id(t, map));
        if let super::notes::Mode::Reply(v) | super::notes::Mode::Edit(v) | super::notes::Mode::Rename(v) = &mut self.nt.mode {
            id(v, map);
        }
        self.drag = None;
        self.menu = None; // its items name the old ones
    }

    /// `c` with the last move this view saw, so the core reads its ids as this view meant them.
    pub(super) fn as_seen(&self, mut c: JamCmd) -> JamCmd {
        let ops = match &mut c {
            JamCmd::Op(op) => std::slice::from_mut(op),
            JamCmd::Ops(ops) => ops.as_mut_slice(),
            _ => return c,
        };
        if self
            .vm
            .open
            .as_ref()
            .is_some_and(|o| !o.moves.is_empty() || o.pending > 0)
        {
            for op in ops.iter_mut().filter_map(Value::as_object_mut) {
                op.insert("seen".into(), json!(self.ids_seen));
            }
        }
        c
    }

    /// Why a rebounce can't start now: one runs, or an edit of ours is unanswered, so the region's id may be a guess.
    pub(super) fn no_rebounce_yet(&self) -> Option<&'static str> {
        if self.mix.rebouncing.is_some() {
            return Some("A rebounce is under way: one at a time.");
        }
        (self.vm.open.as_ref())
            .is_some_and(|o| o.pending > 0)
            .then_some("Saving your last edit: try again in a moment.")
    }
}
