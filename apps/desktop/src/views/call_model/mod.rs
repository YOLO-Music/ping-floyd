//! What the call view, its dock and the sidebar's voice list draw (#1011), built from the Store's roster and the
//! calls' own feed. Pure, with no GPUI, so it is tested headless (ADR-026); `call_view` only draws it.
// Field names are the product's own words (parity.md), as in pf-core's view models.
#![allow(missing_docs)]
use std::collections::{BTreeMap, BTreeSet};

use pf_core::people::{Shown, color_of, letter_of, presence_of};
use pf_core::{Command, PeopleVm, PersonVm};
use pf_proto::{AdminReq, MemberId, Voice};

use super::ears::{Ears, Track};

pub mod cues;
mod ring;
pub use ring::{RING_MS, RingVm, Ringing, can_ring, ring_vm};

/// How a call reaches a friend: both ends on one network, through a NAT, or through the TURN relay.
pub use pf_rtc::Path;

fn label(p: Path) -> &'static str {
    match p {
        Path::DirectHost => "Direct (host)",
        Path::DirectSrflx => "Direct (srflx)",
        Path::Relayed => "Relayed",
    }
}

/// One friend's connection, from the calls' 2 s stats poll.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Link {
    pub rtt_ms: u32,
    /// Their voice's receive jitter buffer.
    pub buffer_ms: u32,
    /// Of their packets, lost over the last ~4 s, 0 to 1.
    pub loss: f32,
    pub jitter_ms: f32,
    /// `None` until the call has picked a candidate pair.
    pub path: Option<Path>,
    /// The call is up (not "Connecting…").
    pub connected: bool,
    /// Our audio to them keeps losing packets: the Audio quality hint.
    pub losing: bool,
}

impl From<pf_rtc::Link> for Link {
    fn from(l: pf_rtc::Link) -> Self {
        Self {
            rtt_ms: l.rtt_ms,
            buffer_ms: l.buffer_ms,
            loss: l.loss,
            jitter_ms: l.jitter_ms,
            path: l.path,
            connected: l.connected,
            losing: l.losing,
        }
    }
}

impl Link {
    /// The one-way delay estimate: half the round trip, the jitter buffer and one 10 ms packet (today's rtc.ts).
    #[must_use]
    pub fn delay_ms(&self) -> u32 {
        self.rtt_ms.div_ceil(2) + self.buffer_ms + 10
    }

    /// 3 good, 2 so-so, 1 bad (today's `qualityOf`).
    /// shortcut: today's picked thresholds, not measured on bad lines; tune them with the measured round trip (#934).
    #[must_use]
    pub fn bars(&self) -> u8 {
        let ms = self.delay_ms();
        if ms > 150 || self.loss > 0.05 || self.jitter_ms > 30.0 {
            1
        } else if ms > 80 || self.loss > 0.01 || self.jitter_ms > 10.0 {
            2
        } else {
            3
        }
    }

    /// Their connection at a glance, as chips in the right-click menu (#772 (e)): the path, the delay, the loss.
    #[must_use]
    pub fn chips(&self) -> Vec<String> {
        let path = self
            .path
            .map(|p| label(p).split(" (").next().unwrap_or_default().to_owned());
        (path.into_iter())
            .chain([
                format!("{} ms", self.delay_ms()),
                format!("{:.0}% loss", self.loss * 100.0),
            ])
            .collect()
    }

    /// The bars' and the delay's tooltip: Direct or Relayed, the delay split into its parts, loss and jitter (#747).
    #[must_use]
    pub fn tip(&self) -> String {
        let word = ["bad", "so-so", "good"][usize::from(self.bars() - 1)];
        let (path, parts) = match self.path {
            Some(p) => (
                format!("{} · ", label(p)),
                format!(
                    " (RTT/2 {} + buffer {} + packet 10)",
                    self.rtt_ms.div_ceil(2),
                    self.buffer_ms
                ),
            ),
            None => (String::new(), String::new()),
        };
        format!(
            "Connection {word}: {path}{} ms{parts} · {:.1}% loss · {} ms jitter",
            self.delay_ms(),
            self.loss * 100.0,
            self.jitter_ms.round()
        )
    }
}

