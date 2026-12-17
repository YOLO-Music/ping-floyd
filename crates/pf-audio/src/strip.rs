//! A channel strip (ADR-030): input → trim → 15 insert slots → fader → pan, then Send (the call) and Listen
//! (the monitor), Solo and Mute.

use crate::meter::{StripMeter, Window};
use crate::{Insert, Planar};

/// Insert slots per strip, Logic's count.
pub const SLOTS: usize = 15;
/// The most frames the engine renders, and an insert gets, at once: the largest device period expected
/// (shared WASAPI's 480 is common). A bigger device period is split, which adds no latency.
pub const MAX_BLOCK: usize = 2_048;
/// Frames of call-path delay a strip can add to match the slowest chain (ADR-030).
// shortcut: a fixed 200 ms at 48 kHz; a chain slower than that is matched only up to it. Size it per graph if one shows up.
pub(crate) const MAX_COMPENSATION: usize = 9_600;
/// Frames each half of an edit's crossfade takes: out under the old chain, in under the new one, 5 ms in all.
pub(crate) const HALF_FADE: usize = 120;
/// The NaN guard's limit on every strip and the call bus, as pf-host's.
pub(crate) const GUARD: f32 = 64.0;

/// A gain in decibels. −100 dB or lower is silence.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub struct Db(pub f32);

impl Db {
    fn to_gain(self, max: f32) -> f32 {
        if self.0.is_nan() || self.0 <= -100.0 {
            0.0
        } else {
            10_f32.powf(self.0.min(max) / 20.0)
        }
    }
}

/// Which device input channels feed a strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputRoute {
    /// One channel, duplicated to both sides.
    Mono(usize),
    /// A pair: this channel and the next, kept stereo.
    Stereo(usize),
}

/// A strip's mix, as the core last set it. Changes glide over one block.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(clippy::struct_excessive_bools)] // one independent lamp each, as pf-host's `mix` command
pub struct Mix {
    /// Input gain before the inserts, −24 to +24 dB.
    pub trim: Db,
    /// The fader, up to +18 dB.
    pub fader: Db,
    /// Balance, −1 (left) to 1 (right): centre leaves both sides at unity.
    pub pan: f32,
    /// On the call bus (To call).
    pub send: bool,
    /// On the monitor (Hear).
    pub listen: bool,
    /// While any strip is soloed, the monitor plays only soloed strips (monitor only, as today).
    pub solo: bool,
    /// Silences the strip everywhere.
    pub mute: bool,
}

impl Default for Mix {
    fn default() -> Self {
        Self {
            trim: Db(0.0),
            fader: Db(0.0),
            pan: 0.0,
            send: true,
            listen: false,
            solo: false,
            mute: false,
        }
    }
}

/// A strip's position in the running graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StripIndex(pub usize);

/// One insert slot of one strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotRef {
    /// The strip.
    pub strip: StripIndex,
    /// The slot, 0 to 14.
    pub slot: usize,
}

/// A new order for a strip's 15 slots: slot `i` takes what was in slot `order[i]`. Always a permutation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotOrder([u8; SLOTS]);

impl SlotOrder {
    /// `None` unless `order` names each of 0..15 once.
    #[must_use]
    pub fn try_new(order: [u8; SLOTS]) -> Option<Self> {
        let mut seen = [false; SLOTS];
        for &i in &order {
            let slot = seen.get_mut(usize::from(i))?;
            if *slot {
                return None;
            }
            *slot = true;
        }
        Some(Self(order))
    }

    /// A drag: the insert in `from` lands in `to`, the ones between shift over by one.
    #[must_use]
    pub fn moving(from: usize, to: usize) -> Option<Self> {
        if from >= SLOTS || to >= SLOTS {
            return None;
        }
        let mut order: Vec<u8> = (0..SLOTS as u8).collect();
        let moved = order.remove(from);
        order.insert(to, moved);
        Self::try_new(order.try_into().ok()?)
    }
}

struct Slot {
    insert: Box<dyn Insert>,
    bypass: bool,
}

/// A gain that glides from its last value to the next target over one block.
#[derive(Default)]
struct Ramp(f32);

impl Ramp {
    /// (start, step): sample `i` of the block gets `start + step * (i + 1)`, so the last lands on `target`.
    fn next(&mut self, target: f32, frames: usize) -> (f32, f32) {
        let start = self.0;
        self.0 = target;
        (start, (target - start) / frames as f32)
    }
}

/// The edit crossfade: a fixed slope down to 0 and back, so an edit lands in silence instead of a click.
struct Fade {
    gain: f32,
    target: f32,
}

/// The delay that lines a strip's call path up with the slowest chain.
struct DelayLine {
    frames: Vec<[f32; 2]>,
    at: usize,
}

/// What a strip carries across a graph swap: its inserts, glide positions, delay line and meter window.
struct Running {
    slots: [Option<Slot>; SLOTS],
    trim: Ramp,
    left: Ramp,
    right: Ramp,
    send: Ramp,
    monitor: Ramp,
    fade: Fade,
    delay: DelayLine,
    window: Window,
    latency: usize,
    /// On the heap, so a graph swap that carries this strip moves a pointer, not 16 KB.
    audio: Vec<f32>,
}

