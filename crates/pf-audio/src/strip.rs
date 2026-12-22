//! A channel strip (ADR-030): input → trim → 15 insert slots → fader → pan, then Send (the call) and Listen
//! (the monitor), Solo and Mute.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use pf_dsp::{AutoLevel, Denoise, Fx, Gate, GateParams};

use crate::meter::{MAX_STRIPS, StripMeter, Window};
use crate::{Insert, Planar, SampleRate};

/// Insert slots per strip, Logic's count.
pub const SLOTS: usize = 15;
/// The most frames the engine renders, and an insert gets, at once: the largest device period expected
/// (shared WASAPI's 480 is common). A bigger device period is split, which adds no latency.
pub const MAX_BLOCK: usize = 2_048;
/// Frames of call-path delay a strip can add to match the slowest chain (ADR-030).
// shortcut: a fixed 200 ms at 48 kHz; a chain slower than that is matched only up to it. Size it per graph if one shows up.
pub(crate) const MAX_COMPENSATION: usize = 9_600;
/// Frames each half of an edit's crossfade takes: out under the old chain, in under the new one, 5 ms in all.
/// A call-path delay change crossfades over the same length.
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

/// Which device input channels feed a strip. A channel the device doesn't have is silence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputRoute {
    /// One channel, duplicated to both sides.
    Mono(u16),
    /// A pair: this channel and the next, kept stereo.
    Stereo(u16),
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
    /// Takes the strip off the call, like Send off; Listen and the meter go on (today's Mute).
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

/// The delay that lines a strip's call path up with the slowest chain. A new delay crossfades from the old read
/// point over [`HALF_FADE`] frames, so another strip's latency change never jumps this one's audio.
struct DelayLine {
    frames: Vec<[f32; 2]>,
    at: usize,
    back: usize,
    from: usize,
    fading: usize,
}

/// What a strip carries across a graph swap: its inserts, glide positions, delay line and meters.
struct Running {
    slots: [Option<Box<dyn Insert>>; SLOTS],
    trim: Ramp,
    /// The last block's trim ramp, for a dry tap ([`Strip::dry`]).
    trimmed: (f32, f32),
    /// Fader × pan per side, for the post-fader meter.
    side: [Ramp; 2],
    /// Fader × pan × Listen per side: one ramp of the product, never a product of two ramps (pf-host #530).
    monitor: [Ramp; 2],
    /// Fader × pan × Send per side, the same way.
    call: [Ramp; 2],
    fade: Fade,
    delay: DelayLine,
    meter: Window,
    /// The chain's latency now, which the compensation follows.
    latency: usize,
    /// The latency the core was last told about for this strip's place; `None`: nothing yet, in this layout.
    reported: Option<usize>,
    /// On the heap, so a graph swap that carries this strip moves a pointer, not 16 KB.
    audio: Vec<f32>,
}

/// One channel strip. Built off the audio thread, then handed over inside a [`crate::Graph`].
pub struct Strip {
    input: InputRoute,
    pub(crate) mix: Mix,
    pub(crate) carry: Option<StripIndex>,
    /// Sent on the instrument track instead of the call bus.
    pub(crate) instrument: bool,
    /// A jam track's rack ([`Strip::on_jam_track`]).
    pub(crate) jam: bool,
    /// The bus its output goes into instead of the jam tracks' ([`Strip::into_bus`]).
    pub(crate) into: Option<usize>,
    /// The bus it sums, and where that bus's own audio comes from ([`Strip::summing`]).
    pub(crate) sums: Option<(usize, InputRoute)>,
    /// Off the call at once, whatever its mix says ([`Strip::with_cut`]).
    cut: Arc<AtomicBool>,
    /// A mic strip's noise gate, after the trim and before the slots (today's place for it).
    gate: Option<Fx<Gate>>,
    /// A mic strip's Strong noise suppression (`RNNoise`), after the trim and before the gate.
    denoise: Option<Fx<Denoise>>,
    /// A mic strip's Auto level, after the gate (so pauses stay closed and never pull noise up).
    auto: Option<Fx<AutoLevel>>,
    run: Running,
}

