//! The call in room-a (we are 1, bob is 2) while room-b is on screen (we are 2, 1 is cat).
#![allow(clippy::unwrap_used)] // test code
use gpui::{TestAppContext, VisualTestContext};
use pf_core::jam::vm::JamVm;
use pf_core::{ChannelVm, ChatVm, MixerCommand, PersonVm, Problem};
use pf_proto::{MemberId, Ms, Voice};
use tokio::sync::mpsc;

use super::super::harness::{Harness, shell};
use super::super::inviting::Slashed;
use super::*;

const SERVER: &str = "ws://127.0.0.1:1";

fn url(room: &str) -> RoomUrl {
    crate::rooms::room_url(SERVER, room)
}

fn person(id: u32, name: &str, me: bool, voice: Voice) -> PersonVm {
    PersonVm {
        id: MemberId(id),
        name: name.into(),
        is_me: me,
        admin: false,
        voice,
        muted: me,
        deafened: false,
        status: None,
        emoji: None,
        presence: None,
        activity: None,
        lite: false,
        ghost: false,
        pic: None,
        profile: None,
        guest: false,
        ears: pf_core::Ears::default(),
        devices: Vec::new(),
        who: None,
    }
}

fn roster(room: &str, members: Vec<PersonVm>) -> PeopleVm {
    PeopleVm {
        room: Some(url(room)),
        members,
        ..PeopleVm::default()
    }
}

fn people_a() -> PeopleVm {
    let lounge = || Voice::In("lounge".into());
    roster(
        "room-a",
        vec![person(1, "ann", true, lounge()), person(2, "bob", false, lounge())],
    )
}

fn people_b() -> PeopleVm {
    roster(
        "room-b",
        vec![person(2, "ann", true, Voice::Out), person(1, "cat", false, Voice::Out)],
    )
}

fn room(name: &str, me: u32, phase: Phase) -> RoomVm {
    let mut r = RoomVm {
        room: Some(url(name)),
        phase,
        me: Some(MemberId(me)),
        voice_channels: vec!["lounge".into()],
        ..RoomVm::default()
    };
    r.call.voice = Some("lounge".into());
    r.call.muted = true;
    r
}

fn kicked() -> Problem {
    Problem {
        message: "You were kicked.".into(),
        code: None,
    }
}

/// What the core holds of room-a while it is off screen.
struct A {
    room: watch::Sender<RoomVm>,
    chat: watch::Sender<ChatVm>,
    people: watch::Sender<PeopleVm>,
    jam: watch::Sender<JamVm>,
    commands: mpsc::UnboundedReceiver<Command>,
    mixer: mpsc::UnboundedReceiver<MixerCommand>,
}

impl A {
    fn left_channel(&mut self) -> bool {
        std::iter::from_fn(|| self.mixer.try_recv().ok()).any(|c| matches!(c, MixerCommand::LeftChannel))
    }
}

fn sent(h: &mut Harness) -> Vec<Command> {
    std::iter::from_fn(|| h.commands.try_recv().ok()).collect()
}

fn joins(sent: &[Command]) -> Vec<RoomUrl> {
    let url = |c: &Command| match c {
        Command::Join(r) => Some(r.url.clone()),
        _ => None,
    };
    sent.iter().filter_map(url).collect()
}

