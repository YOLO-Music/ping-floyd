//! The strips and their insert slots: building a chain, carrying what's unchanged, and each change to a slot.

use super::{Host, Rack, Slot, state_of};
use crate::insert::Marked;
use crate::wire::{GateSpec, InsertSpec, LivePlugin, Request, SlotSpec, StripSpec};
use pf_audio::{Command, Edit, Graph, InputRoute, Insert, MAX_STRIPS, SLOTS, SlotOrder, SlotRef, Strip, StripIndex};

use std::sync::Arc;
use std::sync::atomic::Ordering::Release;

pub(super) fn at(strip: usize, slot: usize) -> SlotRef {
    SlotRef {
        strip: StripIndex(strip),
        slot,
    }
}

/// The same plug-ins in the same slots, bypassed alike: a strip that can keep running as it is. Saved states
/// don't count (the running plug-in's own is newer).
pub(super) fn same_rack(a: &StripSpec, b: &StripSpec) -> bool {
    (0..SLOTS).all(|k| {
        match (
            a.slots.get(k).and_then(Option::as_ref),
            b.slots.get(k).and_then(Option::as_ref),
        ) {
            (None, None) => true,
            (Some(x), Some(y)) => x.uid == y.uid && x.bypass == y.bypass && same_plugin(&x.insert, &y.insert),
            _ => false,
        }
    })
}

fn same_plugin(a: &InsertSpec, b: &InsertSpec) -> bool {
    match (a, b) {
        (
            InsertSpec::Vst3 {
                bundle,
                class,
                instrument,
                ..
            },
            InsertSpec::Vst3 {
                bundle: b2,
                class: c2,
                instrument: i2,
                ..
            },
        ) => (bundle, class, instrument) == (b2, c2, i2),
        (
            InsertSpec::Au {
                component_type,
                sub_type,
                manufacturer,
                ..
            },
            InsertSpec::Au {
                component_type: t2,
                sub_type: s2,
                manufacturer: m2,
                ..
            },
        ) => (component_type, sub_type, manufacturer) == (t2, s2, m2),
        _ => a == b,
    }
}

/// Which running strip each new one takes its plug-ins from: itself (by id) if its rack is unchanged, else one with
/// the same rack in the same place, else anywhere (a strip added above the others still keeps theirs).
fn carried_from(old: &[StripSpec], new: &[StripSpec]) -> Vec<Option<usize>> {
    let mut from = vec![None; new.len()];
    let mut taken = vec![false; old.len()];
    for pass in 0..3 {
        for (i, spec) in new.iter().enumerate() {
            if from[i].is_some() {
                continue;
            }
            let found = (0..old.len()).find(|&j| {
                let near = match pass {
                    0 => spec.id != 0 && old[j].id == spec.id,
                    1 => j == i,
                    _ => true,
                };
                near && !taken[j] && same_rack(&old[j], spec)
            });
            if let Some(j) = found {
                (from[i], taken[j]) = (Some(j), true);
            }
        }
    }
    from
}

impl Host {
    /// Builds every strip from its spec (a new device: nothing to carry).
    pub(super) fn build_all(&mut self) {
        let specs = std::mem::take(&mut self.strips);
        let carry = specs.iter().map(|_| None).collect();
        self.build(specs, carry, &[]);
    }

