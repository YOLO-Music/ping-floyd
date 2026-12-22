//! What runs beside the open device (#979): stereo sources on clocks of their own feed strips as extra inputs (an
//! app's sound, another device's input such as a virtual cable), and friends, Hear, the app's sounds and the song
//! can play on another device's output. Each crosses clocks through a ring read at a steered rate (±0.2%, as today's
//! app worklet), so neither side waits on the other and drift never builds up. ADR-032: nothing in a callback here
//! allocates, frees, locks or makes a syscall.

use pf_audio::{AudioCallback, BufferSize, Planar, SampleRate, StreamConfig};
use pf_audio_io::policy::{self, Api, Opened, Stopped};
use pf_audio_io::{DeviceId, Stream};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::wire::{AuxSource, BackendKind, OutputSpec};

/// Aux slots: stereo sources beside the device, read by strips as `InputSpec::Aux`.
pub const AUX: usize = 4;
/// The input channel of aux slot 0's left side: slot `k` is the pair from `AUX_BASE + 2k`, past any interface's own.
pub(crate) const AUX_BASE: usize = 64;
/// The longest block the edge takes; a longer one plays without the aux sources and the output elsewhere.
const MAX_FRAMES: usize = 4_096;
/// Steering's most, either way: ±0.2% of the rate, inaudible as pitch (today's app worklet).
const MAX_STEER: f64 = 0.002;
/// How long the fill is averaged over before steering on it, in frames (half a second): blocks make it a sawtooth.
const SMOOTH: f64 = 24_000.0;
/// A side ring's room, in frames: far past any target, so a writer never waits.
const RING_FRAMES: usize = 32_768;
/// The ramp over a jump in a source's sound (its start, a gap, a skip), in frames (1.3 ms): a click otherwise.
const FADE: u16 = 64;
/// Plugs on their way to the callback at once.
const PLUGS: usize = 16;
/// A process loopback's packets: 10 ms at 48 kHz.
const LOOPBACK_BLOCK: usize = 480;

/// Reads interleaved stereo from another clock's ring at a rate steered to hold its fill at a target: twice the
/// larger of the writer's and the reader's blocks. Silent until the ring holds the target, and again after it runs
/// dry; a backlog past four targets (a stall) is skipped back to the target. Each such jump is ramped over ([`FADE`]).
pub(crate) struct Steer {
    ring: Consumer<f32>,
    /// The writer's block, in frames.
    writes: usize,
    target: usize,
    /// The fill, averaged.
    fill: f64,
    ratio: f64,
    /// Where between `hist[1]` and `hist[2]` the next frame is read.
    frac: f64,
    hist: [[f32; 2]; 4],
    primed: bool,
    /// The last frame it gave, and the one a jump ramps away from, for `ramp` more frames.
    last: [f32; 2],
    hold: [f32; 2],
    ramp: u16,
    /// Blocks it ran dry, for the tests.
    dry: u64,
}

impl Steer {
    /// Reads `ring`, written `writes` frames at a time.
    pub(crate) fn new(ring: Consumer<f32>, writes: usize) -> Self {
        Self {
            ring,
            writes: writes.max(1),
            target: 0,
            fill: 0.0,
            ratio: 1.0,
            frac: 0.0,
            hist: [[0.0; 2]; 4],
            primed: false,
            last: [0.0; 2],
            hold: [0.0; 2],
            ramp: 0,
            dry: 0,
        }
    }

