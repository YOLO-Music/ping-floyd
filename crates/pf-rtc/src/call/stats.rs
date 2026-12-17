//! One friend's link from a `getStats` report, every [`POLL`] (today's sdp.ts `statsOf` and rtc.ts `latency`,
//! voice-call.md #747): the pair in use and its path, the round trip, their voice's jitter buffer, loss and jitter;
//! the loss friends report on our audio (the packet-loss hint) and the upload back-off ([`Back`]).

use std::collections::VecDeque;
use std::time::Duration;

use libwebrtc::stats::{IceCandidateType, InboundRtpStats, RtcStats};

/// How often each call's stats are read.
pub const POLL: Duration = Duration::from_secs(2);
/// Loss is counted over this many polls (~4 s).
const LOSS_POLLS: usize = 3;
/// The packet-loss hint: the last this many polls (10 s) of our audio to a friend each lost over [`LOSING`].
const UP_POLLS: usize = 5;
/// shortcut: today's picked threshold (sdp.ts `struggling`), not measured on a real weak line; tune it if the hint
/// shows on good lines.
const LOSING: f64 = 0.05;

/// How a call reaches a friend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Path {
    /// Both ends' own addresses: one network (a peer-reflexive end reads as host: mostly a LAN friend's mDNS one).
    DirectHost,
    /// Through a NAT, without the relay.
    DirectSrflx,
    /// Through the TURN relay.
    Relayed,
}

/// One friend's link, as the call view draws it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Link {
    /// The pair in use's current round trip; 0 until there is one.
    pub rtt_ms: u32,
    /// Their voice's receive jitter buffer: its average delay since the last poll.
    pub buffer_ms: u32,
    /// Of their voice's packets, lost over the last ~4 s, 0 to 1.
    pub loss: f32,
    /// Their voice's interarrival jitter.
    pub jitter_ms: f32,
    /// `None` until the call has picked a candidate pair.
    pub path: Option<Path>,
    /// The call is up.
    pub connected: bool,
    /// Our audio to them kept losing over 5% for 10 s (today's `struggling`): the packet-loss hint suggests a lower
    /// Audio quality. A hint only: nothing switches by itself.
    pub losing: bool,
    /// The link's estimate of what we can send them, bits a second; 0 until there is one.
    pub out_bps: u64,
}

/// What a call's next poll compares with: its last few counts.
#[derive(Debug, Default)]
pub(crate) struct Window {
    /// Their voice's `(packets lost, packets received)`, oldest first.
    counts: VecDeque<(i64, u64)>,
    /// Their voice's jitter buffer totals `(delay summed over its samples, in s; samples emitted)`.
    buffer: (f64, u64),
    buffer_ms: u32,
    /// The worst loss friends reported on our audio, a poll each while our voice sends, newest last.
    up: VecDeque<f64>,
    /// The upload back-off.
    pub(crate) back: Back,
}

/// Seconds as whole milliseconds.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a delay: small, never negative
fn ms(s: f64) -> u32 {
    (s.max(0.0) * 1000.0).round() as u32
}

