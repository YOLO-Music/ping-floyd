//! One friend's link from a `getStats` report, every [`POLL`] (today's sdp.ts `statsOf` and rtc.ts `latency`,
//! voice-call.md #747): the pair in use and its path, the round trip, their voice's jitter buffer, loss and jitter.

use std::collections::VecDeque;
use std::time::Duration;

use libwebrtc::stats::{IceCandidateType, InboundRtpStats, RtcStats};

/// How often each call's stats are read.
pub const POLL: Duration = Duration::from_secs(2);
/// Loss is counted over this many polls (~4 s).
const LOSS_POLLS: usize = 3;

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
}

/// What a call's next poll compares with: its last few counts.
#[derive(Debug, Default)]
pub(crate) struct Window {
    /// Their voice's `(packets lost, packets received)`, oldest first.
    counts: VecDeque<(i64, u64)>,
    /// Their voice's jitter buffer totals `(delay summed over its samples, in s; samples emitted)`.
    buffer: (f64, u64),
    buffer_ms: u32,
}

/// Seconds as whole milliseconds.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a delay: small, never negative
fn ms(s: f64) -> u32 {
    (s.max(0.0) * 1000.0).round() as u32
}

/// The link from one report, `window` moved on to it.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)] // packet counts and a 0-1 ratio
pub(crate) fn link_of(stats: &[RtcStats], window: &mut Window, connected: bool) -> Link {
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
    Link {
        rtt_ms: pair.map_or(0, |p| ms(p.candidate_pair.current_round_trip_time)),
        buffer_ms: window.buffer_ms,
        loss,
        jitter_ms,
        path,
        connected,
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
        link_of(&stats, &mut Window::default(), true).path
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
        assert_eq!(link_of(&[], &mut Window::default(), false).path, None, "no pair yet");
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
        let link = link_of(&stats, &mut Window::default(), true);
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
            link_of(&stats, window, true)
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
}