/// What the calls know that the roster doesn't. #978's call wiring fills it; tests and the demo use a fake one.
#[derive(Debug, Clone, Default, PartialEq)]
#[allow(clippy::struct_excessive_bools)] // what is live right now: mute state, share, camera, click
pub struct CallFeed {
    /// The voice this device asked for, ahead of the roster, so a click shows at once (today's `state.voice`):
    /// `Some(None)` is out. `None`: the roster's (the call's room isn't the one on screen).
    pub asked: Option<Option<String>>,
    /// Who is talking now (the green ring).
    pub speaking: BTreeSet<MemberId>,
    /// Each friend's connection; a friend in our channel without one is still connecting.
    pub links: BTreeMap<MemberId, Link>,
    /// Our own `(muted, deafened)` as pressed, before the roster echoes them; `None`: the roster's.
    pub mic: Option<(bool, bool)>,
    /// Friends sending an instrument track (their popover gets an Instrument fader).
    pub instruments: BTreeSet<MemberId>,
    /// Mute friends' instruments.
    pub instruments_off: bool,
    /// Each friend's delay samples, `(when in ms, delay in ms)`, oldest first: the stats poll's, every 2 s.
    pub delays: BTreeMap<MemberId, Vec<(u64, u32)>>,
    /// The live level of what each friend sends, per track, in dB (the meters under My ears' faders), at 30 Hz.
    pub levels: BTreeMap<(MemberId, Track), f32>,
    /// Our share and our camera are live (#1002): the dock's Share and Camera say Stop.
    pub sharing: bool,
    pub camera: bool,
    /// Click for everyone is running, at this tempo: a chip on the dock says so.
    pub click: Option<u32>,
}

/// Adds each connected friend's delay to their graph, at most once a second (each friend's stats land apart),
/// keeping the person card's two minutes.
pub fn log_delays(feed: &mut CallFeed, now_ms: u64) {
    for (id, l) in feed.links.iter().filter(|(_, l)| l.connected) {
        let log = feed.delays.entry(id.clone()).or_default();
        if log.last().is_none_or(|(t, _)| now_ms >= t + 1000) {
            log.push((now_ms, l.delay_ms()));
        }
    }
    feed.delays.retain(|_, log| {
        log.retain(|(t, _)| now_ms.saturating_sub(*t) <= super::ears::CARD_MS);
        !log.is_empty()
    });
}

/// Someone's own Mute or Deafen, as the crossed-out mic or headphones show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mic {
    #[default]
    On,
    Muted,
    Deafened,
}

impl Mic {
    fn of(muted: bool, deafened: bool) -> Self {
        if deafened {
            Mic::Deafened
        } else if muted {
            Mic::Muted
        } else {
            Mic::On
        }
    }

    /// The badge's name for a screen reader, if any.
    #[must_use]
    pub fn label(self) -> Option<&'static str> {
        match self {
            Mic::On => None,
            Mic::Muted => Some("Muted"),
            Mic::Deafened => Some("Deafened"),
        }
    }
}

/// One person in voice: a call tile, or a row in the sidebar's voice list.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::struct_excessive_bools)] // a tile's marks, as the UI draws them
pub struct TileVm {
    pub id: MemberId,
    pub name: String,
    pub you: bool,
    /// The letter avatar's letter and colour (`0xRRGGBB`), which also tints the tile.
    pub initial: String,
    pub color: u32,
    /// Their profile picture (a `data:` URL), drawn instead of the letter when it decodes.
    pub pic: Option<std::sync::Arc<str>>,
    /// Their name's colour and font.
    pub profile: Option<pf_proto::Profile>,
    pub speaking: bool,
    /// Their status dot on the avatar (Online, Idle, Do Not Disturb).
    pub shown: Shown,
    /// A friend whose call isn't up yet: dimmed, "Connecting…".
    pub connecting: bool,
    pub mic: Mic,
    pub muted_for_me: bool,
    /// "42 ms", with `bars` and its tooltip; only for a friend we have a call with.
    pub delay: Option<String>,
    pub bars: Option<u8>,
    pub tip: Option<String>,
}

/// The voice status line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Until every friend's call is up (amber).
    Connecting,
    Connected,
}

impl Status {
    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Status::Connecting => "Connecting…",
            Status::Connected => "Voice connected",
        }
    }
}

/// The call view: our voice channel's tiles and the dock under them.
#[derive(Debug, Clone, PartialEq)]
pub struct CallScreen {
    pub channel: String,
    pub tiles: Vec<TileVm>,
    pub status: Status,
    /// No friend here: the call says "Waiting for friends to join…".
    pub alone: bool,
    pub dock: Vec<DockButton>,
    /// The running click's tempo.
    pub click: Option<u32>,
}

/// A voice channel in the sidebar and who is in it.
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceChannelVm {
    pub name: String,
    /// The one we are in: highlighted.
    pub here: bool,
    /// We are in it on another device only: its row says so and offers to move the call here.
    pub elsewhere: bool,
    pub people: Vec<TileVm>,
}

