//! The bindings and the trampoline against a fake driver object in this process: no device opens.
#![allow(clippy::float_cmp)] // exact rates are the point

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Mutex, PoisonError};

use pf_audio::{BufferSize, Planar};

use super::ffi::{Callbacks, ChannelInfo, ENGINE_VERSION, OVERLOAD, RESET_REQUEST, Raw, SELECTOR_SUPPORTED, Vtbl};
use super::*;

/// The ASIO slot and the trampoline are process-wide: one test at a time touches them.
static SERIAL: Mutex<()> = Mutex::new(());

/// Room for one half buffer of the largest size at 4 bytes a sample.
const HALF: usize = 256 * 4;

/// A driver object with one input and two outputs, run by the test's own calls.
#[repr(C)]
struct Fake {
    /// First, so the driver's pointer is the fake's.
    raw: Raw,
    sample_type: i32,
    rate: Cell<f64>,
    /// Refuses a new rate.
    locked: Cell<bool>,
    refs: Cell<i32>,
    started: Cell<bool>,
    stopped: Cell<bool>,
    disposed: Cell<bool>,
    output_ready: Cell<u32>,
    callbacks: Cell<*const Callbacks>,
    /// Three channels' two halves, `HALF` bytes each, in `create_buffers` order.
    memory: Box<[Cell<u8>]>,
}

impl Fake {
    fn new(sample_type: i32) -> Self {
        Self {
            raw: Raw { vtbl: &raw const VTBL },
            sample_type,
            rate: Cell::new(44_100.0),
            locked: Cell::new(false),
            refs: Cell::new(1),
            started: Cell::new(false),
            stopped: Cell::new(false),
            disposed: Cell::new(false),
            output_ready: Cell::new(0),
            callbacks: Cell::new(std::ptr::null()),
            memory: (0..3 * 2 * HALF).map(|_| Cell::new(0)).collect(),
        }
    }

    fn driver(&self) -> Driver {
        // SAFETY: the fake outlives the driver in every test, and holds the one reference.
        unsafe { Driver::from_raw(NonNull::from(&self.raw).cast()) }
    }

    /// Channel `c`'s half `h` (0 the input, 1 and 2 the outputs).
    fn half(&self, c: usize, h: usize) -> *mut u8 {
        Cell::as_ptr(&self.memory[(c * 2 + h) * HALF])
    }

    #[allow(clippy::mut_from_ref)] // Cells: written as the driver would
    fn bytes(&self, c: usize, h: usize) -> &mut [u8] {
        // SAFETY: inside `memory`; the trampoline isn't running while the test looks.
        unsafe { std::slice::from_raw_parts_mut(self.half(c, h), HALF) }
    }

    fn callbacks(&self) -> &'static Callbacks {
        // SAFETY: the driver got `&'static CALLBACKS`.
        unsafe { &*self.callbacks.get() }
    }
}

fn this<'a>(raw: *mut Raw) -> &'a Fake {
    // SAFETY: only ever called with a fake's pointer.
    unsafe { &*raw.cast::<Fake>() }
}