/// In voice in room-a, then a click on room-b in the rail. The harness has no background sessions to give (it panics),
/// so room-a running as one too would fail every test here.
fn apart(name: &str, cx: &mut TestAppContext) -> (Harness, A) {
    let mut h = shell(name, false, cx);
    let (mixer_tx, mixer) = mpsc::unbounded_channel();
    h.window
        .update(cx, |s, _, cx| {
            s.mixer.commands = mixer_tx;
            for r in ["room-b", "room-a"] {
                s.saved.remember(r, "pw", "ann", 1).unwrap();
            }
            // both saved, neither opened in the background by itself: that is the core's connections' to do here
            s.lite.refused.insert("room-b".into());
            s.name.update(cx, |t, cx| t.set_text("ann", cx));
            s.join("ann", "room-a", "pw", false, cx);
            s.set_room(room("room-a", 1, Phase::Joined), cx);
            s.set_people(people_a(), cx);
            s.switch_to("room-b", cx);
            assert!(s.confirm.is_none(), "the call goes on: nothing to ask");
        })
        .unwrap();
    assert_eq!(joins(&sent(&mut h)), [url("room-a"), url("room-b")]);
    let (commands, from_shell) = mpsc::unbounded_channel();
    let a = A {
        room: watch::channel(room("room-a", 1, Phase::Joined)).0,
        chat: watch::channel(ChatVm {
            room: Some(url("room-a")),
            ..ChatVm::default()
        })
        .0,
        people: watch::channel(people_a()).0,
        jam: watch::channel(JamVm::default()).0,
        commands: from_shell,
        mixer,
    };
    h.apart.send_replace(Some(Apart {
        url: url("room-a"),
        commands,
        room: a.room.subscribe(),
        chat: a.chat.subscribe(),
        people: a.people.subscribe(),
        jam: a.jam.subscribe(),
    }));
    h.window
        .update(cx, |s, _, cx| {
            s.set_room(room("room-b", 2, Phase::Joined), cx);
            s.set_people(people_b(), cx);
        })
        .unwrap();
    cx.run_until_parked();
    sent(&mut h);
    (h, a)
}

#[gpui::test]
fn the_call_stays_the_other_rooms_whatever_is_on_screen(cx: &mut TestAppContext) {
    let (mut h, mut a) = apart("vr-stays", cx);
    assert!(!a.left_channel(), "looking elsewhere leaves nothing");
    h.window
        .update(cx, |s, _, cx| {
            assert!(s.call_apart());
            assert_eq!(s.people.members[1].name, "cat");
            assert_eq!(s.voice_people().members[1].name, "bob");
            // room-a's late words change nothing of room-b
            s.set_people(people_a(), cx);
            s.set_room(room("room-a", 1, Phase::Failed(kicked())), cx);
            assert_eq!(s.people.members[1].name, "cat");
            assert_eq!(s.current.as_deref(), Some("room-b"));
            // bob (2) talking lights nobody here, where 2 is us
            s.voice_ui.feed.speaking.insert(MemberId(2));
            assert!(s.view_feed().speaking.is_empty());
            s.keys.ptt = Some("F8".into());
            let down = gpui::KeyDownEvent {
                keystroke: gpui::Keystroke::parse("f8").unwrap(),
                is_held: false,
                prefer_character_input: false,
            };
            s.ptt_down(&down, false);
        })
        .unwrap();
    let mics = |c: &Command| matches!(c, Command::SetMic { muted: false, .. });
    assert!(
        sent(&mut h).iter().any(mics),
        "push to talk opens the call's microphone"
    );
    // someone joins there: the shell hears it from the call's roster
    let mut more = people_a();
    more.members.push(person(3, "dee", false, Voice::In("lounge".into())));
    a.people.send_replace(more);
    cx.run_until_parked();
    h.window
        .update(cx, |s, _, _| assert_eq!(s.voice_people().members.len(), 3))
        .unwrap();
}

#[gpui::test]
fn a_take_is_asked_about_before_the_other_room_opens(cx: &mut TestAppContext) {
    let (mut h, _a) = apart("vr-take", cx);
    h.window
        .update(cx, |s, _, cx| {
            s.jam.update(cx, |j, _| j.pretend_taking());
            s.switch_to("room-a", cx);
            assert!(s.confirm.as_ref().unwrap().text.starts_with("Stop recording?"));
            s.confirm = None;
            s.open_voice_room(cx);
            assert!(s.confirm.is_some(), "the voice panel's way back asks too");
        })
        .unwrap();
    assert_eq!(joins(&sent(&mut h)), [] as [RoomUrl; 0]);
}