impl Strip {
    /// A strip with empty slots, its gains starting from silence.
    #[must_use]
    pub fn new(input: InputRoute, mix: Mix) -> Self {
        let run = Running {
            slots: [const { None }; SLOTS],
            trim: Ramp::default(),
            trimmed: (0.0, 0.0),
            side: Default::default(),
            monitor: Default::default(),
            call: Default::default(),
            fade: Fade { gain: 1.0, target: 1.0 },
            delay: DelayLine {
                frames: vec![[0.0; 2]; MAX_COMPENSATION + 1],
                at: 0,
                back: 0,
                from: 0,
                fading: 0,
            },
            meter: Window::default(),
            latency: 0,
            reported: None,
            audio: vec![0.0; 2 * MAX_BLOCK],
        };
        Self {
            input,
            mix,
            carry: None,
            instrument: false,
            jam: false,
            into: None,
            sums: None,
            cut: Arc::default(),
            gate: None,
            denoise: None,
            auto: None,
            run,
        }
    }

    /// The mix it starts with instead: one moved since it was made.
    #[must_use]
    pub fn with_mix(mut self, mix: Mix) -> Self {
        self.mix = mix;
        self
    }

    /// While `cut` is set, friends don't hear it, whatever its mix says: a Mute that can't wait for the commands before it.
    #[must_use]
    pub fn with_cut(mut self, cut: Arc<AtomicBool>) -> Self {
        self.cut = cut;
        self
    }

    /// Sends this strip to friends on the instrument track (its own WebRTC track, with each listener's own
    /// volume) instead of the call bus: every Low latency strip does.
    #[must_use]
    pub fn on_instrument_track(mut self) -> Self {
        self.instrument = true;
        self
    }

    /// Makes this a jam track's rack (Mix mode): never sent to friends, heard with the monitor off, left out of
    /// the call's latency compensation and of solo (the jam player reads its track ahead by its latency instead).
    #[must_use]
    pub fn on_jam_track(mut self) -> Self {
        self.jam = true;
        self
    }

    /// Sends this jam strip's output into bus `bus`, after its fader and pan, for the strip [`Strip::summing`] it;
    /// with none, it goes where it did. A bus past the last is ignored.
    #[must_use]
    pub fn into_bus(mut self, bus: usize) -> Self {
        self.into = (bus < MAX_STRIPS).then_some(bus);
        self.on_jam_track()
    }

    /// Makes this the jam strip that sums bus `bus` (a track group's rack): it hears its own input plus every strip
    /// sent [`Strip::into_bus`], in the same block. A bus past the last is ignored.
    #[must_use]
    pub fn summing(mut self, bus: usize) -> Self {
        if bus < MAX_STRIPS {
            self.sums = Some((bus, self.input));
            self.input = InputRoute::Stereo(0); // the bus's own pair
        }
        self.on_jam_track()
    }

    /// A second strip on a bus: it sums nothing and reads no input.
    pub(crate) fn sum_nothing(&mut self) {
        self.sums = None;
        self.input = InputRoute::Stereo(u16::MAX - 1);
    }

    /// The channels a bus's own audio comes from.
    pub(crate) fn fill_bus(from: InputRoute, input: &Planar<'_>, offset: usize, bus: &mut [f32]) {
        let (first, second) = match from {
            InputRoute::Mono(c) => (usize::from(c), usize::from(c)),
            InputRoute::Stereo(c) => (usize::from(c), usize::from(c) + 1),
        };
        let (l, r) = bus.split_at_mut(bus.len() / 2);
        read_input(input, first, offset, l);
        read_input(input, second, offset, r);
    }

    /// Gives a mic strip its noise gate, after the trim and before the slots (it never takes one of the 15). Its
    /// threshold moves live through `params`; off it crossfades out over 5 ms ([`crate::Command::Gate`]).
    #[must_use]
    pub fn with_gate(mut self, params: GateParams, on: bool) -> Self {
        let gate = Gate::new(SampleRate::ENGINE.0 as f32, params);
        self.gate = Some(if on { Fx::new(gate) } else { Fx::bypassed(gate) });
        self
    }

    /// Gives a mic strip Strong noise suppression (`RNNoise`), after the trim and before the gate; off it crossfades
    /// out over 5 ms ([`crate::Command::Noise`]). It adds 10 ms to this strip's sound. Allocates (its network):
    /// build it off the audio thread.
    #[must_use]
    pub fn with_denoise(mut self, on: bool) -> Self {
        let d = Denoise::new();
        self.denoise = Some(if on { Fx::new(d) } else { Fx::bypassed(d) });
        self
    }

    /// Gives a mic strip Auto level (a slow gain rider), after the gate; off it crossfades out over 5 ms
    /// ([`crate::Command::AutoLevel`]).
    #[must_use]
    pub fn with_auto_level(mut self, on: bool) -> Self {
        let a = AutoLevel::new(SampleRate::ENGINE.0 as f32);
        self.auto = Some(if on { Fx::new(a) } else { Fx::bypassed(a) });
        self
    }