/// The link from one report, `window` moved on to it. `sending`: our voice sends now (muted, nothing goes out and
/// the last report's loss is stale, so that poll isn't counted: push-to-talk mutes between presses).
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::too_many_lines
)] // packet counts, a 0-1 ratio and a positive rate
pub(crate) fn link_of(stats: &[RtcStats], window: &mut Window, connected: bool, sending: bool) -> Link {
    let pairs = || {
        stats.iter().filter_map(|s| match s {
            RtcStats::CandidatePair(p) => Some(p),
            _ => None,
        })
    };
    let selected = stats.iter().find_map(|s| match s {
        RtcStats::Transport(t) if !t.transport.selected_candidate_pair_id.is_empty() => {
            pairs().find(|p| p.rtc.id == t.transport.selected_candidate_pair_id)
        }
        _ => None,
    });
    // the transport's selected pair; else a nominated one (after a network change an old one may still say nominated)
    let pair = selected.or_else(|| pairs().find(|p| p.candidate_pair.nominated));
    let kind = |id: &str| {
        stats.iter().find_map(|s| match s {
            RtcStats::LocalCandidate(c) if c.rtc.id == id => c.local_candidate.candidate_type,
            RtcStats::RemoteCandidate(c) if c.rtc.id == id => c.remote_candidate.candidate_type,
            _ => None,
        })
    };
    let path = pair.map(|p| {
        let ends = [
            kind(&p.candidate_pair.local_candidate_id),
            kind(&p.candidate_pair.remote_candidate_id),
        ];
        if ends.contains(&Some(IceCandidateType::Relay)) {
            Path::Relayed
        } else if ends.contains(&Some(IceCandidateType::Srflx)) {
            Path::DirectSrflx
        } else {
            Path::DirectHost
        }
    });
    // their voice: the audio negotiated first (lowest mid); the instrument track comes after
    let voice: Option<&InboundRtpStats> = stats
        .iter()
        .filter_map(|s| match s {
            RtcStats::InboundRtp(r) if r.stream.kind == "audio" => Some(r),
            _ => None,
        })
        .min_by_key(|r| r.inbound.mid.parse::<u32>().unwrap_or(u32::MAX));
    let (mut loss, mut jitter_ms) = (0.0, 0.0);
    if let Some(v) = voice {
        window
            .counts
            .push_back((v.received.packets_lost, v.received.packets_received));
        if window.counts.len() > LOSS_POLLS {
            window.counts.pop_front();
        }
        if let (Some(first), Some(last)) = (window.counts.front(), window.counts.back()) {
            // packetsLost can fall (duplicates): never below none
            let dropped = (last.0 - first.0).max(0) as f64;
            let expected = dropped + last.1.saturating_sub(first.1) as f64;
            if expected > 0.0 {
                loss = (dropped / expected) as f32;
            }
        }
        jitter_ms = (v.received.jitter * 1000.0) as f32;
        let now = (v.inbound.jitter_buffer_delay, v.inbound.jitter_buffer_emitted_count);
        let emitted = now.1.saturating_sub(window.buffer.1);
        if emitted > 0 {
            window.buffer_ms = ms((now.0 - window.buffer.0) / emitted as f64);
        }
        window.buffer = now;
    }
    if sending {
        // the worst loss any of our audio tracks' receiver reports (RTCP)
        let up = stats
            .iter()
            .filter_map(|s| match s {
                RtcStats::RemoteInboundRtp(r) if r.stream.kind == "audio" => Some(r.remote_inbound.fraction_lost),
                _ => None,
            })
            .fold(0.0, f64::max);
        window.up.push_back(up);
        if window.up.len() > UP_POLLS {
            window.up.pop_front();
        }
    }
    Link {
        rtt_ms: pair.map_or(0, |p| ms(p.candidate_pair.current_round_trip_time)),
        buffer_ms: window.buffer_ms,
        loss,
        jitter_ms,
        path,
        connected,
        losing: window.up.len() == UP_POLLS && window.up.iter().all(|l| *l > LOSING),
        out_bps: pair.map_or(0, |p| p.candidate_pair.available_outgoing_bitrate.max(0.0) as u64),
    }
}

/// A rate cut by the back-off level (halved a level), never under its floor (today's `cut`).
pub(crate) fn cut(bps: u64, level: u32, floor: u64) -> u64 {
    (bps >> level).max(floor)
}

/// The upload back-off to one friend (today's sdp.ts `backoff`, #747): its level cuts the instrument, share and
/// camera senders (halved a level, at most 3); the voice is never cut.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Back {
    pub(crate) level: u32,
    /// Calm polls in a row at this level.
    calm: u32,
    /// The best round trip seen, creeping up 5 ms a poll, so a new route's longer trip becomes the baseline.
    best: Option<u32>,
    /// The last poll's estimate of what we can send.
    out: Option<u64>,
}

impl Back {
    /// One poll on: up a level when the link's estimate (`out`) is falling and under 0.8 of what our audio must send
    /// at this level (`need`: Opus is CBR here, it can't adapt by itself), or the round trip climbs 80 ms over its
    /// best (a queue filling); down a level after 5 calm polls (10 s). Falling, not just low: the estimate starts low
    /// and climbs with what is sent, so a low one alone would trip every call's start and then hold itself down.
    /// shortcut: 0.8, 80 ms, 5 ms and 10 s are today's picks, not measured on a bad line; tune them from real numbers.
    pub(crate) fn next(self, out: Option<u64>, need: impl Fn(u32) -> u64, rtt_ms: Option<u32>) -> Self {
        let best = rtt_ms.map_or(self.best, |r| Some(r.min(self.best.map_or(r, |b| b + 5))));
        // out < need × 0.8, in integers
        let falling = matches!((out, self.out), (Some(o), Some(was)) if o < was && o * 5 < need(self.level) * 4);
        let queued = matches!((rtt_ms, best), (Some(r), Some(b)) if r.saturating_sub(b) > 80);
        let (level, calm) = if queued || falling {
            ((self.level + 1).min(3), 0)
        } else if self.level > 0 && self.calm + 1 >= 5 {
            (self.level - 1, 0)
        } else if self.level > 0 {
            (self.level, self.calm + 1)
        } else {
            (0, 0)
        };
        Self { level, calm, best, out }
    }
}

