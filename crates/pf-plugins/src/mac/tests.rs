//! Offline renders through real Audio Units, in memory: nothing reaches an output device. Apple's `AUDelay` ships
//! with macOS; the `#[ignore]`d ones need third-party plug-ins installed.

use objc2_audio_toolbox::{kAudioUnitManufacturer_Apple, kAudioUnitSubType_Delay, kAudioUnitType_Effect};

use super::*;
use crate::Error;
use crate::plugin::ParamId;
use crate::processor::tests::rust_allocations;

const RATE: f64 = 48_000.0;
const N: usize = 128;

fn au_delay() -> AuId {
    AuId {
        kind: kAudioUnitType_Effect,
        sub: kAudioUnitSubType_Delay,
        maker: kAudioUnitManufacturer_Apple,
    }
}

fn tone3000() -> AuId {
    let code = |s: &[u8; 4]| u32::from_be_bytes(*s);
    AuId {
        kind: code(b"aumf"),
        sub: code(b"T3K0"),
        maker: code(b"TFTF"),
    }
}

/// A 220 Hz sine at -12 dBFS.
fn dry(i: usize) -> f32 {
    0.25 * (i as f32 * 220.0 / RATE as f32 * std::f32::consts::TAU).sin()
}

/// `blocks` blocks of the sine through a freshly activated processor, checking each block is finite and allocates
/// nothing on our side; the left channel out.
fn render(p: &mut AuPlugin, blocks: usize) -> Vec<f32> {
    let mut proc = p.activate(RATE, N).unwrap();
    assert!(matches!(p.activate(RATE, N), Err(Error::ProcessorInUse)));
    let (mut input, mut l, mut r) = ([0f32; N], [0f32; N], [0f32; N]);
    let mut out = Vec::with_capacity(blocks * N);
    for b in 0..blocks {
        for (k, s) in input.iter_mut().enumerate() {
            *s = dry(b * N + k);
        }
        let allocations = rust_allocations(|| proc.process(&[&input], &mut [&mut l, &mut r]).unwrap());
        assert_eq!(allocations, 0, "process allocated or freed");
        assert!(l.iter().chain(&r).all(|s| s.is_finite()));
        out.extend_from_slice(&l);
    }
    out
}

fn max_diff(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max)
}

fn rms_diff(a: &[f32], b: &[f32]) -> f64 {
    (a.iter().zip(b).map(|(x, y)| f64::from(x - y).powi(2)).sum::<f64>() / a.len() as f64).sqrt()
}

/// Sets `id`, saves, restores into a fresh instance: the value comes back and both render alike, unlike a fresh
/// instance. The second take lets parameter smoothing settle (spike M0f).
fn state_round_trip(id: AuId, param: ParamId, tolerance: f32) {
    let mut a = AuPlugin::new(id).unwrap();
    a.set_param(param, 0.37);
    let set = a.param(param);
    let state = a.state().unwrap();
    assert_ne!(state.component, Vec::<u8>::new());
    render(&mut a, 100);
    let want = render(&mut a, 100);

    let mut fresh = AuPlugin::new(id).unwrap();
    render(&mut fresh, 100);
    let unrestored = render(&mut fresh, 100);

    let mut b = AuPlugin::new(id).unwrap();
    b.set_state(&state).unwrap();
    assert!((b.param(param) - set).abs() < 1e-4, "{} vs {set}", b.param(param));
    render(&mut b, 100);
    let got = render(&mut b, 100);
    assert!(
        max_diff(&got, &want) <= tolerance,
        "restored differs by {}",
        max_diff(&got, &want)
    );
    assert!(
        max_diff(&unrestored, &want) > tolerance,
        "the parameter changed nothing"
    );
}

#[test]
fn scan_lists_apple_effects_by_name() {
    let found = scan();
    let delay = found
        .iter()
        .find(|i| i.id == au_delay())
        .expect("AUDelay ships with macOS");
    assert_eq!((delay.vendor.as_str(), delay.name.as_str()), ("Apple", "AUDelay"));
    assert_eq!(delay.id.to_string(), "aufx dely appl");
}

