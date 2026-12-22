//! The engine: runs the graph of strips in the device callback, takes commands and gives events back over
//! `rtrb` rings, and hands everything it lets go of back to a normal thread (ADR-025, ADR-032).

use std::sync::Arc;

use pf_dsp::{Fx, Protect, ProtectParams, soft_clip};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::meter::{Hold, MAX_STRIPS, Meters};
use crate::strip::{GUARD, MAX_BLOCK, MAX_COMPENSATION, guard, peak};
use crate::{AudioCallback, Insert, Mix, Planar, SampleRate, SlotOrder, SlotRef, Strip, StripIndex};

const COMMANDS: usize = 256;
const EVENTS: usize = 256;
/// Twice the command ring: [`Controller::send`] empties it before each command that can fill it, so the engine
/// never finds it full (see there).
const GARBAGE: usize = 2 * COMMANDS;
/// Call-bus frames the ring holds for the call thread: 100 ms.
const CALL_FRAMES: usize = 4_800;

/// The strips the engine runs, built off the audio thread and swapped in whole at a block boundary.
#[derive(Default)]
pub struct Graph {
    strips: Vec<Strip>,
    /// Some strip sums a bus: the strips run in two passes.
    bused: bool,
    tags: Tags,
}

/// What a graph's builder says about it, opaque here: it takes effect with the graph ([`Engine::begin_block`]).
pub type Tags = [u64; MAX_STRIPS];

impl Graph {
    /// `None` past [`MAX_STRIPS`] strips.
    #[must_use]
    pub fn try_new(mut strips: Vec<Strip>) -> Option<Self> {
        let mut read = [false; MAX_STRIPS];
        for strip in &mut strips {
            let Some((bus, _)) = strip.sums else { continue };
            // one strip sums a bus, or it would be heard twice: a second plays nothing
            if std::mem::replace(&mut read[bus], true) {
                strip.sum_nothing();
            }
        }
        for strip in &mut strips {
            // a bus nobody sums, and a bus into a bus (none nest), goes to the jam tracks as before
            if strip.into.is_some_and(|b| !read[b] || strip.sums.is_some()) {
                strip.into = None;
            }
        }
        let bused = read.contains(&true);
        (strips.len() <= MAX_STRIPS).then_some(Self {
            strips,
            bused,
            tags: Tags::default(),
        })
    }
}

impl Graph {
    /// With `tags` for whoever runs the engine.
    #[must_use]
    pub fn tagged(mut self, tags: Tags) -> Self {
        self.tags = tags;
        self
    }
}

/// A change to the strips' insert chains. Each lands under a 5 ms crossfade, one at a time.
pub enum Edit {
    /// A new order for one strip's slots (a drag within the strip).
    Reorder {
        /// The strip.
        strip: StripIndex,
        /// Where each slot's insert comes from.
        order: SlotOrder,
    },
    /// Swaps two slots, on one strip or two (a drag to another strip; the instance moves, state and all).
    Move {
        /// One slot.
        from: SlotRef,
        /// The other.
        to: SlotRef,
    },
    /// Puts an insert loaded off-thread into a slot, or empties it; what was there goes to the garbage ring.
    Place {
        /// The slot.
        at: SlotRef,
        /// The new insert, or `None` to remove.
        insert: Option<Box<dyn Insert>>,
    },
    /// Bypasses or restores one insert.
    Bypass {
        /// The slot.
        at: SlotRef,
        /// Bypassed.
        on: bool,
    },
}

impl Edit {
    fn strips(&self) -> (StripIndex, StripIndex) {
        match self {
            Self::Reorder { strip, .. } => (*strip, *strip),
            Self::Move { from, to } => (from.strip, to.strip),
            Self::Place { at, .. } | Self::Bypass { at, .. } => (at.strip, at.strip),
        }
    }
}

