#![allow(clippy::unwrap_used)]
use pf_proto::{MemberId, Ms, SearchHit};

use super::*;
use crate::jam::alerts::{JamAlert, JamAlertKind};
use crate::testing::MemStorage;
use crate::{ChannelVm, Delivery, DmVm};

const URL: &str = "ws://s/room/jam";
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
        riff: None,
        system: false,
    }
}

fn channel(name: &str, messages: Vec<MessageVm>, unread: u32, mentions: u32) -> ChannelVm {
    ChannelVm {
        was: None,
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

fn looking(n: &mut Notifier<MemStorage>, channel: &str, away: bool) {
    n.view = View {
        away,
        channel: Some(channel.into()),
        dm: None,
    };
}

#[test]
fn the_welcome_is_counted_but_only_later_messages_alert() {
    let mut n = Notifier::new(MemStorage::default());
    looking(&mut n, "general", true);
    let old = vec![msg(T0 - 5000, "ann", "hi @me", true)];
    let a = n.feed(URL, &chat(vec![channel("general", old.clone(), 1, 1)]), T0);
    assert_eq!(a, Alerts::default(), "history never alerts");
    let mut now = old;
    now.push(msg(T0 + 1, "ann", "@me look\n📎 a.txt (1 KB)\n[file:abcdef12]", true));
    let a = n.feed(URL, &chat(vec![channel("general", now.clone(), 2, 2)]), T0 + 10);
    assert!(a.sound && a.attention);
    assert_eq!(a.toasts.len(), 1);
    let t = &a.toasts[0];
    assert_eq!(
        (t.title.as_str(), t.body.as_str(), t.silent),
        ("ann in #general", "@me look\n📎 a.txt (1 KB)", true)
    );
    // the same chat again (an edit, a reaction) is nothing new; our own message never alerts
    now.push(msg(T0 + 2, "me", "@me", true));
    assert_eq!(
        n.feed(URL, &chat(vec![channel("general", now.clone(), 2, 2)]), T0 + 20),
        Alerts::default()
    );
    let vm = n.vm(T0);
    assert_eq!(vm.badge, Badge { count: 2, dot: false });
    assert_eq!(vm.title_count, 2);
    // left and joined again: the new welcome's backlog is history too
    n.feed(URL, &chat(Vec::new()), T0 + 30);
    now.push(msg(T0 + 25, "ann", "@me while you were gone", true));
    assert_eq!(
        n.feed(URL, &chat(vec![channel("general", now, 3, 3)]), T0 + 40),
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
    n.set_room_level(URL, Level::Nothing);
    n.set_level(URL, "gear", Level::All);
    assert_eq!(st.get(&format!("notify:{URL}")).as_deref(), Some(r#"{"gear":"all"}"#));
    assert_eq!(
        (n.level_of(URL, "general"), n.level_of(URL, "gear")),
        (Level::Nothing, Level::All)
    );
    // mute a channel for 15 minutes; once it ends it counts again; "until I turn it back on" is stored as 0
    let fifteen = MUTES[0].1;
    n.mute(URL, Some("gear"), Some(fifteen), T0);
    n.feed(URL, &chat(vec![channel("gear", vec![], 3, 1)]), T0);
    let gear = |n: &Notifier<MemStorage>, at| n.vm(at).channels["gear"].clone();
    assert_eq!(gear(&n, T0).muted, Some(T0 + fifteen));
    assert!(!gear(&n, T0).looks_unread() && gear(&n, T0).badge() == 0);
    assert!(gear(&n, T0 + fifteen).looks_unread(), "the mute ended");
    n.mute(URL, None, Some(0), T0);
    assert_eq!(st.get(&format!("mute:{URL}")).as_deref(), Some("0"));
    assert_eq!(n.vm(T0 + 9_999_999).muted, Some(0));
    n.mute(URL, None, None, T0 + fifteen + 1);
    assert_eq!(
        st.get(&format!("mute:{URL}:gear")),
        None,
        "an ended mute is swept by the next change"
    );
    assert_eq!(n.vm(T0).muted, None);
}

#[test]
fn a_muted_channel_is_silent_but_a_dm_still_counts_and_dnd_silences_all() {
    let mut n = Notifier::new(MemStorage::default());
    looking(&mut n, "general", true);
    n.feed(URL, &chat(vec![channel("general", vec![], 0, 0)]), T0);
    n.mute(URL, None, Some(0), T0);
    let mention = vec![msg(T0 + 1, "ann", "@me", true)];
    let a = n.feed(URL, &chat(vec![channel("general", mention.clone(), 1, 1)]), T0 + 1);
    assert_eq!(a, Alerts::default(), "a muted room is Nothing");
    let mut c = chat(vec![channel("general", mention, 1, 1)]);
    c.dms.push(DmVm {
        with: MemberId(2),
        name: "ann".into(),
        messages: vec![msg(T0 + 2, "ann", "psst", false)],
        unread: 1,
        gone: false,
    });
    let a = n.feed(URL, &c, T0 + 2000);
    assert!(a.attention && a.sound);
    assert_eq!(a.toasts[0].title, "ann (direct message)");
    assert_eq!(a.toasts[0].target, Target::Dm(MemberId(2)));
    assert_eq!(
        n.vm(T0).badge,
        Badge { count: 1, dot: false },
        "the DM; the muted mention only a dot"
    );
    // Do Not Disturb: nothing, but the badge stays
    n.dnd = true;
    c.dms[0].messages.push(msg(T0 + 3, "ann", "again", false));
    assert_eq!(n.feed(URL, &c, T0 + 9000), Alerts::default());
    assert_eq!(n.vm(T0).badge.count, 1);
}

#[test]
fn sounds_are_one_a_second_and_toasts_one_per_channel_per_3_s() {
    let mut n = Notifier::new(MemStorage::default());
    looking(&mut n, "general", true);
    n.set_room_level(URL, Level::All);
    let mut msgs = vec![];
    n.feed(URL, &chat(vec![channel("general", msgs.clone(), 0, 0)]), T0);
    let mut at = |n: &mut Notifier<MemStorage>, now: u64| {
        msgs.push(msg(now, "ann", "x", false));
        n.feed(URL, &chat(vec![channel("general", msgs.clone(), 0, 0)]), now)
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
    looking(&mut n, "general", false);
    assert_eq!(at(&mut n, T0 + 9000), Alerts::default());
    // switches off: none of each
    looking(&mut n, "other", true);
    n.set_switch(Switch::MessageSound, false);
    n.set_switch(Switch::Toast, false);
    let a = at(&mut n, T0 + 20_000);
    assert!(!a.sound && a.toasts.is_empty());
    n.deafened = true;
    n.set_switch(Switch::MessageSound, true);
    assert!(!at(&mut n, T0 + 30_000).sound, "deafened");
}

#[test]
fn switches_title_and_the_inbox() {
    let st = MemStorage::default();
    let n = Notifier::new(st.clone());
    assert!(
        n.switch(Switch::Toast) && !n.switch(Switch::JamTakes),
        "new takes is off by default"
    );
    n.set_switch(Switch::JamTakes, true);
    n.set_switch(Switch::Badge, false);
    assert_eq!(
        (st.get("jamTakes"), st.get("notifyBadge")),
        (Some("on".into()), Some("off".into()))
    );
    n.set_switch(Switch::Badge, true);
    assert_eq!(st.get("notifyBadge"), None);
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
    n.inbox_seen(URL, 9);
    n.inbox_seen(URL, 3);
    assert_eq!(n.inbox_since(URL), 9, "never back");
}

#[test]
fn read_all_marks_every_unread_channel_and_dm() {
    let mut c = chat(vec![channel("a", vec![], 2, 0), channel("b", vec![], 0, 0)]);
    c.songs = vec![channel("jam:s1", vec![], 1, 0), channel("jam:s2", vec![], 0, 0)];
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
            Command::MarkRead {
                channel: "jam:s1".into()
            },
            Command::ReadDm { with: MemberId(7) }
        ]
    );
}

/// A song's chat looks unread on the song as a channel does (#1125): its count in the badge, its @mentions, and a
/// muted one never looks unread.
#[test]
fn a_song_chat_looks_unread_by_its_own_mute() {
    let mut n = Notifier::new(MemStorage::default());
    let mut c = chat(vec![channel("general", vec![], 0, 0)]);
    c.songs = vec![channel("jam:s1", vec![], 3, 1)];
    n.feed(URL, &c, T0);
    let song = |n: &Notifier<MemStorage>| n.vm(T0).channels["jam:s1"].clone();
    assert!(song(&n).looks_unread() && song(&n).badge() == 1);
    assert_eq!(n.vm(T0).title_count, 3);
    n.mute(URL, Some("jam:s1"), Some(0), T0);
    assert!(!song(&n).looks_unread() && song(&n).badge() == 0, "muted");
}

fn alert(kind: JamAlertKind) -> JamAlert {
    JamAlert {
        kind,
        song: "s1".into(),
        title: "Ann started jamming on Riff".into(),
        ping: true,
    }
}

#[test]
fn jam_alerts_follow_the_switches_away_dnd_and_mutes() {
    let mut n = Notifier::new(MemStorage::default());
    n.feed(URL, &ChatVm::default(), T0);
    let (voice, song, take, note) = (
        alert(JamAlertKind::Voice),
        alert(JamAlertKind::Song),
        alert(JamAlertKind::Take),
        alert(JamAlertKind::Note),
    );
    assert!(n.jam(&song, T0).is_none(), "in the window: nothing");
    n.view.away = true;
    assert_eq!(n.jam(&song, T0).unwrap().target, Target::Song("s1".into()));
    assert!(n.jam(&take, T0).is_none(), "New takes is off by default");
    n.set_switch(Switch::JamTakes, true);
    assert!(n.jam(&take, T0).is_some());
    n.set_switch(Switch::JamSongs, false);
    assert!(n.jam(&song, T0).is_none());
    assert!(n.jam(&note, T0).is_some(), "a note for you has no switch");
    // someone starting to jam: once per song per 10 minutes
    assert!(n.jam(&voice, T0).is_some());
    assert!(n.jam(&voice, T0 + 9 * 60_000).is_none());
    assert!(n.jam(&voice, T0 + 10 * 60_000).is_some());
    n.dnd = true;
    assert!(n.jam(&note, T0).is_none(), "Do Not Disturb");
    n.dnd = false;
    n.mute(URL, None, Some(3_600_000), T0);
    assert!(n.jam(&note, T0).is_none(), "the room is muted");
    n.mute(URL, None, None, T0);
    n.set_room_level(URL, Level::Nothing);
    assert!(n.jam(&note, T0).is_none(), "the room is set to Nothing");
    n.set_room_level(URL, Level::All);
    n.set_switch(Switch::Toast, false);
    assert!(n.jam(&note, T0).is_none(), "desktop notifications are off");
}

#[test]
fn a_songs_chat_alerts_by_its_own_bell_and_its_history_never_does() {
    let mut n = Notifier::new(MemStorage::default());
    let with = |songs: Vec<ChannelVm>| ChatVm {
        channels: vec![channel("general", vec![], 0, 0)],
        songs,
        ..ChatVm::default()
    };
    n.feed(URL, &with(vec![]), T0); // the welcome
    n.view.away = true;
    let old = vec![msg(T0 - 5, "ann", "earlier", false)];
    assert_eq!(
        n.feed(URL, &with(vec![channel("jam:s1", old.clone(), 1, 0)]), T0),
        Alerts::default()
    );
    let mut now = old;
    now.push(msg(T0 + 10, "ann", "nice take", false));
    let a = n.feed(URL, &with(vec![channel("jam:s1", now.clone(), 2, 0)]), T0 + 10);
    assert_eq!(a.toasts.len(), 1, "song chats are All unless set");
    assert_eq!(a.toasts[0].target, Target::Song("s1".into()));
    // its bell: Only @mentions leaves a plain message quiet
    n.set_level(URL, "jam:s1", Level::Mentions);
    now.push(msg(T0 + 10_000, "ann", "more", false));
    assert_eq!(
        n.feed(URL, &with(vec![channel("jam:s1", now.clone(), 3, 0)]), T0 + 10_000),
        Alerts::default()
    );
    now.push(msg(T0 + 20_000, "ann", "@me look", true));
    assert_eq!(
        n.feed(URL, &with(vec![channel("jam:s1", now, 4, 1)]), T0 + 20_000)
            .toasts
            .len(),
        1
    );
    // the song default (User settings' Song chats)
    n.st.set("songLevel", "none");
    assert_eq!(n.level_of(URL, "jam:s2"), Level::Nothing);
    assert_eq!(n.level_of(URL, "general"), Level::Mentions);
}

#[test]
fn a_notes_alert_follows_the_songs_bell() {
    let mut n = Notifier::new(MemStorage::default());
    n.feed(URL, &ChatVm::default(), T0);
    n.view.away = true;
    let news = JamAlert {
        ping: false,
        ..alert(JamAlertKind::Note)
    };
    let ping = alert(JamAlertKind::Note);
    assert!(n.jam(&news, T0).is_some(), "song chats and notes are All unless set");
    n.set_level(URL, "jam:s1", Level::Mentions);
    assert!(n.jam(&news, T0).is_none(), "plain news at Only @mentions");
    assert!(n.jam(&ping, T0).is_some(), "a note for you still comes");
    n.set_level(URL, "jam:s1", Level::Nothing);
    assert!(n.jam(&ping, T0).is_none());
    n.set_level(URL, "jam:s1", Level::All);
    n.mute(URL, Some("jam:s1"), Some(3_600_000), T0);
    assert!(n.jam(&ping, T0).is_none(), "the song is muted");
}

#[test]
fn a_background_rooms_notifier_follows_that_rooms_own_mute_and_level() {
    // the web keeps one Notifier per background room over the same settings (pf-wasm `LiteNotify`)
    const OTHER: &str = "ws://s/room/other";
    let st = MemStorage::default();
    let (mut shown, mut bg) = (Notifier::new(st.clone()), Notifier::new(st.clone()));
    shown.mute(URL, None, Some(0), T0);
    bg.set_room_level(OTHER, Level::All);
    let first = chat(vec![channel("general", vec![], 0, 0)]);
    let later = chat(vec![channel("general", vec![msg(T0 + 1, "ann", "hi", false)], 1, 0)]);
    for n in [&mut shown, &mut bg] {
        n.view.away = true;
    }
    shown.feed(URL, &first, T0);
    bg.feed(OTHER, &first, T0);
    assert_eq!(shown.feed(URL, &later, T0 + 10), Alerts::default(), "the muted room");
    assert_eq!(bg.feed(OTHER, &later, T0 + 10).toasts.len(), 1, "the other room at All");
    assert_eq!(bg.vm(T0).channels["general"].level, Level::All);
    // muting the other room silences it too, and its channels say so
    bg.mute(OTHER, None, Some(0), T0);
    let more = chat(vec![channel("general", vec![msg(T0 + 2, "ann", "@me", true)], 2, 1)]);
    assert_eq!(bg.feed(OTHER, &more, T0 + 5000), Alerts::default());
    assert_eq!(bg.vm(T0).channels["general"].muted, Some(0));
}

#[test]
fn a_renamed_channels_bell_and_mute_move_and_neither_name_keeps_anothers() {
    let n = Notifier::new(MemStorage::default());
    n.set_level(URL, "general", Level::Nothing);
    n.mute(URL, Some("general"), Some(0), T0);
    n.set_level(URL, "random", Level::All);
    let default = n.level_of(URL, "never-set");
    let mut n = n;
    n.rename(URL, "general", "lobby");
    assert_eq!(n.level_of(URL, "lobby"), Level::Nothing);
    assert!(n.muted(URL, Some("lobby"), T0).is_some());
    // the old name starts afresh, for a channel made with it later
    assert_eq!(n.level_of(URL, "general"), default);
    assert!(n.muted(URL, Some("general"), T0).is_none());
    // a channel with no bell of its own doesn't take one left by an earlier channel of its new name
    n.rename(URL, "nobell", "random");
    assert_eq!(n.level_of(URL, "random"), default);
}
