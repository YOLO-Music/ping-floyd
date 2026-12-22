//! The insert slots: a strip's plug-ins and amp.

use crate::platform::Storage;

use super::{EngineChange, Mixer, MixerCommand, SLOTS, Saved, Slot, SlotAt, Strip};

impl Mixer {
    /// Today's amp None (a hardware amp you already hear): strip `i`'s amp was taken out, so an instrument strip
    /// left with none turns its Hear off; a vocal's (a mic strip) keeps it.
    fn amp_none(&mut self, i: usize) -> Vec<EngineChange> {
        let Some(s) = self.strips.get(i).filter(|s| s.low_latency() && !s.vocal() && s.listen) else {
            return vec![];
        };
        if (s.slots.iter().flatten()).any(|x| self.is_amp(&x.saved.uid)) {
            return vec![];
        }
        self.strips[i].listen = false;
        vec![
            EngineChange::Mix {
                strip: i,
                mix: self.engine_mix(&self.strips[i]),
            },
            self.monitor_change(),
        ]
    }

    /// An amp: today's amp slot, or TONE3000's plug-in (by its name or maker, as its credit).
    pub(super) fn is_amp(&self, uid: &str) -> bool {
        let t3000 = |t: &str| t.to_ascii_uppercase().contains("TONE3000");
        uid == "amp" || (self.plugins.iter()).any(|p| p.uid == uid && (t3000(&p.name) || t3000(&p.vendor)))
    }

    /// The scanned plug-in's name; never its id.
    pub(super) fn plugin_name(&self, uid: &str) -> String {
        self.plugins.iter().find(|p| p.uid == uid).map_or_else(
            || {
                let saved = self.rack_names.get(uid).cloned();
                saved.unwrap_or_else(|| {
                    if self.scanned {
                        "Plug-in not found"
                    } else {
                        "Plug-in loading…"
                    }
                    .to_owned()
                })
            },
            |p| p.name.clone(),
        )
    }

