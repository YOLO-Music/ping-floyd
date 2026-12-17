//! The app's screens, each drawing `pf-core`'s view models (ADR-026): the join screen and the room view.
//! The `Shell` owns what the UI shows; it sends `Command`s and never changes room state itself.
pub mod call_model;
pub mod call_view;
mod join;
mod room;
mod share;
mod shortcuts;
pub use shortcuts::bind_keys as bind_shortcut_keys;

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    App, Context, Entity, Focusable, InteractiveElement, IntoElement, KeyBinding, ParentElement, Render, Role,
    SharedString, StatefulInteractiveElement, Styled, UniformListScrollHandle, Window, div, prelude::*, px, rgb,
};
use pf_core::{ChatVm, Command, Delivery, Event, JoinRequest, PeopleVm, Phase, Problem, RoomVm};
use pf_proto::ErrorCode;
use tokio::sync::{mpsc, watch};

use crate::mixer::{MixerWindow, MixerWiring};
use crate::rooms::{Saved, address_error, is_room, room_url};
use crate::update::{UpdateState, Updater};
use crate::widgets::TextInput;
use crate::write_bench_line;

use crate::theme::{ACCENT, BG, ERROR, ON_ACCENT, PANEL, TEXT};

/// What start-up hands the shell.
pub struct Wiring {
    /// Commands to the `Store`.
    pub commands: mpsc::UnboundedSender<Command>,
    /// The latest view models.
    pub room: watch::Receiver<RoomVm>,
    /// The latest chat.
    pub chat: watch::Receiver<ChatVm>,
    /// The latest roster.
    pub people: watch::Receiver<PeopleVm>,
    /// One-off things (toasts).
    pub events: mpsc::UnboundedReceiver<Event>,
    /// The mixer's task and the app's engine.
    pub mixer: MixerWiring,
    /// Screen share and camera.
    pub share: pf_core::ShareCore,
    /// Their previews.
    pub previews: crate::capture::Previews,
    /// The update flow (the Velopack one, or the fake).
    pub updater: Box<dyn Updater>,
    /// The room server's address (`wss://…`, or a local `ws://` for tests).
    pub server: String,
    /// The settings folder.
    pub settings: PathBuf,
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
        Phase::Joined | Phase::Reconnecting { .. } if entered => Screen::Room,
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

/// The index of the message whose key is `key` (the highlighted row follows the message, not its place).
fn index_of_key(keys: &[String], key: Option<&String>) -> Option<usize> {
    let key = key?;
    keys.iter().position(|k| k == key)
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

/// One channel as the room view draws it, built from the chat view model without keeping a copy of it.
struct ChannelView {
    name: String,
    topic: String,
    labels: Rc<Vec<SharedString>>,
    keys: Vec<String>,
    failed: Vec<bool>,
    unread: u32,
}

fn label_of(m: &pf_core::MessageVm) -> SharedString {
    let tail = match m.delivery {
        Delivery::Sent if m.edited => " (edited)",
        Delivery::Sent => "",
        Delivery::Pending => " (sending…)",
        Delivery::Failed => " (Not sent)",
    };
    format!("{}: {}{tail}", m.name, m.text).into()
}

/// Which field gets the keyboard next time the window draws.
#[derive(Debug, Clone, Copy)]
enum Focus {
    Join,
    Message,
}

#[allow(missing_docs)] // the macro writes the types
mod keys {
    gpui::actions!(shell, [FocusNext, FocusPrev]);
}
use keys::{FocusNext, FocusPrev};

/// Binds Tab and Shift-Tab to the focus order (GPUI never moves focus on Tab by itself).
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", FocusNext, None),
        KeyBinding::new("shift-tab", FocusPrev, None),
    ]);
}

/// A labelled button a screen reader can find and press.
fn button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    crate::widgets::a11y::focus_ring(
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .focusable()
            .tab_stop(true)
            .px_3()
            .py_1()
            .bg(rgb(ACCENT))
            .text_color(rgb(ON_ACCENT)),
    )
    .child(label)
}

/// The window's one view.
pub struct Shell {
    commands: mpsc::UnboundedSender<Command>,
    server: String,
    saved: Saved,
    room: RoomVm,
    chat: Vec<ChannelView>,
    people: PeopleVm,
    share: share::ShareView,
    voice_ui: call_view::VoiceUi,
    joining: Option<Joining>,
    /// The room we're in, as the user typed it, and its URL.
    current: Option<String>,
    current_url: Option<String>,
    /// Set once the room accepted this join: until then a retrying launch join stays on the join screen.
    entered: bool,
    notice: Option<String>,
    /// The update, drawn by every screen through `update_box`.
    update: UpdateState,
    updater: Box<dyn Updater>,
    form_error: Option<String>,
    channel: usize,
    selected_key: Option<String>,
    /// The row highlighted in Your rooms (the arrow keys move it; Enter or a click joins).
    saved_row: Option<usize>,
    scroll: UniformListScrollHandle,
    name: Entity<TextInput>,
    address: Entity<TextInput>,
    password: Entity<TextInput>,
    message: Entity<TextInput>,
    focus: Option<Focus>,
    started: Instant,
    bench_log: Option<PathBuf>,
    keys: crate::keys::Keys,
    settings: PathBuf,
    switcher: Option<shortcuts::Switcher>,
    shortcuts: Option<shortcuts::Shortcuts>,
    dialog: crate::widgets::a11y::FocusRule,
    announcer: crate::widgets::a11y::Announcer,
    exit_after_first_frame: bool,
    mixer: MixerWiring,
    /// The mixer's own window while it's open.
    mixer_window: Option<gpui::WindowHandle<MixerWindow>>,
}

