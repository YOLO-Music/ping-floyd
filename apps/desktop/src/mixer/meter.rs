//! A meter's ballistics, as today's: the peak readout holds the highest peak since the strip was made (a click
//! resets it), the bar's peak line holds 1 s, and the clip LED lights 1 s at full scale. Fed at 30 Hz.
use std::time::{Duration, Instant};

/// The peak line's and the clip LED's hold.
const HOLD: Duration = Duration::from_secs(1);
/// Silence in dBFS.
pub const SILENT_DB: f64 = -100.0;

/// A linear peak in dBFS; silence is [`SILENT_DB`].
#[must_use]
pub fn dbfs(peak: f32) -> f64 {
    if peak.is_finite() && peak > 0.0 {
        (20.0 * f64::from(peak).log10()).max(SILENT_DB)
    } else {
        SILENT_DB
    }
}

/// One meter's state on the UI thread.
#[derive(Clone, Debug)]
pub struct Meter {
    /// This frame's peak, dBFS.
    pub now_db: f64,
    /// The bar's peak line, dBFS.
    pub held_db: f64,
    held_at: Instant,
    /// Lit until then.
    clip_until: Option<Instant>,
    /// The readout above the meter: the highest since made (or reset).
    pub max_db: f64,
}

impl Default for Meter {
    fn default() -> Self {
        Self {
            now_db: SILENT_DB,
            held_db: SILENT_DB,
            held_at: Instant::now(),
            clip_until: None,
            max_db: SILENT_DB,
        }
    }
}

impl Meter {
    /// One frame's linear peak at `now`.
    pub fn feed(&mut self, peak: f32, now: Instant) {
        let db = dbfs(peak);
        self.now_db = db;
        if db >= self.held_db || now.duration_since(self.held_at) >= HOLD {
            self.held_db = db;
            self.held_at = now;
        }
        if peak >= 1.0 {
            self.clip_until = Some(now + HOLD);
        }
        self.max_db = self.max_db.max(db);
    }

    /// The clip LED.
    #[must_use]
    pub fn clipping(&self, now: Instant) -> bool {
        self.clip_until.is_some_and(|t| now < t)
    }

    /// The readout's text and colour: amber past −6, red at 0.0 (mixer.md "Strip settings").
    #[must_use]
    pub fn readout(&self) -> (String, Readout) {
        let db = (self.max_db * 10.0).round() / 10.0;
        let text = if db <= -60.0 {
            "−∞".to_owned()
        } else {
            format!("{}{:.1}", if db < 0.0 { "−" } else { "" }, db.abs())
        };
        let tone = if db >= 0.0 {
            Readout::Red
        } else if db > -6.0 {
            Readout::Amber
        } else {
            Readout::Plain
        };
        (text, tone)
    }
}

/// The peak readout's colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readout {
    Plain,
    Amber,
    Red,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_peak_holds_a_second_and_the_clip_led_lights_at_full_scale() {
        let t0 = Instant::now();
        let mut m = Meter::default();
        m.feed(0.5, t0);
        assert!((m.held_db + 6.02).abs() < 0.01);
        m.feed(0.1, t0 + Duration::from_millis(500));
        assert!((m.held_db + 6.02).abs() < 0.01, "held");
        assert!((m.now_db + 20.0).abs() < 0.01);
        m.feed(0.1, t0 + Duration::from_millis(1001));
        assert!((m.held_db + 20.0).abs() < 0.01, "falls after a second");
        assert!(!m.clipping(t0));
        m.feed(1.0, t0 + Duration::from_secs(2));
        assert!(m.clipping(t0 + Duration::from_millis(2900)));
        assert!(!m.clipping(t0 + Duration::from_millis(3001)));
        assert_eq!(m.readout(), ("0.0".to_owned(), Readout::Red));
    }

    #[test]
    fn the_readout_is_amber_past_minus_6_and_silence_reads_minus_infinity() {
        let mut m = Meter::default();
        assert_eq!(m.readout(), ("−∞".to_owned(), Readout::Plain));
        m.feed(0.6, Instant::now());
        assert_eq!(m.readout(), ("−4.4".to_owned(), Readout::Amber));
        assert_eq!(dbfs(f32::NAN), SILENT_DB);
        assert_eq!(dbfs(0.0), SILENT_DB);
    }
}