    /// Fills `left` and `right` (the same length) with the next frames.
    pub(crate) fn read(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.steer(left, right);
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            if self.ramp > 0 {
                let old = f32::from(self.ramp) / f32::from(FADE);
                *l += old * (self.hold[0] - *l);
                *r += old * (self.hold[1] - *r);
                self.ramp -= 1;
            }
            self.last = [*l, *r];
        }
    }

    /// The sound jumps from here: ramped from the last frame given.
    fn jump(&mut self) {
        (self.hold, self.ramp) = (self.last, FADE);
    }

    fn steer(&mut self, left: &mut [f32], right: &mut [f32]) {
        let frames = left.len().min(right.len());
        self.target = self.target.max(2 * self.writes.max(frames));
        let mut avail = self.ring.slots() / 2;
        if avail > 4 * self.target + frames {
            // a stall's backlog: back to the target at once, rather than play it late
            let skip = avail - self.target;
            if let Ok(chunk) = self.ring.read_chunk(2 * skip) {
                chunk.commit_all();
            }
            avail = self.target;
            self.fill = avail as f64;
            self.jump();
        }
        if !self.primed {
            if avail < self.target {
                left.fill(0.0);
                right.fill(0.0);
                return;
            }
            self.primed = true;
            self.jump();
            self.fill = avail as f64;
        }
        self.fill += (frames as f64 / SMOOTH).min(1.0) * (avail as f64 - self.fill);
        let error = (self.fill - self.target as f64) / self.target as f64;
        self.ratio = 1.0 + (error * MAX_STEER).clamp(-MAX_STEER, MAX_STEER);
        let need = (self.frac + self.ratio * frames as f64) as usize;
        if need > avail {
            left.fill(0.0);
            right.fill(0.0);
            self.primed = false;
            self.jump();
            self.dry += 1;
            return;
        }
        // one frame spare against rounding; only what's used is taken
        let Ok(chunk) = self.ring.read_chunk(2 * (need + 1).min(avail)) else {
            return;
        };
        let (head, tail) = chunk.as_slices();
        let mut src = head.iter().chain(tail).copied();
        let mut used = 0;
        for (to_l, to_r) in left.iter_mut().zip(right.iter_mut()).take(frames) {
            let t = self.frac as f32;
            let hist = &self.hist;
            *to_l = hermite(hist[0][0], hist[1][0], hist[2][0], hist[3][0], t);
            *to_r = hermite(hist[0][1], hist[1][1], hist[2][1], hist[3][1], t);
            self.frac += self.ratio;
            while self.frac >= 1.0 {
                self.frac -= 1.0;
                let next = match (src.next(), src.next()) {
                    (Some(sl), Some(sr)) => {
                        used += 1;
                        [sl, sr]
                    }
                    _ => self.hist[3], // rounding ran one past: hold
                };
                self.hist.rotate_left(1);
                self.hist[3] = next;
            }
        }
        chunk.commit(2 * used);
    }
}

/// How many frames a [`Steer`] holds its source back on average, written `writes` and read `reads` at a time: its
/// target fill, half a written block (a frame waits in its block until the block is whole; the clocks drift through
/// every phase), and the interpolation's two frames (`hist[3]` in, read at `hist[1]`).
fn steered(writes: usize, reads: usize) -> usize {
    2 * writes.max(reads) + writes / 2 + 2
}

/// The 4-point cubic Hermite (Catmull-Rom) between `y1` and `y2` at `t`: `y1` itself at 0, so a ratio of exactly 1
/// passes the samples through two frames late.
fn hermite(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * t + c2) * t + c1) * t + y1
}

/// Writes `frames` frames of `l` and `r` (silence for a missing side) interleaved into `ring`; what doesn't fit is
/// dropped (the reader's skip deals with a backlog, its prime with a gap).
fn push(ring: &mut Producer<f32>, l: Option<&[f32]>, r: Option<&[f32]>, frames: usize) {
    let n = frames.min(ring.slots() / 2);
    if let Ok(chunk) = ring.write_chunk_uninit(2 * n) {
        let side = |s: Option<&[f32]>, i: usize| s.and_then(|s| s.get(i)).copied().unwrap_or(0.0);
        chunk.fill_from_iter((0..2 * n).map(|i| if i % 2 == 0 { side(l, i / 2) } else { side(r, i / 2) }));
    }
}

/// What the host hands the device's callback, between blocks.
pub(crate) enum Plug {
    /// An aux slot's reader, or `None` to empty it.
    In(usize, Option<Steer>),
    /// Where the monitor pair goes instead of the device's outputs, or `None` for back on them.
    Out(Option<Producer<f32>>),
}

/// What the callback hands back to be dropped off the audio thread.
#[allow(dead_code, reason = "held only to be dropped on the host's thread")]
pub(crate) enum Unplugged {
    In(Steer),
    Out(Producer<f32>),
}

/// The host's end of an [`Edge`]'s plugs.
pub(crate) struct Plugs {
    to: Producer<Plug>,
    back: Consumer<Unplugged>,
}

impl Plugs {
    /// Hands `plug` to the callback; `false` when its queue is full (the device stalled), the plug then dropped.
    pub(crate) fn plug(&mut self, plug: Plug) -> bool {
        self.collect();
        self.to.push(plug).is_ok()
    }

    /// Drops what the callback let go of.
    pub(crate) fn collect(&mut self) {
        while self.back.pop().is_ok() {}
    }
}