    /// The app's strips. A strip whose rack is unchanged takes over a running one's plug-ins (pf-audio's
    /// `carrying`): they keep running, state, editor and all, and nothing reloads. The rest are built.
    pub(super) fn set_strips(&mut self, new: Vec<StripSpec>) {
        if new.len() > MAX_STRIPS {
            return self.fail("strips", None, format!("more than {MAX_STRIPS} strips"));
        }
        if self.run.is_none() {
            self.jam.stems(new.iter().map(|s| s.input));
            self.strips = new;
            return;
        }
        let old_specs = std::mem::take(&mut self.strips);
        let mut old: Vec<Option<Rack>> = std::mem::take(&mut self.live).into_iter().map(Some).collect();
        let carry: Vec<Option<(usize, Rack)>> = carried_from(&old_specs, &new)
            .into_iter()
            .map(|j| j.and_then(|j| Some((j, old.get_mut(j)?.take()?))))
            .collect();
        // What isn't carried leaves the layout now (it runs until the swap, listed as on its way out).
        self.retired.extend(old.into_iter().flatten().flatten().flatten());
        let carried_specs: Vec<_> = carry
            .iter()
            .map(|c| c.as_ref().and_then(|(j, _)| old_specs.get(*j)).cloned())
            .collect();
        self.build(new, carry, &carried_specs);
    }

    /// Builds the graph: carried strips take their running racks (and the engine's own slot specs, with the
    /// states read since), the others load their plug-ins. Then swaps it in. The carried racks are listed in
    /// `last-plugins.json` before anything loads, so a crash meanwhile still names its plug-in.
    fn build(&mut self, specs: Vec<StripSpec>, carry: Vec<Option<(usize, Rack)>>, carried: &[Option<StripSpec>]) {
        self.live.clear();
        let old_gates = std::mem::take(&mut self.gates);
        self.strips.clear();
        let mut from = Vec::with_capacity(specs.len());
        let mut tell = Vec::new();
        for (i, (mut spec, carry)) in specs.into_iter().zip(carry).enumerate() {
            if let Some((j, rack)) = carry {
                if let Some(kept) = carried.get(i).and_then(Option::as_ref) {
                    // the running plug-ins' states are the engine's: the app hears of any it hadn't yet
                    for (k, (theirs, ours)) in spec.slots.iter().zip(&kept.slots).enumerate() {
                        if let (Some(theirs), Some(ours)) = (theirs, ours)
                            && let Some(state) = state_of(&ours.insert)
                            && state_of(&theirs.insert).as_ref() != Some(&state)
                        {
                            tell.push((i, k, ours.uid.clone(), state));
                        }
                    }
                    spec.slots.clone_from(&kept.slots);
                }
                self.live.push(rack);
                from.push(Some(j));
            } else {
                self.live.push([const { None }; SLOTS]);
                from.push(None);
            }
            self.strips.push(spec);
        }
        self.write_live(None);
        let carried_from = from.clone();
        let inputs = self.run.as_ref().map_or(0, |r| r.inputs);
        let mut strips = Vec::with_capacity(from.len());
        for (i, from) in from.into_iter().enumerate() {
            let spec = self.strips[i].clone();
            let route = match spec.input.to_route() {
                // a pair whose second input the device lacks (a one-input mic): the first on both sides
                InputRoute::Stereo(c) if c + 1 == inputs => InputRoute::Mono(c),
                route => route,
            };
            let mut strip = Strip::new(route, spec.mix.to_mix());
            if let Some(cut) = self.cuts.get(i) {
                strip = strip.with_cut(Arc::clone(cut));
            }
            if spec.instrument {
                strip = strip.on_instrument_track();
            }
            strip = spec.input.shape(strip);
            let mut kept = None;
            if let Some(gate) = spec.gate {
                // a carried strip keeps its gate's settings handle: the threshold stays live
                let params = from
                    .and_then(|j| old_gates.get(j).cloned().flatten())
                    .unwrap_or_default();
                params.threshold.set(gate.threshold_db.clamp(-100.0, 0.0));
                strip = strip
                    .with_gate(params.clone(), gate.on)
                    .with_denoise(gate.strong)
                    .with_auto_level(gate.auto_level);
                kept = Some(params);
            }
            self.gates.push(kept);
            if let Some(j) = from {
                strip = strip.carrying(StripIndex(j));
            } else {
                for (k, slot) in spec.slots.iter().take(SLOTS).enumerate() {
                    if let Some(slot) = slot.as_ref().filter(|s| !s.bypass)
                        && let Some((insert, built)) = self.make(i, k, slot)
                    {
                        strip = strip.with_insert(k, insert);
                        self.live[i][k] = Some(built);
                    }
                }
            }
            strips.push(strip);
        }
        // a Send, Mute or fader moved while plug-ins loaded: the new layout starts with it, never with an older mix
        self.newest_mixes();
        let strips = (strips.into_iter().zip(&self.strips))
            .map(|(strip, spec)| strip.with_mix(spec.mix.to_mix()))
            .collect();
        if let Some(graph) = Graph::try_new(strips) {
            let owners = crate::jam::owners(self.strips.iter().map(|s| (s.id, s.input)));
            self.send(Command::Graph(Box::new(graph.tagged(owners)))); // never past MAX_STRIPS: checked before anything loads
        }
        // the read-ahead follows the graph: the running layout keeps its own while this one loads
        self.jam.stems(self.strips.iter().map(|s| s.input));
        self.jam.remap(&carried_from);
        // after it: an instrument moved to another stem reads it once the song is mixed that way
        self.seat();
        self.write_live(None);
        for (strip, slot, uid, state) in tell {
            self.emit_state(strip, slot, uid, state);
        }
    }