/// What a click in the voice UI asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum CallAction {
    /// Our Mute and Deafen, each its own toggle (as today).
    SetMic {
        muted: bool,
        deafened: bool,
    },
    JoinVoice(String),
    /// A voice channel tapped in the sidebar or a chat link: a phone out of a call only previews it (voice.ts `voiceTap`).
    TapVoice(String),
    LeaveVoice,
    /// A friend's quick popover (their Voice and Instrument faders).
    OpenEars(MemberId),
    CloseEars,
    /// Deafen's right-click or arrow, pressed there: the output devices.
    OutputMenu(gpui::Point<gpui::Pixels>),
    /// Today's "⋯ More", pressed there: Click for everyone.
    More(gpui::Point<gpui::Pixels>),
    /// What we hear of a friend, kept by their name.
    SetEars {
        name: String,
        ears: Ears,
    },
    /// Their person card (#998's), from the popover's Profile.
    OpenProfile(MemberId),
    /// A voice channel's right-click (or Shift+F10) menu.
    ChannelMenu(String),
    /// Someone in voice's right-click (or Shift+F10) menu: their connection as chips on top.
    PersonMenu(MemberId),
    /// Puts `pf:voice:<name>` on the clipboard.
    CopyLink(String),
    /// Admins: add or delete a voice channel (deleting takes its people out of voice).
    AddVoice(String),
    DeleteVoice(String),
    /// Admins: retype its name where it is (#667).
    RenameVoice(String),
    /// The Add voice channel dialog (admins).
    AskVoiceName,
    /// Ring a friend into our voice channel.
    Ring(MemberId),
    /// Answer a ring: join the caller's channel, or not.
    RingJoin(String),
    RingDecline,
    /// Share screen (the picker) or Stop sharing (#1002).
    Share(bool),
    /// The camera dialog, or Stop camera.
    Camera(bool),
    /// The mixer's own window (opens it, or closes it when open).
    Mixer,
    /// The soundboard dialog.
    Soundboard,
    /// Click for everyone (the shared metronome): start it, or stop it for all.
    Click(bool),
}

impl CallAction {
    /// The Store command it sends; `None` for what stays in the UI.
    #[must_use]
    pub fn command(&self) -> Option<Command> {
        match self {
            CallAction::SetMic { muted, deafened } => Some(Command::SetMic {
                muted: *muted,
                deafened: *deafened,
            }),
            CallAction::JoinVoice(c) | CallAction::RingJoin(c) => Some(Command::SetVoice(Some(c.clone()))),
            CallAction::LeaveVoice => Some(Command::SetVoice(None)),
            CallAction::AddVoice(name) => Some(Command::Admin(AdminReq::NewVoice {
                name: name.trim().to_string(),
            })),
            CallAction::DeleteVoice(name) => Some(Command::Admin(AdminReq::DeleteVoice { name: name.clone() })),
            CallAction::SetEars { name, ears } => Some(Command::SetEars {
                name: name.clone(),
                ears: *ears,
            }),
            CallAction::Ring(to) => Some(Command::Ring { to: to.clone() }),
            CallAction::OpenEars(_)
            | CallAction::CloseEars
            | CallAction::OpenProfile(_)
            | CallAction::ChannelMenu(_)
            | CallAction::PersonMenu(_)
            | CallAction::CopyLink(_)
            | CallAction::RenameVoice(_)
            | CallAction::AskVoiceName
            | CallAction::RingDecline
            | CallAction::Share(_)
            | CallAction::Camera(_)
            | CallAction::Mixer
            | CallAction::OutputMenu(_)
            | CallAction::More(_)
            | CallAction::Click(_)
            | CallAction::Soundboard
            | CallAction::TapVoice(_) => None,
        }
    }
}

/// A round dock button: its label (also its tooltip), whether it's on (Mute and Deafen: a red fill) and its action.
#[derive(Debug, Clone, PartialEq)]
pub struct DockButton {
    pub id: &'static str,
    pub label: &'static str,
    pub pressed: Option<bool>,
    /// Set apart at the end, in red (Leave).
    pub apart: bool,
    pub action: CallAction,
}