/// The device's callback wrapped: `inner` (the engine, at 48 kHz) sees the device's inputs with the aux slots after
/// them from [`AUX_BASE`], and plays its monitor pair on the device's outputs or into another device's ring.
pub(crate) struct Edge {
    inner: Box<dyn AudioCallback>,
    plugs: Consumer<Plug>,
    back: Producer<Unplugged>,
    ins: [Option<Steer>; AUX],
    out: Option<Producer<f32>>,
    /// The inputs inner sees, planar: the device's, silence to [`AUX_BASE`], then the slots.
    input: Vec<f32>,
    /// The (frames, device inputs) `input`'s silent channels were laid out for.
    laid: (usize, usize),
    /// The monitor pair, planar, while it plays elsewhere.
    pair: Vec<f32>,
}

/// `inner` wrapped, with the host's end of its plugs.
pub(crate) fn edge(inner: Box<dyn AudioCallback>) -> (Edge, Plugs) {
    let (to, plugs) = RingBuffer::new(PLUGS);
    let (back, from) = RingBuffer::new(2 * PLUGS + AUX + 1); // never full: each plug hands back at most one
    let edge = Edge {
        inner,
        plugs,
        back,
        ins: [const { None }; AUX],
        out: None,
        input: vec![0.0; (AUX_BASE + 2 * AUX) * MAX_FRAMES],
        laid: (0, 0),
        pair: vec![0.0; 2 * MAX_FRAMES],
    };
    (edge, Plugs { to, back: from })
}

impl Edge {
    fn take_plugs(&mut self) {
        while let Ok(plug) = self.plugs.pop() {
            let old = match plug {
                Plug::In(k, s) => self
                    .ins
                    .get_mut(k)
                    .and_then(|slot| std::mem::replace(slot, s))
                    .map(Unplugged::In),
                Plug::Out(p) => std::mem::replace(&mut self.out, p).map(Unplugged::Out),
            };
            if let Some(old) = old {
                let _ = self.back.push(old); // sized never to be full
            }
        }
    }
}

impl AudioCallback for Edge {
    fn process(&mut self, input: &Planar<'_>, output: &mut Planar<'_>) {
        self.take_plugs();
        let frames = output.frames();
        let aux = frames <= MAX_FRAMES && self.ins.iter().any(Option::is_some);
        let elsewhere = frames <= MAX_FRAMES && self.out.is_some();
        if !aux && !elsewhere {
            return self.inner.process(input, output);
        }
        let extended;
        let input = if aux {
            let mine = input.channels().min(AUX_BASE);
            let buf = &mut self.input[..(AUX_BASE + 2 * AUX) * frames];
            if self.laid != (frames, mine) {
                buf.fill(0.0); // nothing else writes the channels between the device's and the slots
                self.laid = (frames, mine);
            }
            for c in 0..mine {
                if let Some(from) = input.channel(c) {
                    buf[c * frames..(c + 1) * frames].copy_from_slice(from);
                }
            }
            let slots = buf[AUX_BASE * frames..].chunks_exact_mut(2 * frames);
            for (steer, pair) in self.ins.iter_mut().zip(slots) {
                match steer {
                    Some(s) => {
                        let (l, r) = pair.split_at_mut(frames);
                        s.read(l, r);
                    }
                    None => pair.fill(0.0),
                }
            }
            extended = Planar::try_new(buf, frames);
            match &extended {
                Some(p) => p,
                None => input,
            }
        } else {
            input
        };
        match (&mut self.out, elsewhere) {
            (Some(ring), true) => {
                let pair = &mut self.pair[..2 * frames];
                pair.fill(0.0);
                if let Some(mut p) = Planar::try_new(pair, frames) {
                    self.inner.process(input, &mut p);
                }
                let (l, r) = pair.split_at(frames);
                push(ring, Some(l), Some(r), frames);
                output.silence();
            }
            _ => self.inner.process(input, output),
        }
    }
}

/// A side device's input into a ring: two channels from `first` (one on both sides on a mono device).
struct Feed {
    ring: Producer<f32>,
    first: usize,
    /// `first` alone, on both sides.
    mono: bool,
}

impl AudioCallback for Feed {
    fn process(&mut self, input: &Planar<'_>, output: &mut Planar<'_>) {
        output.silence();
        let l = input.channel(self.first);
        let r = input.channel(self.first + 1).filter(|_| !self.mono).or(l);
        push(&mut self.ring, l, r, input.frames());
    }
}