    /// The mixes that wait their turn, up to the next layout's, into the strips' specs, and out of the queue.
    // shortcut: the layout running now keeps its faders and Hear until the plug-ins have loaded (Mute and Send off
    // don't wait: [`Mutes`]); load them off the main thread if that matters
    fn newest_mixes(&mut self) {
        while let Ok(message) = self.rx.try_recv() {
            self.deferred.push_back(message);
        }
        let mut next_layout = false;
        let strips = &mut self.strips;
        self.deferred.retain(|message| {
            next_layout |= matches!(message, Ok(Request::Strips { .. }));
            let Ok(Request::Mix { strip, mix }) = message else {
                return true;
            };
            if next_layout {
                return true;
            }
            if let Some(s) = strips.get_mut(*strip) {
                s.mix = *mix;
            }
            false
        });
    }

    pub(super) fn place(&mut self, strip: usize, slot: usize, insert: Option<SlotSpec>) {
        let Some(spec) = self.strips.get_mut(strip).filter(|_| slot < SLOTS) else {
            let uid = insert.map(|s| s.uid);
            return self.fail_insert(strip, slot, uid, "no such slot".into());
        };
        if spec.slots.len() <= slot {
            spec.slots.resize(slot + 1, None);
        }
        spec.slots[slot].clone_from(&insert);
        if self.run.is_none() {
            return;
        }
        self.unbuild(strip, slot);
        let made = insert.filter(|s| !s.bypass).and_then(|s| self.make(strip, slot, &s));
        let insert = made.map(|(insert, built)| {
            self.set_live(strip, slot, Some(built));
            insert
        });
        self.write_live(None);
        self.send(Command::Edit(Edit::Place {
            at: at(strip, slot),
            insert,
        }));
    }

    /// A strip's gate, live. One built without a gate gets one through a graph swap that carries every strip's
    /// plug-ins (nothing reloads).
    pub(super) fn gate(&mut self, strip: usize, gate: GateSpec) {
        let Some(spec) = self.strips.get_mut(strip) else {
            return self.fail("gate", None, "no such strip".into());
        };
        spec.gate = Some(gate);
        match self.gates.get(strip).and_then(Option::as_ref) {
            Some(params) => {
                params.threshold.set(gate.threshold_db.clamp(-100.0, 0.0));
                self.send(Command::Gate {
                    strip: StripIndex(strip),
                    on: gate.on,
                });
                self.send(Command::Noise {
                    strip: StripIndex(strip),
                    on: gate.strong,
                });
                self.send(Command::AutoLevel {
                    strip: StripIndex(strip),
                    on: gate.auto_level,
                });
            }
            None if self.run.is_some() => self.set_strips(self.strips.clone()),
            None => {}
        }
    }

