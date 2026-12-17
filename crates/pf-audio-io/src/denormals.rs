//! Flush-to-zero around the audio callback, as pf-host's `ScopedNoDenormals`: a reverb or filter tail decaying
//! into subnormal floats can cost a CPU 100× per sample and miss the period.

/// Runs `f` with subnormal floats flushed to zero (`x86_64`: MXCSR FTZ + DAZ; `aarch64`: FPCR.FZ), then puts the
/// thread's mode back as it was. Elsewhere it just runs `f`.
pub(crate) fn flushed<R>(f: impl FnOnce() -> R) -> R {
    let old = set();
    let out = f();
    restore(old);
    out
}

#[cfg(target_arch = "x86_64")]
const FTZ_DAZ: u32 = 0x8040;

#[cfg(target_arch = "x86_64")]
fn set() -> u32 {
    let mut old: u32 = 0;
    // SAFETY: stmxcsr only stores the 4-byte MXCSR into `old`, a live local we hold a unique reference to.
    unsafe { std::arch::asm!("stmxcsr [{}]", in(reg) &raw mut old, options(nostack, preserves_flags)) };
    restore(old | FTZ_DAZ);
    old
}

#[cfg(target_arch = "x86_64")]
fn restore(mode: u32) {
    // SAFETY: ldmxcsr reads 4 bytes from `mode`, a live local. Only the FTZ/DAZ bits differ from the value the
    // thread had (no reserved bit set: it came from stmxcsr), and `flushed` puts the original back before
    // returning, so code outside the callback never sees the changed mode.
    unsafe { std::arch::asm!("ldmxcsr [{}]", in(reg) &raw const mode, options(nostack, readonly)) };
}

#[cfg(target_arch = "aarch64")]
const FZ: u64 = 1 << 24;

#[cfg(target_arch = "aarch64")]
fn set() -> u64 {
    let old: u64;
    // SAFETY: reading FPCR touches no memory and no other register.
    unsafe { std::arch::asm!("mrs {}, fpcr", out(reg) old, options(nomem, nostack, preserves_flags)) };
    restore(old | FZ);
    old
}

#[cfg(target_arch = "aarch64")]
fn restore(mode: u64) {
    // SAFETY: only FPCR.FZ differs from the thread's own value (read just before by `set`), and `flushed` puts the
    // original back before returning, so code outside the callback never sees the changed mode.
    unsafe { std::arch::asm!("msr fpcr, {}", in(reg) mode, options(nomem, nostack, preserves_flags)) };
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
fn set() {}

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
fn restore((): ()) {}

#[cfg(test)]
mod tests {
    use std::hint::black_box;

    use super::flushed;

    fn tiny() -> f32 {
        black_box(f32::MIN_POSITIVE) * black_box(0.5)
    }

    #[test]
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    fn subnormals_flush_inside_and_the_mode_comes_back_after() {
        assert!(tiny().is_subnormal());
        assert_eq!(flushed(tiny).to_bits(), 0);
        assert!(tiny().is_subnormal(), "the thread's mode is restored");
    }
}