    #[allow(clippy::too_many_lines)] // one arm per command
    pub(super) fn slot_command(&mut self, cmd: MixerCommand, st: &impl Storage) -> Vec<EngineChange> {
        use MixerCommand as C;
        let find = |m: &Self, at: SlotAt| m.slot_at(at.strip).filter(|_| at.slot < SLOTS);
        let out = match cmd {
            C::Place { at, uid } => {
                let Some(i) = find(self, at).filter(|i| !self.is_instrument(*i, at.slot)) else {
                    return vec![];
                };
                let slot = uid.map(|uid| Slot {
                    saved: Saved {
                        uid,
                        state: None,
                        bypass: false,
                    },
                    failed: None,
                    turns: 0,
                });
                let insert = slot.as_ref().map(|s| self.engine_slot(&s.saved));
                let emptied = slot.is_none();
                let old = std::mem::replace(&mut self.st(i).slots[at.slot], slot);
                self.save_rack(i, st);
                let mut out = vec![EngineChange::Place {
                    strip: i,
                    slot: at.slot,
                    insert,
                }];
                if emptied && old.is_some_and(|x| self.is_amp(&x.saved.uid)) {
                    out.extend(self.amp_none(i));
                }
                if self.strips.get(i).is_some_and(Strip::vocal) {
                    out.push(self.layout());
                }
                out
            }
            C::Bypass { at, on } => {
                let Some(i) = find(self, at) else { return vec![] };
                let Some(s) = &mut self.st(i).slots[at.slot] else {
                    return vec![];
                };
                s.saved.bypass = on;
                if !on {
                    s.failed = None; // turned back on: tried again (a plug-in kept off after crashing)
                }
                self.save_rack(i, st);
                vec![EngineChange::Bypass {
                    strip: i,
                    slot: at.slot,
                    on,
                }]
            }
            C::OpenEditor(at) => match find(self, at) {
                Some(i) if self.st(i).slots[at.slot].is_some() => vec![EngineChange::OpenEditor {
                    strip: i,
                    slot: at.slot,
                }],
                _ => vec![],
            },
            C::MoveInsert { from, to, copy } => {
                let (Some(a), Some(b)) = (find(self, from), find(self, to)) else {
                    return vec![];
                };
                let fixed = self.is_instrument(a, from.slot) || self.is_instrument(b, to.slot);
                if fixed || self.st(a).slots[from.slot].is_none() || (a == b && from.slot == to.slot) {
                    return vec![];
                }
                if copy {
                    let mut slot = self.st(a).slots[from.slot].clone();
                    if let Some(s) = &mut slot {
                        s.failed = None;
                    }
                    let insert = slot.as_ref().map(|s| self.engine_slot(&s.saved));
                    self.st(b).slots[to.slot] = slot;
                    self.save_rack(b, st);
                    let mut out = vec![EngineChange::Place {
                        strip: b,
                        slot: to.slot,
                        insert,
                    }];
                    // a Vocal's track follows its amp
                    if self.strips.get(b).is_some_and(Strip::vocal) {
                        out.push(self.layout());
                    }
                    return out;
                }
                let change = if a == b {
                    // a drag: the dragged one lands at `to`, the ones between shift over
                    let slots = &mut self.st(a).slots;
                    let mut order: Vec<usize> = (0..SLOTS).collect();
                    if from.slot < to.slot {
                        slots[from.slot..=to.slot].rotate_left(1);
                        order[from.slot..=to.slot].rotate_left(1);
                    } else {
                        slots[to.slot..=from.slot].rotate_right(1);
                        order[to.slot..=from.slot].rotate_right(1);
                    }
                    EngineChange::Reorder { strip: a, order }
                } else {
                    let taken = self.st(a).slots[from.slot].take();
                    self.st(a).slots[from.slot] = self.st(b).slots[to.slot].take();
                    self.st(b).slots[to.slot] = taken;
                    self.save_rack(b, st);
                    EngineChange::Move {
                        from: (a, from.slot),
                        to: (b, to.slot),
                    }
                };
                self.save_rack(a, st);
                let mut out = vec![change];
                if [a, b].iter().any(|i| self.strips.get(*i).is_some_and(Strip::vocal)) {
                    out.push(self.layout());
                }
                out
            }
            _ => vec![],
        };
        self.save_inputs(st); // a strip's first slot gives it a rack key
        out
    }

    /// Slots today's app saved, by the uid it gave a plug-in: they take Next's uid for it, and are saved so.
    pub(super) fn adopt(&mut self, st: &impl Storage) -> bool {
        let mut any = false;
        for i in 0..self.strips.len() {
            let mut moved = false;
            for s in self.strips[i].slots.iter_mut().flatten() {
                if self.plugins.iter().any(|p| p.uid == s.saved.uid) {
                    continue;
                }
                if let Some(p) = self.plugins.iter().find(|p| p.aliases.contains(&s.saved.uid)) {
                    s.saved.uid.clone_from(&p.uid);
                    moved = true;
                }
            }
            if moved {
                self.save_rack(i, st);
            }
            any |= moved;
        }
        any
    }

    /// Strip `i`'s plug-ins placed again, so each loads its saved state (the engine keeps a rack whose plug-ins
    /// match, with their running state).
    pub(super) fn reload(&self, i: usize) -> impl Iterator<Item = EngineChange> + '_ {
        (self.place(i).into_iter().flat_map(|s| s.slots.iter().enumerate())).filter_map(move |(k, s)| {
            Some(EngineChange::Place {
                strip: i,
                slot: k,
                insert: Some(self.engine_slot(&s.as_ref()?.saved)),
            })
        })
    }

    /// The strip at engine place `i`, which a lookup just found.
    #[allow(clippy::expect_used)] // places come from `slot_at`
    pub(super) fn st(&mut self, i: usize) -> &mut Strip {
        self.place_mut(i).expect("a strip found by its place")
    }
}