/// The monitor pair out of a ring onto a side device's outputs from `first` (one, mixed, on a mono device).
struct Drain {
    steer: Steer,
    first: usize,
    spare: Vec<f32>,
}

impl AudioCallback for Drain {
    fn process(&mut self, _: &Planar<'_>, output: &mut Planar<'_>) {
        output.silence();
        let frames = output.frames().min(MAX_FRAMES);
        let mut pair = output.channels_mut().skip(self.first);
        match (pair.next(), pair.next()) {
            (Some(l), Some(r)) => self.steer.read(&mut l[..frames], &mut r[..frames]),
            (Some(l), None) => {
                let r = &mut self.spare[..frames];
                self.steer.read(&mut l[..frames], r);
                for (x, y) in l.iter_mut().zip(r.iter()) {
                    *x = 0.5 * (*x + y);
                }
            }
            _ => {
                let (l, r) = self.spare.split_at_mut(MAX_FRAMES);
                self.steer.read(&mut l[..frames], &mut r[..frames]); // keeps its pace with nowhere to play
            }
        }
    }
}

/// A source running beside the device; dropping it stops it.
pub(crate) struct Side {
    keep: Keep,
    /// What it is, for the app: the device's or the app's name.
    pub(crate) name: String,
    api: Api,
    /// An input's own delay before its ring (the driver's and converting's); an output's whole delay after the
    /// device's callback (the ring's, converting's and the driver's): 48 kHz frames.
    own: f64,
    /// Its writer's block, in 48 kHz frames.
    writes: usize,
}

#[allow(dead_code, reason = "held to keep it running")]
enum Keep {
    Stream(Box<dyn Stream>),
    App(pf_capture::Running),
}

impl Side {
    /// How late an input's sound reaches its strip, in 48 kHz frames, on a device read `block` frames at a time: its
    /// own delay and the ring's ([`steered`]).
    pub(crate) fn delay(&self, block: usize) -> f64 {
        self.own + steered(self.writes, block) as f64
    }

    /// How late an output plays the monitor pair after the device's callback renders it, in 48 kHz frames.
    pub(crate) fn late(&self) -> f64 {
        self.own
    }

    /// What its device said when it stopped by itself, in plain words; never for an app (its sound just ends).
    pub(crate) fn stopped(&self) -> Option<String> {
        match &self.keep {
            Keep::Stream(s) => Stopped::of(&**s).map(|why| why.says(&self.name, self.api)),
            Keep::App(_) => None,
        }
    }
}

/// Starts an aux source, with the reader for its slot.
pub(crate) fn start_in(source: &AuxSource) -> Result<(Side, Steer), String> {
    match source {
        AuxSource::App { name } => start_app(name),
        AuxSource::Device {
            backend,
            id,
            first_input,
            mono,
        } => {
            let (first, mono) = (*first_input, *mono);
            let mut reader = None;
            let mut make = || -> Box<dyn AudioCallback> {
                let (ring, r) = RingBuffer::new(2 * RING_FRAMES);
                reader = Some(r);
                Box::new(Feed { ring, first, mono })
            };
            let (opened, name, api) = open_side(*backend, id, true, &mut make)?;
            let writes = block(&opened);
            let steer = Steer::new(reader.ok_or("the device opened without a callback")?, writes);
            // an inputs-only stream's report is its input's
            let rate = f64::from(opened.config.sample_rate.0.max(1));
            let reported = (opened.stream.reported_latency_frames()).map_or(0.0, |f| f64::from(f) * 48_000.0 / rate);
            let own = reported + crate::convert::delays(opened.config).0 as f64;
            Ok((
                Side {
                    keep: Keep::Stream(opened.stream),
                    api,
                    name,
                    own,
                    writes,
                },
                steer,
            ))
        }
    }
}

/// Starts the output on another device, with the ring the device's callback writes the monitor pair into.
pub(crate) fn start_out(spec: &OutputSpec, pace: usize) -> Result<(Side, Producer<f32>), String> {
    let mut writer = None;
    let first = spec.first_output;
    let mut make = || -> Box<dyn AudioCallback> {
        let (w, ring) = RingBuffer::new(2 * RING_FRAMES);
        writer = Some(w);
        Box::new(Drain {
            steer: Steer::new(ring, pace),
            first,
            spare: vec![0.0; 2 * MAX_FRAMES],
        })
    };
    let (opened, name, api) = open_side(spec.backend, &spec.id, false, &mut make)?;
    let writer = writer.ok_or("the device opened without a callback")?;
    Ok((
        Side {
            own: out_late(&opened, pace),
            keep: Keep::Stream(opened.stream),
            api,
            name,
            writes: pace,
        },
        writer,
    ))
}

