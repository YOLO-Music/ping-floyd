#![allow(clippy::float_cmp)] // exact samples are the point

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use pf_audio::{AudioCallback, BufferSize, Planar, SampleRate, StreamConfig};

use objc2_core_audio::{
    AudioObjectPropertyAddress, AudioObjectSetPropertyData, kAudioDeviceProcessorOverload,
    kAudioDevicePropertyDeviceIsRunningSomewhere, kAudioDevicePropertyNominalSampleRate,
    kAudioDevicePropertyVolumeScalar, kAudioObjectPropertyScopeGlobal,
};

use super::stream::{Counters, Rt, on_property};
use super::{CoreAudio, Workgroup, address, find, get};
use crate::{Backend, DeviceInfo, StreamStats};

/// Copies input channel `c` to output channel `c`, or panics when told to.
struct Through(bool);
impl AudioCallback for Through {
    fn process(&mut self, input: &Planar<'_>, output: &mut Planar<'_>) {
        assert!(!self.0, "told to panic");
        for (c, out) in output.channels_mut().enumerate() {
            match input.channel(c) {
                Some(i) => out.copy_from_slice(i),
                None => out.fill(0.0),
            }
        }
    }
}

fn rt(callback: Through, inputs: usize, outputs: usize) -> (Rt, Arc<Counters>) {
    let counters = Arc::new(Counters::default());
    let rt = Rt::new(
        std::ptr::null_mut(),
        Box::new(callback),
        inputs,
        outputs,
        Arc::clone(&counters),
    );
    (rt, counters)
}

#[test]
fn a_cycle_deinterleaves_calls_back_and_interleaves_without_allocating() {
    let (mut rt, counters) = rt(Through(false), 2, 2);
    let mut out = [0.0_f32; 8];
    rt.interleaved[..8].copy_from_slice(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]);
    assert_no_alloc::assert_no_alloc(|| rt.run(4, &mut out));
    assert_eq!(out, [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]);
    assert_eq!(counters.stats(), StreamStats::default());
}

#[test]
fn mono_in_stereo_out_keeps_channels_apart() {
    let (mut rt, _) = rt(Through(false), 1, 2);
    let mut out = [9.0_f32; 6];
    rt.interleaved[..3].copy_from_slice(&[1.0, 2.0, 3.0]);
    assert_no_alloc::assert_no_alloc(|| rt.run(3, &mut out));
    assert_eq!(out, [1.0, 0.0, 2.0, 0.0, 3.0, 0.0]);
}

#[test]
fn a_panicking_callback_goes_silent_and_is_counted_once() {
    let (mut rt, counters) = rt(Through(true), 2, 2);
    rt.interleaved[..4].fill(1.0);
    let mut out = [9.0_f32; 4];
    rt.run(2, &mut out);
    rt.run(2, &mut out);
    assert_eq!(out, [0.0; 4]);
    assert_eq!(
        counters.stats(),
        StreamStats {
            dropouts: 0,
            faults: 1,
            rate_changes: 0
        }
    );
}

#[test]
fn an_oversized_cycle_is_a_silent_dropout() {
    let (mut rt, counters) = rt(Through(false), 2, 2);
    let mut out = [9.0_f32; 4];
    rt.run(1 << 20, &mut out);
    assert_eq!(out, [0.0; 4]);
    assert_eq!(counters.stats().dropouts, 1);
}

#[test]
fn the_listener_counts_overloads_and_rate_changes_only() {
    let counters = Counters::default();
    let changed: [AudioObjectPropertyAddress; 3] = [
        kAudioDeviceProcessorOverload,
        kAudioDevicePropertyNominalSampleRate,
        kAudioDevicePropertyVolumeScalar,
    ]
    .map(|selector| address(selector, kAudioObjectPropertyScopeGlobal));
    let refcon = (&raw const counters).cast_mut().cast();
    // SAFETY: refcon is a live Counters and `changed` holds the 3 addresses passed.
    unsafe { on_property(0, 3, std::ptr::NonNull::from(&changed).cast(), refcon) };
    assert_eq!(
        counters.stats(),
        StreamStats {
            dropouts: 1,
            faults: 0,
            rate_changes: 1
        }
    );
}

#[test]
fn devices_list_without_error() {
    // CI's Mac runners may have no audio devices at all; listing must still succeed.
    CoreAudio.devices().unwrap();
}

/// Sends a click every half second on channel 0 and times its return on input channel 0.
struct Clicker {
    pos: u64,
    sent: Option<u64>,
    probe: Arc<Probe>,
}

#[derive(Default)]
struct Probe {
    lag_min: AtomicU64,
    lag_max: AtomicU64,
    clicks: AtomicU64,
    stall: AtomicBool,
}

impl AudioCallback for Clicker {
    fn process(&mut self, input: &Planar<'_>, output: &mut Planar<'_>) {
        let frames = output.frames() as u64;
        if let (Some(sent), Some(k)) = (
            self.sent,
            input.channel(0).and_then(|i| i.iter().position(|s| s.abs() > 0.25)),
        ) {
            let lag = self.pos + k as u64 - sent;
            self.probe.lag_min.fetch_min(lag, Relaxed);
            self.probe.lag_max.fetch_max(lag, Relaxed);
            self.probe.clicks.fetch_add(1, Relaxed);
            self.sent = None;
        }
        output.silence();
        // After a second of warm-up, one click per 24,000 frames.
        if self.pos >= 48_000 && self.pos % 24_000 < frames {
            if let Some(out) = output.channel_mut(0) {
                out[0] = 0.5;
            }
            self.sent = Some(self.pos);
        }
        if self.probe.stall.swap(false, Relaxed) {
            let until = Instant::now() + Duration::from_millis(30);
            while Instant::now() < until {}
        }
        self.pos += frames;
    }
}

