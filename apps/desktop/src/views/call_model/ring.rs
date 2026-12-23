//! Ringing a friend into voice (#1011, today's people.ts `ringSync`): who can be rung, and an incoming ring's dialog
//! until it stops.
use pf_core::PeopleVm;
use pf_proto::{MemberId, Presence, Voice};

use super::{CallFeed, me, mic_of};

/// How long a ring rings.
pub const RING_MS: u64 = 20_000;

/// A ring that came in: who rang, into which voice channel, and when.
#[derive(Debug, Clone, PartialEq)]
pub struct Ringing {
    pub from: MemberId,
    pub channel: String,
    pub since_ms: u64,
}

/// The ring dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct RingVm {
    /// Today's "bob is ringing you: join them in Lounge?".
    pub title: String,
    pub channel: String,
    /// The ringtone plays; not with Do Not Disturb, Deafen, or a caller we muted (the dialog still shows).
    /// shortcut: a jam take recording should silence it too; add that when the jam recorder reports it.
    /// shortcut: so should a muted room (today's `muteOn(roomMuteKey)`, `pf_core::mute_on`); add it when the shell reads room mute.
    pub tone: bool,
}

/// Ring shows on a friend's card while we are in voice and they aren't in our channel.
#[must_use]
pub fn can_ring(people: &PeopleVm, id: &MemberId) -> bool {
    let Some(mine) = people.my_voice() else {
        return false;
    };
    people
        .members
        .iter()
        .any(|p| &p.id == id && !p.is_me && p.voice != Voice::In(mine.to_owned()))
}

/// The dialog for `r` at `now_ms`, or `None` once it stops: after 20 s, when the caller is gone or out of that
/// channel, or when we are in it.
#[must_use]
pub fn ring_vm(r: &Ringing, people: &PeopleVm, feed: &CallFeed, now_ms: u64) -> Option<RingVm> {
    if now_ms.saturating_sub(r.since_ms) >= RING_MS {
        return None;
    }
    let caller = people.caller(&r.from)?;
    let there = Voice::In(r.channel.clone());
    if caller.voice != there {
        return None;
    }
    let me = me(people)?;
    if me.voice == there {
        return None;
    }
    let deafened = mic_of(me, feed).1;
    let dnd = me.presence == Some(Presence::Dnd);
    let muted_caller = caller.ears.muted;
    Some(RingVm {
        title: format!(
            "{} is ringing you: join them in {}?",
            caller.name,
            pf_core::people::voice_title(&r.channel)
        ),
        channel: r.channel.clone(),
        tone: !(deafened || dnd || muted_caller),
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::roster;
    use super::*;

    #[test]
    fn ring_only_a_friend_outside_our_channel_while_we_are_in_voice() {
        let mut r = roster();
        assert!(!can_ring(&r, &MemberId(2)), "bob is in our Lounge");
        assert!(can_ring(&r, &MemberId(3)), "cat, in Studio");
        assert!(can_ring(&r, &MemberId(4)), "dan, out of voice (the room says so)");
        assert!(!can_ring(&r, &MemberId(1)), "never ourselves");
        r.members[0].voice = Voice::Out;
        assert!(!can_ring(&r, &MemberId(3)), "not out of voice");
    }

    #[test]
    fn a_ring_stops_on_time_when_the_caller_leaves_or_we_join() {
        // cat (in Studio) rings ann (us, in Lounge)
        let ring = Ringing {
            from: MemberId(3),
            channel: "Studio".into(),
            since_ms: 1_000,
        };
        let feed = CallFeed::default();
        let mut r = roster();
        let vm = ring_vm(&ring, &r, &feed, 1_000).unwrap();
        assert_eq!(vm.title, "cat is ringing you: join them in Studio?");
        assert!(vm.tone);
        assert!(ring_vm(&ring, &r, &feed, 1_000 + RING_MS).is_none(), "20 s");
        r.members[2].voice = Voice::In("Lounge".into());
        assert!(
            ring_vm(&ring, &r, &feed, 2_000).is_none(),
            "the caller left that channel"
        );
        let mut r = roster();
        r.calls.insert(MemberId(3), MemberId(9));
        let other_device = Ringing {
            from: MemberId(9),
            ..ring.clone()
        };
        assert!(
            ring_vm(&other_device, &r, &feed, 2_000).is_some(),
            "their device in voice rang"
        );
        let mut r = roster();
        r.members[0].voice = Voice::In("Studio".into());
        assert!(ring_vm(&ring, &r, &feed, 2_000).is_none(), "we joined it");
    }

    #[test]
    fn no_tone_with_dnd_deafen_or_a_caller_we_muted() {
        let ring = Ringing {
            from: MemberId(3),
            channel: "Studio".into(),
            since_ms: 0,
        };
        let mut r = roster();
        r.members[0].presence = Some(Presence::Dnd);
        assert!(!ring_vm(&ring, &r, &CallFeed::default(), 0).unwrap().tone);
        let deaf = CallFeed {
            mic: Some((false, true)),
            ..CallFeed::default()
        };
        assert!(!ring_vm(&ring, &roster(), &deaf, 0).unwrap().tone);
        let mut muted = roster();
        muted.members[2].ears.muted = true;
        assert!(!ring_vm(&ring, &muted, &CallFeed::default(), 0).unwrap().tone);
    }
}
