//! The call's cues (#1011, today's cues.ts `playCue`): which cue a change asks for, and its sound, synthesized here
//! (no sound files). Pure: tests check what was asked for and the samples, and never play them.
use pf_core::PeopleVm;

use super::CallAction;
use pf_proto::Voice;

/// A cue the voice UI asks to play.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cue {
    Mute,
    Unmute,
    Deafen,
    Undeafen,
    /// Leaving voice.
    Disconnect,
    /// A knock: someone joined our voice channel.
    Join,
    /// A door shutting: someone left it.
    Leave,
    /// One trill of a ring; asked again every [`RING_EVERY_MS`] while the ring dialog has its tone.
    /// shortcut: nothing asks for it until the Store reports rings (asked on #978); ask where `ringing` is set
    Ring,
}

/// How often a ring trills.
pub const RING_EVERY_MS: u64 = 3_000;

/// What decides whether a Mute, Deafen or leave blip plays.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // four independent conditions, as today's stateCue reads them
pub struct BlipRules {
    /// Notifications' "Mute, deafen and leave" switch (on by default).
    pub off: bool,
    pub in_voice: bool,
    pub deafened: bool,
    /// A jam take is recording: a speaker blip would reach the mic.
    pub taking: bool,
}

/// The blip a dock action asks for, from our `(muted, deafened)` before it: Deafen wins over Mute when both change.
#[must_use]
pub fn action_cue(a: &CallAction, (muted, deafened): (bool, bool)) -> Option<Cue> {
    match a {
        CallAction::SetMic { deafened: d, .. } if *d != deafened => Some(if *d { Cue::Deafen } else { Cue::Undeafen }),
        CallAction::SetMic { muted: m, .. } if *m != muted => Some(if *m { Cue::Mute } else { Cue::Unmute }),
        CallAction::LeaveVoice => Some(Cue::Disconnect),
        _ => None,
    }
}

/// The blip a dock action plays, if any: `rules.deafened` is taken from after the click, as today (Undeafen blips).
#[must_use]
pub fn dock_cue(a: &CallAction, mic: (bool, bool), rules: BlipRules) -> Option<Cue> {
    let deafened = match a {
        CallAction::SetMic { deafened, .. } => *deafened,
        _ => mic.1,
    };
    blip(action_cue(a, mic)?, BlipRules { deafened, ..rules })
}

/// A blip for our own Mute, Deafen or leaving voice, if it should play (today's `stateCue`): only in voice (leaving
/// aside), and deafened hears only the Deafen cue itself. Push-to-talk never asks.
#[must_use]
pub fn blip(cue: Cue, r: BlipRules) -> Option<Cue> {
    let ok = !r.off && !r.taking && (r.in_voice || cue == Cue::Disconnect) && (!r.deafened || cue == Cue::Deafen);
    ok.then_some(cue)
}

/// The knocks and doors a roster change asks for: someone else joining or leaving our channel, while we stayed in it
/// and aren't deafened. A ghost (dropped, maybe back in 20 s) hasn't left.
#[must_use]
pub fn roster_cues(before: &PeopleVm, after: &PeopleVm, deafened: bool) -> Option<Cue> {
    let mine = |p: &PeopleVm| match p.members.iter().find(|m| m.is_me).map(|m| &m.voice) {
        Some(Voice::In(c)) => Some(c.clone()),
        _ => None,
    };
    let (Some(c), Some(c2)) = (mine(before), mine(after)) else {
        return None;
    };
    if c != c2 || deafened {
        return None;
    }
    let here = |p: &PeopleVm| -> Vec<pf_proto::MemberId> {
        p.members
            .iter()
            .filter(|m| !m.is_me && m.voice == Voice::In(c.clone()))
            .map(|m| m.id.clone())
            .collect()
    };
    let (was, now) = (here(before), here(after));
    // one or the other, as today: a join wins
    if now.iter().any(|id| !was.contains(id)) {
        Some(Cue::Join)
    } else {
        was.iter().any(|id| !now.contains(id)).then_some(Cue::Leave)
    }
}

/// A mono buffer at `rate` Hz that `cue` mixes into.
struct Buf {
    rate: f32,
    out: Vec<f32>,
}

impl Buf {
    fn at(&mut self, t: f32) -> usize {
        let i = (t * self.rate) as usize;
        if self.out.len() <= i {
            self.out.resize(i + 1, 0.0);
        }
        i
    }

    /// A sine at `freq` from `t`: a 5 ms rise to 0.12, then down to silence at 0.25 s (today's `blip`).
    fn blip(&mut self, t: f32, freq: f32) {
        let start = self.at(t);
        let end = self.at(t + 0.3);
        for (n, s) in self.out[start..end].iter_mut().enumerate() {
            let x = n as f32 / self.rate;
            let env = if x < 0.005 {
                0.12 * x / 0.005
            } else {
                // exponential from 0.12 to 0.0001 between 5 ms and 250 ms
                0.12 * (0.0001f32 / 0.12).powf(((x - 0.005) / 0.245).min(1.0))
            };
            *s += env * (std::f32::consts::TAU * freq * x).sin();
        }
    }