/// One channel strip. Built off the audio thread, then handed over inside a [`crate::Graph`].
pub struct Strip {
    input: InputRoute,
    pub(crate) mix: Mix,
    pub(crate) carry: Option<StripIndex>,
    run: Running,
}

impl Strip {
    /// A strip with empty slots, its gains starting from silence.
    #[must_use]
    pub fn new(input: InputRoute, mix: Mix) -> Self {
        let run = Running {
            slots: [const { None }; SLOTS],
            trim: Ramp::default(),
            left: Ramp::default(),
            right: Ramp::default(),
            send: Ramp::default(),
            monitor: Ramp::default(),
            fade: Fade { gain: 1.0, target: 1.0 },
            delay: DelayLine {
                frames: vec![[0.0; 2]; MAX_COMPENSATION + 1],
                at: 0,
            },
            window: Window::default(),
            latency: 0,
            audio: vec![0.0; 2 * MAX_BLOCK],
        };
        Self {
            input,
            mix,
            carry: None,
            run,
        }
    }

    /// Puts a ready insert in `slot` (past slot 14 it's dropped here, off the audio thread).
    #[must_use]
    pub fn with_insert(mut self, slot: usize, insert: Box<dyn Insert>) -> Self {
        if let Some(s) = self.run.slots.get_mut(slot) {
            *s = Some(Slot { insert, bypass: false });
        }
        self
    }

    /// At the swap, takes over the running strip `from`'s inserts, glides and delay line (as pf-host keeps a
    /// surviving strip's rack), replacing this strip's own inserts.
    #[must_use]
    pub fn carrying(mut self, from: StripIndex) -> Self {
        self.carry = Some(from);
        self
    }

    pub(crate) fn take_running(&mut self, from: &mut Self) {
        std::mem::swap(&mut self.run, &mut from.run);
    }

    /// The chain's delay, bypassed inserts included, so a bypass never moves the call's timing.
    pub(crate) fn chain_latency(&self) -> usize {
        self.run.slots.iter().flatten().map(|s| s.insert.latency_frames()).sum()
    }

    /// Records the chain's latency; true when it changed.
    pub(crate) fn update_latency(&mut self) -> bool {
        let latency = self.chain_latency();
        std::mem::replace(&mut self.run.latency, latency) != latency
    }

    pub(crate) fn latency(&self) -> usize {
        self.run.latency
    }

    pub(crate) fn fade_to(&mut self, target: f32) {
        self.run.fade.target = target;
    }

    pub(crate) fn faded_out(&self) -> bool {
        self.run.fade.gain == 0.0
    }

    pub(crate) fn reorder(&mut self, order: SlotOrder) {
        let mut old = std::mem::replace(&mut self.run.slots, [const { None }; SLOTS]);
        for (slot, from) in self.run.slots.iter_mut().zip(order.0) {
            *slot = old[usize::from(from)].take();
        }
    }

    /// Swaps `slot`'s contents with `other`'s.
    pub(crate) fn swap_slot(&mut self, slot: usize, other: &mut Self, other_slot: usize) {
        if let (Some(a), Some(b)) = (self.run.slots.get_mut(slot), other.run.slots.get_mut(other_slot)) {
            std::mem::swap(a, b);
        }
    }

    pub(crate) fn swap_within(&mut self, a: usize, b: usize) {
        if a < SLOTS && b < SLOTS {
            self.run.slots.swap(a, b);
        }
    }

    /// Puts `insert` in `slot`; gives back what was there (or `insert` itself, past slot 14), to be dropped off
    /// the audio thread.
    pub(crate) fn place(&mut self, slot: usize, insert: Option<Box<dyn Insert>>) -> Option<Box<dyn Insert>> {
        let Some(s) = self.run.slots.get_mut(slot) else {
            return insert;
        };
        let new = insert.map(|insert| Slot { insert, bypass: false });
        std::mem::replace(s, new).map(|old| old.insert)
    }

    pub(crate) fn bypass(&mut self, slot: usize, on: bool) {
        if let Some(Some(s)) = self.run.slots.get_mut(slot) {
            s.bypass = on;
        }
    }