#[cfg(test)]
mod tests {
    use libwebrtc::stats::{
        CandidatePairStats, LocalCandidateStats, RemoteCandidateStats, TransportStats, dictionaries,
    };

    use super::*;

    fn id(id: &str) -> dictionaries::RtcStats {
        dictionaries::RtcStats {
            id: id.into(),
            timestamp: 0,
        }
    }

    fn pair(name: &str, local: &str, remote: &str, nominated: bool, rtt_s: f64) -> RtcStats {
        RtcStats::CandidatePair(CandidatePairStats {
            rtc: id(name),
            candidate_pair: dictionaries::CandidatePairStats {
                local_candidate_id: local.into(),
                remote_candidate_id: remote.into(),
                nominated,
                current_round_trip_time: rtt_s,
                ..Default::default()
            },
        })
    }

    fn local(name: &str, kind: IceCandidateType) -> RtcStats {
        RtcStats::LocalCandidate(LocalCandidateStats {
            rtc: id(name),
            local_candidate: dictionaries::IceCandidateStats {
                candidate_type: Some(kind),
                ..Default::default()
            },
        })
    }

    fn remote(name: &str, kind: IceCandidateType) -> RtcStats {
        RtcStats::RemoteCandidate(RemoteCandidateStats {
            rtc: id(name),
            remote_candidate: dictionaries::IceCandidateStats {
                candidate_type: Some(kind),
                ..Default::default()
            },
        })
    }

    fn selected(pair: &str) -> RtcStats {
        RtcStats::Transport(TransportStats {
            rtc: id("t"),
            transport: dictionaries::TransportStats {
                selected_candidate_pair_id: pair.into(),
                ..Default::default()
            },
        })
    }

    /// An inbound audio track: `(lost, received)` packets, jitter in s, jitter buffer totals in s and samples.
    fn inbound(mid: &str, counts: (i64, u64), jitter_s: f64, buffer: (f64, u64)) -> RtcStats {
        let mut r = InboundRtpStats::default();
        r.stream.kind = "audio".into();
        r.inbound.mid = mid.into();
        (r.received.packets_lost, r.received.packets_received) = counts;
        r.received.jitter = jitter_s;
        (r.inbound.jitter_buffer_delay, r.inbound.jitter_buffer_emitted_count) = buffer;
        RtcStats::InboundRtp(r)
    }

    fn path(local_kind: IceCandidateType, remote_kind: IceCandidateType) -> Option<Path> {
        let stats = [
            local("l", local_kind),
            remote("r", remote_kind),
            pair("p", "l", "r", true, 0.04),
        ];
        link_of(&stats, &mut Window::default(), true, true).path
    }

    #[test]
    fn the_path_comes_from_the_pairs_candidate_types() {
        use IceCandidateType::{Host, Prflx, Relay, Srflx};
        assert_eq!(path(Host, Host), Some(Path::DirectHost));
        assert_eq!(
            path(Prflx, Host),
            Some(Path::DirectHost),
            "peer-reflexive reads as host"
        );
        assert_eq!(path(Host, Srflx), Some(Path::DirectSrflx));
        assert_eq!(path(Srflx, Relay), Some(Path::Relayed), "relay wins over srflx");
        assert_eq!(
            link_of(&[], &mut Window::default(), false, true).path,
            None,
            "no pair yet"
        );
    }

    #[test]
    fn the_transports_selected_pair_wins_over_a_stale_nominated_one() {
        let stats = [
            local("l1", IceCandidateType::Host),
            remote("r1", IceCandidateType::Host),
            local("l2", IceCandidateType::Relay),
            pair("old", "l1", "r1", true, 0.01),
            pair("new", "l2", "r1", false, 0.09),
            selected("new"),
        ];
        let link = link_of(&stats, &mut Window::default(), true, true);
        assert_eq!((link.path, link.rtt_ms), (Some(Path::Relayed), 90));
    }