/// How late an outputs-only stream plays what a callback of `pace` frames writes into its ring: the ring's hold
/// ([`steered`]), converting's and the driver's report (an outputs-only stream's is its output's).
fn out_late(opened: &Opened, pace: usize) -> f64 {
    let rate = f64::from(opened.config.sample_rate.0.max(1));
    let reported = (opened.stream.reported_latency_frames()).map_or(0.0, |f| f64::from(f) * 48_000.0 / rate);
    reported + crate::convert::delays(opened.config).1 as f64 + steered(pace, block(opened)) as f64
}

/// An opened stream's block in 48 kHz frames.
pub(crate) fn block(opened: &Opened) -> usize {
    let rate = u64::from(opened.config.sample_rate.0.max(1));
    (opened.config.buffer.frames() as u64 * u64::from(SampleRate::ENGINE.0) / rate) as usize
}

/// Opens device `id` for its inputs (or outputs) alone, shared on Windows, at 48 kHz or converted.
fn open_side(
    kind: BackendKind,
    id: &str,
    inputs: bool,
    make: &mut dyn FnMut() -> Box<dyn AudioCallback>,
) -> Result<(Opened, String, Api), String> {
    let b = crate::host::backend(kind)?;
    let listed = b.devices().map_err(|e| e.to_string())?;
    let d = listed
        .into_iter()
        .find(|d| d.id.0 == id)
        .ok_or("That device isn't connected now. Plug it in, then pick it again.")?;
    let (ins, outs) = if inputs { (d.inputs, 0) } else { (0, d.outputs) };
    if ins + outs == 0 {
        let what = if inputs { "inputs" } else { "outputs" };
        return Err(format!("{} has no {what}.", d.name));
    }
    let buffer = if d.buffer_sizes.contains(&BufferSize::F128) {
        BufferSize::F128
    } else {
        d.buffer_sizes.first().copied().unwrap_or(BufferSize::F128)
    };
    let config = StreamConfig {
        sample_rate: SampleRate::ENGINE,
        buffer,
        inputs: ins,
        outputs: outs,
    };
    let api = if kind == BackendKind::CoreAudio {
        Api::CoreAudio
    } else {
        Api::WindowsAudio
    };
    #[cfg(windows)]
    if kind == BackendKind::Wasapi {
        // shared: a virtual cable or speakers stay usable by the DAW and every other app
        return crate::host::at_48k(config, make, |config, make| {
            pf_audio_io::windows::open_windows_audio(&d.id, config, true, make)
        })
        .map(|o| (o, d.name.clone(), api))
        .map_err(|e| policy::open_failed(&d.name, api, &e));
    }
    let device = DeviceId(d.id.0.clone());
    crate::host::at_48k(config, make, |config, make| {
        Ok(Opened {
            stream: b.open(&device, config, make())?,
            path: b.name(),
            config,
            refused: None,
        })
    })
    .map(|o| (o, d.name.clone(), api))
    .map_err(|e| policy::open_failed(&d.name, api, &e))
}

/// An app's sound by its process name: its running window's whole process tree.
fn start_app(name: &str) -> Result<(Side, Steer), String> {
    let sources = pf_capture::list_sources().map_err(|e| e.to_string())?;
    let source = sources
        .iter()
        .find(|s| s.kind == pf_capture::SourceKind::Window && s.app.eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("{name} isn't running (or has no window). Start it, then pick it again."))?;
    let stream = pf_capture::start_app_audio(source).map_err(|e| format!("{name}'s sound can't be captured ({e})."))?;
    Ok((
        Side {
            keep: Keep::App(stream.running),
            name: name.to_owned(),
            api: Api::WindowsAudio,
            own: 0.0, // its packets wait in the ring as a block (see steered); what the app adds, the offset field
            writes: LOOPBACK_BLOCK,
        },
        Steer::new(stream.ring, LOOPBACK_BLOCK),
    ))
}

#[cfg(test)]
#[allow(clippy::float_cmp, clippy::cast_precision_loss)] // exact values are the point
mod tests {
    use assert_no_alloc::assert_no_alloc;
    use pf_audio::{AudioCallback, Planar};
    use rtrb::RingBuffer;

    use super::{AUX, AUX_BASE, Plug, Steer, edge, push, steered};

