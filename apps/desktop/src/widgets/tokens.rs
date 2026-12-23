//! Today's renderer/tokens.css sizes: type, radii, spacing, control heights and elevation shadows (colours are in
//! `crate::palette`). All in rems, so they follow the zoom.
#![allow(missing_docs)] // named after their CSS tokens
use gpui::{BoxShadow, Rems, point, px, rgba};

use crate::palette::{Theme, current as pal};

/// `n` CSS pixels at 100% zoom.
#[must_use]
pub const fn u(n: f32) -> Rems {
    Rems(n / 16.)
}

// --fs-*
pub const FS_2XS: Rems = u(10.);
pub const FS_XS: Rems = u(11.);
pub const FS_SM: Rems = u(12.);
pub const FS_MD: Rems = u(13.);
pub const FS_UI: Rems = u(14.);
pub const FS_BASE: Rems = u(15.);
pub const FS_LG: Rems = u(18.);
pub const FS_XL: Rems = u(20.);
pub const FS_2XL: Rems = u(24.);
pub const FS_3XL: Rems = u(28.);
// --lh-tight, --lh, --lh-read: `.line_height(gpui::relative(LH))`; the window's root sets LH
pub const LH_TIGHT: f32 = 1.25;
pub const LH: f32 = 1.4;
pub const LH_READ: f32 = 1.45;
/// The caps headings' letter-spacing, in em.
pub const LS_CAPS: f32 = 0.04;
/// CSS 500. GPUI's own 500 matches the Mac's Regular face: its Medium sits just above. Segoe UI has no 500, and Chrome
/// draws its Semibold.
pub const MEDIUM: gpui::FontWeight = gpui::FontWeight(if cfg!(windows) { 600. } else { 510. });
// --r-* (--r-pill is `.rounded_full()`)
pub const R_2XS: Rems = u(2.);
pub const R_XS: Rems = u(4.);
pub const R_SM: Rems = u(6.);
pub const R_MD: Rems = u(8.);
pub const R_LG: Rems = u(12.);
pub const R_XL: Rems = u(16.);
// --s-*
pub const S_1: Rems = u(4.);
pub const S_2: Rems = u(8.);
pub const S_3: Rems = u(12.);
pub const S_4: Rems = u(16.);
pub const S_5: Rems = u(24.);
pub const S_6: Rems = u(32.);
// --ctl-*
pub const CTL_SM: Rems = u(24.);
pub const CTL_MD: Rems = u(32.);
pub const CTL_LG: Rems = u(40.);
/// --disabled
pub const DISABLED: f32 = 0.45;

/// A `box-shadow` as CSS writes it: GPUI's blur is the sigma, which is half of CSS's.
fn shadow(y: f32, blur: f32, spread: f32, color: u32) -> BoxShadow {
    BoxShadow {
        color: rgba(color).into(),
        offset: point(px(0.), px(y)),
        blur_radius: px(blur / 2.),
        spread_radius: px(spread),
        inset: false,
    }
}

/// `0 0 0 1px color`: a hairline ring.
fn ring(color: u32) -> BoxShadow {
    shadow(0., 0., 1., color)
}

/// --hair: under a header over a scroll.
#[must_use]
pub fn hair() -> Vec<BoxShadow> {
    let p = pal();
    match p.theme {
        Theme::Slate => vec![shadow(1., 0., 0., 0x0000_0033)],
        Theme::Blurple => vec![shadow(1., 0., 0., 0x1f20_23ff)],
        _ => vec![
            shadow(1., 0., 0., p.line_2),
            shadow(2., 6., 0., if p.light() { 0x0000_000f } else { 0x0000_002e }),
        ],
    }
}

/// --hi: a raised top edge.
#[must_use]
pub fn hi() -> Vec<BoxShadow> {
    let p = pal();
    if matches!(p.theme, Theme::Slate | Theme::Blurple) {
        return Vec::new();
    }
    let mut s = shadow(1., 0., 0., if p.light() { 0xffff_ff99 } else { 0xffff_ff0a });
    s.inset = true;
    vec![s]
}

/// --elev-1: cards.
#[must_use]
pub fn elev_1() -> Vec<BoxShadow> {
    let p = pal();
    match p.theme {
        Theme::Slate => vec![shadow(1., 2., 0., 0x0000_0033)],
        Theme::Blurple => vec![ring(0x1f20_23ff)],
        _ => vec![
            ring(p.line),
            shadow(1., 2., 0., if p.light() { 0x0000_0014 } else { 0x0000_0040 }),
        ],
    }
}

/// --elev-2: popovers and menus.
#[must_use]
pub fn elev_2() -> Vec<BoxShadow> {
    let p = pal();
    let (a, b) = if p.light() {
        (0x0000_001f, 0x0000_0014)
    } else {
        (0x0000_0059, 0x0000_0040)
    };
    match p.theme {
        Theme::Slate => vec![shadow(8., 16., 0., 0x0000_003d)],
        Theme::Blurple => vec![ring(0x1f20_23ff), shadow(8., 16., 0., 0x0000_003d)],
        _ => vec![ring(p.line_2), shadow(4., 12., 0., a), shadow(1., 3., 0., b)],
    }
}

/// --elev-3: dialogs.
#[must_use]
pub fn elev_3() -> Vec<BoxShadow> {
    let p = pal();
    let (a, b) = if p.light() {
        (0x0000_002e, 0x0000_001a)
    } else {
        (0x0000_0080, 0x0000_004d)
    };
    match p.theme {
        Theme::Slate => vec![shadow(8., 24., 0., 0x0000_005c)],
        Theme::Blurple => vec![ring(0x1f20_23ff), shadow(8., 24., 0., 0x0000_0066)],
        _ => vec![ring(p.line_2), shadow(16., 40., 0., a), shadow(2., 8., 0., b)],
    }
}