    pub(super) fn built(&self, strip: usize, slot: usize) -> bool {
        self.live
            .get(strip)
            .is_some_and(|l| l.get(slot).is_some_and(Option::is_some))
    }

    pub(super) fn bypass(&mut self, strip: usize, slot: usize, on: bool) {
        let Some(spec) = self.strips.get_mut(strip).and_then(|s| s.slots.get_mut(slot)?.as_mut()) else {
            return;
        };
        spec.bypass = on;
        let spec = spec.clone();
        if self.built(strip, slot) {
            self.send(Command::Edit(Edit::Bypass {
                at: at(strip, slot),
                on,
            }));
        } else if !on && self.run.is_some() {
            // never loaded (it was bypassed from the start, e.g. by the crash marker): load it now
            if let Some((insert, built)) = self.make(strip, slot, &spec) {
                self.set_live(strip, slot, Some(built));
                self.write_live(None);
                self.send(Command::Edit(Edit::Place {
                    at: at(strip, slot),
                    insert: Some(insert),
                }));
            }
        }
    }

    pub(super) fn reorder(&mut self, strip: usize, order: &[usize]) {
        let parsed = <[usize; SLOTS]>::try_from(order)
            .ok()
            .and_then(|o| SlotOrder::try_new(o.map(|i| u8::try_from(i).unwrap_or(u8::MAX))))
            .filter(|_| strip < self.strips.len());
        let Some(slot_order) = parsed else {
            return self.fail("reorder", None, "an order names each of 0 to 14 once".into());
        };
        let spec = &mut self.strips[strip];
        spec.slots.resize(SLOTS.max(spec.slots.len()), None);
        let mut old: Vec<_> = spec.slots.drain(..SLOTS).collect();
        let rest = std::mem::take(&mut spec.slots);
        spec.slots = order.iter().map(|&i| old[i].take()).chain(rest).collect();
        if let Some(rack) = self.live.get_mut(strip) {
            let mut was = std::mem::replace(rack, [const { None }; SLOTS]);
            for (slot, &from) in rack.iter_mut().zip(order) {
                *slot = was[from].take();
            }
        }
        if self.run.is_some() {
            self.write_live(None);
            self.send(Command::Edit(Edit::Reorder {
                strip: StripIndex(strip),
                order: slot_order,
            }));
        }
    }

    pub(super) fn move_slots(&mut self, from: (usize, usize), to: (usize, usize)) {
        let ok = |(s, k): (usize, usize)| s < self.strips.len() && k < SLOTS;
        if !ok(from) || !ok(to) {
            return self.fail("move", Some(from), "no such slot".into());
        }
        for (s, _) in [from, to] {
            let slots = &mut self.strips[s].slots;
            slots.resize(SLOTS.max(slots.len()), None);
        }
        let a = self.strips[from.0].slots[from.1].take();
        let b = std::mem::replace(&mut self.strips[to.0].slots[to.1], a);
        self.strips[from.0].slots[from.1] = b;
        if self.run.is_some() {
            let a = self.live[from.0][from.1].take();
            let b = std::mem::replace(&mut self.live[to.0][to.1], a);
            self.live[from.0][from.1] = b;
            self.write_live(None);
            self.seat();
            self.send(Command::Edit(Edit::Move {
                from: at(from.0, from.1),
                to: at(to.0, to.1),
            }));
        }
    }

    pub(super) fn open_editor(&mut self, strip: usize, slot: usize) {
        let name = self
            .strips
            .get(strip)
            .and_then(|s| s.slots.get(slot)?.as_ref())
            .map(|s| s.name.clone());
        let hosted = self.live.get_mut(strip).and_then(|l| l.get_mut(slot)?.as_mut());
        let opened = match (hosted, name) {
            (Some(s), Some(name)) => s.instance.open_editor(&name),
            _ => Err("no plug-in in that slot".into()),
        };
        if let Err(reason) = opened {
            self.fail("editor", Some((strip, slot)), reason);
        }
    }