    /// Renders `frames` of this strip from `input` (from frame `offset`) and adds it to the monitor and call
    /// buses (planar stereo, `frames` each side). The call path is delayed by `call_delay` frames.
    #[allow(clippy::too_many_arguments)] // the one render call; a struct for it would only rename these
    pub(crate) fn process(
        &mut self,
        input: &Planar<'_>,
        offset: usize,
        frames: usize,
        any_solo: bool,
        monitor: &mut [f32],
        call: &mut [f32],
        call_delay: usize,
        meter: &StripMeter,
    ) {
        let mix = self.mix;
        let run = &mut self.run;
        let (first, second) = match self.input {
            InputRoute::Mono(c) => (c, c),
            InputRoute::Stereo(c) => (c, c + 1),
        };
        {
            let (l, r) = run.audio[..2 * frames].split_at_mut(frames);
            read_input(input, first, offset, l);
            read_input(input, second, offset, r);
            meter.input(peak(l).max(peak(r)));
            let trim = run.trim.next(Db(mix.trim.0.clamp(-24.0, 24.0)).to_gain(24.0), frames);
            apply(trim, l);
            apply(trim, r);
        }
        if let Some(mut audio) = Planar::try_new(&mut run.audio[..2 * frames], frames) {
            for slot in run.slots.iter_mut().flatten().filter(|s| !s.bypass) {
                slot.insert.process(&mut audio);
            }
        }
        let (l, r) = run.audio[..2 * frames].split_at_mut(frames);
        run.fade.apply(l, r);
        guard(l, GUARD);
        guard(r, GUARD);
        let gain = mix.fader.to_gain(18.0);
        let pan = if mix.pan.is_nan() {
            0.0
        } else {
            mix.pan.clamp(-1.0, 1.0)
        };
        apply(run.left.next(gain * (1.0 - pan).min(1.0), frames), l);
        apply(run.right.next(gain * (1.0 + pan).min(1.0), frames), r);
        meter.post(peak(l).max(peak(r)));
        run.window.add(l, r, meter);

        let heard = !mix.mute && if any_solo { mix.solo } else { mix.listen };
        let (ml, mr) = monitor.split_at_mut(frames);
        let mon = run.monitor.next(if heard { 1.0 } else { 0.0 }, frames);
        add(mon, l, ml);
        add(mon, r, mr);

        let (start, step) = run.send.next(if mix.send && !mix.mute { 1.0 } else { 0.0 }, frames);
        let (cl, cr) = call.split_at_mut(frames);
        let delay = &mut run.delay;
        let len = delay.frames.len();
        let back = call_delay.min(len - 1);
        for i in 0..frames {
            let g = start + step * (i + 1) as f32;
            delay.frames[delay.at] = [l[i] * g, r[i] * g];
            let [dl, dr] = delay.frames[(delay.at + len - back) % len];
            cl[i] += dl;
            cr[i] += dr;
            delay.at = (delay.at + 1) % len;
        }
    }
}

impl Fade {
    #[allow(clippy::float_cmp)] // the gain lands exactly on its target (min/max below)
    fn apply(&mut self, l: &mut [f32], r: &mut [f32]) {
        if self.gain == 1.0 && self.target == 1.0 {
            return;
        }
        let step = 1.0 / HALF_FADE as f32;
        for (a, b) in l.iter_mut().zip(r.iter_mut()) {
            self.gain = if self.target > self.gain {
                (self.gain + step).min(self.target)
            } else {
                (self.gain - step).max(self.target)
            };
            *a *= self.gain;
            *b *= self.gain;
        }
    }
}

fn read_input(input: &Planar<'_>, channel: usize, offset: usize, out: &mut [f32]) {
    match input.channel(channel).and_then(|c| c.get(offset..offset + out.len())) {
        Some(src) => out.copy_from_slice(src),
        None => out.fill(0.0),
    }
}

fn apply((start, step): (f32, f32), buf: &mut [f32]) {
    for (i, x) in buf.iter_mut().enumerate() {
        *x *= start + step * (i + 1) as f32;
    }
}

fn add((start, step): (f32, f32), src: &[f32], dst: &mut [f32]) {
    if start == 0.0 && step == 0.0 {
        return; // off is exact silence
    }
    for (i, (d, s)) in dst.iter_mut().zip(src).enumerate() {
        *d += s * (start + step * (i + 1) as f32);
    }
}

/// The largest magnitude; a NaN is skipped.
pub(crate) fn peak(buf: &[f32]) -> f32 {
    buf.iter().fold(0.0, |m, x| m.max(x.abs()))
}

/// Non-finite samples become 0, the rest are held within ±`limit`.
pub(crate) fn guard(buf: &mut [f32], limit: f32) {
    for x in buf {
        *x = if x.is_finite() { x.clamp(-limit, limit) } else { 0.0 };
    }
}

#[cfg(test)]
mod tests {
    use super::{SLOTS, SlotOrder};

    #[test]
    fn a_slot_order_is_a_permutation() {
        let mut order: [u8; SLOTS] = std::array::from_fn(|i| i as u8);
        assert!(SlotOrder::try_new(order).is_some());
        order[3] = 4;
        assert!(SlotOrder::try_new(order).is_none());
        order[3] = 15;
        assert!(SlotOrder::try_new(order).is_none());
    }

    #[test]
    fn moving_shifts_the_slots_between() {
        let SlotOrder(down) = SlotOrder::moving(1, 3).unwrap();
        assert_eq!(&down[..5], &[0, 2, 3, 1, 4]);
        let SlotOrder(up) = SlotOrder::moving(3, 1).unwrap();
        assert_eq!(&up[..5], &[0, 3, 1, 2, 4]);
        assert!(SlotOrder::moving(0, SLOTS).is_none());
    }
}
