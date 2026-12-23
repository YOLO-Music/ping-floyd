//! My ears (#1011): a friend's Voice and Instrument faders for the quick popover from a call tile or voice row, the
//! voice part of their person card (the delay graph, Volume, Mute for me) and the graph's numbers. Pure, like
//! `call_model`, so it is tested headless.
// Field names are the product's own words (parity.md), as in pf-core's view models.
#![allow(missing_docs)]
use pf_core::{PeopleVm, PersonVm};
use pf_proto::{MemberId, Profile, Voice};

use super::call_model::{CallFeed, can_ring};
use pf_core::people::color_of;
use pf_core::people::{Shown, name_color, presence_of};

mod view;
thread_local! {
    /// Where the tile or row last clicked is: its popover opens beside it.
    pub(super) static ANCHOR: std::cell::Cell<gpui::Bounds<gpui::Pixels>> = std::cell::Cell::default();
}
pub use view::{EarsPop, card_voice as draw_card_voice, fader_row};

/// The fader's bottom: −∞, silence (today's fader.ts `FLOOR`).
pub const FLOOR_DB: f32 = -60.0;
/// How far back the person card graphs a friend's delay; the popover draws the last minute.
pub const CARD_MS: u64 = 120_000;
pub const POPOVER_MS: u64 = 60_000;
/// The graph's average past which the card shows the jam tip: ~40 ms is the floor on one network.
const TIP_MS: f32 = 50.0;
/// The jam tip, in today's words.
pub const JAM_TIP: &str = "Jamming? About 40 ms is the floor, even on one network; the rest is the internet path. To cut \
     it: wired instead of Wi-Fi on both ends, pause other uploads (cloud sync, streams), and play with friends in your \
     region.";

pub use pf_core::Ears;

/// A gain as a volume fader shows it: dB on 0.5 dB steps, from the floor up to 0 (today's `gainDb`).
#[must_use]
pub fn gain_db(gain: f32) -> f32 {
    let db = if gain <= 0.001 { FLOOR_DB } else { 20.0 * gain.log10() };
    ((db * 2.0).round() / 2.0).clamp(FLOOR_DB, 0.0)
}

/// A fader's dB back to a gain (today's `fromDb`): the floor is silence.
#[must_use]
pub fn db_gain(db: f32) -> f32 {
    if db <= FLOOR_DB {
        0.0
    } else {
        10f32.powf(db.min(0.0) / 20.0)
    }
}

/// A volume's words: "−∞", "0.0 dB", "−6.5 dB" (today's `dbText`).
#[must_use]
pub fn db_text(db: f32) -> String {
    if db <= FLOOR_DB {
        "−∞".into()
    } else if db < 0.0 {
        format!("−{:.1} dB", -db)
    } else {
        "0.0 dB".into()
    }
}

/// Which of a friend's tracks a fader is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Track {
    Voice = 0,
    /// Their second call track: an instrument, whatever it is.
    Instrument,
}

/// One fader of My ears.
#[derive(Debug, Clone, PartialEq)]
pub struct FaderVm {
    pub track: Track,
    /// "Voice" or "Instrument".
    pub title: &'static str,
    /// The fader's name for a screen reader: "bob's voice volume".
    pub label: String,
    pub db: f32,
    pub value: String,
    pub muted: bool,
    /// The mute lamp's one name, whatever its state: "Mute bob's voice".
    pub mute_label: String,
    /// Silenced anyway (their Instrument under Mute for me or Mute friends' instruments): dimmed, not hidden.
    pub off: bool,
}

/// A friend's delay over time, as a graph draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphVm {
    /// Each sample at (0…1 across, oldest left; 0…1 up), for a polyline.
    pub points: Vec<(f32, f32)>,
    /// "Last 2 min: low 38, avg 42, high 51 ms", shown when nothing is hovered.
    pub summary: String,
    samples: Vec<(u64, u32)>,
    now_ms: u64,
    span_ms: u64,
}

impl GraphVm {
    /// The sample nearest `x` (0…1 across), as its place in `points`.
    #[must_use]
    pub fn nearest(&self, x: f32) -> Option<usize> {
        let t = self.now_ms as f64 - (1.0 - f64::from(x.clamp(0.0, 1.0))) * self.span_ms as f64;
        let near = |s: &(u64, u32)| (s.0 as f64 - t).abs();
        (0..self.samples.len()).min_by(|a, b| near(&self.samples[*a]).total_cmp(&near(&self.samples[*b])))
    }

