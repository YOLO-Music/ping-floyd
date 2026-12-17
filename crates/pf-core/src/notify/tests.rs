#![allow(clippy::unwrap_used)]
use pf_proto::{MemberId, Ms, SearchHit};

use super::*;
use crate::testing::MemStorage;
use crate::{ChannelVm, Delivery, DmVm};

const URL: &str = "ws://s/room/jam";
const OTHER: &str = "ws://s/room/band";
const T0: u64 = 1_700_000_000_000;

fn msg(ts: u64, name: &str, text: &str, mentions_me: bool) -> MessageVm {
    MessageVm {
        key: format!("k{ts}"),
        id: None,
        from: Some(MemberId(2)),
        name: name.into(),
        text: text.into(),
        ts: Ms(ts),
        mine: name == "me",
        edited: false,
        delivery: Delivery::Sent,
        pinned: false,
        reply: None,
        image: None,
        poll: None,
        reactions: Vec::new(),
        fwd: None,
        mentions_me,
        file: None,
    }
}

fn channel(name: &str, messages: Vec<MessageVm>, unread: u32, mentions: u32) -> ChannelVm {
    ChannelVm {
        name: name.into(),
        topic: String::new(),
        messages,
        read: Ms(0),
        unread,
        mentions,
        typing: Vec::new(),
        pins: Vec::new(),
    }
}

fn chat(channels: Vec<ChannelVm>) -> ChatVm {
    ChatVm {
        channels,
        ..ChatVm::default()
    }
}

fn away_in(n: &mut Notifier<MemStorage>, room: &str, channel: &str, away: bool) {
    n.apply(
        NotifyCommand::View(View {
            away,
            room: Some(room.into()),
            channel: Some(channel.into()),
            dm: None,
        }),
        T0,
    );
}

#[test]
fn the_welcome_is_counted_but_only_later_messages_alert() {
    let mut n = Notifier::new(MemStorage::default());
    away_in(&mut n, URL, "general", true);
    let old = vec![msg(T0 - 5000, "ann", "hi @me", true)];
    let a = n.feed(URL, "jam", &chat(vec![channel("general", old.clone(), 1, 1)]), T0);
    assert_eq!(a, Alerts::default(), "history never alerts");
    let mut now = old;
    now.push(msg(T0 + 1, "ann", "@me look\n📎 a.txt (1 KB)\n[file:abcdef12]", true));
    let a = n.feed(URL, "jam", &chat(vec![channel("general", now.clone(), 2, 2)]), T0 + 10);
    assert!(a.sound && a.attention);
    assert_eq!(a.toasts.len(), 1);
    let t = &a.toasts[0];
    assert_eq!(
        (t.title.as_str(), t.tag.as_str(), t.body.as_str(), t.silent),
        ("ann in #general", "chat-general", "@me look\n📎 a.txt (1 KB)", true)
    );
    // the same chat again (an edit, a reaction) is nothing new; our own message never alerts
    now.push(msg(T0 + 2, "me", "@me", true));
    assert_eq!(
        n.feed(URL, "jam", &chat(vec![channel("general", now.clone(), 2, 2)]), T0 + 20),
        Alerts::default()
    );
    let vm = n.vm(T0);
    assert_eq!(vm.badge, Badge { count: 2, dot: false });
    assert_eq!(vm.title_count, 2);
    // left and joined again: the new welcome's backlog is history too
    n.feed(URL, "jam", &chat(Vec::new()), T0 + 30);
    now.push(msg(T0 + 25, "ann", "@me while you were gone", true));
    assert_eq!(
        n.feed(URL, "jam", &chat(vec![channel("general", now, 3, 3)]), T0 + 40),
        Alerts::default()
    );
}

