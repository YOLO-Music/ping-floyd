//! The app's screens, each drawing `pf-core`'s view models (ADR-026): the join screen and the room view.
//! The `Shell` owns what the UI shows; it sends `Command`s and never changes room state itself.
mod access;
mod account;
pub mod call_model;
pub mod call_view;
mod chat;
mod demo;
#[cfg(feature = "smoke")]
mod drive;
pub mod ears;
mod frame;
#[cfg(test)]
pub(crate) mod harness;
mod host;
mod inbox;
pub mod jam;
mod join;
mod lite;
#[cfg(test)]
mod mixer_tests;
mod overlay;
mod rail;
mod room;
mod room_admin;
pub(crate) mod saved;
mod settings;
mod share;
mod shortcuts;
mod songs;
mod space;
mod toast;
mod voice;
pub use shortcuts::bind_keys as bind_shortcut_keys;
mod composer;
mod effects;
mod events;
mod files;
mod find;
mod ingame;
mod news;
mod notify;
pub(crate) mod people;
mod player;
mod profile;
mod rich;
mod riff;
mod sounds;
mod time;
mod tray;
mod viewer;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    App, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyBinding, ListState,
    ParentElement, Render, Role, StatefulInteractiveElement, Styled, Window, div, prelude::*, px, rgb,
};
use pf_core::chat::look::Row;
use pf_core::jam::state::{JamCmd, JamEvent};
use pf_core::jam::vm::JamVm;
use pf_core::{ChatVm, Command, Event, JoinRequest, PeopleVm, Phase, Problem, RoomVm};
use pf_proto::{ErrorCode, Ms, Reply};
use tokio::sync::{mpsc, watch};

use crate::mixer::{MixerWindow, MixerWiring};
use crate::rooms::{Saved, address_error, is_room, room_url};
use crate::update::{UpdateState, Updater};
use crate::widgets::{Editor, TextInput};
use crate::{APP_NAME, write_bench_line};

use crate::prefs::{self, Prefs};

/// Screens a test copy opens by itself once in a room (`--open-settings`, `--open-jam`, `--jam-mode`).
#[derive(Default)]
pub struct Demo {
    /// A User settings section by name.
    pub settings: Option<String>,
    /// A folder of audio and MIDI files for a new song.
    pub jam: Option<PathBuf>,
    /// The jam room's mode: `mix`, `chat` or `notes`.
    pub mode: Option<String>,
    /// A JSON file of timed steps (`demo.rs`).
    pub smoke: Option<PathBuf>,
}

/// What start-up hands the shell.
pub struct Wiring {
    /// Test-only screens to open.
    pub demo: Demo,
    /// Commands to the `Store`.
    pub commands: mpsc::UnboundedSender<Command>,
    /// The latest view models.
    pub room: watch::Receiver<RoomVm>,
    /// The latest chat.
    pub chat: watch::Receiver<ChatVm>,
    /// The latest roster.
    pub people: watch::Receiver<PeopleVm>,
    /// The jam room.
    pub jam: watch::Receiver<JamVm>,
    /// One-off things (toasts).
    pub events: mpsc::UnboundedReceiver<Event>,
    /// The calls' own state (who is talking); `None` when the audio engine didn't start.
    pub call: Option<crate::call::CallView>,
    /// Files in chat; `None` sends and fetches nothing.
    pub files: Option<crate::files::FilesView>,
    /// The mixer's task and the app's engine.
    pub mixer: MixerWiring,
    /// Screen share and camera.
    pub share: pf_core::ShareCore,
    /// Their previews.
    pub previews: crate::capture::Previews,
    /// The update flow (the Velopack one, or the fake).
    pub updater: Box<dyn Updater>,
    /// The account (optional): Sign in with Discord on the join screen.
    pub account: pf_core::AccountCore,
    /// What the account stores: it syncs this device's rooms and name through it, so a forgotten room is noted there.
    pub account_store: crate::account_store::SyncStorage,
    /// Makes another `Store` for a saved room kept live in the background (a lite session).
    pub lite: Box<dyn Fn() -> pf_core::Core>,
    /// The room server's address (`wss://…`, or a local `ws://` for tests).
    pub server: String,
    /// The settings folder.
    pub settings: PathBuf,
    /// Hosting a server on this computer (join card).
    pub host: crate::host::Host,
    /// First-frame bookkeeping (`--bench-log`, `--exit-after-first-frame`).
    pub started: Instant,
    /// Where to write the bench line.
    pub bench_log: Option<PathBuf>,
    /// Quit once the first frame is drawn.
    pub exit_after_first_frame: bool,
}

/// A join we sent and will save once the room accepts it.
struct Joining {
    address: String,
    password: String,
    name: String,
}

/// Where the user is: the join screen, or inside a room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Join,
    Room,
}

/// The room view shows only once the room accepted us: a launch join that is still retrying stays on the join screen
/// ("Could not connect. Trying again…"), where Cancel is.
fn screen(phase: &Phase, entered: bool) -> Screen {
    match phase {
        Phase::Joined | Phase::Reconnecting { .. } | Phase::Connecting if entered => Screen::Room,
        _ => Screen::Join,
    }
}

/// A room the server deleted must be forgotten here too, or the next launch would make it again (#772).
fn forgets_room(phase: &Phase) -> bool {
    matches!(
        phase,
        Phase::Removed(Problem {
            code: Some(ErrorCode::Deleted),
            ..
        })
    )
}

/// What the join screen says about a failure, in today's words (connect.ts).
fn problem_text(address: &str, p: &Problem) -> String {
    let unreachable = p.message.starts_with("Could not reach the room server");
    if unreachable && !is_room(address) {
        format!("Could not reach {address}. Is the host's app open and Tailscale on?")
    } else {
        p.message.clone()
    }
}

/// The retry line while a launch join waits (1, 2, 4 … 60 s, as today).
fn retry_text(attempt: u32) -> String {
    let wait = 2u64.pow(attempt.saturating_sub(1).min(6)).min(60);
    format!("Could not connect. Trying again in {wait} s…")
}

/// Whether the roster has us in a voice channel.
fn in_voice(p: &PeopleVm) -> bool {
    p.members.iter().any(|m| m.is_me && m.voice != pf_proto::Voice::Out)
}