/// The dock's buttons, in today's order: Mute, Deafen, Camera, Share (#1002), Soundboard, Mixer, More, Leave.
/// Each toggles only its own flag (Mute and then Deafen, undeafened, is still muted); Mute shows pressed while deafened.
fn dock((muted, deafened): (bool, bool), (sharing, camera): (bool, bool)) -> Vec<DockButton> {
    vec![
        DockButton {
            id: "mute",
            label: "Mute",
            pressed: Some(muted || deafened),
            apart: false,
            action: CallAction::SetMic {
                muted: !muted,
                deafened,
            },
        },
        DockButton {
            id: "deafen",
            label: "Deafen",
            pressed: Some(deafened),
            apart: false,
            action: CallAction::SetMic {
                muted,
                deafened: !deafened,
            },
        },
        DockButton {
            id: "dock-camera",
            label: if camera { "Stop camera" } else { "Camera" },
            pressed: Some(camera),
            apart: false,
            action: CallAction::Camera(!camera),
        },
        DockButton {
            id: "dock-share",
            label: if sharing { "Stop sharing" } else { "Share screen" },
            pressed: Some(sharing),
            apart: false,
            action: CallAction::Share(!sharing),
        },
        DockButton {
            id: "dock-soundboard",
            label: "Soundboard",
            pressed: None,
            apart: false,
            action: CallAction::Soundboard,
        },
        DockButton {
            id: "dock-mixer",
            label: "Mixer",
            pressed: None,
            apart: false,
            action: CallAction::Mixer,
        },
        DockButton {
            id: "dock-more",
            label: "More",
            pressed: None,
            apart: false,
            action: CallAction::More(gpui::Point::default()),
        },
        DockButton {
            id: "leave-voice",
            label: "Leave voice",
            pressed: None,
            apart: true,
            action: CallAction::LeaveVoice,
        },
    ]
}

fn me(people: &PeopleVm) -> Option<&PersonVm> {
    people.members.iter().find(|p| p.is_me)
}

/// The voice channel this device is in, by the roster.
pub(super) fn my_channel(people: &PeopleVm) -> Option<&str> {
    people.my_voice()
}

/// `None` out of voice, else whether someone else is in our channel.
pub(super) fn my_company(people: &PeopleVm) -> Option<bool> {
    let mine = Voice::In(my_channel(people)?.to_owned());
    Some(people.members.iter().any(|p| !p.is_me && p.voice == mine))
}

/// Our own `(muted, deafened)`, as the dock shows it.
pub(super) fn my_mic(people: &PeopleVm, feed: &CallFeed) -> Option<(bool, bool)> {
    me(people).map(|p| mic_of(p, feed))
}

/// Someone's own `(muted, deafened)`: ours as pressed when the feed has it, else the roster's.
fn mic_of(p: &PersonVm, feed: &CallFeed) -> (bool, bool) {
    match (p.is_me, feed.mic) {
        (true, Some(m)) => m,
        _ => (p.muted, p.deafened),
    }
}

fn tile(people: &PeopleVm, p: &PersonVm, feed: &CallFeed, with_me: bool) -> TileVm {
    let call = people.call_id(&p.id);
    // a friend's delay only means something when we share a call
    // a call still connecting has no numbers worth showing
    let link = (with_me && !p.is_me)
        .then(|| feed.links.get(call))
        .flatten()
        .filter(|l| l.connected);
    let (muted, deafened) = mic_of(p, feed);
    TileVm {
        id: p.id.clone(),
        name: p.name.clone(),
        you: p.is_me,
        initial: letter_of(&p.name),
        color: color_of(&p.name),
        pic: p.pic.clone(),
        profile: p.profile.clone(),
        speaking: feed.speaking.contains(call),
        shown: presence_of(p.presence.as_ref()),
        connecting: with_me && !p.is_me && link.is_none(),
        mic: Mic::of(muted, deafened),
        muted_for_me: !p.is_me && p.ears.muted,
        delay: link.map(|l| format!("{} ms", l.delay_ms())),
        bars: link.map(Link::bars),
        tip: link.map(Link::tip),
    }
}

/// Our voice channel as the views show it: as asked, else the roster's.
fn shown_channel<'a>(people: &'a PeopleVm, feed: &'a CallFeed) -> Option<&'a str> {
    match &feed.asked {
        Some(asked) => asked.as_deref(),
        None => my_channel(people),
    }
}