/// What the core sends the engine.
pub enum Command {
    /// Swap in a new graph. Its strips marked [`Strip::carrying`] take over the running ones' inserts.
    Graph(Box<Graph>),
    /// A strip's whole mix.
    Mix {
        /// The strip.
        strip: StripIndex,
        /// Its mix.
        mix: Mix,
    },
    /// The monitor master (off is exact silence) and the output pair it plays on.
    Monitor {
        /// Monitor on.
        on: bool,
        /// The pair's first output channel (default 0: outputs 1 + 2).
        first_output: usize,
    },
    /// A chain edit.
    Edit(Edit),
    /// Protect from clipping on both call buses (on by default): off crossfades it out over 5 ms.
    Protect {
        /// On.
        on: bool,
    },
    /// A lone plain mic: the voice bus goes out as it is, without Protect or the soft clip (today's direct mic:
    /// its capture is never past full scale). Off by default.
    Direct {
        /// On.
        on: bool,
    },
    /// A mic strip's noise gate (one made with [`Strip::with_gate`]) on or off; its threshold moves through the
    /// `GateParams` given there.
    Gate {
        /// The strip.
        strip: StripIndex,
        /// On.
        on: bool,
    },
    /// A mic strip's Strong noise suppression (one made with [`Strip::with_denoise`]) on or off.
    Noise {
        /// The strip.
        strip: StripIndex,
        /// On.
        on: bool,
    },
    /// A mic strip's Auto level (one made with [`Strip::with_auto_level`]) on or off.
    AutoLevel {
        /// The strip.
        strip: StripIndex,
        /// On.
        on: bool,
    },
}

/// What the engine tells the core.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A strip's insert chain now delays it by `frames`.
    Latency {
        /// The strip.
        strip: StripIndex,
        /// Its chain's latency.
        frames: usize,
    },
}