unsafe extern "system" fn release(raw: *mut Raw) -> u32 {
    let f = this(raw);
    f.refs.set(f.refs.get() - 1);
    f.refs.get().cast_unsigned()
}
unsafe extern "system" fn init(_: *mut Raw, _: *mut c_void) -> i32 {
    1
}
unsafe extern "system" fn error_message(_: *mut Raw, _: *mut u8) {}
unsafe extern "system" fn start_(raw: *mut Raw) -> i32 {
    this(raw).started.set(true);
    0
}
unsafe extern "system" fn stop(raw: *mut Raw) -> i32 {
    this(raw).stopped.set(true);
    0
}
unsafe extern "system" fn channels(_: *mut Raw, i: *mut i32, o: *mut i32) -> i32 {
    // SAFETY: the binding's out pointers.
    unsafe { (i.write(1), o.write(2)) };
    0
}
unsafe extern "system" fn latencies(_: *mut Raw, i: *mut i32, o: *mut i32) -> i32 {
    // SAFETY: as above.
    unsafe { (i.write(64), o.write(96)) };
    0
}
unsafe extern "system" fn buffer_size(_: *mut Raw, a: *mut i32, b: *mut i32, c: *mut i32, d: *mut i32) -> i32 {
    // SAFETY: as above: 64 to 256 in powers of two.
    unsafe { (a.write(64), b.write(256), c.write(128), d.write(-1)) };
    0
}
unsafe extern "system" fn can_sample_rate(_: *mut Raw, rate: f64) -> i32 {
    if rate == 48_000.0 || rate == 44_100.0 { 0 } else { -995 }
}
unsafe extern "system" fn sample_rate(raw: *mut Raw, rate: *mut f64) -> i32 {
    // SAFETY: as above.
    unsafe { rate.write(this(raw).rate.get()) };
    0
}
unsafe extern "system" fn set_sample_rate(raw: *mut Raw, rate: f64) -> i32 {
    let f = this(raw);
    if f.locked.get() {
        return -995;
    }
    f.rate.set(rate);
    0
}
unsafe extern "system" fn channel_info(raw: *mut Raw, info: *mut ChannelInfo) -> i32 {
    // SAFETY: as above.
    unsafe { (*info).sample_type = this(raw).sample_type };
    0
}
unsafe extern "system" fn create_buffers(
    raw: *mut Raw,
    infos: *mut BufferInfo,
    n: i32,
    frames: i32,
    callbacks: *const Callbacks,
) -> i32 {
    let f = this(raw);
    assert_eq!((n, frames), (3, 128));
    // SAFETY: the binding passes `n` entries.
    let infos = unsafe { std::slice::from_raw_parts_mut(infos, n as usize) };
    assert_eq!(
        infos.iter().map(|b| (b.is_input, b.channel)).collect::<Vec<_>>(),
        [(1, 0), (0, 0), (0, 1)]
    );
    for (c, b) in infos.iter_mut().enumerate() {
        b.buffers = [f.half(c, 0).cast(), f.half(c, 1).cast()];
    }
    f.callbacks.set(callbacks);
    0
}
unsafe extern "system" fn dispose_buffers(raw: *mut Raw) -> i32 {
    this(raw).disposed.set(true);
    0
}
unsafe extern "system" fn output_ready(raw: *mut Raw) -> i32 {
    let f = this(raw);
    f.output_ready.set(f.output_ready.get() + 1);
    0
}

static VTBL: Vtbl = Vtbl {
    _query_interface: 0,
    _add_ref: 0,
    release,
    init,
    _driver_name: 0,
    _driver_version: 0,
    error_message,
    start: start_,
    stop,
    channels,
    latencies,
    buffer_size,
    can_sample_rate,
    sample_rate,
    set_sample_rate,
    _clock_sources: 0,
    _set_clock_source: 0,
    _sample_position: 0,
    channel_info,
    create_buffers,
    dispose_buffers,
    _control_panel: 0,
    _future: 0,
    output_ready,
};

/// Doubles input 0 into every output.
struct Double;
impl AudioCallback for Double {
    fn process(&mut self, input: &Planar<'_>, output: &mut Planar<'_>) {
        let i = input.channel(0).unwrap_or_default();
        for o in output.channels_mut() {
            for (o, i) in o.iter_mut().zip(i) {
                *o = i * 2.0;
            }
        }
    }
}

fn config(buffer: BufferSize) -> StreamConfig {
    StreamConfig {
        sample_rate: SampleRate::ENGINE,
        buffer,
        inputs: 1,
        outputs: 2,
    }
}

fn decoded(fmt: SampleFormat, bytes: &[u8]) -> Vec<f32> {
    let mut out = vec![0.0; 128];
    fmt.decode(bytes, 1, 0, &mut out);
    out
}