/// The call view for our voice channel, or `None` out of voice.
#[must_use]
pub fn call_screen(people: &PeopleVm, feed: &CallFeed) -> Option<CallScreen> {
    let channel = shown_channel(people, feed)?;
    // no tiles until the roster has us there: today's "Joining…"
    let joining = my_channel(people) != Some(channel);
    let tiles: Vec<TileVm> = people
        .members
        .iter()
        .filter(|p| !joining && p.voice == Voice::In(channel.to_string()))
        .map(|p| tile(people, p, feed, true))
        .collect();
    let mic = me(people).map_or((false, false), |p| mic_of(p, feed));
    Some(CallScreen {
        channel: channel.to_string(),
        status: if joining || tiles.iter().any(|t| t.connecting) {
            Status::Connecting
        } else {
            Status::Connected
        },
        alone: !joining && tiles.iter().all(|t| t.you),
        tiles,
        dock: dock(mic, (feed.sharing, feed.camera)),
        click: feed.click,
    })
}

/// The sidebar's voice channels, each with who is in it (a song's `jam:` voice is the jam room's, not listed here).
#[must_use]
pub fn voice_list(channels: &[String], people: &PeopleVm, feed: &CallFeed) -> Vec<VoiceChannelVm> {
    let mine = shown_channel(people, feed);
    channels
        .iter()
        .map(|name| {
            let here = mine == Some(name.as_str());
            let elsewhere = people.elsewhere.as_ref() == Some(name);
            VoiceChannelVm {
                name: name.clone(),
                here,
                elsewhere,
                people: people
                    .members
                    .iter()
                    .filter(|p| matches!(&p.voice, Voice::In(c) if c == name))
                    .map(|p| {
                        let mut t = tile(people, p, feed, here);
                        if elsewhere && t.you {
                            t.name.push_str(" (on another device)");
                        }
                        t
                    })
                    .collect(),
            }
        })
        .collect()
}

/// A room's most voice channels (today's `MAX_VOICE`).
pub const MAX_VOICE: usize = 10;

/// A voice channel's link, as a chat message or Copy link carries it.
#[must_use]
pub fn voice_link(name: &str) -> String {
    format!("pf:voice:{name}")
}

/// One row of a voice channel's menu.
#[derive(Debug, Clone, PartialEq)]
pub struct MenuRow {
    pub label: &'static str,
    pub danger: bool,
    pub action: CallAction,
}

/// A voice channel's menu: Join voice (Leave voice on ours, Join here on the one another device of ours is in), Copy link, and for an admin Delete (never the last one).
#[must_use]
pub fn channel_menu(c: &VoiceChannelVm, admin: bool, count: usize) -> Vec<MenuRow> {
    let row = |label, danger, action| MenuRow { label, danger, action };
    let mut rows = vec![
        if c.here {
            row("Leave voice", false, CallAction::LeaveVoice)
        } else {
            let join = if c.elsewhere { "Join here" } else { "Join voice" };
            row(join, false, CallAction::JoinVoice(c.name.clone()))
        },
        row("Copy link", false, CallAction::CopyLink(c.name.clone())),
    ];
    if admin {
        rows.push(row(
            "Rename voice channel",
            false,
            CallAction::RenameVoice(c.name.clone()),
        ));
    }
    if admin && count > 1 {
        rows.push(row("Delete channel", true, CallAction::DeleteVoice(c.name.clone())));
    }
    rows
}

/// Whether the voice list offers an admin "+": admins only, and only below the room's limit.
#[must_use]
pub fn can_add_voice(admin: bool, count: usize) -> bool {
    admin && count < MAX_VOICE
}