/// The join request for what was typed (or saved): a launch join retries, and a room we are admin of gets its key.
fn join_request(server: &str, saved: &Saved, name: &str, address: &str, password: &str, retry: bool) -> JoinRequest {
    let url = room_url(server, address);
    JoinRequest {
        key: saved.key_for(&url.0),
        url,
        name: name.to_string(),
        password: password.to_string(),
        retry,
        ..JoinRequest::default()
    }
}

/// Which field gets the keyboard next time the window draws.
#[derive(Debug, Clone, Copy)]
pub(super) enum Focus {
    Join,
    Message,
    /// The code field while Discord waits in the browser.
    Code,
}

#[allow(missing_docs)] // the macro writes the types
mod keys {
    gpui::actions!(shell, [FocusNext, FocusPrev, ZoomIn, ZoomOut, ZoomReset]);
}
// a popped-out window binds these too (the mixer's)
pub(crate) use keys::{FocusNext, FocusPrev, ZoomIn, ZoomOut, ZoomReset};
pub(crate) use shortcuts::{
    ChannelNext, ChannelPrev, OpenSettings, OpenShortcuts, OpenSwitcher, UnreadNext, UnreadPrev,
};

/// Quitting in a call hangs up first, so friends don't hold our tile while the link times out.
pub fn hang_up_on_quit(commands: mpsc::UnboundedSender<pf_core::Command>, cx: &mut App) {
    cx.on_app_quit(move |cx| {
        let _ = commands.send(pf_core::Command::SetVoice(None));
        cx.background_executor().timer(std::time::Duration::from_millis(80))
    })
    .detach();
}

#[cfg(test)]
#[gpui::test]
fn quitting_hangs_up(cx: &mut gpui::TestAppContext) {
    let (commands, mut sent) = mpsc::unbounded_channel();
    cx.update(|cx| hang_up_on_quit(commands, cx));
    cx.quit();
    assert!(matches!(sent.try_recv(), Ok(pf_core::Command::SetVoice(None))));
}

/// Binds Tab and Shift-Tab to the focus order (GPUI never moves focus on Tab by itself).
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", FocusNext, None),
        KeyBinding::new("shift-tab", FocusPrev, None),
        KeyBinding::new(if cfg!(target_os = "macos") { "cmd-=" } else { "ctrl-=" }, ZoomIn, None),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-shift-="
            } else {
                "ctrl-shift-="
            },
            ZoomIn,
            None,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") { "cmd--" } else { "ctrl--" },
            ZoomOut,
            None,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") { "cmd-0" } else { "ctrl-0" },
            ZoomReset,
            None,
        ),
    ]);
    jam::bind_keys(cx);
}

use crate::widgets::button::{button, quiet};

/// The colours in force (the user's theme and accent).
pub(super) fn pal() -> crate::palette::Palette {
    crate::palette::current()
}

type Then = Box<dyn FnOnce(&mut Shell, &mut Context<Shell>)>;

/// A question waiting for Yes.
struct Confirm {
    text: String,
    yes: &'static str,
    /// The other button (Cancel unless the question is a choice between two things to do).
    no: &'static str,
    then: Then,
    focus: FocusHandle,
    focused: bool,
    back: Option<FocusHandle>,
    /// Asked from the song in its own window: shown there, as today's `ask()` opens where it was asked.
    in_song: bool,
    /// Runs when it is closed with Cancel or Escape (a question something waits on).
    declined: Option<Then>,
}

/// The text boxes of Room settings.
struct AdminInputs {
    text: Entity<TextInput>,
    voice: Entity<TextInput>,
    pw: Entity<TextInput>,
    pw2: Entity<TextInput>,
}

/// What fills the room view beside the sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pane {
    Chat,
    Jam,
}