#[test]
fn a_fake_driver_streams_both_halves_and_reports_its_events() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let fake = Fake::new(ffi::INT32_LSB);
    let stream = start(
        fake.driver(),
        "Fake ASIO",
        config(BufferSize::F128),
        Box::new(Double),
        OneStream::take().unwrap(),
    )
    .unwrap();
    assert!(fake.started.get());
    assert_eq!(fake.rate.get(), 48_000.0, "moved to the engine's rate");
    assert_eq!(stream.reported_latency_frames(), Some(160));
    assert_eq!(
        stream.reported_output_latency_frames(),
        Some(96),
        "the driver's output alone"
    );
    let fmt = SampleFormat::I32;
    let cb = fake.callbacks();

    // half 0 through buffer_switch, half 1 through the time-info one, neither allocating
    fmt.encode(&[0.25; 128], fake.bytes(0, 0), 1, 0);
    fmt.encode(&[-0.125; 128], fake.bytes(0, 1), 1, 0);
    assert_no_alloc::assert_no_alloc(|| {
        (cb.buffer_switch)(0, 1);
        assert!((cb.buffer_switch_time_info)(std::ptr::null_mut(), 1, 0).is_null());
    });
    for c in 1..3 {
        assert!(
            decoded(fmt, fake.bytes(c, 0)).iter().all(|x| (x - 0.5).abs() < 1e-6),
            "out {c} half 0"
        );
        assert!(
            decoded(fmt, fake.bytes(c, 1)).iter().all(|x| (x + 0.25).abs() < 1e-6),
            "out {c} half 1"
        );
    }
    assert_eq!(fake.output_ready.get(), 3, "the probe, then once a period");

    assert_eq!(
        (cb.message)(
            SELECTOR_SUPPORTED,
            RESET_REQUEST,
            std::ptr::null_mut(),
            std::ptr::null_mut()
        ),
        1
    );
    assert_eq!(
        (cb.message)(SELECTOR_SUPPORTED, 4, std::ptr::null_mut(), std::ptr::null_mut()),
        0
    );
    assert_eq!(
        (cb.message)(ENGINE_VERSION, 0, std::ptr::null_mut(), std::ptr::null_mut()),
        2
    );
    let dropouts = stream.stats().dropouts;
    assert_eq!((cb.message)(OVERLOAD, 0, std::ptr::null_mut(), std::ptr::null_mut()), 1);
    assert_eq!(stream.stats().dropouts, dropouts + 1);
    (cb.sample_rate_did_change)(44_100.0);
    assert_eq!(stream.stats().rate_changes, 1);
    assert!(stream.ended().is_none());
    (cb.message)(RESET_REQUEST, 0, std::ptr::null_mut(), std::ptr::null_mut());
    assert!(matches!(stream.ended(), Some(Error::Reset)));
    assert_eq!(stream.stats().faults, 0);

    drop(stream);
    assert!(fake.stopped.get() && fake.disposed.get());
    assert_eq!(fake.refs.get(), 0, "released");
    // a late callback after the stream is gone reaches nothing
    fake.bytes(1, 0).fill(0);
    (cb.buffer_switch)(0, 1);
    assert!(fake.bytes(1, 0).iter().all(|&b| b == 0));
    drop(OneStream::take().unwrap());
}

#[test]
fn what_the_driver_cant_run_is_refused_and_released() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let fake = Fake::new(ffi::INT32_LSB);
    let odd = start(
        fake.driver(),
        "Fake ASIO",
        config(BufferSize::Device(std::num::NonZeroU32::new(100).unwrap())),
        Box::new(Double),
        OneStream::take().unwrap(),
    );
    assert!(matches!(odd, Err(Error::Unsupported(_))));
    assert_eq!(fake.refs.get(), 0);
    let fake = Fake::new(20); // 64-bit float
    let f64s = start(
        fake.driver(),
        "Fake ASIO",
        config(BufferSize::F128),
        Box::new(Double),
        OneStream::take().unwrap(),
    );
    assert!(matches!(f64s, Err(Error::Unsupported(_))));
    assert!(fake.callbacks.get().is_null(), "no buffers made");
    let fake = Fake::new(ffi::INT32_LSB);
    fake.locked.set(true); // a clock locked elsewhere
    let locked = start(
        fake.driver(),
        "Fake ASIO",
        config(BufferSize::F128),
        Box::new(Double),
        OneStream::take().unwrap(),
    );
    assert!(matches!(locked, Err(Error::Rate(Some(44_100)))));
    drop(OneStream::take().unwrap());
}

#[test]
fn the_little_endian_types_map_to_their_conversions() {
    assert_eq!(format(16).unwrap(), SampleFormat::I16);
    assert_eq!(format(17).unwrap(), SampleFormat::I24);
    assert_eq!(format(18).unwrap(), SampleFormat::I32);
    assert_eq!(format(19).unwrap(), SampleFormat::F32);
    for big_endian_or_wider in [0, 2, 3, 20, 24] {
        assert!(format(big_endian_or_wider).is_err());
    }
}

#[test]
fn a_second_stream_is_busy_until_the_first_closes() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let first = OneStream::take().unwrap();
    let second = Asio.open(
        &DeviceId("any driver".into()),
        config(BufferSize::F128),
        Box::new(Double),
    );
    assert!(matches!(second, Err(Error::DeviceBusy)));
    assert!(matches!(Asio.devices(), Err(Error::DeviceBusy)));
    drop(first);
    drop(OneStream::take().unwrap());
}
