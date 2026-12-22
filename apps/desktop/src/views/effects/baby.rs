//! Baby talk's pictures, which every avatar draws while it's on, and their ripple as it's turned on or off.
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::Arc;

use gpui::{Image, ImageFormat};
use pf_core::chat::beth::baby_face;

use super::scene::{Ease, kf};

/// The pictures changing over just now: seconds since, and which way.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Ripple {
    pub age: f32,
    pub on: bool,
}

thread_local! {
    /// Baby talk's seed while it's on (set each frame by the shell; every avatar reads it), the last one for the
    /// pictures rippling back, and the pictures made.
    static BABY: Cell<Option<u32>> = const { Cell::new(None) };
    static LAST: Cell<u32> = const { Cell::new(1) };
    static RIPPLE: Cell<Option<Ripple>> = const { Cell::new(None) };
    /// Avatars drawn so far this frame, and in the frame before.
    static DRAWN: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    static BABIES: RefCell<BTreeMap<(u32, String), Arc<Image>>> = const { RefCell::new(BTreeMap::new()) };
}

/// Before anything draws an avatar: whether baby talk is on, and a ripple in progress.
pub(super) fn frame(seed: Option<u32>, ripple: Option<Ripple>) {
    BABY.with(|b| b.set(seed));
    if let Some(s) = seed {
        LAST.with(|l| l.set(s));
    }
    RIPPLE.with(|r| r.set(ripple));
    DRAWN.with(|d| d.set((0, d.get().0)));
}

/// The `n`th of `of` pictures, `age` seconds into the ripple: has it changed, and how big it is as it pops (`.45s`
/// from 0.4, overshooting). The whole line goes within 1.5 s, at most 80 ms apart.
pub(super) fn pop(n: usize, of: usize, age: f32) -> (bool, f32) {
    #[allow(clippy::cast_precision_loss)] // a count of avatars
    let (n, step) = (n as f32, (1.5 / of.max(1) as f32).min(0.08));
    let t = age - (0.3 + n * step);
    if t < 0.0 {
        return (false, 1.0);
    }
    (true, kf(t / 0.45, Ease(0.3, 1.6, 0.5, 1.0), &[(0.0, 0.4), (1.0, 1.0)]))
}

/// The picture `name` has while baby talk is on, the same for everyone in the room.
fn pic(seed: u32, name: &str) -> Arc<Image> {
    BABIES.with(|b| {
        let mut b = b.borrow_mut();
        if b.len() > 256 {
            b.clear(); // a new seed each time it's turned on: the old ones are never drawn again
        }
        let svg = || {
            Arc::new(Image::from_bytes(
                ImageFormat::SVG,
                baby_face(f64::from(seed), name).into_bytes(),
            ))
        };
        b.entry((seed, name.to_owned())).or_insert_with(svg).clone()
    })
}

/// What the next avatar drawn shows for `name`: the baby (none: their own picture) and its size. Each call is one
/// avatar, in drawing order.
pub(crate) fn avatar_pic(name: &str) -> (Option<Arc<Image>>, f32) {
    let (n, of) = DRAWN.with(|d| {
        let (n, of) = d.get();
        d.set((n + 1, of));
        (n, of)
    });
    let on = BABY.with(Cell::get);
    let Some(r) = RIPPLE.with(Cell::get) else {
        return (on.map(|s| pic(s, name)), 1.0);
    };
    let (changed, size) = pop(n, of, r.age);
    // until its turn a picture keeps the old look
    let baby = if changed { r.on } else { !r.on };
    let seed = on.unwrap_or_else(|| LAST.with(Cell::get));
    (baby.then(|| pic(seed, name)), size)
}