#[gpui::test]
fn the_calls_room_is_a_background_room_on_its_own_connection(cx: &mut TestAppContext) {
    let (h, mut a) = apart("vr-lite", cx);
    a.chat.send_replace(ChatVm {
        room: Some(url("room-a")),
        channels: vec![ChannelVm {
            name: "general".into(),
            unread: 2,
            was: None,
            topic: String::new(),
            messages: Vec::new(),
            read: Ms(0),
            mentions: 0,
            typing: Vec::new(),
            pins: Vec::new(),
        }],
        songs: vec![ChannelVm {
            name: "jam:s1".into(),
            unread: 1,
            was: None,
            topic: String::new(),
            messages: Vec::new(),
            read: Ms(0),
            mentions: 1,
            typing: Vec::new(),
            pins: Vec::new(),
        }],
        ..ChatVm::default()
    });
    cx.run_until_parked();
    h.window
        .update(cx, |s, _, cx| {
            assert!(s.lite_live("room-a"));
            assert_eq!(
                s.lite_pill("room-a"),
                (true, 1),
                "unread and a song chat's mention show in the rail"
            );
            s.lite_sync(cx);
            s.lite_restart(cx);
            assert!(s.lite_live("room-a"));
        })
        .unwrap();
    let left = std::iter::from_fn(|| a.commands.try_recv().ok()).any(|c| matches!(c, Command::Leave));
    assert!(!left, "nothing closes the call's connection");
}

#[gpui::test]
fn an_event_of_one_room_is_never_handled_as_the_others(cx: &mut TestAppContext) {
    let (h, _a) = apart("vr-events", cx);
    let ring = || Event::Ring {
        from: MemberId(2),
        channel: "lounge".into(),
    };
    h.window
        .update(cx, |s, _, cx| {
            s.room_event(Some(&url("room-a")), ring(), cx);
            assert!(s.voice_ui.ringing.is_none(), "a toast, not this room's ring dialog");
            s.room_event(Some(&url("room-a")), Event::Notice("Slow down.".into()), cx);
            assert_eq!(s.notice.as_deref(), Some("room-a: Slow down."));
            s.notice = None;
            s.room_event(Some(&url("room-c")), Event::Notice("Bye.".into()), cx);
            assert_eq!(s.notice, None, "a room we left");
            s.room_event(Some(&url("room-a")), Event::Key("k-a".into()), cx);
            assert_eq!(s.saved.key_for(&url("room-b").0), None);
            assert_eq!(s.saved.key_for(&url("room-a").0).as_deref(), Some("k-a"));
        })
        .unwrap();
}

#[gpui::test]
fn an_invite_to_the_calls_room_is_that_rooms_whatever_is_on_screen(cx: &mut TestAppContext) {
    let (mut h, mut a) = apart("vr-invite", cx);
    let mut v = room("room-a", 1, Phase::Joined);
    v.links = true;
    a.room.send_replace(v);
    let link = "https://h/#join=room-a&inv=Ab-_5678901234567890yZ";
    h.window
        .update(cx, |s, _, cx| {
            assert!(!s.room.links, "room-b makes none");
            s.copy_invite("room-a", cx);
        })
        .unwrap();
    assert_eq!(
        a.commands.try_recv().unwrap(),
        Command::InviteLink,
        "asked on the call's connection"
    );
    assert_eq!(sent(&mut h), [], "never the room on screen");
    h.window
        .update(cx, |s, _, cx| {
            s.room_event(
                Some(&url("room-a")),
                Event::InviteRefused("Only room admins can invite here.".into()),
                cx,
            );
            assert_eq!(s.notice.as_deref(), Some("room-a: Only room admins can invite here."));
            s.room_event(Some(&url("room-a")), Event::InviteLink(link.into()), cx);
        })
        .unwrap();
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some(link));
    // asked of room-b, answered once room-b is off screen
    h.window
        .update(cx, |s, _, cx| {
            s.saved.set_look("room-b", Some("Studio B"), None).unwrap();
            s.back_to_voice(cx);
            s.room_event(Some(&url("room-b")), Event::InviteLink(link.into()), cx);
            assert!(
                s.notice
                    .as_deref()
                    .unwrap()
                    .starts_with("Invite link to Studio B copied")
            );
        })
        .unwrap();
}

