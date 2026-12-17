//! The app's colours as tokens, with the contrast each pair must reach (web.md "Contrast": text 4.5:1).
//! Every view takes its colours from here so the check below covers them all.

/// The window's background.
pub const BG: u32 = 0x001e_1e2e;
/// Panels and dialogs.
pub const PANEL: u32 = 0x0031_3244;
/// Rows and idle buttons.
pub const SURFACE: u32 = 0x0045_475a;
/// Body text.
pub const TEXT: u32 = 0x00cd_d6f4;
/// Quieter text (hints, topics): still 4.5:1 on every surface.
pub const MUTED: u32 = 0x00ba_c2de;
/// Errors.
pub const ERROR: u32 = 0x00f3_8ba8;
/// The accent (primary buttons, the selected row).
pub const ACCENT: u32 = 0x0089_b4fa;
/// Text on the accent.
pub const ON_ACCENT: u32 = 0x001e_1e2e;
/// The focus ring: 3:1 or more against every surface, as the guidelines ask of a control's boundary.
pub const FOCUS: u32 = 0x00f9_e2af;
/// Good news text (the person card's "In Lounge" chip).
pub const POSITIVE: u32 = 0x00a6_e3a1;
/// Caution text (the person card's "Idle" chip).
pub const CAUTION: u32 = 0x00f9_e2af;
/// A picture's status dot (graphics: 3:1): Online.
pub const ONLINE: u32 = 0x0023_a55a;
/// Idle's dot.
pub const IDLE: u32 = 0x00f0_b232;
/// Do Not Disturb's dot.
pub const DND: u32 = 0x00f2_3f43;
/// Offline's (and Invisible's) dot.
pub const OFFLINE: u32 = 0x0080_848e;

fn channel(c: u32) -> f64 {
    let c = f64::from(c) / 255.0;
    if c <= 0.039_28 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn luminance(rgb: u32) -> f64 {
    0.2126 * channel((rgb >> 16) & 0xff) + 0.7152 * channel((rgb >> 8) & 0xff) + 0.0722 * channel(rgb & 0xff)
}

/// WCAG's contrast ratio of two colours (1.0 … 21.0).
#[must_use]
pub fn contrast(a: u32, b: u32) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_ratios() {
        assert!((contrast(0x00ff_ffff, 0) - 21.0).abs() < 0.01);
        assert!((contrast(0x00ff_ffff, 0x00ff_ffff) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn text_reaches_4_5_on_every_surface() {
        for bg in [BG, PANEL, SURFACE] {
            for fg in [TEXT, MUTED] {
                assert!(contrast(fg, bg) >= 4.5, "{fg:06x} on {bg:06x} = {}", contrast(fg, bg));
            }
        }
        for bg in [BG, PANEL] {
            assert!(contrast(ERROR, bg) >= 4.5, "error on {bg:06x}");
        }
        assert!(contrast(ON_ACCENT, ACCENT) >= 4.5, "text on the accent");
    }

    #[test]
    fn chips_and_status_dots_stand_out() {
        for fg in [POSITIVE, CAUTION] {
            assert!(contrast(fg, BG) >= 4.5, "chip text {fg:06x}");
        }
        for dot in [ONLINE, IDLE, DND, OFFLINE] {
            for bg in [BG, PANEL] {
                assert!(contrast(dot, bg) >= 3.0, "dot {dot:06x} on {bg:06x}");
            }
        }
    }

    #[test]
    fn the_focus_ring_stands_out_from_every_surface() {
        // the ring is drawn at a control's edge, so what it must stand out from is what surrounds the control
        for bg in [BG, PANEL, SURFACE] {
            assert!(contrast(FOCUS, bg) >= 3.0, "ring on {bg:06x} = {}", contrast(FOCUS, bg));
        }
    }
}