fn vb_cable() -> DeviceInfo {
    let vb = CoreAudio
        .devices()
        .unwrap()
        .into_iter()
        .find(|d| d.name.contains("VB-Cable"))
        .expect("VB-Cable installed"); // never output anywhere else: speakers and headphones stay closed
    assert_eq!(
        vb.sample_rates,
        [SampleRate::ENGINE],
        "VB-Cable must already run at 48 kHz"
    );
    let busy = get(
        find(&vb.id).unwrap(),
        kAudioDevicePropertyDeviceIsRunningSomewhere,
        kAudioObjectPropertyScopeGlobal,
        0_u32,
    );
    // Another client (e.g. an aggregate device a DAW or call app has open) shifts and drifts the loop.
    assert_eq!(busy.unwrap(), 0, "another app is running VB-Cable; close it first");
    vb
}

/// VB-Cable loopback at each buffer size: the measured round trip, a clean run, the workgroup join,
/// and an overload counted. Run alone: `cargo test -p pf-audio-io -- --ignored --exact mac::tests::vb_cable_loop`.
#[test]
#[ignore = "needs VB-Cable"]
fn vb_cable_loop() {
    let vb = vb_cable();
    for buffer in [BufferSize::F64, BufferSize::F128, BufferSize::F256] {
        let probe = Arc::new(Probe {
            lag_min: AtomicU64::new(u64::MAX),
            ..Probe::default()
        });
        let clicker = Clicker {
            pos: 0,
            sent: None,
            probe: Arc::clone(&probe),
        };
        let config = StreamConfig {
            sample_rate: SampleRate::ENGINE,
            buffer,
            inputs: 2,
            outputs: 2,
        };
        let stream = CoreAudio.open(&vb.id, config, Box::new(clicker)).unwrap();

        let workgroup = Workgroup::of_device(&vb.id).unwrap();
        std::thread::spawn(move || workgroup.join(|| ()).unwrap())
            .join()
            .unwrap();

        std::thread::sleep(Duration::from_secs(4));
        let clean = stream.stats();
        probe.stall.store(true, Relaxed);
        std::thread::sleep(Duration::from_millis(500));
        let stalled = stream.stats();
        let reported = stream.reported_latency_frames().map(u64::from);
        drop(stream);

        let (min, max, clicks) = (
            probe.lag_min.load(Relaxed),
            probe.lag_max.load(Relaxed),
            probe.clicks.load(Relaxed),
        );
        let frames = buffer.frames() as u64;
        eprintln!(
            "VB-Cable {frames}: round trip {min}..{max} frames over {clicks} clicks, reported {reported:?}; \
             {clean:?} then {stalled:?}"
        );
        assert!(clicks >= 4 && min == max, "every click returns at the same lag");
        // VB-Cable reports 0 for its latency terms, so reported = 2 buffers; it really adds 1097 frames (spike M4).
        assert_eq!(reported, Some(2 * frames));
        assert_eq!(min, 2 * frames + 1097);
        assert_eq!(clean, StreamStats::default());
        assert!(stalled.dropouts > 0, "a 30 ms stall overruns the HAL's deadline");
    }
}

/// Puts VB-Cable back at 48 kHz however the test ends.
struct RestoreRate(u32);
impl Drop for RestoreRate {
    fn drop(&mut self) {
        set_rate(self.0, 48_000.0);
    }
}

fn set_rate(device: u32, rate: f64) {
    let property = address(kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal);
    // SAFETY: the nominal rate is an f64 and the size says so.
    let status = unsafe {
        AudioObjectSetPropertyData(
            device,
            std::ptr::NonNull::from(&property),
            0,
            std::ptr::null(),
            size_of::<f64>() as u32,
            std::ptr::NonNull::from(&rate).cast(),
        )
    };
    assert_eq!(status, 0, "setting VB-Cable's rate");
}

/// Plays the other app: changes VB-Cable's rate under a silent stream, then puts it back. Run alone:
/// `cargo test -p pf-audio-io -- --ignored --exact mac::tests::a_device_rate_change_is_counted`.
#[test]
#[ignore = "needs VB-Cable; changes its rate system-wide for a moment, so other apps on it react"]
fn a_device_rate_change_is_counted() {
    let vb = vb_cable();
    let config = StreamConfig {
        sample_rate: SampleRate::ENGINE,
        buffer: BufferSize::F128,
        inputs: 0,
        outputs: 2,
    };
    let stream = CoreAudio.open(&vb.id, config, Box::new(Through(false))).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(stream.stats().rate_changes, 0);
    let restore = RestoreRate(find(&vb.id).unwrap());
    set_rate(restore.0, 44_100.0);
    std::thread::sleep(Duration::from_millis(500));
    let stats = stream.stats();
    drop(stream);
    drop(restore);
    eprintln!("VB-Cable rate change: {stats:?}");
    assert!(stats.rate_changes > 0);
}