    /// The words for the sample nearest `x`: "42 ms, 12 s ago".
    #[must_use]
    pub fn at(&self, x: f32) -> Option<String> {
        let (at, ms) = self.samples.get(self.nearest(x)?)?;
        Some(format!(
            "{ms} ms, {} s ago",
            (self.now_ms.saturating_sub(*at) + 500) / 1000
        ))
    }

    /// The newest sample's delay.
    #[must_use]
    pub fn last_ms(&self) -> u32 {
        self.samples.last().map_or(0, |s| s.1)
    }

    /// The average over the graph.
    fn avg(&self) -> f32 {
        self.samples.iter().map(|s| s.1 as f32).sum::<f32>() / self.samples.len().max(1) as f32
    }
}

/// The graph of `log` (`(when, ms)`, oldest first) over the last `span_ms` before `now_ms`; `None` under 2 samples.
#[must_use]
pub fn delay_graph(log: &[(u64, u32)], now_ms: u64, span_ms: u64) -> Option<GraphVm> {
    let samples: Vec<(u64, u32)> = log
        .iter()
        .copied()
        .filter(|(t, _)| now_ms.saturating_sub(*t) <= span_ms)
        .collect();
    if samples.len() < 2 {
        return None;
    }
    let (lo, hi) = samples
        .iter()
        .fold((u32::MAX, 0), |(lo, hi), (_, ms)| (lo.min(*ms), hi.max(*ms)));
    // room above the highest point; a 50 ms floor keeps small wobbles small
    let top = hi.max(50) as f32 * 1.2;
    let points = samples
        .iter()
        .map(|(t, ms)| {
            let age = now_ms.saturating_sub(*t) as f32 / span_ms as f32;
            (1.0 - age, *ms as f32 / top)
        })
        .collect();
    let mut g = GraphVm {
        points,
        summary: String::new(),
        samples,
        now_ms,
        span_ms,
    };
    let span = if span_ms >= 120_000 { "2 min" } else { "minute" };
    g.summary = format!("Last {span}: low {lo}, avg {}, high {hi} ms", g.avg().round());
    Some(g)
}

/// The quick popover: a friend's faders, and their delay over the last minute.
#[derive(Debug, Clone, PartialEq)]
pub struct EarsVm {
    pub id: MemberId,
    pub name: String,
    pub pic: Option<std::sync::Arc<str>>,
    pub shown: Shown,
    pub profile: Option<Profile>,
    /// The popover's band: their chosen colour, else their name's.
    pub color: u32,
    /// Voice, then Instrument while they send one.
    pub faders: Vec<FaderVm>,
    pub graph: Option<GraphVm>,
    /// What the faders change.
    pub ears: Ears,
    /// The live level of their voice and instrument, in dB, by `Track`.
    pub levels: [Option<f32>; 2],
}

/// The voice part of a friend's person card.
#[derive(Debug, Clone, PartialEq)]
pub struct CardVoiceVm {
    /// "42 ms", while we share a call.
    pub delay: Option<String>,
    pub graph: Option<GraphVm>,
    /// The jam tip, when the graph's average passes 50 ms.
    pub jam_tip: bool,
    /// Volume, while they are in any voice channel (opens nothing: it is the fader itself).
    pub volume: Option<FaderVm>,
    /// What Volume and its Mute for me change.
    pub ears: Ears,
    /// Ring: we are in voice and they aren't in our channel.
    pub ring: bool,
    /// We just rang them.
    pub ringing: bool,
}

fn fader(p: &PersonVm, ears: Ears, track: Track, instruments_off: bool) -> FaderVm {
    let (title, gain, muted, off) = match track {
        Track::Voice => ("Voice", ears.volume, ears.muted, false),
        Track::Instrument => (
            "Instrument",
            ears.instrument_volume,
            ears.instrument_muted,
            ears.muted || instruments_off,
        ),
    };
    let what = format!("{}'s {}", p.name, title.to_lowercase());
    let db = gain_db(gain);
    FaderVm {
        track,
        title,
        label: format!("{what} volume"),
        db,
        value: db_text(db),
        muted,
        mute_label: format!("Mute {what}"),
        off,
    }
}

fn friend_in_voice<'a>(people: &'a PeopleVm, id: &MemberId) -> Option<&'a PersonVm> {
    people
        .members
        .iter()
        .find(|p| &p.id == id && !p.is_me && p.voice != Voice::Out)
}

/// The live level of a friend's voice and instrument, by `Track`; `id`: the calls' (`PeopleVm::call_id`).
#[must_use]
pub fn levels_of(feed: &CallFeed, id: &MemberId) -> [Option<f32>; 2] {
    [Track::Voice, Track::Instrument].map(|t| feed.levels.get(&(id.clone(), t)).copied())
}

