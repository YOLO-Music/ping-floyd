//! The app's screens, each drawing `pf-core`'s view models (ADR-026): the join screen and the room view.
//! The `Shell` owns what the UI shows; it sends `Command`s and never changes room state itself.
mod join;
mod room;
mod voice;

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    App, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, UniformListScrollHandle, Window, div, prelude::*, px, rgb,
};
use pf_core::{ChatVm, Command, Delivery, Event, JoinRequest, PeopleVm, Phase, RoomVm};
use tokio::sync::{mpsc, watch};

use crate::rooms::{Saved, room_url};
use crate::update::{UpdateState, Updater};
use crate::widgets::TextInput;
use crate::write_bench_line;

const TEXT: u32 = 0x00cd_d6f4;
const PANEL: u32 = 0x0031_3244;
const ERROR: u32 = 0x00f3_8ba8;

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
    /// The calls' own state (who is talking); `None` when the audio engine didn't start.
    pub call: Option<crate::call::CallView>,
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

/// The window's one view.
pub struct Shell {
    commands: mpsc::UnboundedSender<Command>,
    server: String,
    saved: Saved,
    room: RoomVm,
    chat: ChatVm,
    people: PeopleVm,
    /// Who is talking now, from the calls.
    speaking: std::collections::BTreeSet<pf_proto::MemberId>,
    /// Message labels per channel, built when the chat changes, not per frame.
    labels: Vec<Rc<Vec<SharedString>>>,
    joining: Option<Joining>,
    /// The room we're in, as the user typed it.
    current: Option<String>,
    notice: Option<String>,
    /// The update, drawn by every screen through `update_box`.
    update: UpdateState,
    updater: Box<dyn Updater>,
    form_error: Option<String>,
    channel: usize,
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
    name: Entity<TextInput>,
    address: Entity<TextInput>,
    password: Entity<TextInput>,
    message: Entity<TextInput>,
    started: Instant,
    bench_log: Option<PathBuf>,
    exit_after_first_frame: bool,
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

/// A labelled button a screen reader can find and press.
fn button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .focusable()
        .tab_stop(true)
        .px_3()
        .py_1()
        .bg(rgb(0x0089_b4fa))
        .text_color(rgb(0x001e_1e2e))
        .child(label)
}

impl Shell {
    /// Builds the shell, starts watching the view models, and joins the last room when there is one.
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
                let v = chat.borrow_and_update().clone();
                if this.update(cx, |s, cx| s.set_chat(v, cx)).is_err() {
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
        if let Some(mut speaking) = w.call.map(|c| c.speaking) {
            cx.spawn(async move |this, cx| {
                while speaking.changed().await.is_ok() {
                    let v = speaking.borrow_and_update().clone();
                    if this.update(cx, |s, cx| s.set_speaking(v, cx)).is_err() {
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

        let mut shell = Self {
            commands: w.commands,
            server: w.server,
            saved,
            room: RoomVm::default(),
            chat: ChatVm::default(),
            people: PeopleVm::default(),
            speaking: std::collections::BTreeSet::new(),
            labels: Vec::new(),
            joining: None,
            current: None,
            notice: None,
            update: UpdateState::default(),
            updater: w.updater,
            form_error: None,
            channel: 0,
            selected: None,
            scroll: UniformListScrollHandle::new(),
            name,
            address,
            password,
            message,
            started: w.started,
            bench_log: w.bench_log,
            exit_after_first_frame: w.exit_after_first_frame,
        };
        // launch opens the last room (owner: no login page every time)
        if let Some(r) = shell.saved.rooms.first().cloned()
            && !shell.saved.name.is_empty()
        {
            let name = shell.saved.name.clone();
            shell.join(&name, &r.address, &r.password, cx);
        }
        shell
    }

    fn set_room(&mut self, v: RoomVm, cx: &mut Context<Self>) {
        if v.phase == Phase::Joined
            && let Some(j) = self.joining.take()
        {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64);
            if let Err(e) = self.saved.remember(&j.address, &j.password, &j.name, now) {
                tracing::warn!("saving the room: {e}");
            }
            self.current = Some(j.address);
        }
        if matches!(v.phase, Phase::Idle | Phase::Failed(_) | Phase::Removed(_)) {
            self.joining = None;
            self.current = None;
        }
        self.room = v;
        cx.notify();
    }

    fn set_chat(&mut self, v: ChatVm, cx: &mut Context<Self>) {
        self.labels = v
            .channels
            .iter()
            .map(|c| Rc::new(c.messages.iter().map(label_of).collect()))
            .collect();
        if self.channel >= v.channels.len() {
            self.channel = 0;
        }
        // shortcut: always jump to the newest message; keep the place when scrolled back once history paging lands.
        if let Some(n) = self.labels.get(self.channel).map(|l| l.len()).filter(|n| *n > 0) {
            self.scroll.scroll_to_item(n - 1, gpui::ScrollStrategy::Bottom);
        }
        self.chat = v;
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
        self.people = v;
        cx.notify();
    }

    fn event(&mut self, e: Event, cx: &mut Context<Self>) {
        match e {
            Event::Notice(s) => self.notice = Some(s),
            Event::SessionReset => self.notice = Some("Reconnected to a new session.".into()),
            // shortcut: the admin key isn't kept yet (a follow-up: adminKey:<url> per room).
            Event::Key(_) | Event::Moved => {}
        }
        cx.notify();
    }

    fn send_command(&self, c: Command) {
        // the Store ends only when we drop this sender, so a failed send means the app is closing
        let _ = self.commands.send(c);
    }

    fn join(&mut self, name: &str, address: &str, password: &str, cx: &mut Context<Self>) {
        let (name, address) = (name.trim(), address.trim());
        if name.is_empty() || address.is_empty() {
            self.form_error = Some("Enter your name and a room.".into());
            cx.notify();
            return;
        }
        self.form_error = None;
        self.notice = None;
        self.joining = Some(Joining {
            address: address.to_string(),
            password: password.to_string(),
            name: name.to_string(),
        });
        self.send_command(Command::Join(Box::new(JoinRequest {
            url: room_url(&self.server, address),
            name: name.to_string(),
            password: password.to_string(),
            ..JoinRequest::default()
        })));
        cx.notify();
    }

    fn join_typed(&mut self, cx: &mut Context<Self>) {
        let (n, a, p) = (
            self.name.read(cx).text().to_string(),
            self.address.read(cx).text().to_string(),
            self.password.read(cx).text().to_string(),
        );
        self.join(&n, &a, &p, cx);
    }

    fn send_typed(&mut self, cx: &mut Context<Self>) {
        let text = self.message.read(cx).text().trim().to_string();
        let Some(channel) = self.chat.channels.get(self.channel).map(|c| c.name.clone()) else {
            return;
        };
        if text.is_empty() || self.room.phase != Phase::Joined {
            return; // the box waits for the room (as online() does today)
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
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let body = match self.room.phase {
            Phase::Joined | Phase::Reconnecting { .. } => self.render_room(cx).into_any_element(),
            _ => self.render_join(cx).into_any_element(),
        };
        div()
            .size_full()
            .bg(rgb(0x001e_1e2e))
            .text_color(rgb(TEXT))
            .text_size(px(14.))
            .child(body)
    }
}