/// The window's one view.
#[allow(clippy::struct_excessive_bools)]
pub struct Shell {
    commands: mpsc::UnboundedSender<Command>,
    server: String,
    saved: Saved,
    room: RoomVm,
    chat: Rc<ChatVm>,
    people: Rc<PeopleVm>,
    share: share::ShareView,
    voice_ui: call_view::VoiceUi,
    player: player::Player,
    joining: Option<Joining>,
    /// The room we're in, as the user typed it, and its URL.
    current: Option<String>,
    current_url: Option<String>,
    /// Set once the room accepted this join: until then a retrying launch join stays on the join screen.
    entered: bool,
    /// This device had rooms or a name before this launch (a returning guest, not a fresh profile).
    returning: bool,
    /// The sign-in hint was answered or acted on this session.
    signin_hint_seen: bool,
    /// The What's new pill after an update, until dismissed.
    whats_new: Option<crate::update::velopack::WhatsNew>,
    notice: Option<String>,
    /// The notice on screen and what takes it away.
    fading: Option<(String, gpui::Task<()>)>,
    /// The dialog up holds something typed: a click outside leaves it.
    modal_typed: bool,
    /// The dialog up asks for more than the usual width.
    modal_wide: Option<f32>,
    /// Who we rang last and until when their card says so.
    rang: Option<(pf_proto::MemberId, std::time::Instant)>,
    /// The update, drawn by every screen through `update_box`.
    update: UpdateState,
    updater: Box<dyn Updater>,
    form_error: Option<String>,
    channel: usize,
    selected_key: Option<String>,
    /// The account as the join screen uses it (Sign in with Discord, the launch join).
    acct: join::JoinAccount,
    /// The open channel's rows (welcome, date lines, New, messages) and the list that draws them.
    rows: Rc<Vec<Row>>,
    list: ListState,
    /// The read time when the channel was opened: the New line goes over what came after it.
    new_since: Option<Ms>,
    /// Messages that arrived below the view while scrolled up (the jump pill says them).
    below: usize,
    offset_ms: i64,
    hovered: Option<String>,
    reply: Option<Reply>,
    /// The message being edited, and its box.
    editing: Option<String>,
    edit: Entity<Editor>,
    messages_focus: FocusHandle,
    /// How often we used each reaction (the tools bar shows the top three).
    react_use: BTreeMap<String, u32>,
    saved_msgs: Vec<saved::SavedMsg>,
    menu: Option<overlay::OpenMenu>,
    /// The menu being opened came from Shift+F10 or the Menu key: light its first row.
    menu_by_key: bool,
    modal: Option<overlay::Modal>,
    host_ui: host::HostUi,
    name: Entity<TextInput>,
    address: Entity<TextInput>,
    password: Entity<TextInput>,
    message: Entity<Editor>,
    focus: Option<Focus>,
    /// The jam room, and what fills the room view: the chat or it.
    jam: Entity<jam::JamView>,
    /// The jam room's view model, read for whether a take is under way (the switcher won't leave it).
    jam_vm: watch::Receiver<JamVm>,
    pane: Pane,
    started: Instant,
    bench_log: Option<PathBuf>,
    keys: crate::keys::Keys,
    /// The global hotkeys and push-to-talk (shortcuts.rs).
    hot: shortcuts::Hot,
    /// The in-game overlay (ingame.rs).
    ingame: ingame::IngameUi,
    settings: PathBuf,
    switcher: Option<shortcuts::Switcher>,
    renaming: Option<room_admin::Renaming>,
    shortcuts: Option<shortcuts::Shortcuts>,
    dialog: crate::widgets::a11y::FocusRule,
    announcer: crate::widgets::a11y::Announcer,
    exit_after_first_frame: bool,
    mixer: MixerWiring,
    /// The mixer's own window while it's open.
    mixer_window: Option<gpui::WindowHandle<MixerWindow>>,
    /// Its window is on its way: a second click waits for it instead of opening two.
    mixer_opening: bool,
    /// The song in its own window (⧉), while it's there.
    jam_window: Option<gpui::WindowHandle<jam::popout::JamWindow>>,
    /// The sidebar's song tree: its keyboard, and what you folded.
    song_ui: songs::SongUi,
    /// User settings, kept in `settings.json`.
    prefs: Prefs,
    /// The settings window, when open.
    settings_ui: Option<settings::SettingsUi>,
    /// An "are you sure?" waiting for its answer.
    confirm: Option<Confirm>,
    space: Entity<space::SpaceBanner>,
    /// What had focus before the settings page took it.
    settings_back: Option<gpui::FocusHandle>,
    /// What the open Search dialog asked for.
    asked: Option<String>,
    /// A pasted invite link, until its room lets us in.
    invite: Option<pf_core::invite::Invite>,
    /// "+" in the rail: the join card over the room we are in.
    adding: bool,
    /// The room we are leaving for, while it connects (the room view's "Connecting to …" pill).
    switching: Option<String>,
    /// A line that is not a problem ("Invite link copied").
    info: Option<String>,
    /// A password we asked the room to change to, kept once it says it did.
    new_password: Option<String>,
    /// The window title last set.
    title: String,
    admin_in: AdminInputs,
    /// The OS is dark (for Follow system).
    os_dark: bool,
    /// The message box's drafts, recall, picker and suggestions, and message bodies' pictures (composer.rs).
    compose: composer::Compose,
    riffs: riff::Riffs,
    /// The member list, your status, the person card, your profile and conversations (#998).
    people_ui: people::PeopleUi,
    /// Notifications, the unread look and the room effects (#998).
    notify_ui: notify::NotifyUi,
    inbox: inbox::InboxUi,
    events_ui: events::EventsUi,
    /// The tray and the close button, once the window exists (#1082).
    tray_ui: Option<tray::TrayUi>,
    /// Files in chat (#998).
    files_ui: files::FilesUi,
    /// Saved rooms kept connected in the background (#997).
    lite: lite::LiteUi,
    /// Settings › Account: sign in, create, reset, the password, devices.
    acct_ui: account::AccountUi,
}

