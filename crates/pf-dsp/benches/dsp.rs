//! Each processor on one 128-frame stereo block at 48 kHz. The budget is 1% of that block, 26.7 µs.

#![allow(missing_docs)] // criterion's macros generate undocumented items

use criterion::{Criterion, criterion_group, criterion_main};
use pf_dsp::{Fx, Gate, GateParams, Kernel, Protect, ProtectParams, SoftClip};
use std::hint::black_box;

const SR: f32 = 48_000.0;
const FRAMES: usize = 128;

fn block<K: Kernel>(c: &mut Criterion, name: &str, mut fx: Fx<K>) {
    // a loud, busy signal: the gate open, Protect reducing, the soft clip on its knee
    let src: Vec<f32> = (0..2 * FRAMES).map(|i| 1.5 * (i as f32 * 0.21).sin()).collect();
    let (mut l, mut r) = ([0.0_f32; FRAMES], [0.0_f32; FRAMES]);
    c.bench_function(name, |b| {
        b.iter(|| {
            l.copy_from_slice(&src[..FRAMES]);
            r.copy_from_slice(&src[FRAMES..]);
            fx.process(black_box(&mut l), Some(black_box(&mut r)));
        });
    });
}

fn benches(c: &mut Criterion) {
    block(c, "gate 128 stereo", Fx::new(Gate::new(SR, GateParams::default())));
    block(
        c,
        "protect 128 stereo",
        Fx::new(Protect::new(SR, ProtectParams::default())),
    );
    block(c, "soft clip 128 stereo", Fx::new(SoftClip));
}

criterion_group!(dsp, benches);
criterion_main!(dsp);