    /// A thud (today's `thump`): a falling sine body and a band-passed noise burst, both decaying.
    fn thump(&mut self, t: f32, th: Thump, noise: &mut Noise) {
        let start = self.at(t);
        let end = self.at(t + th.decay + 0.05);
        let mut bp = Bandpass::new(th.band, th.q, self.rate);
        let mut phase = 0.0f32;
        for (n, s) in self.out[start..end].iter_mut().enumerate() {
            let x = n as f32 / self.rate;
            let k = (x / th.decay).min(1.0);
            let freq = th.freq * th.drop.powf(k);
            phase += std::f32::consts::TAU * freq / self.rate;
            let body = 0.9 * (0.0001f32 / 0.9).powf(k) * phase.sin();
            let nk = (x / (th.decay * 0.4)).min(1.0);
            let burst = if x < th.decay {
                1.2 * (0.0001f32 / 1.2).powf(nk) * bp.run(noise.next())
            } else {
                0.0
            };
            *s += th.gain * (body + burst);
        }
    }
}

#[derive(Clone, Copy)]
struct Thump {
    freq: f32,
    drop: f32,
    decay: f32,
    band: f32,
    q: f32,
    gain: f32,
}

const KNOCK: Thump = Thump {
    freq: 170.0,
    drop: 0.8,
    decay: 0.09,
    band: 900.0,
    q: 2.0,
    gain: 0.5,
};

/// White noise from a fixed seed, so a cue sounds the same each time and tests are repeatable.
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        // xorshift32
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

/// Web Audio's band-pass biquad (the RBJ cookbook's, 0 dB at its centre).
struct Bandpass {
    b0: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x: [f32; 2],
    y: [f32; 2],
}

impl Bandpass {
    fn new(freq: f32, q: f32, rate: f32) -> Self {
        let w = std::f32::consts::TAU * freq / rate;
        let alpha = w.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: alpha / a0,
            b2: -alpha / a0,
            a1: -2.0 * w.cos() / a0,
            a2: (1.0 - alpha) / a0,
            x: [0.0; 2],
            y: [0.0; 2],
        }
    }

    fn run(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.b2 * self.x[1] - self.a1 * self.y[0] - self.a2 * self.y[1];
        self.x = [x, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }
}

/// `cue`'s sound: mono samples at `rate` Hz, ready for the output.
#[must_use]
pub fn sound(cue: Cue, rate: u32) -> Vec<f32> {
    let mut b = Buf {
        rate: rate as f32,
        out: Vec::new(),
    };
    let mut noise = Noise(0x9e37_79b9);
    let notes: &[f32] = match cue {
        Cue::Mute => &[660.0, 440.0],
        Cue::Unmute => &[440.0, 660.0],
        Cue::Deafen => &[440.0, 294.0, 220.0],
        Cue::Undeafen => &[220.0, 294.0, 440.0],
        Cue::Disconnect => &[494.0, 330.0, 247.0],
        _ => &[],
    };
    for (i, f) in notes.iter().enumerate() {
        b.blip(i as f32 * 0.09, *f);
    }
    match cue {
        Cue::Join => {
            for (at, gain) in [(0.0, 0.5), (0.16, 0.42), (0.31, 0.47)] {
                b.thump(at, Thump { gain, ..KNOCK }, &mut noise);
            }
        }
        Cue::Leave => {
            // the door hits the frame, then the latch
            let door = Thump {
                freq: 75.0,
                drop: 0.6,
                decay: 0.32,
                band: 260.0,
                q: 2.0,
                gain: 0.7,
            };
            b.thump(0.0, door, &mut noise);
            let latch = Thump {
                freq: 420.0,
                drop: 0.8,
                decay: 0.035,
                band: 3200.0,
                q: 6.0,
                gain: 0.18,
            };
            b.thump(0.075, latch, &mut noise);
        }
        Cue::Ring => {
            for i in 0..10 {
                b.blip(i as f32 * 0.1, if i % 2 == 1 { 831.0 } else { 659.0 });
            }
        }
        _ => {}
    }
    b.out
}

#[cfg(test)]
mod tests {
    use super::super::tests::roster;
    use super::*;

    const RATE: u32 = 48_000;

    fn peak(s: &[f32]) -> f32 {
        s.iter().fold(0.0f32, |m, x| m.max(x.abs()))
    }