    /// #1323: the monitor on another device is heard as late as that device's ring holds it (written a block of the
    /// device's at a time, read one of its own) plus its driver's and converting's (none on the null device).
    #[test]
    fn an_output_elsewhere_is_as_late_as_its_ring_and_driver() {
        let spec = crate::wire::OutputSpec {
            backend: crate::wire::BackendKind::Null,
            id: "null".into(),
            first_output: 0,
        };
        let (side, _ring) = super::start_out(&spec, 64).unwrap();
        assert_eq!(side.late(), steered(64, 128) as f64, "written 64 at a time, read 128");
    }

    /// A strip on one input of a second device plays it on both sides; a pair keeps its sides.
    #[test]
    fn a_second_devices_pair_or_one_input_is_read() {
        let mut input = vec![0.1, 0.1, 0.2, 0.2, 0.3, 0.3, 0.4, 0.4]; // four inputs, two frames
        for (first, mono, want) in [(2, false, [0.3, 0.4]), (3, true, [0.4, 0.4]), (3, false, [0.4, 0.4])] {
            let (ring, mut r) = RingBuffer::new(8);
            let mut out = vec![0.0; 4];
            super::Feed { ring, first, mono }.process(
                &Planar::try_new(&mut input, 2).unwrap(),
                &mut Planar::try_new(&mut out, 2).unwrap(),
            );
            assert_eq!([r.pop().unwrap(), r.pop().unwrap()], want, "{first} {mono}");
        }
    }

    /// Any input records (#1125): a take from an aux source is placed by how long the ring holds it back, on
    /// average over where a sound falls in the blocks (each block reaches the ring once it's whole).
    #[test]
    fn a_steered_source_arrives_as_late_as_its_delay_says() {
        const GAP: usize = 4_801; // clicks at every phase of both blocks
        for (writes, reads) in [(480, 128), (128, 480), (441, 256), (480, 97)] {
            let (mut w, r) = RingBuffer::new(2 * 32_768);
            let mut steer = Steer::new(r, writes);
            let (mut l, mut rr) = (vec![0.0; reads], vec![0.0; reads]);
            let (end, from) = (130 * 48_000, 120 * 48_000); // past steering's settling
            let mut out = Vec::with_capacity(end + reads);
            let (mut written, mut read) = (0, 0);
            while read < end {
                while written + writes <= read {
                    for f in written..written + writes {
                        let x = if f >= from && (f - from) % GAP == 0 { 1.0 } else { 0.0 };
                        w.push(x).unwrap();
                        w.push(x).unwrap();
                    }
                    written += writes;
                }
                steer.read(&mut l, &mut rr);
                out.extend_from_slice(&l);
                read += reads;
            }
            let lates: Vec<usize> = (from..end - GAP)
                .step_by(GAP)
                .map(|c| {
                    let span = &out[c..c + GAP];
                    let top = span.iter().copied().fold(0.0, f32::max);
                    span.iter().position(|&x| x == top).unwrap()
                })
                .collect();
            let mean = lates.iter().sum::<usize>() as f64 / lates.len() as f64;
            let want = steered(writes, reads) as f64;
            // locked clocks meet in fewer phases: the mean is off by up to half their common step
            let step = (1..=writes.min(reads))
                .rev()
                .find(|g| writes % g == 0 && reads % g == 0)
                .unwrap();
            let off = (mean - want).abs();
            assert!(
                off <= (step / 2 + 2) as f64,
                "{writes}/{reads}: {mean} (want {want}), {lates:?}"
            );
        }
    }

    /// A writer at `ppm` off the reader's clock, in blocks of `writes`, read in blocks of `reads`, for `secs`, of a
    /// slow sine: the reader's dry blocks once primed, its fill at the end, and its largest step frame to frame.
    fn drift(ppm: f64, writes: usize, reads: usize, secs: f64) -> (u64, usize, f32) {
        let (mut w, r) = RingBuffer::new(2 * 32_768);
        let mut steer = Steer::new(r, writes);
        let (mut l, mut rr) = (vec![0.0; reads], vec![0.0; reads]);
        let (mut written, mut read) = (0.0_f64, 0.0_f64);
        let (mut x, mut worst, mut last) = (0u64, 0f32, 0f32);
        let mut block = vec![0.0; writes];
        while read < secs * 48_000.0 {
            // the writer runs on its own clock: a block whenever its time has come
            while written <= read * (1.0 + ppm * 1e-6) {
                for (i, s) in block.iter_mut().enumerate() {
                    // the phase in f64: an f32 sample index past a few million steps by half a sample
                    *s = (((x + i as u64) as f64 * 0.001) % std::f64::consts::TAU).sin() as f32;
                }
                x += writes as u64;
                push(&mut w, Some(&block), Some(&block), writes);
                written += writes as f64;
            }
            assert_no_alloc(|| steer.read(&mut l, &mut rr));
            for &s in &l {
                if read > 4_800.0 {
                    worst = worst.max((s - last).abs()); // past the ramp it starts with
                }
                last = s;
            }
            read += reads as f64;
        }
        (steer.dry, steer.ring.slots() / 2, worst)
    }

