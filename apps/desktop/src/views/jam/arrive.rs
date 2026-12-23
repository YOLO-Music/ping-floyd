//! When each thing on the timeline first showed, for today's one-off animations: a region rises in as it lands and its
//! waveform fades in once drawn (the canvas has no element of its own to hang `Enter` on).
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui::Instant;

use crate::widgets::motion::EASE_EMPH;

#[derive(Default)]
pub(super) struct Arrivals {
    song: String,
    /// `None`: it was there when the song opened.
    at: HashMap<String, Option<Instant>>,
}

impl Arrivals {
    /// Takes what is drawn now and gives those still on their way in, each 0 to 1 over `dur`. With `quiet_first`, what
    /// a song opens with is just there.
    pub(super) fn step<'a>(
        &mut self,
        song: &str,
        shown: impl Iterator<Item = &'a str>,
        quiet_first: bool,
        now: Instant,
        dur: Duration,
    ) -> HashMap<String, f32> {
        let first = self.song != song;
        if first {
            song.clone_into(&mut self.song);
            self.at.clear();
        }
        let mut moving = HashMap::new();
        // what left the screen arrives anew
        let shown: Vec<&str> = shown.collect();
        if self.at.len() > shown.len() {
            let here: HashSet<&str> = shown.iter().copied().collect();
            self.at.retain(|k, _| here.contains(k.as_str()));
        }
        for key in shown {
            // no allocation for one seen before: this runs on every frame of playback
            let born = if let Some(born) = self.at.get(key) {
                *born
            } else {
                let born = (!(first && quiet_first)).then_some(now);
                self.at.insert(key.to_owned(), born);
                born
            };
            if let Some(born) = born {
                let x = now.duration_since(born).as_secs_f32() / dur.as_secs_f32();
                if x < 1. {
                    moving.insert(key.to_owned(), EASE_EMPH.at(x));
                }
            }
        }
        moving
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_region_rises_once_and_what_a_song_opens_with_does_not() {
        let (mut a, t, dur) = (Arrivals::default(), Instant::now(), Duration::from_millis(240));
        assert!(a.step("one", ["a"].into_iter(), true, t, dur).is_empty());
        let m = a.step("one", ["a", "b"].into_iter(), true, t, dur);
        assert_eq!(m.keys().collect::<Vec<_>>(), ["b"]);
        assert!(m["b"] < 0.01);
        assert!(
            a.step("one", ["a", "b"].into_iter(), true, t + dur, dur).is_empty(),
            "it settles"
        );
        assert!(
            a.step("two", ["c"].into_iter(), true, t, dur).is_empty(),
            "another song opens still"
        );
        assert!(a.step("two", [].into_iter(), true, t, dur).is_empty());
        assert_eq!(
            a.step("two", ["c"].into_iter(), true, t, dur).len(),
            1,
            "gone and back, it rises again"
        );
        assert_eq!(
            a.step("three", ["w"].into_iter(), false, t, dur).len(),
            1,
            "a waveform fades even then"
        );
    }
}