    #[test]
    fn blips_follow_todays_rules() {
        let on = BlipRules {
            in_voice: true,
            ..BlipRules::default()
        };
        assert_eq!(blip(Cue::Mute, on), Some(Cue::Mute));
        assert_eq!(blip(Cue::Mute, BlipRules { off: true, ..on }), None, "the switch");
        assert_eq!(blip(Cue::Mute, BlipRules::default()), None, "out of voice");
        assert_eq!(
            blip(Cue::Disconnect, BlipRules::default()),
            Some(Cue::Disconnect),
            "leaving"
        );
        let deaf = BlipRules { deafened: true, ..on };
        assert_eq!(blip(Cue::Unmute, deaf), None);
        assert_eq!(blip(Cue::Deafen, deaf), Some(Cue::Deafen), "Deafen itself still plays");
        assert_eq!(
            blip(Cue::Deafen, BlipRules { taking: true, ..on }),
            None,
            "never into a take"
        );
    }

    #[test]
    fn dock_actions_ask_for_their_blip() {
        let mic = |muted, deafened| CallAction::SetMic { muted, deafened };
        assert_eq!(action_cue(&mic(true, false), (false, false)), Some(Cue::Mute));
        assert_eq!(action_cue(&mic(false, false), (true, false)), Some(Cue::Unmute));
        assert_eq!(action_cue(&mic(true, true), (true, false)), Some(Cue::Deafen));
        assert_eq!(action_cue(&mic(true, false), (true, true)), Some(Cue::Undeafen));
        assert_eq!(
            action_cue(&CallAction::LeaveVoice, (false, false)),
            Some(Cue::Disconnect)
        );
        assert_eq!(action_cue(&CallAction::CloseEars, (false, false)), None);
        let rules = BlipRules {
            in_voice: true,
            ..BlipRules::default()
        };
        assert_eq!(dock_cue(&mic(true, false), (true, true), rules), Some(Cue::Undeafen));
        assert_eq!(dock_cue(&mic(true, true), (true, false), rules), Some(Cue::Deafen));
        assert_eq!(
            dock_cue(&mic(false, true), (true, true), rules),
            None,
            "deafened hears no Unmute"
        );
    }

    #[test]
    fn knocks_and_doors_for_others_in_our_channel() {
        let before = roster(); // ann (us) and bob in Lounge, cat in Studio, dan out
        let mut after = roster();
        after.members[3].voice = Voice::In("Lounge".into());
        assert_eq!(roster_cues(&before, &after, false), Some(Cue::Join));
        assert_eq!(roster_cues(&before, &after, true), None, "deafened");
        let mut gone = roster();
        gone.members[1].voice = Voice::Out;
        assert_eq!(roster_cues(&before, &gone, false), Some(Cue::Leave));
        // cat moving between other channels, or us joining or switching, asks for nothing
        let mut moved = roster();
        moved.members[2].voice = Voice::Out;
        assert_eq!(roster_cues(&before, &moved, false), None);
        let mut switched = roster();
        switched.members[0].voice = Voice::In("Studio".into());
        assert_eq!(roster_cues(&before, &switched, false), None);
        // a ghost keeps its voice, so it hasn't left
        let mut ghost = roster();
        ghost.members[1].ghost = true;
        assert_eq!(roster_cues(&before, &ghost, false), None);
    }

    #[test]
    fn blips_are_soft_and_short() {
        let s = sound(Cue::Mute, RATE);
        // two notes 90 ms apart, each 300 ms
        assert_eq!(s.len(), (0.39 * RATE as f32) as usize + 1);
        assert!(peak(&s) <= 0.25 && peak(&s) > 0.1, "{}", peak(&s));
        assert!(peak(&s[s.len() - 480..]) < 0.001, "silent by the end");
        assert_eq!(sound(Cue::Mute, RATE), s, "the same every time");
        assert_eq!(sound(Cue::Deafen, RATE).len(), (0.48 * RATE as f32) as usize + 1);
    }

    #[test]
    fn the_knock_has_three_hits_and_the_door_dies_away() {
        let s = sound(Cue::Join, RATE);
        let hit = |t: f32| peak(&s[(t * RATE as f32) as usize..((t + 0.02) * RATE as f32) as usize]);
        for t in [0.0, 0.16, 0.31] {
            assert!(hit(t) > 0.1, "a hit at {t}: {}", hit(t));
        }
        assert!(hit(0.12) < hit(0.16) / 4.0, "quiet between hits");
        let door = sound(Cue::Leave, RATE);
        assert!(door.iter().all(|x| x.is_finite()));
        assert!(peak(&door) < 1.0, "{}", peak(&door));
        assert!(peak(&door[door.len() - 480..]) < 0.01);
    }

    #[test]
    fn a_ring_is_one_trill_of_ten_notes() {
        let s = sound(Cue::Ring, RATE);
        assert_eq!(s.len(), (1.2 * RATE as f32) as usize + 1);
        assert!(peak(&s) < 0.3);
    }
}