impl Shell {
    /// Builds the shell, starts watching the view models, and opens the last named room when there is one.
    #[allow(clippy::too_many_lines)] // wiring: one watcher task per view model
    pub fn new(w: Wiring, cx: &mut Context<Self>) -> Self {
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
        let (t1, t2, t3) = (this.clone(), this.clone(), this.clone());
        let name =
            cx.new(|cx| TextInput::new("Your name", "what friends see", cx).on_submit(submit(t1, Self::join_typed)));
        let address = cx.new(|cx| {
            TextInput::new("Room", "your room name, or a host's IP address", cx).on_submit(submit(t2, Self::join_typed))
        });
        let password = cx.new(|cx| {
            TextInput::new("Room password", "a new room: pick one", cx)
                .secret()
                .on_submit(submit(t3, Self::join_typed))
        });
        let message = cx.new(|cx| TextInput::new("Message", "Message", cx).on_submit(submit(this, Self::send_typed)));
        let saved = Saved::load(&w.settings);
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
        cx.spawn(async move |this, cx| {
            while let Some(e) = events.recv().await {
                if this.update(cx, |s, cx| s.event(e, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        let share = share::ShareView::start(w.share, w.previews, cx);
        let mut shell = Self {
            commands: w.commands,
            server: w.server,
            saved,
            room: RoomVm::default(),
            chat: Vec::new(),
            people: PeopleVm::default(),
            share,
            voice_ui: call_view::VoiceUi::default(),
            joining: None,
            current: None,
            current_url: None,
            entered: false,
            notice: None,
            update: UpdateState::default(),
            updater: w.updater,
            form_error: None,
            channel: 0,
            selected_key: None,
            saved_row: None,
            scroll: UniformListScrollHandle::new(),
            name,
            address,
            password,
            message,
            focus: Some(Focus::Join),
            started: w.started,
            bench_log: w.bench_log,
            keys: crate::keys::Keys::load(&w.settings),
            settings: w.settings.clone(),
            switcher: None,
            shortcuts: None,
            dialog: crate::widgets::a11y::FocusRule::new(cx),
            announcer: crate::widgets::a11y::Announcer::default(),
            exit_after_first_frame: w.exit_after_first_frame,
            mixer: w.mixer,
            mixer_window: None,
        };
        // launch opens the last named room (owner: no login page every time), filling the form so a failure shows
        // its error over the room and password, and retries like a reconnect (boot.js)
        if let Some(r) = shell.saved.launch().cloned() {
            shell.address.update(cx, |t, cx| t.set_text(&r.address, cx));
            shell.password.update(cx, |t, cx| t.set_text(&r.password, cx));
            let name = shell.saved.name.clone();
            shell.join(&name, &r.address, &r.password, true, cx);
        }
        shell
    }

    fn set_room(&mut self, v: RoomVm, cx: &mut Context<Self>) {
        if v.phase == Phase::Joined {
            if !self.entered {
                self.focus = Some(Focus::Message);
            }
            self.entered = true;
            if let Some(j) = self.joining.take() {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64);
                if let Err(e) = self.saved.remember(&j.address, &j.password, &j.name, now) {
                    tracing::warn!("saving the room: {e}");
                }
                self.current = Some(j.address);
            }
        }
        if forgets_room(&v.phase)
            && let Some(a) = self
                .current
                .clone()
                .or_else(|| self.joining.as_ref().map(|j| j.address.clone()))
            && let Err(e) = self.saved.forget(&a)
        {
            tracing::warn!("forgetting the deleted room: {e}");
        }
        if matches!(v.phase, Phase::Idle | Phase::Failed(_) | Phase::Removed(_)) {
            self.left_voice();
            self.joining = None;
            self.current = None;
            self.entered = false;
            self.focus = Some(Focus::Join);
        }
        self.room = v;
        cx.notify();
    }

    fn set_chat(&mut self, v: &ChatVm, cx: &mut Context<Self>) {
        // shortcut: every channel's labels are rebuilt per change (O(history)); only the clone of the ChatVm is gone.
        self.chat = v
            .channels
            .iter()
            .map(|c| ChannelView {
                name: c.name.clone(),
                topic: c.topic.clone(),
                labels: Rc::new(c.messages.iter().map(label_of).collect()),
                keys: c.messages.iter().map(|m| m.key.clone()).collect(),
                failed: c.messages.iter().map(|m| m.delivery == Delivery::Failed).collect(),
                unread: c.unread,
            })
            .collect();
        if self.channel >= self.chat.len() {
            self.channel = 0;
        }
        // shortcut: always jump to the newest message; keep the place when scrolled back once history paging lands.
        if let Some(n) = self.chat.get(self.channel).map(|c| c.keys.len()).filter(|n| *n > 0) {
            self.scroll.scroll_to_item(n - 1, gpui::ScrollStrategy::Bottom);
        }
        cx.notify();
    }

    fn set_update(&mut self, s: UpdateState, cx: &mut Context<Self>) {
        self.update = s;
        cx.notify();
    }

    /// The update box's button: Restart when ready, else check.
    fn press_update(&self) {
        if matches!(self.update, UpdateState::Ready { .. }) {
            self.updater.restart_to_update();
        } else {
            self.updater.check();
        }
    }

    fn set_people(&mut self, v: PeopleVm, cx: &mut Context<Self>) {
        if in_voice(&self.people) && !in_voice(&v) {
            self.left_voice();
        }
        self.people = v;
        cx.notify();
    }

    fn event(&mut self, e: Event, cx: &mut Context<Self>) {
        match e {
            Event::Notice(s) => {
                self.announcer.say(&s);
                self.notice = Some(s);
            }
            Event::SessionReset => self.notice = Some("Reconnected to a new session.".into()),
            // the room made us admin: keep its key and send it with every join (today's `adminKey:<url>`)
            Event::Key(k) => {
                if let Some(url) = &self.current_url
                    && let Err(e) = self.saved.set_key(url, &k)
                {
                    tracing::warn!("keeping the admin key: {e}");
                }
            }
            // shortcut: the jam room has no view yet, its events are dropped; PR B (#958) shows them
            Event::Moved | Event::Jam(_) => {}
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
        self.notice = None;
        self.entered = false;
        let req = join_request(&self.server, &self.saved, name, address, password, retry);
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
        cx.notify();
    }

    fn send_typed(&mut self, cx: &mut Context<Self>) {
        let text = self.message.read(cx).text().trim().to_string();
        let Some(channel) = self.chat.get(self.channel).map(|c| c.name.clone()) else {
            return;
        };
        if text.is_empty() {
            return;
        }
        if self.room.phase != Phase::Joined {
            // the text stays in the box (chat-send.ts)
            self.notice =
                Some("Reconnecting to the room… Your message stays in the box: send it once it's back.".into());
            cx.notify();
            return;
        }
        self.notice = None;
        self.send_command(Command::SendChat {
            channel,
            text,
            reply: None,
        });
        self.message.update(cx, |t, cx| t.set_text("", cx));
        cx.notify();
    }

    /// The Mixer button: opens the mixer in its own window, or closes it when it's open (parity, 0.5.6).
    fn toggle_mixer(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.mixer_window.take()
            && h.update(cx, |_, window, _| window.remove_window()).is_ok()
        {
            return;
        }
        let opening = crate::mixer::open(self.mixer.clone(), cx);
        cx.spawn(async move |this, cx| match opening.await {
            Ok(h) => {
                this.update(cx, |s, _| s.mixer_window = Some(h)).ok();
            }
            Err(e) => tracing::warn!("opening the mixer: {e:#}"),
        })
        .detach();
    }

    /// The highlighted message's row in the open channel.
    fn selected(&self) -> Option<usize> {
        index_of_key(&self.chat.get(self.channel)?.keys, self.selected_key.as_ref())
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                Focus::Message => &self.message,
                Focus::Join if self.name.read(cx).text().is_empty() => &self.name,
                Focus::Join => &self.address,
            };
            window.focus(&field.focus_handle(cx), cx);
        }
        self.settle_dialog_focus(window, cx);
        let dialog = self.render_dialog(cx);
        let body = match screen(&self.room.phase, self.entered) {
            Screen::Room => self.render_room(cx).into_any_element(),
            Screen::Join => self.render_join(cx).into_any_element(),
        };
        let root = div()
            .size_full()
            .relative()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .text_size(px(14.))
            .on_action(cx.listener(|_, _: &FocusNext, w, cx| w.focus_next(cx)))
            .on_action(cx.listener(|_, _: &FocusPrev, w, cx| w.focus_prev(cx)))
            .child(body);
        Self::on_shortcut_actions(root, cx)
            .child(self.announcer.element())
            .children(dialog)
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

    #[test]
    fn the_selection_follows_the_message_not_the_row() {
        let keys: Vec<String> = ["a", "b", "c"].map(String::from).into();
        assert_eq!(index_of_key(&keys, Some(&"b".to_string())), Some(1));
        let after_older_history: Vec<String> = ["x", "a", "b", "c"].map(String::from).into();
        assert_eq!(index_of_key(&after_older_history, Some(&"b".to_string())), Some(2));
        assert_eq!(index_of_key(&keys, Some(&"gone".to_string())), None);
        assert_eq!(index_of_key(&keys, None), None);
    }
}
