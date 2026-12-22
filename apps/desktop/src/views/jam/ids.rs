//! What the view holds by id follows when the core's guesses move (#1448): what an edit of ours makes has a guessed id
//! until the room answers, and a friend's take may get that number first.

use std::collections::{BTreeMap, BTreeSet};

use gpui::Context;
use pf_core::jam::state::{JamCmd, Renumber, SAVING, renumber};
use pf_core::jam::vm::JamVm;
use serde_json::{Value, json};

use super::model::Drag;
use super::track::Naming;
use super::{Ask, JamView};

/// A key: an id as JSON text, alone or after a name (a group's rack `group9`, its fold `song:9`).
fn key(k: &mut String, map: &Renumber) {
    let at = k.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    if (at == 0 || k[..at].ends_with(':') || &k[..at] == "group")
        && let Some(new) = k[at..].parse().ok().and_then(|id: u64| map.get(&id))
    {
        k.replace_range(at.., &new.to_string());
    }
}

fn keys(set: &mut BTreeSet<String>, map: &Renumber) {
    *set = (std::mem::take(set).into_iter())
        .map(|mut k| {
            key(&mut k, map);
            k
        })
        .collect();
}

/// A map's keys.
fn map_keys<V>(m: &mut BTreeMap<String, V>, map: &Renumber) {
    *m = (std::mem::take(m).into_iter())
        .map(|(mut k, v)| {
            key(&mut k, map);
            (k, v)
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

    /// Everything here that names something of the song by its id or place, but what only ever holds ids the room gave
    /// (the bounces, a rebounce, the takes under way: they wait for it).
    fn renumber(&mut self, map: &Renumber) {
        let sets = [&mut self.sel, &mut self.folders, &mut self.solo, &mut self.heads];
        for set in sets.into_iter().chain([
            &mut self.lcd.typing_for,
            &mut self.folded_groups,
            &mut self.unlinked_groups,
        ]) {
            keys(set, map);
        }
        map_keys(&mut self.roll.touched, map);
        map_keys(&mut self.rec.inputs, map);
        let one_key = (self.track.iter_mut())
            .chain(self.roll.open.as_mut().map(|o| &mut o.clip))
            .chain(self.mix.adding.as_mut().map(|a| &mut a.0))
            .chain(self.reorder.as_mut().map(|r| &mut r.0));
        one_key.for_each(|k| key(k, map));
        let ids = (self.mix.dry.iter_mut())
            .chain(self.rec.arms.iter_mut().filter_map(|a| a.1.as_mut()))
            .chain(self.rec.arm_next.iter_mut().flat_map(|n| &mut n.had))
            .chain(self.mix.window.iter_mut().flat_map(|w| &mut w.0))
            .chain(self.making.iter_mut().flat_map(super::new_region::Making::ids))
            .chain(self.group_lift.as_mut().map(|l| &mut l.id))
            .chain(self.mark_drag.as_mut().map(|d| &mut d.0))
            .chain(self.note_drag.as_mut().map(|d| &mut d.0))
            .chain(self.nt.open.as_mut().map(|o| &mut o.0));
        ids.for_each(|v| id(v, map));
        for (track, clip) in &mut self.copied {
            id(track, map);
            if let Some(c) = clip.get_mut("id") {
                id(c, map);
            }
        }
        match &mut self.ask {
            Some(Ask::Marker(op) | Ask::Note(op) | Ask::Track(op, _) | Ask::Lane(op, _)) => renumber(op, map),
            Some(Ask::Takes(ops)) => ops.iter_mut().for_each(|op| renumber(op, map)),
            _ => {}
        }
        if let Some((Naming::Track(v) | Naming::Group(v), _)) = &mut self.naming {
            id(v, map);
        }
        self.nt.renumber(map);
        // a flip that left just before named the old one: said again
        if !self.mix.dry_sent.is_empty() {
            self.mix.dry_sent.iter_mut().for_each(|v| id(v, map));
            self.send(JamCmd::Dry(self.mix.dry_sent.clone()));
        }
        // these hold places in the old song, or closures with its ids
        if matches!(
            self.drag,
            Some(Drag::Move { .. } | Drag::Trim { .. } | Drag::Fade { .. } | Drag::Swipe { .. })
        ) {
            self.drag = None;
        }
        (self.mark, self.lane, self.size_drag) = (None, None, None);
        self.menu = None;
        if !self.mix.new_track {
            self.plugin_pick = None;
        }
    }

    /// The new song shows. Nothing of ours unanswered: every id is the room's, so what waited for that goes.
    pub(super) fn settled(&mut self, cx: &mut Context<Self>) {
        if self.vm.open.as_ref().is_some_and(|o| o.pending == 0) {
            self.roll_bounces(cx);
            if self.rec.save_due {
                self.rec_save();
            }
        }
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

    /// The room hasn't given this id yet: its number may turn out a friend's.
    pub(super) fn is_guess(&self, id: &Value) -> bool {
        (self.vm.open.as_ref()).is_some_and(|o| o.pending > 0 && id.as_u64().is_none_or(|id| id >= o.next))
    }

    /// One of these ids is a guess, and says so: what takes a while, or goes to the room at once, waits.
    pub(super) fn id_waits<'a>(&mut self, ids: impl IntoIterator<Item = &'a Value>) -> bool {
        let waits = ids.into_iter().any(|id| self.is_guess(id));
        if waits {
            self.status = Some(SAVING.into());
        }
        waits
    }

    /// An edit of ours is unanswered, and says so: a render of the song waits, whatever it reads.
    pub(super) fn saving(&mut self) -> bool {
        let waits = self.vm.open.as_ref().is_some_and(|o| o.pending > 0);
        if waits {
            self.status = Some(SAVING.into());
        }
        waits
    }

    /// The element id of a control that is held (a fader, a knob): by what it sets, never its row, so a hold can't go
    /// on over a friend's track.
    pub(super) fn hold_id(&self, name: &str, id: impl std::fmt::Display) -> gpui::SharedString {
        format!("{name}-{id}-{}-{}", self.since, self.ids_seen).into()
    }

    /// A rebounce can't start now, and why.
    pub(super) fn no_rebounce_yet(&mut self) -> bool {
        if self.mix.rebouncing.is_some() {
            self.status = Some("A rebounce is under way: one at a time.".into());
            return true;
        }
        self.saving()
    }
}
