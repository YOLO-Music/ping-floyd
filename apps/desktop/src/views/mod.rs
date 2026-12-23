//! The app's screens, each drawing `pf-core`'s view models (ADR-026): the join screen and the room view.
//! The `Shell` owns what the UI shows; it sends `Command`s and never changes room state itself.
mod access;
mod account;
mod also_in;
mod anim;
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
#[cfg(test)]
mod idle_tests;
mod inbox;
mod inviting;
pub mod jam;
mod join;
mod lite;
#[cfg(test)]
mod mixer_tests;
mod overlay;
mod phase;
mod phone;
mod rail;
mod render;
mod room;
mod room_admin;
pub(crate) mod saved;
mod settings;
mod share;
mod shortcuts;
mod songs;
mod space;
mod start;
mod stickers;
mod toast;
mod voice;
mod voice_room;
pub use shortcuts::bind_keys as bind_shortcut_keys;
mod board;
mod composer;
mod effects;
mod events;
mod files;
mod find;
mod ingame;
mod news;
mod notify;
mod own_dialogs;
pub(crate) mod people;
mod player;
mod profile;
mod rich;
mod riff;
mod sounds;
mod time;
mod tray;
mod viewer;

use phase::{Screen, forgets_room, in_voice, join_request, problem_text, retry_text, screen};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    App, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyBinding, ListState,
    ParentElement, Render, Styled, Window, div, prelude::*, px, rgb,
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
    pub events: mpsc::UnboundedReceiver<(Option<pf_core::RoomUrl>, Event)>,
    /// The call's room while another is on screen.
    pub apart: watch::Receiver<Option<pf_core::Apart>>,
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