    #[test]
    fn a_drifting_clock_is_steered_without_running_dry_or_piling_up() {
        for ppm in [-500.0, -100.0, 0.0, 100.0, 500.0] {
            let (dry, fill, worst) = drift(ppm, 480, 128, 120.0);
            assert_eq!(dry, 0, "{ppm} ppm ran dry");
            assert!(fill <= 2 * 960, "{ppm} ppm piled up to {fill} frames");
            assert!(worst < 0.0011, "{ppm} ppm stepped {worst}: not a clean sine");
        }
        let (dry, ..) = drift(100.0, 128, 480, 60.0);
        assert_eq!(dry, 0, "a smaller writer than reader");
    }

    /// #1377's review (a Mac run's 0.25 tone peaked at 0.2815): a source that starts, runs dry or skips a backlog in the
    /// middle of its sound never clicks: no overshoot, no jump past what the sound itself makes.
    #[test]
    fn a_tone_never_clicks_at_its_start_a_gap_or_a_skip() {
        const N: usize = 128;
        let (mut w, r) = RingBuffer::new(2 * 32_768);
        let mut steer = Steer::new(r, N);
        let (mut l, mut rr) = (vec![0.0; N], vec![0.0; N]);
        let (mut at, mut last) = (27, 0.0_f32); // from its crest
        // how many blocks are written, then read: the tone runs, stops coming, comes back, then piles up
        for (what, rounds, writes, reads) in [
            ("its start", 20, 1, 1),
            ("the middle", 200, 1, 1),
            ("a gap", 1, 0, 9),
            ("after the gap", 20, 1, 1),
            ("a backlog", 1, 37, 1),
            ("after the backlog", 20, 1, 1),
        ] {
            let (mut peak, mut step) = (0.0_f32, 0.0_f32);
            for _ in 0..rounds {
                for _ in 0..writes {
                    let tone: Vec<f32> = (at..at + N)
                        .map(|i| 0.25 * (i as f64 * 440.0 / 48_000.0 * std::f64::consts::TAU).sin() as f32)
                        .collect();
                    push(&mut w, Some(&tone), Some(&tone), N);
                    at += N;
                }
                for _ in 0..reads {
                    steer.frac = 0.5; // the worst place between two samples
                    assert_no_alloc(|| steer.read(&mut l, &mut rr));
                    for &s in &l {
                        peak = peak.max(s.abs());
                        step = step.max((s - last).abs());
                        last = s;
                    }
                }
            }
            // the tone's own steps are 0.0144; a ramp's at most half of the tone's height over FADE beside them
            assert!(
                peak < 0.2505 && step < 0.025,
                "{what}: peak {peak}, largest step {step}"
            );
        }
    }

    #[test]
    fn a_stall_is_skipped_back_to_the_target_and_a_gap_waits_for_it() {
        let (mut w, r) = RingBuffer::new(2 * 32_768);
        let mut steer = Steer::new(r, 128);
        let (mut l, mut rr) = (vec![0.0; 128], vec![0.0; 128]);
        steer.read(&mut l, &mut rr);
        assert!(
            !steer.primed && l.iter().all(|&s| s == 0.0),
            "silent until it holds the target"
        );
        let ones = vec![1.0; 10_000];
        push(&mut w, Some(&ones), None, 10_000);
        steer.read(&mut l, &mut rr);
        assert!(steer.primed);
        assert!(steer.ring.slots() / 2 <= 256, "the backlog went");
        assert!(rr.iter().all(|&s| s == 0.0), "a missing side is silence");
        for _ in 0..4 {
            steer.read(&mut l, &mut rr);
        }
        assert!(
            !steer.primed && steer.dry == 1,
            "ran dry once, then waits for the target again"
        );
        assert!(l.iter().all(|&s| s == 0.0));
    }