#[test]
fn offline_render_through_au_delay_changes_the_output() {
    let mut p = AuPlugin::new(au_delay()).unwrap();
    let wet = render(&mut p, 375);
    let dry: Vec<f32> = (0..wet.len()).map(dry).collect();
    assert!(rms_diff(&wet, &dry) > 1e-2, "rms(wet - dry) {}", rms_diff(&wet, &dry));
}

#[test]
fn au_delay_state_round_trips_into_a_fresh_instance() {
    // AUDelay's parameter 0 is its wet/dry mix (0–100 %).
    state_round_trip(au_delay(), ParamId(0), 1e-4);
}

#[test]
fn a_block_longer_than_activated_is_refused_and_unknown_ids_fail_to_load() {
    let mut p = AuPlugin::new(au_delay()).unwrap();
    let mut proc = p.activate(RATE, N).unwrap();
    assert!(matches!(
        proc.process(&[], &mut [&mut [0f32; N + 1][..]]),
        Err(Error::BlockTooLong { frames: 129, max: 128 })
    ));
    let missing = AuId { sub: 0, ..au_delay() };
    assert!(matches!(
        AuPlugin::new(AuId { maker: 1, ..missing }),
        Err(Error::LoadFailed { .. })
    ));
}

#[test]
#[ignore = "needs TONE3000 installed"]
fn tone3000_loads_renders_and_restores() {
    let mut p = AuPlugin::new(tone3000()).unwrap();
    let wet = render(&mut p, 375);
    let dry: Vec<f32> = (0..wet.len()).map(dry).collect();
    assert!(rms_diff(&wet, &dry) > 1e-3, "rms(wet - dry) {}", rms_diff(&wet, &dry));
    let param = p
        .params()
        .into_iter()
        .find(|&id| p.range(id).is_some_and(|(_, _, writable)| writable))
        .expect("a writable parameter");
    drop(p);
    state_round_trip(tone3000(), param, 1e-3);
}

#[test]
fn a_block_that_comes_out_non_finite_is_silenced() {
    let mut p = AuPlugin::new(au_delay()).unwrap();
    let mut proc = p.activate(RATE, N).unwrap();
    let (mut l, mut r) = ([1f32; N], [1f32; N]);
    // AUDelay passes its dry input through, NaN included.
    proc.process(&[&[f32::NAN; N]], &mut [&mut l, &mut r]).unwrap();
    assert!(l.iter().chain(&r).all(|&s| s == 0.0));
    assert_eq!(proc.silenced_blocks(), 1);
}

#[test]
fn listeners_flag_a_latency_or_format_change_until_taken() {
    use objc2_audio_toolbox::{kAudioUnitProperty_Latency, kAudioUnitScope_Global};
    use std::sync::atomic::AtomicI32;
    use vst3::Steinberg::Vst::RestartFlags_::{kIoChanged, kLatencyChanged};

    // `new` sets its formats with the listeners already on: proof they're registered.
    let mut p = AuPlugin::new(au_delay()).unwrap();
    assert_eq!(p.take_restart_flags().0 & kIoChanged as i32, kIoChanged as i32);
    let _proc = p.activate(RATE, N).unwrap();
    assert_eq!(
        p.take_restart_flags().0,
        0,
        "activate's own changes are already taken into account"
    );

    let flag = AtomicI32::new(0);
    let refcon = std::ptr::NonNull::from(&flag).cast();
    // SAFETY: the listener only reads its refcon, a live AtomicI32.
    unsafe {
        au::changed(
            refcon,
            std::ptr::null_mut(),
            kAudioUnitProperty_Latency,
            kAudioUnitScope_Global,
            0,
        );
    };
    assert_eq!(flag.load(std::sync::atomic::Ordering::Relaxed), kLatencyChanged as i32);
}

#[test]
fn a_saved_state_that_isnt_a_dictionary_is_refused_before_the_au_sees_it() {
    let mut p = AuPlugin::new(au_delay()).unwrap();
    let string = br#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><string>x</string></plist>"#;
    let state = crate::PluginState {
        component: string.to_vec(),
        controller: Vec::new(),
    };
    assert!(p.set_state(&state).is_err());
    let good = p.state().unwrap();
    p.set_state(&good).unwrap();
}