/// Things the audio thread let go of, dropped by [`Controller::collect_garbage`].
enum Garbage {
    Graph(#[allow(dead_code)] Box<Graph>), // held only to be dropped off the audio thread
    Insert(#[allow(dead_code)] Box<dyn Insert>),
}

/// A strip copied out while the engine taps (a jam take): its audio after the inserts and before the fader (or,
/// `dry`, its input after the trim), interleaved stereo, into `ring`.
pub struct Tap {
    /// The strip's index.
    pub strip: usize,
    /// The dry copy: the strip's input after its trim, before Noise, the gate and the inserts.
    pub dry: bool,
    /// Where its frames go; a full ring drops them, and the next that fit follow a [`Gap`].
    ring: Producer<f32>,
    gaps: Producer<Gap>,
    /// Frames that went into the ring, and those dropped since the last that did.
    sent: u64,
    owed: u64,
}

/// Frames a [`Tap`] dropped: `frames` of them, after the first `at` that went into its ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gap {
    /// The ring's frames before it.
    pub at: u64,
    /// How many are missing there.
    pub frames: u64,
}

/// A [`Tap`]'s other end. A gap is there before the frames after it are: read `audio`'s length first.
pub struct TapOut {
    /// The strip's frames, interleaved stereo.
    pub audio: Consumer<f32>,
    /// What's missing among them, in order.
    pub gaps: Consumer<Gap>,
}

/// Gaps the ring to the reader holds; with it full, the tap goes on dropping into the one it owes.
const GAPS: usize = 64;

impl Tap {
    /// A tap of strip `strip` (`dry`: its input) whose ring holds `frames` frames, and its other end.
    pub fn new(strip: usize, dry: bool, frames: usize) -> (Self, TapOut) {
        let (ring, audio) = RingBuffer::new(2 * frames);
        let (gaps, missing) = RingBuffer::new(GAPS);
        let tap = Self {
            strip,
            dry,
            ring,
            gaps,
            sent: 0,
            owed: 0,
        };
        (tap, TapOut { audio, gaps: missing })
    }
}

/// The real-time side: a device backend runs it as its [`AudioCallback`].
#[allow(clippy::struct_excessive_bools)] // independent switches the callback reads
pub struct Engine {
    /// The taps (swapped in by [`Engine::swap_taps`], never allocated here), and whether they copy now.
    taps: Vec<Tap>,
    tapping: bool,
    graph: Box<Graph>,
    commands: Consumer<Command>,
    events: Producer<Event>,
    garbage: Producer<Garbage>,
    call: Producer<f32>,
    /// The instrument track: the strips marked [`Strip::on_instrument_track`], a second call bus.
    instrument: Producer<f32>,
    /// The jam tracks' racks as heard, for whoever sends the song on ([`Controller::take_jam_out`]).
    jam: Producer<f32>,
    meters: Arc<Meters>,
    pending: Option<Edit>,
    monitor_on: bool,
    first_output: usize,
    master: f32,
    call_peak: Hold,
    monitor_peak: Hold,
    monitor_bus: [f32; 2 * MAX_BLOCK],
    call_bus: [f32; 2 * MAX_BLOCK],
    instrument_bus: [f32; 2 * MAX_BLOCK],
    /// The jam tracks' racks ([`Strip::on_jam_track`]): onto the monitor after its master, so heard with it off.
    jam_bus: [f32; 2 * MAX_BLOCK],
    /// The buses strips send into ([`Strip::into_bus`]): a planar pair each, for one piece.
    buses: Box<[f32]>,
    /// The song's level on that bus: where the next piece glides from, and to ([`Engine::glide_jam`]).
    jam_gain: (f32, f32),
    /// Protect on each call bus, as today's `makeBus` (one `ProtectParams`: the master shows the larger reduction).
    call_protect: Fx<Protect>,
    instrument_protect: Fx<Protect>,
    /// [`Command::Direct`]: the voice bus skips its last stages.
    direct: bool,
    /// This thread has made Strong noise suppression's one-time allocations.
    warm: bool,
    /// The next block's commands have run ([`Engine::begin_block`]).
    begun: bool,
}

/// The core's side of the engine, on a normal thread.
pub struct Controller {
    commands: Producer<Command>,
    events: Consumer<Event>,
    garbage: Consumer<Garbage>,
    call: Consumer<f32>,
    instrument: Consumer<f32>,
    jam: Consumer<f32>,
    meters: Arc<Meters>,
    protect: ProtectParams,
}

impl Engine {
    /// An engine with no strips and its controller. Everything is allocated here, never in the callback.
    #[must_use]
    pub fn new() -> (Self, Controller) {
        let (commands_in, commands) = RingBuffer::new(COMMANDS);
        let (events, events_out) = RingBuffer::new(EVENTS);
        let (garbage, garbage_out) = RingBuffer::new(GARBAGE);
        let (call, call_out) = RingBuffer::new(2 * CALL_FRAMES);
        let (instrument, instrument_out) = RingBuffer::new(2 * CALL_FRAMES);
        let (jam, jam_out) = RingBuffer::new(2 * CALL_FRAMES);
        let meters = Arc::new(Meters::default());
        let protect = ProtectParams::default();
        let rate = SampleRate::ENGINE.0 as f32;
        let engine = Self {
            taps: Vec::new(),
            tapping: false,
            graph: Box::default(),
            commands,
            events,
            garbage,
            call,
            instrument,
            jam,
            meters: Arc::clone(&meters),
            pending: None,
            monitor_on: false,
            first_output: 0,
            master: 0.0,
            call_peak: Hold::default(),
            monitor_peak: Hold::default(),
            monitor_bus: [0.0; 2 * MAX_BLOCK],
            call_bus: [0.0; 2 * MAX_BLOCK],
            instrument_bus: [0.0; 2 * MAX_BLOCK],
            jam_bus: [0.0; 2 * MAX_BLOCK],
            buses: vec![0.0; 2 * MAX_BLOCK * MAX_STRIPS].into(),
            jam_gain: (1.0, 1.0),
            call_protect: Fx::new(Protect::new(rate, protect.clone())),
            instrument_protect: Fx::new(Protect::new(rate, protect.clone())),
            direct: false,
            warm: false,
            begun: false,
        };
        let controller = Controller {
            commands: commands_in,
            events: events_out,
            garbage: garbage_out,
            call: call_out,
            instrument: instrument_out,
            jam: jam_out,
            meters,
            protect,
        };
        (engine, controller)
    }