    /// The jam stem strip `i` reads.
    fn stem(&self, i: usize) -> Option<usize> {
        self.strips.get(i)?.input.jam_stem()
    }

    /// Every instrument reads the notes of its strip's stem.
    fn seat(&self) {
        for (i, rack) in self.live.iter().enumerate() {
            for seat in rack.iter().flatten().filter_map(|s| s.seat.as_ref()) {
                seat.sit(self.stem(i));
            }
        }
    }

    /// Loads a slot's plug-in and its first processor, marked for the crash marker; `None` (and a `Failed`
    /// event) if it can't. `last-plugins.json` names it before the load, so a crash in the load is its own.
    pub(super) fn make(&mut self, strip: usize, slot: usize, spec: &SlotSpec) -> Option<(Box<dyn Insert>, Slot)> {
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).unwrap_or(1);
        self.write_live(Some(LivePlugin {
            id,
            uid: spec.uid.clone(),
            name: spec.name.clone(),
            at: Some((strip, slot)),
        }));
        self.shared.loading.store(id, Release);
        let token = Arc::new(());
        let made = self.load(&spec.insert).and_then(|mut instance| {
            let mut seat = None;
            if spec.insert.is_instrument() {
                let stem = self.stem(strip).ok_or("an instrument plays only on a jam track")?;
                // shortcut: longer blocks play the song without stems (jam::player), so its notes too; none is known
                if self.run.as_ref().is_some_and(|r| r.block > crate::jam::STEM_FRAMES) {
                    return Err("this device's buffer is too long for an instrument: choose a smaller one".into());
                }
                seat = Some(self.jam.seat(stem));
            }
            if let Some(seat) = &seat {
                instance.plays(seat.clone())?;
            }
            Ok((instance.activate(Arc::clone(&token))?, instance, seat))
        });
        self.shared.unmark(&self.shared.loading);
        match made {
            Ok((inner, instance, seat)) => {
                let marked = Marked {
                    inner,
                    shared: Arc::clone(&self.shared),
                    id,
                };
                let built = Slot {
                    instance,
                    token,
                    id,
                    uid: spec.uid.clone(),
                    name: spec.name.clone(),
                    reactivate: false,
                    seat,
                };
                Some((Box::new(marked), built))
            }
            Err(reason) => {
                self.fail_insert(strip, slot, Some(spec.uid.clone()), reason);
                None
            }
        }
    }

    fn set_live(&mut self, strip: usize, slot: usize, built: Option<Slot>) {
        if let Some(s) = self.live.get_mut(strip).and_then(|l| l.get_mut(slot)) {
            *s = built;
        }
    }

    pub(super) fn unbuild(&mut self, strip: usize, slot: usize) {
        if let Some(built) = self
            .live
            .get_mut(strip)
            .and_then(|l| l.get_mut(slot))
            .and_then(Option::take)
        {
            self.retired.push(built);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{InputSpec, MixSpec};

    /// A strip that moved keeps its own plug-ins, not those of one with the same rack now where it was: their
    /// states differ (a group's rack goes before the tracks').
    #[test]
    fn a_strip_that_moved_takes_its_own_rack() {
        let strip = |id| StripSpec {
            id,
            input: InputSpec::Jam(0),
            mix: MixSpec::default(),
            slots: Vec::new(),
            instrument: false,
            gate: None,
        };
        let old = [strip(1), strip(2)];
        assert_eq!(
            carried_from(&old, &[strip(3), strip(1), strip(2)]),
            [None, Some(0), Some(1)]
        );
        // no ids (or new ones): by place, then anywhere
        assert_eq!(carried_from(&old, &[strip(7), strip(8)]), [Some(0), Some(1)]);
    }
}
