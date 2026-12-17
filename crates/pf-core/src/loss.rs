//! The packet-loss hint (today's sdp.ts `struggling`, voice-call.md): a friend's receiver keeps reporting over 5% of
//! our audio lost for 10 s (five 2 s polls), so the Audio quality chips suggest the next lower one. A hint only:
//! nothing switches by itself. The desktop (pf-rtc's stats) and the web (`getStats`) each read the report; the rule
//! and the words are here.

use std::collections::VecDeque;

use crate::AudioQuality;

/// Polls the hint looks back over (10 s at one every 2 s).
const POLLS: usize = 5;
/// shortcut: today's picked threshold, not measured on a real weak line; tune it if the hint shows on good lines.
const LOSING: f64 = 0.05;

/// One friend's last polls of the loss they report on our audio (0 to 1).
#[derive(Debug, Default)]
pub struct UpLoss(VecDeque<f64>);

impl UpLoss {
    /// Adds a poll (call it only while we send: a muted mic's last report is stale).
    pub fn push(&mut self, lost: f64) {
        self.0.push_back(lost);
        if self.0.len() > POLLS {
            self.0.pop_front();
        }
    }

    /// The last poll's loss (0 before any).
    #[must_use]
    pub fn last(&self) -> f64 {
        self.0.back().copied().unwrap_or(0.0)
    }

    /// Every one of the last [`POLLS`] polls lost over 5%.
    #[must_use]
    pub fn losing(&self) -> bool {
        self.0.len() == POLLS && self.0.iter().all(|l| *l > LOSING)
    }
}

/// The hint's words while a friend is `losing`: the next lower Audio quality (none under Data saver).
#[must_use]
pub fn loss_hint(quality: AudioQuality, losing: bool) -> Option<String> {
    let next = match quality {
        AudioQuality::Max => "High",
        AudioQuality::High => "Data saver",
        AudioQuality::DataSaver => return None,
    };
    losing.then(|| format!("Audio to friends is losing packets: try {next}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_polls_over_five_percent_then_the_next_lower_quality() {
        let mut w = UpLoss::default();
        for _ in 0..4 {
            w.push(0.2);
        }
        assert!(!w.losing(), "four polls are not enough");
        w.push(0.06);
        assert!(w.losing());
        w.push(0.01);
        assert!(!w.losing(), "one good poll clears it");
        assert_eq!(
            loss_hint(AudioQuality::Max, true).as_deref(),
            Some("Audio to friends is losing packets: try High.")
        );
        assert_eq!(
            loss_hint(AudioQuality::High, true).as_deref(),
            Some("Audio to friends is losing packets: try Data saver.")
        );
        assert_eq!(loss_hint(AudioQuality::DataSaver, true), None);
        assert_eq!(loss_hint(AudioQuality::Max, false), None);
    }
}