    /// Runs the waiting commands, a new graph too, ahead of the block [`AudioCallback::process`] renders next, and
    /// gives the running graph's tags: for whoever makes that block's input by what the graph does with it. Audio
    /// thread only.
    pub fn begin_block(&mut self) -> Tags {
        self.drain_commands();
        self.begun = true;
        self.graph.tags
    }

    /// The song's level on the jam tracks' racks, heard and handed on: the next block's first [`MAX_BLOCK`] frames
    /// glide `from`, `to`. Audio thread only: whoever plays the rest of the song calls it with the same glide.
    pub fn glide_jam(&mut self, from: f32, to: f32) {
        self.jam_gain = (from, to);
    }

    fn drain_commands(&mut self) {
        loop {
            let Ok(next) = self.commands.peek() else { return };
            if self.pending.is_some() && matches!(next, Command::Graph(_) | Command::Edit(_)) {
                return; // waits for the running edit's crossfade, in order
            }
            let Ok(command) = self.commands.pop() else { return };
            match command {
                Command::Graph(graph) => self.swap(graph),
                Command::Mix { strip, mix } => {
                    if let Some(s) = self.graph.strips.get_mut(strip.0) {
                        s.mix = mix;
                    }
                }
                Command::Monitor { on, first_output } => {
                    self.monitor_on = on;
                    self.first_output = first_output;
                }
                Command::Edit(edit) => self.begin(edit),
                Command::Protect { on } => {
                    self.call_protect.set_bypass(!on);
                    self.instrument_protect.set_bypass(!on);
                }
                Command::Direct { on } => self.direct = on,
                Command::Gate { strip, on } => {
                    if let Some(s) = self.graph.strips.get_mut(strip.0) {
                        s.gate_on(on);
                    }
                }
                Command::Noise { strip, on } => {
                    if let Some(s) = self.graph.strips.get_mut(strip.0) {
                        s.denoise_on(on);
                    }
                }
                Command::AutoLevel { strip, on } => {
                    if let Some(s) = self.graph.strips.get_mut(strip.0) {
                        s.auto_level_on(on);
                    }
                }
            }
        }
    }

    fn swap(&mut self, mut graph: Box<Graph>) {
        for strip in &mut graph.strips {
            if let Some(old) = strip.carry.take().and_then(|i| self.graph.strips.get_mut(i.0)) {
                strip.take_running(old);
            }
        }
        let old = std::mem::replace(&mut self.graph, graph);
        self.meters.clear_from(self.graph.strips.len());
        self.throw(Garbage::Graph(old));
    }

    /// Hands `garbage` back to be dropped off the audio thread.
    fn throw(&mut self, garbage: Garbage) {
        if let Err(rtrb::PushError::Full(garbage)) = self.garbage.push(garbage) {
            // Can't happen while the core uses Controller::send, which keeps room; never free it here.
            std::mem::forget(garbage);
        }
    }

    fn begin(&mut self, edit: Edit) {
        let (a, b) = edit.strips();
        let count = self.graph.strips.len();
        if a.0 >= count || b.0 >= count {
            if let Edit::Place {
                insert: Some(insert), ..
            } = edit
            {
                self.throw(Garbage::Insert(insert));
            }
            return;
        }
        self.graph.strips[a.0].fade_to(0.0);
        self.graph.strips[b.0].fade_to(0.0);
        self.pending = Some(edit);
    }