/// The quick popover for `id`: a friend in any voice channel (so you can set them before you join), else `None`.
#[must_use]
pub fn ears_vm(people: &PeopleVm, feed: &CallFeed, id: &MemberId, now_ms: u64) -> Option<EarsVm> {
    let p = friend_in_voice(people, id)?;
    let (ears, call) = (p.ears, people.call_id(id));
    let mut faders = vec![fader(p, ears, Track::Voice, feed.instruments_off)];
    if feed.instruments.contains(call) {
        faders.push(fader(p, ears, Track::Instrument, feed.instruments_off));
    }
    Some(EarsVm {
        id: id.clone(),
        name: p.name.clone(),
        pic: p.pic.clone(),
        shown: presence_of(p.presence.as_ref()),
        profile: p.profile.clone(),
        color: name_color(p.profile.as_ref()).unwrap_or_else(|| color_of(&p.name)),
        faders,
        graph: feed
            .delays
            .get(call)
            .and_then(|log| delay_graph(log, now_ms, POPOVER_MS)),
        ears,
        levels: levels_of(feed, call),
    })
}

/// The voice part of `id`'s person card; `None` on our own card.
#[must_use]
pub fn card_voice(people: &PeopleVm, feed: &CallFeed, id: &MemberId, now_ms: u64) -> Option<CardVoiceVm> {
    let p = people.members.iter().find(|p| &p.id == id && !p.is_me)?;
    let (ears, call) = (p.ears, people.call_id(id));
    let graph = feed.delays.get(call).and_then(|log| delay_graph(log, now_ms, CARD_MS));
    Some(CardVoiceVm {
        delay: (feed.links.get(call))
            .filter(|l| l.connected)
            .map(|l| format!("{} ms", l.delay_ms())),
        jam_tip: graph.as_ref().is_some_and(|g| g.avg() > TIP_MS),
        graph,
        volume: (p.voice != Voice::Out).then(|| fader(p, ears, Track::Voice, feed.instruments_off)),
        ears,
        ring: can_ring(people, id),
        ringing: false, // the shell knows
    })
}

/// `ears` after a fader moved to `db`: moving it unmutes (as today).
#[must_use]
pub fn with_db(mut ears: Ears, track: Track, db: f32) -> Ears {
    // snapped to the fader's 0.5 dB steps, so a drag to the bottom is silence, as it shows
    let g = db_gain((db * 2.0).round() / 2.0);
    match track {
        Track::Voice => (ears.volume, ears.muted) = (g, false),
        Track::Instrument => (ears.instrument_volume, ears.instrument_muted) = (g, false),
    }
    ears
}