#[gpui::test]
fn the_voice_panel_names_the_calls_room_and_goes_back_to_it(cx: &mut TestAppContext) {
    let (mut h, mut a) = apart("vr-panel", cx);
    let mut v = VisualTestContext::from_window(h.window.into(), cx);
    v.run_until_parked();
    let at = v.debug_bounds("voice-room").expect("a way back").center();
    v.simulate_click(at, gpui::Modifiers::default());
    v.run_until_parked();
    assert_eq!(joins(&sent(&mut h)), [url("room-a")]);
    h.window
        .update(cx, |s, _, cx| {
            // at once: its connection never went, though the core's word isn't here yet
            assert_eq!(s.current.as_deref(), Some("room-a"));
            assert_eq!(s.people.members[1].name, "bob");
            assert!(!s.call_apart() && s.switching.is_none());
            s.set_people(people_b(), cx);
            assert_eq!(s.people.members[1].name, "bob", "room-b's last words");
        })
        .unwrap();
    h.apart.send_replace(None);
    cx.run_until_parked();
    assert!(!a.left_channel(), "the same call all along");
    let mut v = VisualTestContext::from_window(h.window.into(), cx);
    assert!(v.debug_bounds("voice-room").is_none());
}

#[gpui::test]
fn a_kick_from_the_calls_room_ends_the_call_and_nothing_else(cx: &mut TestAppContext) {
    let (mut h, mut a) = apart("vr-kick-a", cx);
    a.room.send_replace(room("room-a", 1, Phase::Removed(kicked())));
    h.apart.send_replace(None);
    cx.run_until_parked();
    assert!(a.left_channel());
    assert_eq!(joins(&sent(&mut h)), [] as [RoomUrl; 0]);
    h.window
        .update(cx, |s, _, _| {
            assert_eq!(s.notice.as_deref(), Some("room-a: You were kicked."));
            assert_eq!(s.current.as_deref(), Some("room-b"));
            assert!(!s.call_apart() && !s.lite_live("room-a"));
        })
        .unwrap();
}

#[gpui::test]
fn a_kick_from_the_room_on_screen_goes_back_to_the_call(cx: &mut TestAppContext) {
    let (mut h, mut a) = apart("vr-kick-b", cx);
    h.window
        .update(cx, |s, _, cx| {
            s.set_room(room("room-b", 2, Phase::Removed(kicked())), cx);
            assert!(s.notice.as_deref().unwrap().starts_with("room-b: "));
            assert_eq!(s.current.as_deref(), Some("room-a"));
            assert!(s.entered);
        })
        .unwrap();
    assert_eq!(joins(&sent(&mut h)), [url("room-a")]);
    assert!(!a.left_channel());
}

#[gpui::test]
fn leaving_the_room_on_screen_goes_back_to_the_call(cx: &mut TestAppContext) {
    let (mut h, _a) = apart("vr-leave", cx);
    h.window
        .update(cx, |s, _, cx| {
            s.leave_room(cx);
            let ask = s.confirm.take().expect("leaving asks");
            assert!(ask.text.starts_with("Leave ") && ask.yes == "Leave", "{}", ask.text);
            (ask.then)(s, cx);
        })
        .unwrap();
    let sent = sent(&mut h);
    assert!(sent.contains(&Command::Leave) && !sent.contains(&Command::SetVoice(None)));
    assert_eq!(joins(&sent), [url("room-a")]);
}