    pub(crate) fn auto_level_on(&mut self, on: bool) {
        if let Some(a) = &mut self.auto {
            if on && a.is_bypassed() {
                a.reset(); // starts again from 0 dB: no fade into a gain found long ago
            }
            a.set_bypass(!on);
        }
    }

    pub(crate) fn has_denoise(&self) -> bool {
        self.denoise.is_some()
    }

    pub(crate) fn denoise_on(&mut self, on: bool) {
        if let Some(d) = &mut self.denoise {
            d.set_bypass(!on);
        }
    }

    pub(crate) fn gate_on(&mut self, on: bool) {
        if let Some(g) = &mut self.gate {
            g.set_bypass(!on);
        }
    }

    /// Puts a ready insert in `slot`, its bypass already set (past slot 14 it's dropped here, off the audio
    /// thread).
    #[must_use]
    pub fn with_insert(mut self, slot: usize, insert: Box<dyn Insert>) -> Self {
        if let Some(s) = self.run.slots.get_mut(slot) {
            *s = Some(insert);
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
        self.run.reported = None; // told by its place, which may be another now
        // Strong noise suppression goes on as it was too (its network state carries), taking the new on or off
        if let (Some(new), Some(old)) = (&mut self.denoise, &mut from.denoise) {
            let on = !new.is_bypassed();
            std::mem::swap(new, old);
            new.set_bypass(!on);
        }
        // the gate goes on as it was (open mid-word stays open), taking the new layout's on or off; its threshold
        // is the carried one's, as the engine keeps a strip's `GateParams` while the strip lives
        if let (Some(new), Some(old)) = (&mut self.gate, &mut from.gate) {
            let on = !new.is_bypassed();
            std::mem::swap(new, old);
            new.set_bypass(!on);
        }
        // Auto level keeps the gain it found
        if let (Some(new), Some(old)) = (&mut self.auto, &mut from.auto) {
            let on = !new.is_bypassed();
            std::mem::swap(new, old);
            new.set_bypass(!on);
        }
    }

    /// Reads the chain's latency (each insert's cached value; bypassed ones still delay; Strong noise suppression's
    /// 10 ms while it's on) for the compensation; gives it back when the core hasn't been told it yet.
    pub(crate) fn update_latency(&mut self) -> Option<usize> {
        let denoise = self
            .denoise
            .as_ref()
            .filter(|d| !d.is_bypassed())
            .map_or(0, |_| Denoise::LATENCY);
        self.run.latency = denoise
            + self
                .run
                .slots
                .iter()
                .flatten()
                .map(|s| s.latency_frames())
                .sum::<usize>();
        (Some(self.run.latency) != self.run.reported).then_some(self.run.latency)
    }

    /// The core was told `latency`.
    pub(crate) fn reported(&mut self, latency: usize) {
        self.run.reported = Some(latency);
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
        match self.run.slots.get_mut(slot) {
            Some(s) => std::mem::replace(s, insert),
            None => insert,
        }
    }

    pub(crate) fn bypass(&mut self, slot: usize, on: bool) {
        if let Some(Some(insert)) = self.run.slots.get_mut(slot) {
            insert.set_bypass(on);
        }
    }

    /// The last block [`Strip::process`] rendered, after the inserts and before the fader: what a take records.
    pub(crate) fn rendered(&self, frames: usize) -> (&[f32], &[f32]) {
        self.run.audio[..2 * frames].split_at(frames)
    }

    /// Frame `i` of the last block as [`Strip::process`] read it from `input` (from frame `offset`), after the trim
    /// and before everything else: a take's dry copy (today's: after the trim, before Noise, the gate and the rack).
    pub(crate) fn dry(&self, input: &Planar<'_>, offset: usize, i: usize) -> [f32; 2] {
        let (first, second) = self.channels();
        let (start, step) = self.run.trimmed;
        let gain = start + step * (i + 1) as f32;
        let at = |c: usize| {
            let x = input
                .channel(c)
                .and_then(|ch| ch.get(offset + i))
                .map_or(0.0, |x| x * gain);
            if x.is_finite() { x.clamp(-GUARD, GUARD) } else { 0.0 }
        };
        [at(first), at(second)]
    }

    fn channels(&self) -> (usize, usize) {
        match self.input {
            InputRoute::Mono(c) => (usize::from(c), usize::from(c)),
            InputRoute::Stereo(c) => (usize::from(c), usize::from(c) + 1),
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
        let (first, second) = self.channels();
        let run = &mut self.run;
        let audio = &mut run.audio[..2 * frames];
        {
            let (l, r) = audio.split_at_mut(frames);
            read_input(input, first, offset, l);
            read_input(input, second, offset, r);
            run.meter.input(peak(l).max(peak(r)), frames, meter);
            let trim = run.trim.next(Db(mix.trim.0.clamp(-24.0, 24.0)).to_gain(24.0), frames);
            run.trimmed = trim;
            apply(trim, l);
            apply(trim, r);
        }
        guard(audio, GUARD);
        if let Some(denoise) = &mut self.denoise {
            let (l, r) = audio.split_at_mut(frames);
            denoise.process(l, Some(r));
        }
        if let Some(gate) = &mut self.gate {
            let (l, r) = audio.split_at_mut(frames);
            gate.process(l, Some(r));
        }
        if let Some(auto) = &mut self.auto {
            let (l, r) = audio.split_at_mut(frames);
            auto.process(l, Some(r));
            let db = if auto.is_bypassed() {
                0.0
            } else {
                auto.kernel().gain_db()
            };
            meter.put_auto(db);
        }
        // Every insert runs, bypassed ones too (soft bypass), and the guard follows each, so one plug-in's NaN
        // never reaches the next one's state.
        for insert in run.slots.iter_mut().flatten() {
            if let Some(mut planes) = Planar::try_new(audio, frames) {
                insert.process(&mut planes);
            }
            guard(audio, GUARD);
        }
        let (l, r) = audio.split_at_mut(frames);
        run.fade.apply(l, r);

        let gain = mix.fader.to_gain(18.0);
        let pan = if mix.pan.is_nan() {
            0.0
        } else {
            mix.pan.clamp(-1.0, 1.0)
        };
        let side = [gain * (1.0 - pan).min(1.0), gain * (1.0 + pan).min(1.0)];
        let (pl, sl) = level(l, run.side[0].next(side[0], frames));
        let (pr, sr) = level(r, run.side[1].next(side[1], frames));
        run.meter.post(pl.max(pr), sl + sr, frames, meter);

        let on = |b: bool| if b { 1.0 } else { 0.0 };
        let heard = on(if any_solo { mix.solo } else { mix.listen });
        let (ml, mr) = monitor.split_at_mut(frames);
        add(run.monitor[0].next(side[0] * heard, frames), l, ml);
        add(run.monitor[1].next(side[1] * heard, frames), r, mr);

        let sent = on(mix.send && !mix.mute && !self.jam && !self.cut.load(Relaxed));
        let (left, left_step) = run.call[0].next(side[0] * sent, frames);
        let (right, right_step) = run.call[1].next(side[1] * sent, frames);
        let (cl, cr) = call.split_at_mut(frames);
        let target = call_delay.min(run.delay.frames.len() - 1);
        for i in 0..frames {
            let n = (i + 1) as f32;
            let frame = [l[i] * (left + left_step * n), r[i] * (right + right_step * n)];
            let [dl, dr] = run.delay.run(target, frame);
            cl[i] += dl;
            cr[i] += dr;
        }
    }
}

impl DelayLine {
    /// Writes one frame and reads the one `target` frames back, crossfading when `target` changes.
    fn run(&mut self, target: usize, frame: [f32; 2]) -> [f32; 2] {
        let len = self.frames.len();
        if self.fading == 0 && target != self.back {
            self.from = std::mem::replace(&mut self.back, target);
            self.fading = HALF_FADE;
        }
        self.frames[self.at] = frame;
        let [nl, nr] = self.frames[(self.at + len - self.back) % len];
        let out = if self.fading > 0 {
            let [ol, or] = self.frames[(self.at + len - self.from) % len];
            let t = self.fading as f32 / HALF_FADE as f32;
            self.fading -= 1;
            [ol * t + nl * (1.0 - t), or * t + nr * (1.0 - t)]
        } else {
            [nl, nr]
        };
        self.at = (self.at + 1) % len;
        out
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

/// The peak and sum of squares of `buf` under a gain ramp, without writing it.
fn level(buf: &[f32], (start, step): (f32, f32)) -> (f32, f32) {
    buf.iter().enumerate().fold((0.0_f32, 0.0), |(p, s), (i, x)| {
        let y = x * (start + step * (i + 1) as f32);
        (p.max(y.abs()), s + y * y)
    })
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