/// `ears` with that track's mute flipped.
#[must_use]
pub fn with_mute_toggled(mut ears: Ears, track: Track) -> Ears {
    match track {
        Track::Voice => ears.muted = !ears.muted,
        Track::Instrument => ears.instrument_muted = !ears.instrument_muted,
    }
    ears
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::call_model::tests::{GOOD, roster};

    #[test]
    fn decibels_like_todays_fader() {
        assert_eq!(gain_db(1.0), 0.0);
        assert_eq!(gain_db(0.5), -6.0);
        assert_eq!(gain_db(0.0), FLOOR_DB);
        assert_eq!(gain_db(2.0), 0.0, "no boost above 100%");
        assert_eq!(db_gain(FLOOR_DB), 0.0);
        assert!((db_gain(-6.0) - 0.501).abs() < 0.001);
        assert_eq!(db_gain(6.0), 1.0);
        assert_eq!(
            (db_text(FLOOR_DB), db_text(-6.5), db_text(0.0)),
            ("−∞".into(), "−6.5 dB".into(), "0.0 dB".into())
        );
    }

    #[test]
    fn the_popover_has_voice_and_instrument_only_while_they_send_one() {
        let mut feed = CallFeed::default();
        let bob = MemberId(2);
        let vm = ears_vm(&roster(), &feed, &bob, 0).unwrap();
        assert_eq!(vm.faders.len(), 1);
        assert_eq!(vm.faders[0].label, "bob's voice volume");
        assert_eq!(vm.faders[0].mute_label, "Mute bob's voice");
        feed.instruments.insert(bob.clone());
        let vm = ears_vm(&roster(), &feed, &bob, 0).unwrap();
        assert_eq!(vm.faders[1].title, "Instrument");
        assert!(!vm.faders[1].off);
        // Mute for me silences their instrument anyway: said, not hidden
        let mut r = roster();
        r.members[1].ears.muted = true;
        let vm = ears_vm(&r, &feed, &bob, 0).unwrap();
        assert!(vm.faders[1].off && vm.faders[0].muted);
        assert_eq!(
            vm.faders[0].mute_label, "Mute bob's voice",
            "one name; the state is the toggle's"
        );
        feed.instruments_off = true;
        assert!(ears_vm(&roster(), &feed, &bob, 0).unwrap().faders[1].off);
    }

    #[test]
    fn the_popover_is_for_friends_in_voice_even_another_channel() {
        let feed = CallFeed::default();
        assert!(ears_vm(&roster(), &feed, &MemberId(3), 0).is_some(), "cat, in Studio");
        assert!(
            ears_vm(&roster(), &feed, &MemberId(4), 0).is_none(),
            "dan, out of voice"
        );
        assert!(ears_vm(&roster(), &feed, &MemberId(1), 0).is_none(), "never ourselves");
    }

    /// #1448: bob is in voice on a second device (7), which is what the calls know them by.
    #[test]
    fn what_the_calls_know_of_a_friend_is_found_by_their_device_in_voice() {
        let mut people = roster();
        let (bob, phone) = (MemberId(2), MemberId(7));
        people.calls.insert(bob.clone(), phone.clone());
        let mut feed = CallFeed::default();
        feed.links.insert(phone.clone(), GOOD);
        feed.speaking.insert(phone.clone());
        feed.instruments.insert(phone.clone());
        feed.levels.insert((phone.clone(), Track::Voice), -12.0);
        let screen = crate::views::call_model::call_screen(&people, &feed).unwrap();
        let tile = screen.tiles.iter().find(|t| t.id == bob).unwrap();
        assert!(tile.speaking && !tile.connecting);
        let vm = ears_vm(&people, &feed, &bob, 0).unwrap();
        assert_eq!((vm.faders.len(), vm.levels[0]), (2, Some(-12.0)));
        assert!(card_voice(&people, &feed, &bob, 0).unwrap().delay.is_some());
    }

    #[test]
    fn a_fader_unmutes_and_the_lamp_toggles() {
        let e = with_mute_toggled(Ears::default(), Track::Instrument);
        assert!(e.instrument_muted && !e.muted);
        let e = with_db(e, Track::Instrument, -6.0);
        assert!(!e.instrument_muted);
        assert!((e.instrument_volume - 0.501).abs() < 0.001);
        assert_eq!(e.volume, 1.0, "the voice is left alone");
        assert_eq!(with_db(e, Track::Voice, -59.8).volume, 0.0, "the bottom is silence");
    }

    #[test]
    fn the_card_graphs_two_minutes_with_the_jam_tip_past_50_ms() {
        let mut feed = CallFeed::default();
        let bob = MemberId(2);
        feed.links.insert(bob.clone(), GOOD);
        // a sample every 2 s; the oldest is past 2 minutes and left out
        feed.delays
            .insert(bob.clone(), vec![(0, 400), (130_000, 40), (132_000, 44), (134_000, 48)]);
        let card = card_voice(&roster(), &feed, &bob, 134_000).unwrap();
        let g = card.graph.unwrap();
        assert_eq!(g.summary, "Last 2 min: low 40, avg 44, high 48 ms");
        assert_eq!(g.points.len(), 3);
        assert_eq!(g.points[2].0, 1.0, "the newest at the right");
        assert_eq!(g.at(1.0).as_deref(), Some("48 ms, 0 s ago"));
        assert_eq!(g.at(0.0).as_deref(), Some("40 ms, 4 s ago"));
        assert!(!card.jam_tip);
        assert_eq!(card.delay.as_deref(), Some("42 ms"));
        assert_eq!(card.volume.unwrap().label, "bob's voice volume");
        feed.delays.insert(bob.clone(), vec![(130_000, 60), (132_000, 70)]);
        assert!(card_voice(&roster(), &feed, &bob, 134_000).unwrap().jam_tip);
        // one sample draws nothing
        feed.delays.insert(bob.clone(), vec![(132_000, 70)]);
        assert!(card_voice(&roster(), &feed, &bob, 134_000).unwrap().graph.is_none());
    }

    #[test]
    fn the_card_has_volume_only_in_voice_and_none_on_our_own() {
        let feed = CallFeed::default();
        let dan = card_voice(&roster(), &feed, &MemberId(4), 0).unwrap();
        assert!(dan.volume.is_none() && dan.delay.is_none());
        assert!(dan.ring, "we're in voice, dan isn't");
        assert!(
            !card_voice(&roster(), &feed, &MemberId(2), 0).unwrap().ring,
            "bob is with us"
        );
        assert!(card_voice(&roster(), &feed, &MemberId(1), 0).is_none());
    }
}