    /// Applies the pending edit once its strips have faded out, then fades them back in.
    fn finish_edit(&mut self) {
        let Some(edit) = &self.pending else { return };
        let (a, b) = edit.strips();
        let strips = &mut self.graph.strips;
        if !strips[a.0].faded_out() || !strips[b.0].faded_out() {
            return;
        }
        let mut thrown = None;
        match self.pending.take() {
            Some(Edit::Reorder { strip, order }) => strips[strip.0].reorder(order),
            Some(Edit::Move { from, to }) if from.strip == to.strip => {
                strips[from.strip.0].swap_within(from.slot, to.slot);
            }
            Some(Edit::Move { from, to }) => {
                if let Ok([x, y]) = strips.get_disjoint_mut([from.strip.0, to.strip.0]) {
                    x.swap_slot(from.slot, y, to.slot);
                }
            }
            Some(Edit::Place { at, insert }) => thrown = strips[at.strip.0].place(at.slot, insert),
            Some(Edit::Bypass { at, on }) => strips[at.strip.0].bypass(at.slot, on),
            None => {}
        }
        strips[a.0].fade_to(1.0);
        strips[b.0].fade_to(1.0);
        if let Some(old) = thrown {
            self.throw(Garbage::Insert(old));
        }
    }

    /// The strips over one piece, onto the buses (empty ones).
    fn run_strips(&mut self, input: &Planar<'_>, offset: usize, frames: usize) {
        let any_solo = self.graph.strips.iter().any(|s| s.mix.solo && !s.jam);
        let slowest = self
            .graph
            .strips
            .iter()
            .filter(|s| !s.jam)
            .map(Strip::latency)
            .max()
            .unwrap_or(0)
            .min(MAX_COMPENSATION);
        let monitor = &mut self.monitor_bus[..2 * frames];
        let call = &mut self.call_bus[..2 * frames];
        let instrument = &mut self.instrument_bus[..2 * frames];
        let jam = &mut self.jam_bus[..2 * frames];
        monitor.fill(0.0);
        call.fill(0.0);
        instrument.fill(0.0);
        jam.fill(0.0);
        let pair = 2 * frames;
        // each summed bus starts as its own audio; then the strips into it run, then the ones that sum it
        for strip in self.graph.strips.iter().filter(|_| self.graph.bused) {
            if let Some((b, from)) = strip.sums {
                Strip::fill_bus(from, input, offset, &mut self.buses[b * pair..][..pair]);
            }
        }
        for summing in [false, true] {
            if summing && !self.graph.bused {
                break;
            }
            for (i, strip) in self.graph.strips.iter_mut().enumerate() {
                if strip.sums.is_some() != summing {
                    continue;
                }
                let Some(meter) = self.meters.strip_meter(i) else {
                    continue;
                };
                let delay = slowest.saturating_sub(strip.latency());
                let bus = if strip.instrument { &mut *instrument } else { &mut *call };
                if let Some((b, _)) = strip.sums {
                    // a bus's pair is never empty, so this always holds; a bus strip is a jam track's
                    if let Some(sum) = Planar::try_new(&mut self.buses[b * pair..][..pair], frames) {
                        strip.process(&sum, 0, frames, false, jam, bus, delay, meter);
                    }
                } else {
                    let (heard, solo) = match strip.into {
                        Some(b) => (&mut self.buses[b * pair..][..pair], false),
                        None if strip.jam => (&mut *jam, false),
                        None => (&mut *monitor, any_solo),
                    };
                    strip.process(input, offset, frames, solo, heard, bus, delay, meter);
                }
            }
        }
    }