/// The tiles' columns and width: the column count that gives the biggest tiles with all of them in view, never under
/// 120 px wide (today's `fitGrid`). `aspect` is width over height (16:9 on computers).
#[must_use]
pub fn fit_grid(n: usize, width: f32, height: f32, aspect: f32, gap: f32) -> (usize, f32) {
    let (mut best, mut cols) = (0.0f32, 1);
    for c in 1..=n.max(1) {
        let rows = n.div_ceil(c).max(1);
        let w =
            ((width - gap * (c - 1) as f32) / c as f32).min((height - gap * (rows - 1) as f32) / rows as f32 * aspect);
        if w > best {
            best = w;
            cols = c;
        }
    }
    (cols, best.max(120.0).floor())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn person(id: u32, name: &str, voice: Option<&str>) -> PersonVm {
        PersonVm {
            id: MemberId(id),
            name: name.into(),
            is_me: id == 1,
            admin: false,
            voice: voice.map_or(Voice::Out, |c| Voice::In(c.into())),
            muted: false,
            deafened: false,
            status: None,
            emoji: None,
            presence: None,
            activity: None,
            ghost: false,
            pic: None,
            profile: None,
            guest: false,
            devices: Vec::new(),
            who: None,
            lite: false,
            ears: pf_core::Ears::default(),
        }
    }

    /// ann (us) and bob in Lounge, cat in Studio, dan out of voice.
    pub(crate) fn roster() -> PeopleVm {
        PeopleVm {
            members: vec![
                person(1, "ann", Some("Lounge")),
                person(2, "bob", Some("Lounge")),
                person(3, "cat", Some("Studio")),
                person(4, "dan", None),
            ],
            ..PeopleVm::default()
        }
    }

    pub(crate) const GOOD: Link = Link {
        rtt_ms: 40,
        buffer_ms: 12,
        loss: 0.0,
        jitter_ms: 2.0,
        path: Some(Path::DirectHost),
        connected: true,
        losing: false,
    };

    #[test]
    fn a_tile_per_person_in_our_channel_you_on_yours() {
        let s = call_screen(&roster(), &CallFeed::default()).unwrap();
        assert_eq!(s.channel, "Lounge");
        let names: Vec<_> = s.tiles.iter().map(|t| (t.name.as_str(), t.you)).collect();
        assert_eq!(names, [("ann", true), ("bob", false)]);
        assert_eq!(s.tiles[1].initial, "B");
        assert_eq!(s.tiles[1].color, color_of("bob"));
        assert!(!s.alone);
    }

    #[test]
    fn out_of_voice_there_is_no_call() {
        let mut r = roster();
        r.members[0].voice = Voice::Out;
        assert_eq!(call_screen(&r, &CallFeed::default()), None);
    }

    #[test]
    fn a_click_shows_the_call_before_the_roster_has_us_and_leaving_hides_it() {
        let mut r = roster();
        r.members[0].voice = Voice::Out;
        let mut feed = CallFeed {
            asked: Some(Some("Studio".into())),
            ..CallFeed::default()
        };
        let s = call_screen(&r, &feed).unwrap();
        assert!(s.channel == "Studio" && s.tiles.is_empty() && !s.alone);
        assert_eq!(s.status.text(), "Connecting…", "the room hasn't answered yet");
        assert!(voice_list(&["Studio".into()], &r, &feed)[0].here);
        feed.asked = Some(None);
        assert_eq!(call_screen(&roster(), &feed), None);
    }

    #[test]
    fn a_friend_without_a_call_up_is_connecting_then_connected() {
        let mut feed = CallFeed::default();
        let s = call_screen(&roster(), &feed).unwrap();
        assert!(s.tiles[1].connecting && !s.tiles[0].connecting);
        assert_eq!(s.status.text(), "Connecting…");
        let waiting = Link {
            connected: false,
            ..GOOD
        };
        feed.links.insert(MemberId(2), waiting);
        let s = call_screen(&roster(), &feed).unwrap();
        assert!(s.tiles[1].connecting && s.tiles[1].delay.is_none() && s.tiles[1].bars.is_none());
        feed.links.insert(MemberId(2), GOOD);
        let s = call_screen(&roster(), &feed).unwrap();
        assert!(!s.tiles[1].connecting);
        assert_eq!(s.status.text(), "Voice connected");
    }

    #[test]
    fn delays_log_each_connected_friend_once_a_poll_for_two_minutes() {
        let mut feed = CallFeed {
            links: [
                (MemberId(2), GOOD),
                (
                    MemberId(3),
                    Link {
                        connected: false,
                        ..GOOD
                    },
                ),
            ]
            .into(),
            ..CallFeed::default()
        };
        log_delays(&mut feed, 10_000);
        log_delays(&mut feed, 10_050); // another friend's stats, the same poll
        log_delays(&mut feed, 12_000);
        assert_eq!(feed.delays[&MemberId(2)], [(10_000, 42), (12_000, 42)]);
        assert!(!feed.delays.contains_key(&MemberId(3)), "not connected: no delay yet");
        log_delays(&mut feed, 131_000);
        assert_eq!(feed.delays[&MemberId(2)], [(12_000, 42), (131_000, 42)]);
        feed.links.clear();
        log_delays(&mut feed, 300_000);
        assert!(feed.delays.is_empty(), "older than the card's two minutes");
    }

    #[test]
    fn alone_it_waits_for_friends() {
        let mut r = roster();
        r.members[1].voice = Voice::Out;
        let s = call_screen(&r, &CallFeed::default()).unwrap();
        assert!(s.alone);
        assert_eq!(s.status, Status::Connected);
    }

    #[test]
    fn delay_bars_and_tooltip_like_today() {
        assert_eq!(GOOD.delay_ms(), 42);
        assert_eq!(GOOD.bars(), 3);
        assert_eq!(
            GOOD.tip(),
            "Connection good: Direct (host) · 42 ms (RTT/2 20 + buffer 12 + packet 10) · 0.0% loss · 2 ms jitter"
        );
        let soso = Link { rtt_ms: 120, ..GOOD };
        assert_eq!((soso.delay_ms(), soso.bars()), (82, 2));
        assert_eq!(Link { loss: 0.06, ..GOOD }.bars(), 1);
        assert_eq!(
            Link {
                jitter_ms: 31.0,
                ..GOOD
            }
            .bars(),
            1
        );
        let relayed = Link {
            path: Some(Path::Relayed),
            ..GOOD
        };
        assert!(relayed.tip().contains("Relayed · 42 ms"));
        assert!(
            Link { path: None, ..GOOD }
                .tip()
                .starts_with("Connection good: 42 ms · ")
        );
    }

    /// Right-click someone in voice: Direct, 42 ms, 0% loss as chips (#772 (e)); no path until one is picked.
    #[test]
    fn connection_chips_like_today() {
        assert_eq!(GOOD.chips(), ["Direct", "42 ms", "0% loss"]);
        let bad = Link {
            path: Some(Path::Relayed),
            loss: 0.06,
            ..GOOD
        };
        assert_eq!(bad.chips(), ["Relayed", "42 ms", "6% loss"]);
        assert_eq!(Link { path: None, ..GOOD }.chips(), ["42 ms", "0% loss"]);
    }

    #[test]
    fn speaking_mic_and_muted_for_me_marks() {
        let mut r = roster();
        r.members[1].deafened = true;
        r.members[1].muted = true;
        r.members[0].ears.muted = true;
        r.members[1].ears.muted = true;
        let feed = CallFeed {
            speaking: [MemberId(1)].into(),
            links: [(MemberId(2), GOOD)].into(),
            mic: Some((true, false)),
            ..CallFeed::default()
        };
        let s = call_screen(&r, &feed).unwrap();
        let (ann, bob) = (&s.tiles[0], &s.tiles[1]);
        assert!(ann.speaking && !bob.speaking);
        assert_eq!((ann.mic, bob.mic), (Mic::Muted, Mic::Deafened));
        assert_eq!(bob.mic.label(), Some("Deafened"));
        assert!(!ann.muted_for_me && bob.muted_for_me, "never muted-for-me on yourself");
        assert_eq!((ann.delay.as_deref(), bob.delay.as_deref()), (None, Some("42 ms")));
        assert_eq!(bob.bars, Some(3));
    }

    #[test]
    fn the_dock_toggles_mute_and_deafen_apart_and_leaves() {
        let mut r = roster();
        r.members[0].muted = true;
        let s = call_screen(&r, &CallFeed::default()).unwrap();
        let ids: Vec<_> = s.dock.iter().map(|b| (b.id, b.pressed, b.apart)).collect();
        assert_eq!(
            ids,
            [
                ("mute", Some(true), false),
                ("deafen", Some(false), false),
                ("dock-camera", Some(false), false),
                ("dock-share", Some(false), false),
                ("dock-soundboard", None, false),
                ("dock-mixer", None, false),
                ("dock-more", None, false),
                ("leave-voice", None, true)
            ]
        );
        assert_eq!(s.dock[3].action, CallAction::Share(true));
        let live = CallFeed {
            sharing: true,
            camera: true,
            click: Some(120),
            ..CallFeed::default()
        };
        let d = call_screen(&r, &live).unwrap().dock;
        assert_eq!((d[3].label, d[2].label), ("Stop sharing", "Stop camera"));
        assert_eq!(
            (&d[3].action, &d[2].action),
            (&CallAction::Share(false), &CallAction::Camera(false))
        );
        assert_eq!(
            s.dock[0].action.command(),
            Some(Command::SetMic {
                muted: false,
                deafened: false
            })
        );
        assert_eq!(
            s.dock[1].action.command(),
            Some(Command::SetMic {
                muted: true,
                deafened: true
            })
        );
        assert_eq!(s.dock[7].action.command(), Some(Command::SetVoice(None)));
        assert_eq!(CallAction::OpenEars(MemberId(2)).command(), None);
        assert_eq!(
            CallAction::Ring(MemberId(3)).command(),
            Some(Command::Ring { to: MemberId(3) })
        );
        let ears = Ears {
            muted: true,
            ..Ears::default()
        };
        assert_eq!(
            CallAction::SetEars {
                name: "bob".into(),
                ears
            }
            .command(),
            Some(Command::SetEars {
                name: "bob".into(),
                ears
            })
        );
        // what we pressed wins over the roster's echo
        let feed = CallFeed {
            mic: Some((false, false)),
            ..CallFeed::default()
        };
        assert_eq!(call_screen(&r, &feed).unwrap().dock[0].pressed, Some(false));
    }

    #[test]
    fn undeafening_keeps_you_muted() {
        let mut r = roster();
        (r.members[0].muted, r.members[0].deafened) = (true, true);
        let s = call_screen(&r, &CallFeed::default()).unwrap();
        assert_eq!(s.tiles[0].mic, Mic::Deafened);
        assert_eq!(s.dock[0].pressed, Some(true));
        assert_eq!(
            s.dock[1].action.command(),
            Some(Command::SetMic {
                muted: true,
                deafened: false
            })
        );
        // deafened alone: Mute shows pressed, and a press mutes without undeafening
        r.members[0].muted = false;
        let s = call_screen(&r, &CallFeed::default()).unwrap();
        assert_eq!(s.dock[0].pressed, Some(true));
        assert_eq!(
            s.dock[0].action.command(),
            Some(Command::SetMic {
                muted: true,
                deafened: true
            })
        );
    }

    #[test]
    fn the_voice_list_shows_who_is_where_and_our_channel() {
        let feed = CallFeed {
            links: [(MemberId(2), GOOD), (MemberId(3), GOOD)].into(),
            ..CallFeed::default()
        };
        let channels = ["Lounge".to_string(), "Studio".to_string(), "Empty".to_string()];
        let list = voice_list(&channels, &roster(), &feed);
        let who: Vec<_> = list
            .iter()
            .map(|c| {
                (
                    c.name.as_str(),
                    c.here,
                    c.people.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
                )
            })
            .collect();
        assert_eq!(
            who,
            [
                ("Lounge", true, vec!["ann", "bob"]),
                ("Studio", false, vec!["cat"]),
                ("Empty", false, vec![])
            ]
        );
        assert_eq!(list[0].people[1].delay.as_deref(), Some("42 ms"));
        // no call with cat: no delay, and not "connecting" either
        assert_eq!(
            (list[1].people[0].delay.as_ref(), list[1].people[0].connecting),
            (None, false)
        );
        assert_eq!(
            CallAction::JoinVoice("Studio".into()).command(),
            Some(Command::SetVoice(Some("Studio".into())))
        );
    }

    #[test]
    fn the_channel_menu_joins_copies_and_lets_admins_delete() {
        let list = voice_list(
            &["Lounge".to_string(), "Studio".to_string()],
            &roster(),
            &CallFeed::default(),
        );
        let labels = |rows: Vec<MenuRow>| rows.iter().map(|r| (r.label, r.danger)).collect::<Vec<_>>();
        assert_eq!(
            labels(channel_menu(&list[0], false, 2)),
            [("Leave voice", false), ("Copy link", false)]
        );
        assert_eq!(
            labels(channel_menu(&list[1], true, 2)),
            [
                ("Join voice", false),
                ("Copy link", false),
                ("Rename voice channel", false),
                ("Delete channel", true)
            ]
        );
        assert_eq!(
            channel_menu(&list[1], true, 1).len(),
            3,
            "never delete the last voice channel"
        );
        assert_eq!(voice_link("Studio"), "pf:voice:Studio");
        assert_eq!(
            CallAction::DeleteVoice("Studio".into()).command(),
            Some(Command::Admin(AdminReq::DeleteVoice { name: "Studio".into() }))
        );
        assert_eq!(
            CallAction::AddVoice(" Late ".into()).command(),
            Some(Command::Admin(AdminReq::NewVoice { name: "Late".into() }))
        );
        assert!(can_add_voice(true, 9) && !can_add_voice(true, MAX_VOICE) && !can_add_voice(false, 1));
    }

    #[test]
    fn the_grid_picks_the_biggest_tiles_that_fit() {
        // two tiles in a wide area: side by side
        assert_eq!(fit_grid(2, 1000.0, 400.0, 16.0 / 9.0, 8.0).0, 2);
        // four in a square-ish area: 2 × 2
        assert_eq!(fit_grid(4, 800.0, 600.0, 16.0 / 9.0, 8.0).0, 2);
        // one in a tall narrow area: as wide as it is
        assert_eq!(fit_grid(1, 300.0, 900.0, 16.0 / 9.0, 8.0), (1, 300.0));
        // many in a tiny area: never under 120 px
        assert_eq!(fit_grid(30, 200.0, 100.0, 16.0 / 9.0, 8.0).1, 120.0);
        assert_eq!(fit_grid(0, 200.0, 100.0, 16.0 / 9.0, 8.0).0, 1);
    }
}