/// #1448: the Drive sign-in page went to the browser around the test copy's guard.
#[cfg(test)]
#[gpui::test]
fn a_test_copy_opens_no_drive_sign_in(cx: &mut gpui::TestAppContext) {
    let h = harness::shell("drive-signin", false, cx);
    cx.run_until_parked();
    let url = "https://example.test/sign-in".to_owned();
    h.window
        .update(cx, |s, _, cx| s.event(Event::DriveSignIn(url), cx))
        .unwrap();
    assert_eq!(cx.opened_url(), None);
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
#[allow(clippy::struct_excessive_bools)] // one question's flags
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
    /// The jam room's: its words and whether Delete is offered are asked of it at each draw.
    jam: bool,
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
    /// The call's room while another is on screen (#484).
    voice_room: voice_room::VoiceRoom,
    player: player::Player,
    joining: Option<Joining>,
    /// The room we're in, as the user typed it, and its URL.
    current: Option<String>,
    /// The rail icon under the pointer (`usize::MAX`: the +), for its corner and pill.
    rail_over: Option<usize>,
    phone: phone::Phone,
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
    /// Room settings' Add and Edit magic word dialog.
    magic_editor: Option<settings::MagicEditor>,
    /// A line of the app's own at the foot of the open channel (today's `li.notice`), gone with the channel.
    chat_note: Option<gpui::SharedString>,
    /// The open dialog is one today closes on a click outside.
    modal_light: bool,
    /// The open dialog's line under its title; its body says so as it draws.
    modal_sub: Option<gpui::SharedString>,
    /// A title the body changed its mind about.
    modal_title: Option<gpui::SharedString>,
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
    /// The pointer was used last (today's `.by-pointer`): the message box, which nearly always has the focus, then shows
    /// a quiet edge. Typing in it doesn't end that; Tab or a key elsewhere does.
    by_pointer: bool,
    /// The account as the join screen uses it (Sign in with Discord, the launch join).
    acct: join::JoinAccount,
    /// The open channel's rows (welcome, date lines, New, messages) and the list that draws them.
    rows: Rc<Vec<Row>>,
    list: ListState,
    /// The read time when the channel was opened: the New line goes over what came after it.
    new_since: Option<Ms>,
    /// The open channel you marked unread: not read on sight again (`mark_unread`).
    unread_held: Option<String>,
    /// Messages that arrived below the view while scrolled up (the jump pill says them).
    below: usize,
    chat_fx: chat::ChatFx,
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
    /// What just closed, drawn fading out (today's `--t-out`).
    left_menu: crate::widgets::motion::Presence<overlay::OpenMenu>,
    left_settings: crate::widgets::motion::Presence<settings::SettingsUi>,
    left_keys: crate::widgets::motion::Presence<(Option<shortcuts::Switcher>, Option<shortcuts::Shortcuts>)>,
    left_modal: crate::widgets::motion::Presence<overlay::Modal>,
    left_confirm: crate::widgets::motion::Presence<rail::Asked>,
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
    inviting: inviting::InviteUi,
    /// "+" in the rail: the join card over the room we are in.
    /// The room we are leaving for, while it connects (the room view's "Connecting to …" pill).
    switching: Option<String>,
    /// A line that is not a problem, for the join screen and Settings (a room shows `notice`).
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
    fn set_room(&mut self, v: RoomVm, cx: &mut Context<Self>) {
        if self.other_room(v.room.as_ref()) {
            return;
        }
        self.apart_sync(cx);
        if self.call_apart() && matches!(v.phase, Phase::Failed(_) | Phase::Removed(_)) {
            return self.lost_view(&v, cx);
        }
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
                self.jam_rainbows(cx);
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
            self.jam_rainbows(cx);
            // put out of the room: its settings page and its last news don't stay over the join screen
            if self.entered {
                self.close_settings(cx);
                self.notice = None;
            }
            self.entered = false;
            self.focus = Some(Focus::Join);
            self.switching = None;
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

    /// This room's party messages, to the song chat (message numbers are only unique within a room).
    fn jam_rainbows(&mut self, cx: &mut Context<Self>) {
        let ids = self.notify_ui.fx.rainbows(self.current.as_deref());
        self.jam.update(cx, |j, cx| j.set_rainbows(ids, cx));
    }

    fn set_chat(&mut self, v: &ChatVm, cx: &mut Context<Self>) {
        if self.other_room(v.room.as_ref()) {
            return;
        }
        // shortcut: one clone of the chat per change (O(history)); share it once the Store publishes Arcs.
        let moved = self.follow_renames(v);
        let was = self.chat.channels.get(self.channel).map(|c| {
            let to = moved.iter().find(|(from, _)| *from == c.name);
            to.map_or(&c.name, |(_, to)| to).clone()
        });
        // read elsewhere since it was marked unread: the hold is over
        if let Some(held) = &self.unread_held {
            let unread = |c: &ChatVm| c.channels.iter().any(|c| c.name == *held && c.unread > 0);
            if unread(&self.chat) && !unread(v) {
                self.unread_held = None;
            }
        }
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
        self.relayout(true, cx);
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
            match self.quit_question(cx) {
                Some(q) => self.ask(q, "Restart", Self::restart_into_update, cx),
                None => self.restart_into_update(cx),
            }
        } else {
            self.updater.check();
        }
    }

    fn restart_into_update(&mut self, _: &mut Context<Self>) {
        // the restart exits at once, with no quit hook: hang up first, so friends don't hold our tile
        let voice = self.me_in_voice();
        if voice.is_some() {
            self.send_command(pf_core::Command::SetVoice(None));
            std::thread::sleep(std::time::Duration::from_millis(80)); // the core's thread sends it
        }
        self.updater.restart_to_update();
        // still here, so the installer didn't start: back into the call (not from another room: its connection went)
        if voice.is_some() && !self.call_apart() {
            self.send_command(pf_core::Command::SetVoice(voice));
        }
    }

    fn set_people(&mut self, v: PeopleVm, cx: &mut Context<Self>) {
        if self.other_room(v.room.as_ref()) {
            return;
        }
        self.apart_sync(cx);
        self.keep_my_name(&v, cx);
        if !self.call_apart() {
            let was = self.people.clone();
            self.voice_rosters(&was, &v);
        }
        self.people = Rc::new(v);
        self.tell_mic_problem(cx);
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
            Event::DriveSignIn(url) => crate::platform::open_url(&url, cx),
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
                    // today's chip shows the number: 20 to 300
                    self.voice_ui.feed.click = g.map(|g| g.bpm.round() as u32);
                }
                self.jam.update(cx, |j, cx| j.event(e, cx));
            }
            Event::Sound { from, url, .. } => {
                let on = self.notify_ui.core.switch(pf_core::notify::Switch::BoardSound);
                if player::board_sound_plays(self.room.me.as_ref(), &from, on) {
                    self.board_play(url, cx);
                }
            }
            // our account joined voice on another device (today's words)
            Event::Moved => {
                let moved = "You joined voice on another device, so you left voice here.";
                self.announcer.say(moved);
                self.notice = Some(moved.into());
                cx.notify();
            }
            // an invite: `room_event` has it, with its room
            Event::InviteLink(_) | Event::InviteRefused(_) | Event::InviteAnswer { .. } | Event::Invited { .. } => {}
            Event::Effects(e) => {
                // the message keeps its rainbow, window hidden or not
                for msg in e.iter().filter_map(pf_core::chat::beth::Effect::party_message) {
                    self.notify_ui.fx.rainbow(self.current.as_deref(), msg.clone());
                }
                self.jam_rainbows(cx);
                if !self.notify_ui.hidden {
                    let sounds = self.notify_ui.fx.play(&e);
                    self.fx_sounds(&sounds, cx);
                }
            }
            Event::Babytalk(on) => {
                // hidden: no fanfare, but a screen reader still hears it
                if !self.notify_ui.hidden {
                    let sound = self.notify_ui.fx.baby(on);
                    self.fx_sounds(&[sound], cx);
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
        // a riff is for the room on screen, so a running one ends here whatever asked for the join
        self.riff_stop(cx);
        self.notice = None;
        self.info = None;
        let mut req = join_request(&self.server, &self.saved, name, address, password, retry);
        req.inv = self.invite_code(address);
        let back = self.leaving_view(&req.url, cx);
        // from inside a room the app stays up with a "Connecting to …" pill (never the join card)
        let switching = self.entered;
        self.switching = switching.then(|| address.to_string());
        self.entered = switching;
        self.joining = Some(Joining {
            address: address.to_string(),
            password: password.to_string(),
            name: name.to_string(),
        });
        self.current_url = Some(req.url.0.clone());
        self.send_command(Command::Join(Box::new(req)));
        if back {
            self.show_apart(address, cx);
        }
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
        match self.run_slash(&text, Some(&channel), cx) {
            inviting::Slashed::Message => {}
            inviting::Slashed::Done => return self.clear_box(&text, cx),
            inviting::Slashed::Refused => return,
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
            text: pf_core::chat::slash::literal(&text).to_owned(),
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
        let over = me.clone();
        let over = move |w: &mut gpui::Window, cx: &mut gpui::App| {
            over.upgrade().map_or_else(Vec::new, |s| {
                s.update(cx, |s, cx| {
                    let ask = s.confirm_in_song().then(|| s.render_confirm(w, cx)).flatten();
                    ask.into_iter().chain(s.render_notice(cx)).collect()
                })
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
        let opening = jam::popout::open(jam, closed, over, cx);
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
        self.phone.went();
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