    fn render(&mut self, input: &Planar<'_>, output: &mut Planar<'_>, offset: usize, frames: usize) {
        for (i, strip) in self.graph.strips.iter_mut().enumerate() {
            // marked told only once the event is in the ring, so a full ring retries next block
            if let Some(frames) = strip.update_latency()
                && self
                    .events
                    .push(Event::Latency {
                        strip: StripIndex(i),
                        frames,
                    })
                    .is_ok()
            {
                strip.reported(frames);
            }
        }
        self.run_strips(input, offset, frames);
        let monitor = &mut self.monitor_bus[..2 * frames];
        let call = &mut self.call_bus[..2 * frames];
        let instrument = &mut self.instrument_bus[..2 * frames];
        let jam = &mut self.jam_bus[..2 * frames];
        if self.tapping {
            tap(&mut self.taps, &self.graph.strips, input, offset, frames);
        }

        guard(instrument, GUARD);
        let instrument_peak = peak(instrument);
        finish(&mut self.instrument_protect, instrument, frames);
        // Nobody may read it (no strip on it, or a core without the track): a full ring drops quietly.
        put(&mut self.instrument, instrument);
        guard(jam, GUARD);
        let (from, to) = self.jam_gain;
        let step = (to - from) / frames as f32;
        for (i, x) in jam.iter_mut().enumerate() {
            *x *= from + step * (i % frames + 1) as f32;
        }
        self.jam_gain.0 = to;
        if self.graph.strips.iter().any(|s| s.jam) {
            put(&mut self.jam, jam);
        }
        guard(call, GUARD);
        let call_peak = peak(call);
        if self.direct {
            guard(call, 1.0); // as captured; a float device past full scale still stops there
        } else {
            finish(&mut self.call_protect, call, frames);
        }
        if !put(&mut self.call, call) {
            self.meters.dropped(frames);
        }

        let start = self.master;
        self.master = if self.monitor_on { 1.0 } else { 0.0 };
        let step = (self.master - start) / frames as f32;
        for (i, x) in monitor.iter_mut().enumerate() {
            *x *= start + step * (i % frames + 1) as f32;
        }
        for (x, j) in monitor.iter_mut().zip(&*jam) {
            *x += j;
        }
        guard(monitor, 1.0); // the clamp: the monitor is the only output a speaker hears
        let (call_meter, monitor_meter) = self.meters.bus_peaks();
        // To call's meter: the louder of the two tracks friends get, before Protect, so an over still shows
        self.call_peak
            .update(call_peak.max(instrument_peak), frames, call_meter);
        self.monitor_peak.update(peak(monitor), frames, monitor_meter);
        let (ml, mr) = monitor.split_at(frames);
        for ch in 0..output.channels() {
            let Some(out) = output.channel_mut(ch).and_then(|c| c.get_mut(offset..offset + frames)) else {
                continue;
            };
            match ch.checked_sub(self.first_output) {
                Some(0) => out.copy_from_slice(ml),
                Some(1) => out.copy_from_slice(mr),
                _ => out.fill(0.0),
            }
        }
    }
}

/// `bus` (left, then right) into `ring`, interleaved; false, and nothing of it, when it doesn't fit.
fn put(ring: &mut Producer<f32>, bus: &[f32]) -> bool {
    if ring.slots() < bus.len() {
        return false;
    }
    let (l, r) = bus.split_at(bus.len() / 2);
    for (a, b) in l.iter().zip(r) {
        let _ = ring.push(*a);
        let _ = ring.push(*b);
    }
    true
}

/// A call bus's last stages, as today's `makeBus`: Protect, then the soft clip WebRTC's 16 bits need (pf-dsp).
fn finish(protect: &mut Fx<Protect>, bus: &mut [f32], frames: usize) {
    let (l, r) = bus.split_at_mut(frames);
    protect.process(l, Some(r));
    for x in bus {
        *x = soft_clip(*x);
    }
}

impl Engine {
    /// Exchanges the taps for `taps` (on the audio thread: nothing is allocated or freed here).
    pub fn swap_taps(&mut self, taps: &mut Vec<Tap>) {
        std::mem::swap(&mut self.taps, taps);
    }