impl Shell {
    /// Builds the shell, starts watching the view models, and opens the last named room when there is one.
    #[allow(clippy::too_many_lines)] // wiring: one watcher task per view model
    pub fn new(mut w: Wiring, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        let submit = |this: gpui::WeakEntity<Self>, f: fn(&mut Self, &mut Context<Self>)| {
            move |_: &str, _: &mut Window, cx: &mut App| {
                // deferred: the field is mid-update while its key action runs
                let this = this.clone();
                cx.defer(move |cx| {
                    this.update(cx, f).ok();
                });
            }
        };
        let (t1, t2, t3, t6) = (this.clone(), this.clone(), this.clone(), this.clone());
        let name = cx.new(|cx| {
            TextInput::new("Your name", "what friends see", cx)
                .tall()
                .on_submit(submit(t1, Self::join_another))
        });
        let address = cx.new(|cx| {
            TextInput::new("Room", "a room name, invite link or host's IP", cx)
                .tall()
                .on_submit(submit(t2, Self::join_another))
                .on_change(move |text, _, cx| {
                    // an invite link pasted in the box fills in the room and its password
                    let (text, this) = (text.to_string(), t6.clone());
                    cx.defer(move |cx| {
                        this.update(cx, |s, cx| {
                            if text.contains("#join=") {
                                s.fill_invite(&text, cx);
                            } else {
                                s.fill_saved_password(&text, cx);
                            }
                        })
                        .ok();
                    });
                })
        });
        let password = cx.new(|cx| {
            TextInput::new("Room password", "a new room: pick one", cx)
                .tall()
                .secret()
                .on_submit(submit(t3, Self::join_another))
        });
        let (message, edit) = composer::boxes(&this, cx);
        let compose = composer::Compose::new(&w.settings, w.commands.clone(), this, cx);
        let saved = Saved::load(&w.settings);
        // the jam room's files, and the layout kept for it (ADR-031: per user)
        let _ = w.commands.send(Command::Jam(JamCmd::Init {
            dir: Some(w.settings.join("jam")),
            layout: jam::load_layout(&w.settings),
        }));
        let (jam_tx, jam_vms, jam_dir) = (w.commands.clone(), w.jam, w.settings.join("jam"));
        let jam_chat = w.chat.clone();
        let jam_vm = jam_vms.clone();
        let prefs = prefs::load(&w.settings);
        crate::palette::apply(prefs.theme(), prefs.accent_rgb(), false);
        // the call's settings are this device's (today's localStorage): the store starts from them
        for c in [
            Command::SetAudioQuality(prefs.audio_quality),
            Command::SetMaxEverything(prefs.max_all),
            Command::SetVoiceBuffer(prefs.voice_buffer),
        ] {
            let _ = w.commands.send(c);
        }
        let demo = std::mem::take(&mut w.demo);
        let admin_in = AdminInputs {
            text: cx.new(|cx| TextInput::new("New text channel", "channel name", cx)),
            voice: cx.new(|cx| TextInput::new("New voice channel", "voice channel name", cx)),
            pw: cx.new(|cx| TextInput::new("New room password", "new password", cx).secret()),
            pw2: cx.new(|cx| TextInput::new("Confirm the password", "type it again", cx).secret()),
        };
        // User settings shows the mixer's Output setting
        let mut outputs = w.mixer.vm.clone();
        cx.spawn(async move |s, cx| {
            let of = |v: &pf_core::MixerVm| (v.output_devices.clone(), v.output_problem.clone(), v.taking);
            let mut seen = of(&outputs.borrow());
            while outputs.changed().await.is_ok() {
                let now = of(&outputs.borrow_and_update());
                if now != seen {
                    seen = now;
                    if s.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }
        })
        .detach();
        // the song plays on the app's one engine, and an open song holds its device open
        let jam_engine = w.mixer.engine.client().map(|c| c.jam());
        let player = jam::play::Player::new(jam_engine, Some(w.mixer.commands.clone()), Some(w.mixer.vm.clone()));
        let jam = cx.new(|cx| jam::JamView::new(jam_tx, jam_vms, Some(jam_dir), player, jam_chat, cx));
        let banner_store = w.account_store.notify_store();
        let banner_commands = w.commands.clone();
        let space = cx.new(|_| space::SpaceBanner::new(banner_store, banner_commands));
        jam.update(cx, |j, _| j.space = Some(space.clone()));
        cx.subscribe(&jam, |s, jam, _: &jam::popout::PopOut, cx| s.pop_out_jam(jam, cx))
            .detach();
        cx.subscribe(&jam, |s, jam, _: &jam::popout::Opened, cx| {
            if !s.front_jam_window(cx) && s.prefs.jam_own_window {
                s.pop_out_jam(jam, cx);
            }
        })
        .detach();
        cx.subscribe(&jam, |s, _, _: &jam::side::SongBell, cx| s.song_bell(cx))
            .detach();
        cx.subscribe(&jam, |s, _, _: &jam::mix::Rescan, _| {
            let m = s.mixer.clone();
            if !m.mute_audio {
                // off the UI thread: it waits on a child process per bundle
                std::thread::spawn(move || {
                    let _ = m.commands.send(pf_core::MixerCommand::Plugins(m.engine.scan(true)));
                });
            }
        })
        .detach();
        cx.subscribe(&jam, |s, _, e: &jam::rec::StopAsk, cx| {
            s.ask_stop_take(e.0.clone(), cx);
            // the song's ← asked: in its own window when it's out
            if let Some(c) = s.confirm.as_mut() {
                c.in_song = s.jam_window.is_some();
            }
        })
        .detach();
        name.update(cx, |t, cx| t.set_text(&saved.name, cx));

        let mut room = w.room;
        let mut chat = w.chat;
        let mut people = w.people;
        let mut events = w.events;
        let (update_tx, mut update_rx) = mpsc::unbounded_channel();
        w.updater.subscribe(Box::new(move |s| {
            let _ = update_tx.send(s); // the shell is gone only at quit
        }));
        cx.spawn(async move |this, cx| {
            while let Some(s) = update_rx.recv().await {
                if this.update(cx, |sh, cx| sh.set_update(s, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while room.changed().await.is_ok() {
                let v = room.borrow_and_update().clone();
                if this.update(cx, |s, cx| s.set_room(v, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while chat.changed().await.is_ok() {
                // read in place: the chat is the biggest view model, and the shell keeps only what it draws
                if this
                    .update(cx, |s, cx| s.set_chat(&chat.borrow_and_update(), cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while people.changed().await.is_ok() {
                let v = people.borrow_and_update().clone();
                if this.update(cx, |s, cx| s.set_people(v, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut cue_out = None;
        if let Some(crate::call::CallView {
            mut speaking,
            mut levels,
            mut links,
            cues,
        }) = w.call
        {
            cue_out = Some(cues);
            cx.spawn(async move |this, cx| {
                while speaking.changed().await.is_ok() {
                    let v = speaking.borrow_and_update().clone();
                    if this.update(cx, |s, cx| s.set_speaking(v, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
            cx.spawn(async move |this, cx| {
                while levels.changed().await.is_ok() {
                    let v = levels.borrow_and_update().clone();
                    if this.update(cx, |s, cx| s.set_levels(v, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
            cx.spawn(async move |this, cx| {
                while links.changed().await.is_ok() {
                    let v = links.borrow_and_update().clone();
                    if this.update(cx, |s, cx| s.set_links(v, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.spawn(async move |this, cx| {
            while let Some(e) = events.recv().await {
                if this.update(cx, |s, cx| s.event(e, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        let share = share::ShareView::start(w.share, w.previews, cx);
        let launch = saved.launch().cloned();
        let notify_store = w.account_store.notify_store();
        let dm_store = w.account_store.dm_store();
        let returning = !saved.rooms.is_empty() || !saved.name.is_empty();
        let mut shell = Self {
            commands: w.commands,
            server: w.server,
            saved,
            room: RoomVm::default(),
            chat: Rc::default(),
            people: Rc::default(),
            share,
            voice_ui: call_view::VoiceUi::default(),
            player: player::Player::default(),
            joining: None,
            invite: None,
            current: None,
            current_url: None,
            entered: false,
            returning,
            signin_hint_seen: false,
            whats_new: None,
            notice: None,
            fading: None,
            modal_typed: false,
            modal_wide: None,
            rang: None,
            update: UpdateState::default(),
            updater: w.updater,
            form_error: None,
            channel: 0,
            selected_key: None,
            acct: join::JoinAccount::start(w.account, w.account_store, launch.clone(), cx),
            rows: Rc::default(),
            list: chat::new_list(),
            new_since: None,
            below: 0,
            offset_ms: time::offset_ms(),
            hovered: None,
            reply: None,
            editing: None,
            edit,
            messages_focus: cx.focus_handle(),
            react_use: Self::load_react_use(&w.settings),
            saved_msgs: Self::load_saved(&w.settings),
            menu: None,
            menu_by_key: false,
            modal: None,
            name,
            address,
            password,
            message,
            focus: Some(Focus::Join),
            jam,
            jam_vm,
            pane: Pane::Chat,
            started: w.started,
            bench_log: w.bench_log,
            keys: {
                let keys = crate::keys::Keys::load(&w.settings);
                jam::keymap::load(&w.settings, &keys, cx);
                keys
            },
            hot: shortcuts::Hot::default(),
            ingame: ingame::IngameUi::default(),
            settings: w.settings.clone(),
            switcher: None,
            renaming: None,
            shortcuts: None,
            dialog: crate::widgets::a11y::FocusRule::new(cx),
            announcer: crate::widgets::a11y::Announcer::default(),
            exit_after_first_frame: w.exit_after_first_frame,
            mixer: w.mixer,
            mixer_window: None,
            mixer_opening: false,
            jam_window: None,
            song_ui: songs::SongUi::new(&w.settings, cx),
            prefs,
            settings_ui: None,
            confirm: None,
            space,
            settings_back: None,
            asked: None,
            host_ui: host::HostUi::new(w.host, cx),
            adding: false,
            switching: None,
            info: crate::rooms::cant_read(&w.settings).or_else(crate::import::summary),
            new_password: None,
            title: String::new(),
            admin_in,
            os_dark: false,
            compose,
            riffs: riff::Riffs::default(),
            people_ui: people::PeopleUi::new(&w.settings, cx),
            notify_ui: notify::NotifyUi::new(notify_store, cx),
            inbox: inbox::InboxUi::new(dm_store),
            events_ui: events::EventsUi::default(),
            tray_ui: None,
            files_ui: files::FilesUi::default(),
            lite: lite::LiteUi::new(w.lite),
            acct_ui: account::AccountUi::new(cx),
        };
        shell.voice_ui.cue_out = cue_out;
        shell.whats_new = shell.updater.whats_new(&shell.settings);
        shell.start_files(w.files, cx);
        shell.start_people(cx);
        Shell::start_demo(demo, cx);
        // the launch join fills the form now (a failure shows over it) and starts once the account is ready (join.rs)
        if let Some(r) = launch {
            shell.address.update(cx, |t, cx| t.set_text(&r.address, cx));
            shell.password.update(cx, |t, cx| t.set_text(&r.password, cx));
        }
        shell
    }

    fn set_room(&mut self, v: RoomVm, cx: &mut Context<Self>) {
        self.files_room(&v);
        // what a bug report needs: each phase change and voice join or leave (#1069)
        if v.phase != self.room.phase {
            tracing::info!("room phase: {:?}", v.phase);
        }
        if v.call.voice != self.room.call.voice {
            tracing::info!("voice: {:?} -> {:?}", self.room.call.voice, v.call.voice);
        }
        if v.phase == Phase::Joined {
            self.switching = None;
            self.adding = false;
            if !self.entered {
                self.focus = Some(Focus::Message);
                self.send_status(true); // a new join starts with none
            }
            self.entered = true;
            if let Some(j) = self.joining.take() {
                self.invite.take_if(|i| i.room == crate::rooms::room_id(&j.address)); // used, or not needed
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64);
                match self.saved.remember(&j.address, &j.password, &j.name, now) {
                    Ok(cut) => self.rooms_cut(pf_core::rooms_cut(&cut)),
                    Err(e) => self.not_saved("this room", &e),
                }
                self.current = Some(j.address);
            }
            if let Some(room) = self.current.clone() {
                self.keep_look(&room, v.name.as_deref(), v.pic.as_deref());
            }
        }
        if forgets_room(&v.phase)
            && let Some(a) = self
                .current
                .clone()
                .or_else(|| self.joining.as_ref().map(|j| j.address.clone()))
        {
            if let Err(e) = self.saved.forget(&a) {
                self.not_saved("your rooms", &e);
            }
            self.acct.forgot(&a); // else the account's list brings it back
        }
        if matches!(v.phase, Phase::Idle | Phase::Failed(_) | Phase::Removed(_)) {
            self.left_voice();
            self.riff_drop_recording(); // nothing keeps recording behind the join screen
            self.joining = None;
            self.current = None;
            self.entered = false;
            self.focus = Some(Focus::Join);
            self.switching = None;
            self.adding = false;
        }
        self.room = v;
        self.space_sync(cx);
        self.sync_feed();
        self.lite_sync(cx);
        cx.notify();
    }

    /// Says that something couldn't be kept on this computer, wherever the user is (the join screen shows `info`).
    pub(super) fn not_saved(&mut self, what: &str, e: &std::io::Error) {
        tracing::warn!("saving {what}: {e}");
        let line = Some(format!("Couldn't save {what} on this computer: {e}"));
        if self.entered {
            self.notice = line;
        } else {
            self.info = line;
        }
    }

    fn set_chat(&mut self, v: &ChatVm, cx: &mut Context<Self>) {
        // shortcut: one clone of the chat per change (O(history)); share it once the Store publishes Arcs.
        let moved = self.follow_renames(v);
        let was = self.chat.channels.get(self.channel).map(|c| {
            let to = moved.iter().find(|(from, _)| *from == c.name);
            to.map_or(&c.name, |(_, to)| to).clone()
        });
        let mut v = v.clone();
        let (session, people) = (self.current.as_deref().map(crate::rooms::room_id), self.people.clone());
        self.inbox_take(&session.unwrap_or_default(), &people, &mut v.dms, cx);
        self.chat = Rc::new(v);
        self.notify_chat(cx);
        self.dms_changed();
        self.inbox_flush(cx);
        let now = self.chat.channels.get(self.channel).map(|c| c.name.clone());
        if now.is_none() || now != was {
            // the channel went (deleted) or the list arrived: show the first, or the same one at its new place
            let i = was
                .and_then(|n| self.chat.channels.iter().position(|c| c.name == n))
                .unwrap_or(0);
            self.open_channel(i, cx);
            return;
        }
        self.relayout(true);
        self.mark_read();
        cx.notify();
    }

    fn set_update(&mut self, s: UpdateState, cx: &mut Context<Self>) {
        self.update = s;
        cx.notify();
    }

    /// The update box's button: Restart when ready, else check.
    fn press_update(&mut self, cx: &mut Context<Self>) {
        if matches!(self.update, UpdateState::Ready { .. }) {
            if self.jam.read(cx).taking() {
                return self.ask_stop_take(None, cx);
            }
            // the restart exits at once, with no quit hook: hang up first, so friends don't hold our tile
            let voice = self.me_in_voice();
            if voice.is_some() {
                self.send_command(pf_core::Command::SetVoice(None));
                std::thread::sleep(std::time::Duration::from_millis(80)); // the core's thread sends it
            }
            self.updater.restart_to_update();
            // still here, so the installer didn't start: back into the call
            if voice.is_some() {
                self.send_command(pf_core::Command::SetVoice(voice));
            }
        } else {
            self.updater.check();
        }
    }

    fn set_people(&mut self, v: PeopleVm, cx: &mut Context<Self>) {
        self.keep_my_name(&v, cx);
        self.voice_roster(&v);
        let was = call_model::my_channel(&self.people);
        if was.is_some() && was != call_model::my_channel(&v) {
            let _ = self.mixer.commands.send(pf_core::MixerCommand::LeftChannel);
        }
        let company = call_model::my_company(&v);
        if company != call_model::my_company(&self.people) {
            let _ = self.mixer.commands.send(pf_core::MixerCommand::InChannel(company));
        }
        if in_voice(&self.people) && !in_voice(&v) {
            self.left_voice();
        }
        self.people = Rc::new(v);
        self.inbox_flush(cx);
        self.space_sync(cx);
        cx.notify();
    }

    /// The "running out of space" banner (#644): for this room's admins only.
    fn space_sync(&mut self, cx: &mut Context<Self>) {
        let (warn, room) = (self.am_admin() && self.room.drive.space.low, self.current.clone());
        self.space.update(cx, |b, cx| b.set(room.as_deref(), warn, cx));
    }

    fn event(&mut self, e: Event, cx: &mut Context<Self>) {
        match e {
            Event::Notice(s) => {
                self.box_notice(&s, cx);
                self.announcer.say(&s);
                self.got_notice(&s);
            }
            Event::InviteLink(link) => self.invite_made(&self.current.clone().unwrap_or_default(), Ok(link), cx),
            Event::InviteRefused(why) => self.invite_made(&self.current.clone().unwrap_or_default(), Err(why), cx),
            Event::DriveSignIn(url) => cx.open_url(&url),
            Event::SessionReset => self.notice = Some("Reconnected to a new session.".into()),
            // the room made us admin: keep its key and send it with every join (today's `adminKey:<url>`)
            Event::Key(k) => {
                if let Some(url) = &self.current_url
                    && let Err(e) = self.saved.set_key(url, &k)
                {
                    self.not_saved("this room's admin key", &e);
                }
            }
            Event::Jam(JamEvent::Layout(l)) => {
                if let Err(e) = jam::save_layout(&self.settings, &l) {
                    tracing::warn!("keeping the jam room's layout: {e}");
                }
            }
            Event::FileTicket { id, url } => {
                let answer = Ok(url);
                if !self.riff_ticket(&id, &answer, cx) {
                    self.file_ticket(&id, answer, cx);
                }
            }
            Event::FileRefused { id, text } => {
                let answer = Err(text);
                if !self.riff_ticket(&id, &answer, cx) {
                    self.file_ticket(&id, answer, cx);
                }
            }
            Event::Ring { from, channel } => self.rang(from, channel, cx),
            Event::Reminder(r) => self.reminded(&r.text, cx),
            Event::JamAlert(a) => self.jam_alert(&a, cx),
            // the jam room's file transfers and engine commands: its view runs them
            Event::Jam(e) => {
                // the dock's Click is lit while the shared metronome runs
                if let JamEvent::Together(pf_core::jam::together::TogetherEvent::Click(g)) = &e {
                    self.voice_ui.feed.click = g.is_some();
                }
                self.jam.update(cx, |j, cx| j.event(e, cx));
            }
            Event::Sound { from, url, .. } => {
                let on = self.notify_ui.core.switch(pf_core::notify::Switch::BoardSound);
                if player::board_sound_plays(self.room.me.as_ref(), &from, on) {
                    self.board_play(url, cx);
                }
            }
            Event::Moved => {}
            Event::Effects(_) if self.notify_ui.hidden => {}
            Event::Effects(e) => {
                let sounds = self.notify_ui.fx.play(&e);
                self.fx_sounds(&sounds);
            }
            Event::Babytalk(on) => {
                // hidden: no fanfare, but a screen reader still hears it
                if !self.notify_ui.hidden {
                    let sound = self.notify_ui.fx.baby(on);
                    self.fx_sounds(&[sound]);
                }
                self.announcer
                    .say(if on { "Baby talk is on." } else { "Baby talk is over." });
            }
        }
        cx.notify();
    }

    fn send_command(&self, c: Command) {
        // the Store ends only when we drop this sender, so a failed send means the app is closing
        let _ = self.commands.send(c);
    }

    /// Joins `address`. `retry` is for a launch join, which keeps trying when the server is down (1, 2, 4 … 60 s).
    fn join(&mut self, name: &str, address: &str, password: &str, retry: bool, cx: &mut Context<Self>) {
        let (name, address) = (name.trim(), address.trim());
        self.form_error = if name.is_empty() {
            Some("Enter your name.".into())
        } else {
            address_error(address).map(Into::into)
        };
        if self.form_error.is_some() {
            cx.notify();
            return;
        }
        // a join clears Mute, so a running riff ends here whatever asked for it
        self.riff_stop(cx);
        self.notice = None;
        self.info = None;
        // from inside a room the app stays up with a "Connecting to …" pill (never the join card)
        let switching = self.entered;
        self.switching = switching.then(|| address.to_string());
        self.entered = switching;
        let mut req = join_request(&self.server, &self.saved, name, address, password, retry);
        req.inv = self.invite_code(address);
        self.joining = Some(Joining {
            address: address.to_string(),
            password: password.to_string(),
            name: name.to_string(),
        });
        self.current_url = Some(req.url.0.clone());
        self.send_command(Command::Join(Box::new(req)));
        cx.notify();
    }

    fn join_typed(&mut self, cx: &mut Context<Self>) {
        let (n, a, p) = (
            self.name.read(cx).text().to_string(),
            self.address.read(cx).text().to_string(),
            self.password.read(cx).text().to_string(),
        );
        self.join(&n, &a, &p, false, cx);
    }

    /// Cancel on the join screen: stop connecting or retrying.
    fn cancel_join(&mut self, cx: &mut Context<Self>) {
        self.send_command(Command::Leave);
        self.joining = None;
        self.acct.cancel_launch();
        cx.notify();
    }

    fn send_typed(&mut self, cx: &mut Context<Self>) {
        let text = self.message.read(cx).text().trim().to_string();
        let Some(channel) = self.chat.channels.get(self.channel).map(|c| c.name.clone()) else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let members: Vec<_> = self
            .people
            .members
            .iter()
            .filter(|p| !p.ghost)
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        let here = pf_core::chat::slash::Here {
            am_admin: self.am_admin(),
            room_has_admin: self.people.members.iter().any(|p| p.admin),
            channel: Some(&channel),
            members: &members,
            babytalk: self.room.babytalk,
        };
        match pf_core::chat::slash::run(&text, &here) {
            pf_core::chat::slash::Outcome::Chat => {}
            pf_core::chat::slash::Outcome::Run(c) => {
                self.notice = None;
                // a new password is saved here once the room says it changed (`got_notice`)
                if let Command::Admin(pf_proto::AdminReq::Password { password }) = &*c {
                    self.new_password = Some(password.clone());
                }
                self.send_command(*c);
                self.clear_box(&text, cx);
                cx.notify();
                return;
            }
            pf_core::chat::slash::Outcome::Say(s) => {
                self.notice = Some(s);
                cx.notify();
                return;
            }
        }
        if self.room.phase != Phase::Joined {
            // the text stays in the box (chat-send.ts)
            self.notice =
                Some("Reconnecting to the room… Your message stays in the box: send it once it's back.".into());
            cx.notify();
            return;
        }
        self.notice = None;
        let reply = self.reply.take();
        self.send_command(Command::SendChat {
            channel,
            text: text.clone(),
            reply,
        });
        self.clear_box(&text, cx);
        self.list.scroll_to_end();
        self.list.set_follow_mode(gpui::FollowMode::Tail);
        cx.notify();
    }

    /// ⧉: the song moves into its own window and the room goes back to the chat.
    fn pop_out_jam(&mut self, jam: Entity<jam::JamView>, cx: &mut Context<Self>) {
        if self.jam_window.is_some() || jam.read(cx).popped {
            return; // open, or on its way (a double click)
        }
        let me = cx.weak_entity();
        let ask = me.clone();
        let ask = move |w: &mut gpui::Window, cx: &mut gpui::App| {
            (ask.upgrade()?).update(cx, |s, cx| {
                s.confirm_in_song().then(|| s.render_confirm(w, cx)).flatten()
            })
        };
        let closed = move |cx: &mut gpui::App| {
            me.update(cx, |s, cx| {
                // its window closed the song: the question asked there goes with it
                if s.confirm.as_ref().is_some_and(|c| c.in_song) {
                    s.confirm = None;
                }
                s.jam_window = None;
                s.focus = Some(Focus::Message);
                cx.notify();
            })
            .ok();
        };
        let opening = jam::popout::open(jam, closed, ask, cx);
        cx.spawn(async move |this, cx| {
            let opened = opening.await;
            this.update(cx, |s, cx| {
                match opened {
                    Ok(h) => {
                        s.jam_window = Some(h);
                        s.pane = Pane::Chat;
                        // the room's focus left with it: keys here need something on screen
                        s.focus = Some(Focus::Message);
                    }
                    Err(e) => {
                        tracing::warn!("popping the song out: {e:#}");
                        s.jam.update(cx, |j, cx| {
                            j.popped = false;
                            cx.notify();
                        });
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Brings the song's own window to the front, if it is out.
    pub(super) fn front_jam_window(&self, cx: &mut Context<Self>) -> bool {
        // shown first: hidden in the Windows tray, activating alone would show nothing
        (self.jam_window).is_some_and(|h| h.update(cx, |_, w, cx| crate::platform::show_window(w, cx)).is_ok())
    }

    /// The shell's one way to open a song: its own window comes forward when it's out (true), else the jam room
    /// shows here, and moves out from there if Settings says so.
    pub(super) fn open_song(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        // mid-take the question comes instead, where the song is
        if !self.jam.update(cx, |j, cx| j.may_open(id, cx)) {
            return self.front_jam_window(cx);
        }
        self.jam.update(cx, |j, cx| j.show(Some(id), cx));
        self.send_command(Command::Jam(pf_core::jam::state::JamCmd::Open(id.to_owned())));
        let out = self.front_jam_window(cx);
        if !out {
            self.pane = Pane::Jam;
        }
        out
    }

    /// The open question belongs to the song's own window (see [`Confirm::in_song`]).
    fn confirm_in_song(&self) -> bool {
        self.jam_window.is_some() && self.confirm.as_ref().is_some_and(|c| c.in_song)
    }

    /// The Mixer button: opens the mixer in its own window, or closes it when it's open (parity, 0.5.6).
    fn toggle_mixer(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.mixer_window.take()
            && h.update(cx, |_, window, _| window.remove_window()).is_ok()
        {
            return;
        }
        if self.mixer_opening {
            return;
        }
        self.mixer_opening = true;
        let opening = crate::mixer::open(self.mixer.clone(), cx);
        cx.spawn(async move |this, cx| {
            let opened = opening.await;
            this.update(cx, |s, scx| {
                s.mixer_opening = false;
                match opened {
                    Ok(h) => {
                        // push-to-talk works with the mixer focused too
                        let shell = scx.weak_entity();
                        h.update(scx, |m, _, _| m.ptt = Some(shell)).ok();
                        s.mixer_window = Some(h);
                    }
                    Err(e) => tracing::warn!("opening the mixer: {e:#}"),
                }
            })
            .ok();
        })
        .detach();
    }
}

impl Shell {
    /// The zoom picked in User settings, for windows of their own (the mixer's).
    pub(crate) fn zoom_pct(&self) -> u32 {
        self.prefs.zoom_pct()
    }
}

impl Render for Shell {
    #[allow(clippy::too_many_lines)] // the window's element tree
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.baby_frame();
        self.clip_frame();
        self.riff_only_on_screen(cx);
        if let Some(said) = self.announcer.take_unsaid() {
            crate::platform::announce(window, &said);
        }
        if let Some(file) = self.bench_log.take() {
            // the first render is the first interactive frame
            if let Err(e) = write_bench_line(&file, self.started) {
                tracing::warn!("bench-log: {e}");
            }
        }
        if self.exit_after_first_frame {
            self.exit_after_first_frame = false;
            cx.defer(|cx| cx.quit());
        }
        if let Some(f) = self.focus.take() {
            let field = match f {
                Focus::Message => self.message.focus_handle(cx),
                Focus::Join if self.name.read(cx).text().is_empty() => self.name.focus_handle(cx),
                Focus::Join => self.address.focus_handle(cx),
                Focus::Code => self.acct.code_focus(cx),
            };
            window.focus(&field, cx);
        }
        self.notify_frame(window, cx);
        self.settle_dialog_focus(window, cx);
        let dark = !matches!(window.appearance(), gpui::WindowAppearance::Light);
        if dark != self.os_dark || self.prefs.theme() == crate::palette::Theme::System {
            self.os_dark = dark;
            crate::palette::apply(self.prefs.theme(), self.prefs.accent_rgb(), dark);
        }
        // zoom: spacing and inherited text sizes follow the rem size
        window.set_rem_size(px(16. * self.prefs.zoom_pct() as f32 / 100.));
        let (title, bar) = match (&self.current, self.entered) {
            (Some(room), true) => {
                let name = self.saved.title(room);
                (format!("{name} - {APP_NAME}"), name)
            }
            _ => (APP_NAME.to_string(), APP_NAME.to_string()),
        };
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        let dialog = self.render_dialog(cx);
        let in_room = screen(&self.room.phase, self.entered) == Screen::Room;
        let page = if in_room && !self.adding {
            self.render_room(window, cx).into_any_element()
        } else {
            self.render_join(cx).into_any_element()
        };
        let body = if in_room {
            div()
                .size_full()
                .flex()
                .child(self.render_rail(cx))
                .child(div().flex_1().min_w(px(0.)).h_full().child(page))
                .into_any_element()
        } else {
            page
        };
        let pill = self.switching.as_ref().map(|to| {
            div()
                .id("switching")
                .role(Role::Status)
                .absolute()
                .top(gpui::rems(40. / 16.))
                .left(gpui::rems(72. / 16.))
                .px_3()
                .py_1()
                .rounded_full()
                .bg(rgb(pal().accent))
                .text_color(rgb(pal().on_accent))
                .child(format!("Connecting to {to}…"))
        });
        let before = window.focused(cx);
        match &mut self.settings_ui {
            Some(ui) => {
                if ui.take_focus(window, cx) {
                    self.settings_back = before;
                }
            }
            None => {
                if let Some(back) = self.settings_back.take() {
                    window.focus(&back, cx);
                }
            }
        }
        let settings = self.settings_ui.is_some().then(|| self.render_settings(cx));
        let confirm = (!self.confirm_in_song())
            .then(|| self.render_confirm(window, cx))
            .flatten();
        let overlays = self.render_overlays(window, cx);
        let viewer = rich::viewer_overlay(&self.compose.rich, window, cx);
        let root = div()
            .size_full()
            .relative()
            .bg(rgb(pal().bg))
            .text_color(rgb(pal().text))
            .text_size(gpui::rems(15. / 16.)) // today's --fs-base
            .on_action(cx.listener(|s, _: &ZoomIn, _, cx| s.zoom(Some(true), cx)))
            .on_action(cx.listener(|s, _: &ZoomOut, _, cx| s.zoom(Some(false), cx)))
            .on_action(cx.listener(|s, _: &ZoomReset, _, cx| s.zoom(None, cx)))
            .on_action(cx.listener(|_, _: &FocusNext, w, cx| w.focus_next(cx)))
            .on_action(cx.listener(|_, _: &FocusPrev, w, cx| w.focus_prev(cx)))
            // any input ends auto idle
            .capture_key_down(cx.listener(|s, e, w, cx| {
                s.people_input();
                let typing = s.typing(w, cx);
                s.ptt_down(e, typing);
            }))
            .capture_key_up(cx.listener(|s, e, _, cx| s.ptt_up(e, cx)))
            .capture_any_mouse_down(cx.listener(|s, _, _, _| s.people_input()))
            .flex()
            .flex_col()
            .child(crate::widgets::title_bar::title_bar(bar, window))
            .child(div().flex_1().min_h(px(0.)).child(body));
        let share = (in_room && !self.adding)
            .then(|| self.render_share_dialogs(window, cx))
            .flatten();
        Self::on_shortcut_actions(root, cx)
            .children(share)
            .children(pill)
            .children(settings)
            .children(self.render_signin_hint(cx))
            .children(self.render_whats_new(cx))
            .child(self.announcer.element())
            .children(dialog)
            .children(overlays)
            .children(self.render_effects(window))
            .children(confirm)
            .children(viewer)
            .children(self.render_notice(cx))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn problem(m: &str, code: Option<ErrorCode>) -> Problem {
        Problem {
            message: m.into(),
            code,
        }
    }

    #[test]
    fn a_retrying_launch_join_stays_on_the_join_screen() {
        let r = Phase::Reconnecting { attempt: 1 };
        assert_eq!(screen(&r, false), Screen::Join, "never accepted: no room view yet");
        assert_eq!(screen(&r, true), Screen::Room, "a real reconnect keeps the room");
        assert_eq!(screen(&Phase::Joined, true), Screen::Room);
        assert_eq!(screen(&Phase::Connecting, false), Screen::Join);
        assert_eq!(screen(&Phase::Idle, true), Screen::Join);
        assert_eq!(retry_text(1), "Could not connect. Trying again in 1 s…");
        assert_eq!(retry_text(4), "Could not connect. Trying again in 8 s…");
        assert_eq!(retry_text(40), "Could not connect. Trying again in 60 s…");
    }

    #[test]
    fn only_a_deleted_room_is_forgotten() {
        assert!(forgets_room(&Phase::Removed(problem("gone", Some(ErrorCode::Deleted)))));
        assert!(!forgets_room(&Phase::Removed(problem("kicked", None))));
        assert!(!forgets_room(&Phase::Failed(problem("x", Some(ErrorCode::Deleted)))));
        assert!(!forgets_room(&Phase::Joined));
    }

    #[test]
    fn an_unreachable_host_gets_its_own_words() {
        let p = problem("Could not reach the room server. Check your internet connection.", None);
        assert_eq!(problem_text("jam", &p), p.message);
        assert_eq!(
            problem_text("100.1.2.3", &p),
            "Could not reach 100.1.2.3. Is the host's app open and Tailscale on?"
        );
        assert_eq!(
            problem_text("100.1.2.3", &problem("Wrong password.", None)),
            "Wrong password."
        );
    }

    #[test]
    fn a_launch_join_retries_and_carries_the_admin_key() {
        let dir = std::env::temp_dir().join(format!("pf-join-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut saved = Saved::load(&dir);
        saved.set_key("ws://s/room/jam", "KEY").unwrap();
        let launch = join_request("ws://s", &saved, "Ann", "Jam", "pw", true);
        assert!(launch.retry);
        assert_eq!(
            (launch.url.0.as_str(), launch.key.as_deref()),
            ("ws://s/room/jam", Some("KEY"))
        );
        assert!(!join_request("ws://s", &saved, "Ann", "other", "", false).retry);
        assert_eq!(join_request("ws://s", &saved, "Ann", "other", "", false).key, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