#[test]
fn levels_mutes_and_the_room_default() {
    let st = MemStorage::default();
    let mut n = Notifier::new(st.clone());
    assert_eq!(n.level_of(URL, "general"), Level::Mentions);
    st.set("notify", "all");
    assert_eq!(n.level_of(URL, "general"), Level::All, "the old single bell");
    n.apply(
        NotifyCommand::SetRoomLevel {
            url: URL.into(),
            level: Level::Nothing,
        },
        T0,
    );
    n.apply(
        NotifyCommand::SetLevel {
            url: URL.into(),
            channel: "gear".into(),
            level: Level::All,
        },
        T0,
    );
    assert_eq!(st.get(&format!("notify:{URL}")).as_deref(), Some(r#"{"gear":"all"}"#));
    assert_eq!(
        (n.level_of(URL, "general"), n.level_of(URL, "gear")),
        (Level::Nothing, Level::All)
    );
    // mute a channel for 15 minutes; once it ends it counts again; "until I turn it back on" is stored as 0
    let fifteen = MUTES[0].1;
    n.apply(
        NotifyCommand::Mute {
            url: URL.into(),
            channel: Some("gear".into()),
            ms: fifteen,
        },
        T0,
    );
    n.feed(URL, "jam", &chat(vec![channel("gear", vec![], 3, 1)]), T0);
    let gear = |n: &Notifier<MemStorage>, at| n.vm(at).rooms[URL].channels["gear"].clone();
    assert_eq!(gear(&n, T0).muted, Some(T0 + fifteen));
    assert!(!gear(&n, T0).looks_unread() && gear(&n, T0).badge() == 0);
    assert!(gear(&n, T0 + fifteen).looks_unread(), "the mute ended");
    n.apply(
        NotifyCommand::Mute {
            url: URL.into(),
            channel: None,
            ms: 0,
        },
        T0,
    );
    assert_eq!(st.get(&format!("mute:{URL}")).as_deref(), Some("0"));
    assert_eq!(n.vm(T0 + 9_999_999).rooms[URL].muted, Some(0));
    n.apply(
        NotifyCommand::Unmute {
            url: URL.into(),
            channel: None,
        },
        T0 + fifteen + 1,
    );
    assert_eq!(
        st.get(&format!("mute:{URL}:gear")),
        None,
        "an ended mute is swept by the next change"
    );
    assert_eq!(n.vm(T0).rooms[URL].muted, None);
}

#[test]
fn a_muted_channel_is_silent_but_a_dm_still_counts_and_dnd_silences_all() {
    let st = MemStorage::default();
    let mut n = Notifier::new(st.clone());
    away_in(&mut n, URL, "general", true);
    n.feed(URL, "jam", &chat(vec![channel("general", vec![], 0, 0)]), T0);
    n.apply(
        NotifyCommand::Mute {
            url: URL.into(),
            channel: None,
            ms: 0,
        },
        T0,
    );
    let mention = vec![msg(T0 + 1, "ann", "@me", true)];
    let a = n.feed(
        URL,
        "jam",
        &chat(vec![channel("general", mention.clone(), 1, 1)]),
        T0 + 1,
    );
    assert_eq!(a, Alerts::default(), "a muted room is Nothing");
    let mut c = chat(vec![channel("general", mention.clone(), 1, 1)]);
    c.dms.push(DmVm {
        with: MemberId(2),
        name: "ann".into(),
        messages: vec![msg(T0 + 2, "ann", "psst", false)],
        unread: 1,
        gone: false,
    });
    let a = n.feed(URL, "jam", &c, T0 + 2000);
    assert!(a.attention && a.sound);
    assert_eq!(a.toasts[0].title, "ann (direct message)");
    assert_eq!(a.toasts[0].target, Target::Dm(MemberId(2)));
    let vm = n.vm(T0);
    assert_eq!(
        vm.badge,
        Badge { count: 1, dot: false },
        "the DM; the muted mention only a dot"
    );
    // Do Not Disturb for an hour: nothing, but the badge stays; after the hour it's off
    n.apply(
        NotifyCommand::SetDnd {
            on: true,
            until: Some(T0 + 3_600_000),
        },
        T0,
    );
    c.dms[0].messages.push(msg(T0 + 3, "ann", "again", false));
    assert_eq!(n.feed(URL, "jam", &c, T0 + 9000), Alerts::default());
    assert!(n.vm(T0).dnd && n.vm(T0).badge.count == 1);
    assert!(!n.vm(T0 + 3_600_000).dnd);
    n.apply(NotifyCommand::SetDnd { on: false, until: None }, T0);
    assert_eq!((st.get("dnd"), st.get("presenceUntil")), (None, None));
}

#[test]
fn sounds_are_one_a_second_and_toasts_one_per_channel_per_3_s() {
    let mut n = Notifier::new(MemStorage::default());
    away_in(&mut n, URL, "general", true);
    n.apply(
        NotifyCommand::SetRoomLevel {
            url: URL.into(),
            level: Level::All,
        },
        T0,
    );
    let mut msgs = vec![];
    n.feed(URL, "jam", &chat(vec![channel("general", msgs.clone(), 0, 0)]), T0);
    let mut at = |n: &mut Notifier<MemStorage>, now: u64| {
        msgs.push(msg(now, "ann", "x", false));
        n.feed(URL, "jam", &chat(vec![channel("general", msgs.clone(), 0, 0)]), now)
    };
    let a = at(&mut n, T0 + 1);
    assert!(
        a.sound && a.toasts.len() == 1 && !a.attention,
        "All: no flash without a mention"
    );
    let a = at(&mut n, T0 + 500);
    assert!(!a.sound && a.toasts.is_empty());
    let a = at(&mut n, T0 + 1500);
    assert!(a.sound && a.toasts.is_empty());
    assert_eq!(at(&mut n, T0 + 3001).toasts.len(), 1);
    // on screen in a focused window: neither
    away_in(&mut n, URL, "general", false);
    assert_eq!(at(&mut n, T0 + 9000), Alerts::default());
    // switches off: none of each
    away_in(&mut n, URL, "other", true);
    n.apply(NotifyCommand::SetSwitch(Switch::MessageSound, false), T0);
    n.apply(NotifyCommand::SetSwitch(Switch::Toast, false), T0);
    let a = at(&mut n, T0 + 20_000);
    assert!(!a.sound && a.toasts.is_empty());
    n.apply(NotifyCommand::SetDeafened(true), T0);
    n.apply(NotifyCommand::SetSwitch(Switch::MessageSound, true), T0);
    assert!(!at(&mut n, T0 + 30_000).sound, "deafened");
}

#[test]
fn a_live_room_has_its_own_pill_count_and_toasts() {
    let mut n = Notifier::new(MemStorage::default());
    away_in(&mut n, URL, "general", false); // looking at jam, focused
    n.feed(OTHER, "band", &chat(vec![channel("gear", vec![], 0, 0)]), T0);
    let m = vec![msg(T0 + 1, "bob", "@me riff?", true)];
    let a = n.feed(OTHER, "band", &chat(vec![channel("gear", m, 1, 1)]), T0 + 1);
    assert_eq!(a.toasts, vec![], "not away: no toast");
    assert!(a.sound, "another room is never on screen");
    let vm = n.vm(T0);
    let band = &vm.rooms[OTHER];
    assert!(band.unread && band.mentions == 1);
    assert_eq!(
        vm.badge,
        Badge { count: 0, dot: false },
        "the badge is the room on screen's"
    );
    away_in(&mut n, URL, "general", true);
    let m = vec![msg(T0 + 9, "bob", "again", false), msg(T0 + 10, "bob", "@me now", true)];
    let a = n.feed(OTHER, "band", &chat(vec![channel("gear", m, 3, 2)]), T0 + 5000);
    assert_eq!(a.toasts.len(), 1);
    assert_eq!(
        (a.toasts[0].title.as_str(), a.toasts[0].room.as_str()),
        ("bob in band · #gear", OTHER)
    );
    // set to Nothing there: no pill, no count
    n.apply(
        NotifyCommand::SetRoomLevel {
            url: OTHER.into(),
            level: Level::Nothing,
        },
        T0,
    );
    assert!(!n.vm(T0).rooms[OTHER].unread);
    n.apply(NotifyCommand::Forget { url: OTHER.into() }, T0);
    assert!(!n.vm(T0).rooms.contains_key(OTHER));
}

#[test]
fn switches_sound_files_jam_alerts_title_and_the_inbox() {
    let st = MemStorage::default();
    let mut n = Notifier::new(st.clone());
    let vm = n.vm(T0);
    assert!(
        vm.switch(Switch::Toast) && !vm.switch(Switch::JamTakes),
        "new takes is off by default"
    );
    n.apply(NotifyCommand::SetSwitch(Switch::JamTakes, true), T0);
    n.apply(NotifyCommand::SetSwitch(Switch::Badge, false), T0);
    assert_eq!(
        (st.get("jamTakes"), st.get("notifyBadge")),
        (Some("on".into()), Some("off".into()))
    );
    n.apply(NotifyCommand::SetSwitch(Switch::Badge, true), T0);
    assert_eq!(st.get("notifyBadge"), None);
    assert_eq!(sound_kind(Some("custom"), false), SoundKind::UhOh);
    assert_eq!(sound_kind(Some("classic"), false), SoundKind::Classic);
    assert_eq!(sound_kind(None, true), SoundKind::UhOh);
    assert_eq!(
        msg_sound_error(300 * 1024, 1.0).as_deref(),
        Some("That file is 300 KB: pick one under 200 KB.")
    );
    assert_eq!(
        msg_sound_error(1000, 4.25).as_deref(),
        Some("That sound is 4.2 s: pick one of 3 seconds or less.")
    );
    assert_eq!(msg_sound_error(1000, 2.0), None);
    assert!(jam_alert_of(true, false, true, false, 0, T0));
    assert!(
        !jam_alert_of(true, false, true, false, T0 - 60_000, T0),
        "once per song per 10 minutes"
    );
    assert!(!jam_alert_of(true, true, true, false, 0, T0) && !jam_alert_of(true, false, false, false, 0, T0));
    assert_eq!(
        (title_of(3, "Ping Floyd"), title_of(0, "Ping Floyd")),
        ("(3) Ping Floyd".into(), "Ping Floyd".into())
    );
    let hit = |name: &str, text: &str, ts| SearchHit {
        channel: "general".into(),
        name: name.into(),
        text: text.into(),
        ts: Ms(ts),
    };
    let hits = [
        hit("ann", "@Al hi", 5),
        hit("bob", "@alex yo", 9),
        hit("Al", "@Al me", 9),
        hit("cy", "@al", 2),
    ];
    let rows = inbox_of(&hits, "Al", 4);
    assert_eq!(
        rows.iter().map(|r| (r.hit.ts.0, r.new)).collect::<Vec<_>>(),
        [(5, true), (2, false)]
    );
    assert_eq!(inbox_query("Al"), "@Al");
    n.apply(NotifyCommand::InboxSeen { url: URL.into(), ts: 9 }, T0);
    n.apply(NotifyCommand::InboxSeen { url: URL.into(), ts: 3 }, T0);
    assert_eq!(n.inbox_since(URL), 9, "never back");
}

#[test]
fn read_all_marks_every_unread_channel_and_dm() {
    let mut c = chat(vec![channel("a", vec![], 2, 0), channel("b", vec![], 0, 0)]);
    c.dms.push(DmVm {
        with: MemberId(7),
        name: "x".into(),
        messages: vec![],
        unread: 1,
        gone: false,
    });
    assert_eq!(
        read_all(&c),
        [
            Command::MarkRead { channel: "a".into() },
            Command::ReadDm { with: MemberId(7) }
        ]
    );
}