#[gpui::test]
fn the_rail_marks_the_room_the_call_is_in(cx: &mut TestAppContext) {
    let (h, a) = apart("rail-call", cx);
    let marks = |cx: &mut TestAppContext| {
        h.window
            .update(cx, |s, _, _| (s.call_in("room-a"), s.call_in("room-b")))
            .unwrap()
    };
    assert_eq!(marks(cx), (true, false), "room-b is on screen, the call is in room-a");
    h.window.update(cx, |s, _, cx| s.switch_to("room-a", cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(marks(cx), (true, false), "and with its room on screen");
    h.window
        .update(cx, |s, _, cx| {
            s.set_people(roster("room-a", vec![person(1, "ann", true, Voice::Out)]), cx);
        })
        .unwrap();
    assert_eq!(marks(cx), (false, false), "no call, no mark");
    assert_eq!(
        with_call(true, "Room, this room".into()),
        "Room, this room, your call is here"
    );
    drop(a);
}

/// room-b on screen with cat signed in, and we may invite to room-a.
fn with_cat(h: &mut Harness, a: &mut A, cx: &mut TestAppContext) {
    let mut v = room("room-a", 1, Phase::Joined);
    v.may_invite = true;
    a.room.send_replace(v);
    let mut b = people_b();
    b.members[1].who = Some("a:cat".into());
    h.window
        .update(cx, |s, _, cx| {
            s.set_room(room("room-b", 2, Phase::Joined), cx);
            s.set_people(b, cx);
        })
        .unwrap();
    sent(h);
}

#[gpui::test]
fn an_invite_asks_the_room_first_then_tells_them_where_you_see_them(cx: &mut TestAppContext) {
    let (mut h, mut a) = apart("vr-invite-who", cx);
    with_cat(&mut h, &mut a, cx);
    let answer = |error: Option<&str>| Event::InviteAnswer {
        who: "a:cat".into(),
        error: error.map(str::to_owned),
    };
    h.window
        .update(cx, |s, _, cx| {
            assert_eq!(s.run_slash("/nope", Some("general"), cx), Slashed::Refused);
            assert_eq!(s.notice.as_deref(), Some("Unknown command: /nope"));
            assert_eq!(s.run_slash("/r/music", Some("general"), cx), Slashed::Message);
            assert_eq!(s.run_slash("/invite cat room-a", None, cx), Slashed::Done);
        })
        .unwrap();
    let give = Command::GiveAccess {
        who: "a:cat".into(),
        later: false,
    };
    assert_eq!(
        a.commands.try_recv().unwrap(),
        give,
        "the room they get into, on its own connection"
    );
    assert_eq!(sent(&mut h), [], "nobody is told before that room says yes");
    h.window
        .update(cx, |s, _, cx| s.room_event(Some(&url("room-a")), answer(None), cx))
        .unwrap();
    let invite = Command::Invite {
        who: "a:cat".into(),
        room: "room-a".into(),
    };
    assert_eq!(sent(&mut h), [invite]);
    h.window
        .update(cx, |s, _, cx| {
            s.room_event(Some(&url("room-b")), answer(None), cx);
            assert_eq!(s.notice.as_deref(), Some("cat is invited to room-a."));
            // refused: the reason, and no invite
            s.run_slash("/invite cat room-a", None, cx);
            s.room_event(
                Some(&url("room-a")),
                answer(Some("Only room admins can give access here.")),
                cx,
            );
            assert_eq!(s.notice.as_deref(), Some("Only room admins can give access here."));
        })
        .unwrap();
    assert_eq!(sent(&mut h), []);
}

/// What waits for someone who left goes to them only: not to whoever joins with no key (so no `who`) under a name made to
/// look like theirs, nor to someone who took the same name.
#[gpui::test]
fn a_waiting_message_never_goes_to_someone_who_only_took_the_name(cx: &mut TestAppContext) {
    const BO: &str = "g:0123456789abcdef";
    let (mut h, _a) = apart("vr-spoof", cx);
    let bob = |id: u32, name: &str, who: Option<&str>| PersonVm {
        who: who.map(Into::into),
        ..person(id, name, false, Voice::Out)
    };
    let with = |p: Option<PersonVm>| {
        let me = person(2, "ann", true, Voice::Out);
        roster("room-b", std::iter::once(me).chain(p).collect())
    };
    let dms = |h: &mut Harness| -> Vec<u32> {
        (sent(h).iter())
            .filter_map(|c| match c {
                Command::SendDm { to, .. } => Some(to.0),
                _ => None,
            })
            .collect()
    };
    h.window
        .update(cx, |s, _, cx| {
            s.set_room(room("room-b", 2, Phase::Joined), cx);
            for p in [bob(5, "bo", Some(BO)), bob(6, "old app", None)] {
                let key = s.inbox_key("room-b", &p);
                s.inbox.core.open(&key, &p.name);
                assert!(s.inbox.core.queue(&key, "for you only", 1));
            }
        })
        .unwrap();
    let mut arrives = |p: PersonVm, cx: &mut TestAppContext| {
        h.window
            .update(cx, |s, _, cx| {
                s.set_people(with(Some(p)), cx);
                s.inbox_flush(cx);
                s.set_people(with(None), cx);
                s.inbox_flush(cx);
            })
            .unwrap();
        dms(&mut h)
    };
    assert_eq!(
        arrives(bob(7, BO, None), cx),
        [0u32; 0],
        "a name that is their public id"
    );
    assert_eq!(
        arrives(bob(8, "old app", None), cx),
        [0u32; 0],
        "the same name, someone else"
    );
    assert_eq!(arrives(bob(9, "bo", Some(BO)), cx), [9], "them, back");
}

#[gpui::test]
fn invites_that_waited_show_once_and_never_from_someone_blocked_or_to_a_room_we_are_in(cx: &mut TestAppContext) {
    let (h, _a) = apart("vr-waited", cx);
    let one = |room: &str, by: &str| pf_core::WaitingInvite {
        room: room.into(),
        by: by.into(),
        name: "Dot".into(),
    };
    h.window
        .update(cx, |s, _, cx| {
            let shown = |s: &Shell, cx: &mut Context<Shell>| s.invite_cards(cx).len();
            s.inbox.core.block("a:eve", "Eve", 1);
            s.invites_waited(vec![one("den", "a:eve"), one("room-b", "a:dot")]);
            assert_eq!(shown(s, cx), 0, "blocked, or a room we're in");
            for _ in 0..2 {
                s.invites_waited(vec![one("den", "a:dot"), one("attic", "a:dot")]); // each look finds them again
            }
            assert_eq!(shown(s, cx), 2);
            assert!(s.render_invited(cx).is_some());
            s.inbox.shown = true;
            assert!(s.render_invited(cx).is_none(), "in the list there, not twice");
            s.inbox.core.block("a:dot", "Dot", 1);
            assert_eq!(shown(s, cx), 0, "blocked after they came");
        })
        .unwrap();
}

#[gpui::test]
fn an_invite_opens_the_room_on_our_own_server_and_only_our_own_rooms_can_send_one(cx: &mut TestAppContext) {
    let (mut h, mut a) = apart("vr-invited", cx);
    with_cat(&mut h, &mut a, cx);
    let invited = |room: &str| Event::Invited {
        from: MemberId(1),
        room: room.into(),
    };
    let card = |s: &Shell, cx: &mut Context<Shell>| s.render_invited(cx).is_some();
    h.window
        .update(cx, |s, _, cx| {
            s.room_event(Some(&url("room-b")), invited("room-a"), cx);
            assert!(!card(s, cx), "we're in it");
            // blocked in direct messages: their invites too
            s.toggle_block(&MemberId(1), cx);
            s.room_event(Some(&url("room-b")), invited("den"), cx);
            assert!(!card(s, cx));
            s.toggle_block(&MemberId(1), cx);
            // a hosted room on screen can say anyone sent it
            let server = std::mem::replace(&mut s.server, "wss://elsewhere.example".into());
            s.current = Some("127.0.0.1:1".into());
            s.room_event(None, invited("den"), cx);
            assert!(!card(s, cx));
            (s.server, s.current) = (server, Some("room-b".into()));
            s.room_event(Some(&url("room-b")), invited("den"), cx);
            assert!(card(s, cx));
        })
        .unwrap();
    assert_eq!(joins(&sent(&mut h)), [], "only once you accept");
    h.window
        .update(cx, |s, _, cx| {
            s.accept_invite("den", cx);
            assert!(!card(s, cx));
        })
        .unwrap();
    assert_eq!(joins(&sent(&mut h)), [url("den")]);
}