    struct Copy;

    impl AudioCallback for Copy {
        // input 0 and the aux slot 1's left onto the pair
        fn process(&mut self, input: &Planar<'_>, output: &mut Planar<'_>) {
            let a = input.channel(0).map_or_else(Vec::new, <[f32]>::to_vec);
            let b = input.channel(AUX_BASE + 2).map_or_else(Vec::new, <[f32]>::to_vec);
            if let Some(l) = output.channel_mut(0) {
                l.copy_from_slice(&a);
            }
            if let Some(r) = output.channel_mut(1)
                && !b.is_empty()
            {
                r.copy_from_slice(&b);
            }
        }
    }

    #[test]
    fn the_edge_adds_aux_slots_and_sends_the_pair_elsewhere_without_allocating() {
        const N: usize = 128;
        let (mut cb, mut plugs) = edge(Box::new(Copy));
        let (mut w, r) = RingBuffer::new(2 * 8_192);
        let src = vec![0.5; 4 * N];
        push(&mut w, Some(&src), Some(&src), 4 * N);
        assert!(plugs.plug(Plug::In(1, Some(Steer::new(r, N)))));
        let (out_w, mut out_r) = RingBuffer::new(2 * 8_192);
        assert!(plugs.plug(Plug::Out(Some(out_w))));
        let mut input = vec![0.25; 2 * N];
        let mut output = vec![9.0; 2 * N];
        // the Copy callback allocates; the edge's own work is checked through it below
        let i = Planar::try_new(&mut input, N).unwrap();
        let mut o = Planar::try_new(&mut output, N).unwrap();
        cb.process(&i, &mut o);
        assert!(output.iter().all(|&s| s == 0.0), "the device's own outputs go silent");
        let got: Vec<f32> = (0..2 * N).map(|_| out_r.pop().unwrap_or(f32::NAN)).collect();
        assert!(
            got.iter().step_by(2).all(|&s| s == 0.25),
            "the device's input 0 on the left"
        );
        let right: Vec<f32> = got.iter().skip(1).step_by(2).copied().collect();
        assert!(
            right[64..].iter().all(|&s| (s - 0.5).abs() < 1e-3),
            "aux slot 1 on the right, once ramped in: {:?}",
            &right[56..]
        );
        // back on the device: unplugged, handed back, dropped here
        assert!(plugs.plug(Plug::Out(None)));
        assert!(plugs.plug(Plug::In(1, None)));
        let i = Planar::try_new(&mut input, N).unwrap();
        let mut o = Planar::try_new(&mut output, N).unwrap();
        cb.process(&i, &mut o);
        assert!(output[..N].iter().all(|&s| s == 0.25));
        assert!(
            output[N..].iter().all(|&s| s == 0.0),
            "no slot: nothing past the device's channels"
        );
        plugs.collect();
        assert_eq!(AUX, 4);
    }

    struct Quiet;

    impl AudioCallback for Quiet {
        fn process(&mut self, _: &Planar<'_>, output: &mut Planar<'_>) {
            output.silence();
        }
    }

    #[test]
    fn the_edge_with_every_slot_and_the_output_elsewhere_allocates_nothing() {
        const N: usize = 256;
        let (mut cb, mut plugs) = edge(Box::new(Quiet));
        let mut writers = Vec::new();
        for k in 0..AUX {
            let (w, r) = RingBuffer::new(2 * 8_192);
            writers.push(w);
            assert!(plugs.plug(Plug::In(k, Some(Steer::new(r, N)))));
        }
        let (out_w, _out_r) = RingBuffer::new(2 * 8_192);
        assert!(plugs.plug(Plug::Out(Some(out_w))));
        let mut input = vec![0.1; 8 * N];
        let mut output = vec![0.0; 2 * N];
        for round in 0..20 {
            for w in &mut writers {
                push(w, Some(&[0.2; N]), Some(&[0.3; N]), N);
            }
            if round == 10 {
                let (w, r) = RingBuffer::new(2 * 8_192);
                writers[0] = w;
                assert!(plugs.plug(Plug::In(0, Some(Steer::new(r, N))))); // a slot swapped while it runs
            }
            assert_no_alloc(|| {
                let i = Planar::try_new(&mut input, N).unwrap();
                let mut o = Planar::try_new(&mut output, N).unwrap();
                cb.process(&i, &mut o);
            });
        }
        plugs.collect();
    }
}