    /// Whether the taps copy from the next block on: a take starts and ends on a block's edge.
    pub fn set_tapping(&mut self, on: bool) {
        self.tapping = on;
    }
}

/// Copies each tapped strip's last `frames` (its input read from `input` at `offset`) into its tap's ring (a full
/// ring drops them, and says so before the next that fit).
fn tap(taps: &mut [Tap], strips: &[Strip], input: &Planar<'_>, offset: usize, frames: usize) {
    for tap in taps {
        let Some(strip) = strips.get(tap.strip) else {
            continue;
        };
        let mut fits = tap.ring.slots() >= 2 * frames;
        if fits && tap.owed > 0 {
            let gap = Gap {
                at: tap.sent,
                frames: tap.owed,
            };
            fits = tap.gaps.push(gap).is_ok();
        }
        if !fits {
            tap.owed += frames as u64;
            continue;
        }
        tap.owed = 0;
        tap.sent += frames as u64;
        // room was checked
        if tap.dry {
            for i in 0..frames {
                let [a, b] = strip.dry(input, offset, i);
                let _ = tap.ring.push(a);
                let _ = tap.ring.push(b);
            }
        } else {
            let (l, r) = strip.rendered(frames);
            for (a, b) in l.iter().zip(r) {
                let _ = tap.ring.push(*a);
                let _ = tap.ring.push(*b);
            }
        }
    }
}

impl AudioCallback for Engine {
    fn process(&mut self, input: &Planar<'_>, output: &mut Planar<'_>) {
        if !std::mem::take(&mut self.begun) {
            self.drain_commands();
        }
        if !self.warm && self.graph.strips.iter().any(Strip::has_denoise) {
            // RNNoise's FFT plans are per thread: made the block its strip arrives (as the stream starts), not at
            // its first frame of sound, mid-song
            pf_dsp::Denoise::warm_thread();
            self.warm = true;
        }
        let frames = output.frames();
        let mut offset = 0;
        while offset < frames {
            let n = (frames - offset).min(MAX_BLOCK);
            self.render(input, output, offset, n);
            offset += n;
        }
        self.finish_edit();
    }
}

impl Controller {
    /// Queues a command; hands it back when the ring is full.
    ///
    /// Before a command that hands something back (a graph, a `Place`), it drops what the audio thread already
    /// let go of. Each command hands back at most one thing, so the garbage ring, twice the command ring, never
    /// fills and the engine never has to hold up Deafen, a fader or an edit for room.
    pub fn send(&mut self, command: Command) -> Result<(), Command> {
        if matches!(command, Command::Graph(_) | Command::Edit(Edit::Place { .. })) {
            self.collect_garbage();
        }
        self.commands.push(command).map_err(|rtrb::PushError::Full(c)| c)
    }

    /// The next event, if any.
    pub fn event(&mut self) -> Option<Event> {
        self.events.pop().ok()
    }

    /// Drops what the audio thread let go of (old graphs, replaced inserts). Call it from a normal thread.
    pub fn collect_garbage(&mut self) {
        while self.garbage.pop().is_ok() {}
    }

    /// Protect's largest gain reduction on either call bus since the last call, in dB (≤ 0), for the master
    /// meter's amber bar. One reader: taking it starts it over.
    pub fn take_protect_reduction_db(&self) -> f32 {
        self.protect.take_gain_reduction_db()
    }

    /// The meters, for the 30 Hz feed.
    pub fn meters(&self) -> &Meters {
        &self.meters
    }

    /// The call bus as interleaved stereo at 48 kHz, for the call's re-blocking FIFO.
    pub fn call_out(&mut self) -> &mut Consumer<f32> {
        &mut self.call
    }

    /// Hands the call bus's reader to another thread, e.g. pf-engine's callback, which forwards it into shared
    /// memory right after each block; [`Controller::call_out`] reads nothing after this.
    pub fn take_call_out(&mut self) -> Consumer<f32> {
        std::mem::replace(&mut self.call, RingBuffer::new(0).1) // capacity 0 allocates nothing
    }

    /// Hands the instrument track's reader (interleaved stereo at 48 kHz) to another thread, as
    /// [`Controller::take_call_out`] does the call bus's.
    pub fn take_instrument_out(&mut self) -> Consumer<f32> {
        std::mem::replace(&mut self.instrument, RingBuffer::new(0).1)
    }

    /// Hands over the reader of the jam tracks' racks ([`Strip::on_jam_track`]) as they're heard (interleaved stereo
    /// at 48 kHz, no block while there are none).
    pub fn take_jam_out(&mut self) -> Consumer<f32> {
        std::mem::replace(&mut self.jam, RingBuffer::new(0).1)
    }
}

#[cfg(test)]
mod tests;