    #[test]
    fn rtt_jitter_and_buffer_in_ms_loss_over_three_polls_from_the_voice() {
        let mut window = Window::default();
        let poll = |window: &mut Window, voice: RtcStats| {
            let stats = [
                local("l", IceCandidateType::Host),
                remote("r", IceCandidateType::Host),
                pair("p", "l", "r", true, 0.0406),
                // the instrument track (a later mid) never counts
                inbound("1", (500, 0), 0.5, (100.0, 1)),
                voice,
            ];
            link_of(&stats, window, true, true)
        };
        let first = poll(&mut window, inbound("0", (0, 100), 0.003, (960.0, 96_000)));
        assert_eq!(
            (first.rtt_ms, first.jitter_ms, first.buffer_ms, first.loss),
            (41, 3.0, 10, 0.0)
        );
        // 2 s on: 10 lost of 100 sent; 96,000 more samples held 20 ms each (the delay is summed per sample, in s)
        let second = poll(&mut window, inbound("0", (10, 190), 0.012, (2880.0, 192_000)));
        assert_eq!((second.jitter_ms, second.buffer_ms), (12.0, 20));
        assert!((second.loss - 0.1).abs() < 1e-6, "{}", second.loss);
        // no samples since: the buffer keeps its last value; loss spans the oldest of the last three polls
        let third = poll(&mut window, inbound("0", (10, 290), 0.0, (2880.0, 192_000)));
        assert_eq!(third.buffer_ms, 20);
        assert!((third.loss - 10.0 / 200.0).abs() < 1e-6, "{}", third.loss);
        let fourth = poll(&mut window, inbound("0", (10, 390), 0.0, (2880.0, 192_000)));
        assert!(
            (fourth.loss - 0.0).abs() < 1e-6,
            "the first poll left the window: {}",
            fourth.loss
        );
    }

    fn up(lost: f64) -> RtcStats {
        let mut r = libwebrtc::stats::RemoteInboundRtpStats::default();
        r.stream.kind = "audio".into();
        r.remote_inbound.fraction_lost = lost;
        RtcStats::RemoteInboundRtp(r)
    }

    #[test]
    fn losing_takes_five_polls_over_five_percent_counted_only_while_sending() {
        let mut window = Window::default();
        let mut poll = |lost, sending| link_of(&[up(0.01), up(lost)], &mut window, true, sending).losing;
        for _ in 0..4 {
            assert!(!poll(0.08, true), "not yet 10 s");
        }
        assert!(!poll(0.0, false), "a muted poll isn't counted");
        assert!(poll(0.08, true), "five in a row, the worst track's loss");
        assert!(!poll(0.05, true), "5% isn't over");
    }

    #[test]
    fn the_estimate_comes_from_the_pair_in_use() {
        let mut p = pair("p", "l", "r", true, 0.02);
        if let RtcStats::CandidatePair(c) = &mut p {
            c.candidate_pair.available_outgoing_bitrate = 1_500_000.0;
        }
        assert_eq!(link_of(&[p], &mut Window::default(), true, true).out_bps, 1_500_000);
    }

    #[test]
    fn back_off_steps_up_on_a_queue_or_a_falling_estimate_and_down_after_10_s_calm() {
        let need = |level: u32| 128_000 + cut(510_000, level, 64_000);
        let mut b = Back::default();
        // the estimate climbs at the start: low but not falling, no step
        for out in [300_000, 400_000, 500_000] {
            b = b.next(Some(out), need, Some(40));
            assert_eq!(b.level, 0);
        }
        // falling, but still over 0.8 of what audio needs (638 kbps): no step
        b = b
            .next(Some(1_000_000), need, Some(40))
            .next(Some(900_000), need, Some(40));
        assert_eq!(b.level, 0);
        // falling under it: up a level, the instrument now 255 kbps
        b = b.next(Some(400_000), need, Some(40));
        assert_eq!((b.level, cut(510_000, b.level, 64_000)), (1, 255_000));
        // a round trip 80 ms over its best: up again; at most 3; the floor holds
        for _ in 0..4 {
            b = b.next(Some(400_000), need, Some(200));
        }
        assert_eq!(b.level, 3);
        assert_eq!(cut(128_000, 3, 64_000), 64_000, "floored");
        // the best creeps up 5 ms a poll: a lasting 200 ms trip becomes calm, then a level comes off per 5 calm polls
        let mut polls = 0;
        while b.level == 3 {
            b = b.next(Some(400_000), need, Some(200));
            polls += 1;
        }
        assert!(polls > 5, "{polls}");
        for _ in 0..4 {
            b = b.next(Some(400_000), need, Some(200));
        }
        assert_eq!(b.level, 2, "not yet 10 s");
        b = b.next(Some(400_000), need, Some(200));
        assert_eq!(b.level, 1);
        // no pair yet: nothing moves the best
        assert_eq!(Back::default().next(None, need, None), Back::default());
    }
}
