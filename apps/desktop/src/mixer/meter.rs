//! A meter's ballistics (#1146): attack is instant, the bar releases at 24 dB/s (8 dB/s when motion is reduced), the
//! peak line holds 1.5 s and then falls at 20 dB/s, the clip LED lights 1 s at full scale, and the peak readout holds
//! the highest peak since the strip was made (a click resets it). Fed at 30 Hz.
use std::time::{Duration, Instant};

/// The clip LED's hold.
const HOLD: Duration = Duration::from_secs(1);
/// The peak line's hold, and how fast it falls after.
const PEAK_HOLD: Duration = Duration::from_millis(1500);
const PEAK_FALL: f64 = 20.0;
/// The bar's release in dB per second.
const RELEASE: f64 = 24.0;
const RELEASE_CALM: f64 = 8.0;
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
    fed_at: Instant,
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
            fed_at: Instant::now(),
            clip_until: None,
            max_db: SILENT_DB,
        }
    }
}

impl Meter {
    /// One frame's linear peak at `now`; `calm` slows the release (reduced motion).
    pub fn feed(&mut self, peak: f32, now: Instant, calm: bool) {
        let db = dbfs(peak);
        let dt = now.saturating_duration_since(self.fed_at).as_secs_f64();
        self.fed_at = now;
        self.now_db = db.max(self.now_db - dt * if calm { RELEASE_CALM } else { RELEASE });
        if db >= self.held_db {
            self.held_db = db;
            self.held_at = now;
        } else if now.duration_since(self.held_at) >= PEAK_HOLD {
            self.held_db = db.max(self.held_db - dt * PEAK_FALL);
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
    fn the_bar_releases_slowly_the_peak_holds_then_falls_and_the_clip_led_lights() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut m = Meter::default();
        m.feed(0.5, t0, false);
        assert!(
            (m.now_db + 6.02).abs() < 0.01 && (m.held_db + 6.02).abs() < 0.01,
            "attack is instant"
        );
        m.feed(0.0, t0 + ms(500), false);
        assert!((m.now_db + 6.02 + 12.0).abs() < 0.01, "24 dB/s release");
        assert!((m.held_db + 6.02).abs() < 0.01, "held");
        m.feed(0.0, t0 + ms(2000), false);
        assert!(m.held_db < -6.02 && m.held_db > -SILENT_DB.abs(), "falls after 1.5 s");
        let calm = {
            let mut c = Meter::default();
            c.feed(0.5, t0, true);
            c.feed(0.0, t0 + ms(500), true);
            c.now_db
        };
        assert!((calm + 6.02 + 4.0).abs() < 0.01, "8 dB/s when calm");
        assert!(!m.clipping(t0));
        m.feed(1.0, t0 + Duration::from_secs(3), false);
        assert!(m.clipping(t0 + ms(3900)));
        assert!(!m.clipping(t0 + ms(4001)));
        assert_eq!(m.readout(), ("0.0".to_owned(), Readout::Red));
    }

    #[test]
    fn the_readout_is_amber_past_minus_6_and_silence_reads_minus_infinity() {
        let mut m = Meter::default();
        assert_eq!(m.readout(), ("−∞".to_owned(), Readout::Plain));
        m.feed(0.6, Instant::now(), false);
        assert_eq!(m.readout(), ("−4.4".to_owned(), Readout::Amber));
        assert_eq!(dbfs(f32::NAN), SILENT_DB);
        assert_eq!(dbfs(0.0), SILENT_DB);
    }
}
