//! Notifications in the window (unread.ts, rooms-live.ts today): pf-core's `Notifier` fed every chat, the window title's
//! unread count, the taskbar flash / Dock bounce, desktop notifications whose click opens the chat, and every other saved
//! room kept live through a lite join (up to 9) so its rail pill, count and alerts are live too.
use std::collections::BTreeMap;

use gpui::{AnyWindowHandle, AsyncApp, Context, Subscription, WeakEntity, Window};
use pf_core::{
    ChatVm, Command, JoinRequest, NoIdentity, Notifier, NotifyCommand, Phase, Target, Toast, TokioClock, View,
    WsSocket, title_of,
};
use tokio::sync::{mpsc, watch};

use super::Shell;
use crate::APP_NAME;
use crate::notify_os::{NoSound, SoundOut, Toaster};
use crate::notify_store::NotifyStore;
use crate::rooms::{room_id, room_url};

/// Every other saved room, at most (rooms-live.ts `LIVE_MAX`).
const LIVE_MAX: usize = 9;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// What the shell keeps for notifications.
pub struct Notify {
    pub core: Notifier<NotifyStore>,
    store: NotifyStore,
    toaster: Toaster,
    sound: Box<dyn SoundOut>,
    /// `--mute-audio`: nothing ever plays.
    mute_audio: bool,
    runtime: tokio::runtime::Handle,
    window: Option<AnyWindowHandle>,
    activation: Option<Subscription>,
    title: String,
    view: View,
    /// A channel marked unread while open stays unread until you leave it (`kept`).
    kept: Option<String>,
    /// Lite sessions by room URL: dropping the sender ends that room's `Store`.
    live: BTreeMap<String, mpsc::UnboundedSender<Command>>,
    /// Rooms that refused a lite join (a changed password, a ban, the name taken): not again until a relaunch.
    refused: Vec<String>,
}

impl Notify {
    pub fn new(
        store: NotifyStore,
        runtime: tokio::runtime::Handle,
        mute_audio: bool,
        clicks: mpsc::UnboundedSender<Toast>,
    ) -> Self {
        Self {
            core: Notifier::new(store.clone()),
            store,
            toaster: Toaster::new(clicks),
            sound: Box::new(NoSound),
            mute_audio,
            runtime,
            window: None,
            activation: None,
            title: APP_NAME.into(),
            view: View::default(),
            kept: None,
            live: BTreeMap::new(),
            refused: Vec::new(),
        }
    }

    /// Mark unread keeps this channel unread while it stays open.
    #[allow(dead_code)] // the chat view's Mark unread calls it
    pub fn keep_unread(&mut self, channel: &str) {
        self.kept = Some(channel.to_owned());
    }
}

/// Starts the watchers: the room's chat (a clone of the shell's receiver) and notification clicks.
pub(super) fn start(
    this: WeakEntity<Shell>,
    mut chat: watch::Receiver<ChatVm>,
    mut clicks: mpsc::UnboundedReceiver<Toast>,
    cx: &mut Context<Shell>,
) {
    let t = this.clone();
    cx.spawn(async move |_, cx| {
        while chat.changed().await.is_ok() {
            let Ok(w) = t.update(cx, |s, cx| s.notify_chat(None, &chat.borrow_and_update(), cx)) else {
                break;
            };
            to_window(&w, cx);
        }
    })
    .detach();
    cx.spawn(async move |_, cx| {
        while let Some(toast) = clicks.recv().await {
            let Ok(handle) = this.update(cx, |s, cx| s.toast_clicked(&toast, cx)) else {
                break;
            };
            if let Some(h) = handle {
                drop(h.update(cx, |_, w, _| w.activate_window()));
            }
        }
    })
    .detach();
}

/// The title and flash to put on the window (outside the shell's update, so a minimized window gets them too).
struct ToWindow {
    handle: Option<AnyWindowHandle>,
    title: Option<String>,
    attention: bool,
}

fn to_window(w: &ToWindow, cx: &mut AsyncApp) {
    let Some(h) = w.handle else { return };
    drop(h.update(cx, |_, win, _| {
        if let Some(t) = &w.title {
            win.set_window_title(t);
        }
        if w.attention {
            win.request_attention();
        }
    }));
}

impl Shell {
    /// The first frame's hook: the window's handle and its focus changes.
    pub(super) fn notify_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.notify.activation.is_none() {
            self.notify.window = Some(window.window_handle());
            self.notify.activation = Some(cx.observe_window_activation(window, |s, w, cx| {
                s.notify_look(!w.is_window_active(), cx);
            }));
            self.notify_look(!window.is_window_active(), cx);
        }
        let room = self.current_url.clone().filter(|_| self.entered);
        let channel = self.chat.get(self.channel).map(|c| c.name.clone());
        if room != self.notify.view.room || channel != self.notify.view.channel {
            self.notify_look(self.notify.view.away, cx);
            self.live_sync(cx);
        }
    }

    /// Where the user looks changed (focus, the open channel): reading clears unread only in a focused window.
    pub(super) fn notify_look(&mut self, away: bool, cx: &mut Context<Self>) {
        let channel = self.chat.get(self.channel).map(|c| c.name.clone());
        if self.notify.kept.is_some() && self.notify.kept != channel {
            self.notify.kept = None;
        }
        let view = View {
            away,
            room: self.current_url.clone().filter(|_| self.entered),
            channel,
            dm: None, // shortcut: no DM view yet; set it when the chat view opens one
        };
        if view != self.notify.view {
            self.notify.view = view.clone();
            self.notify.core.apply(NotifyCommand::View(view), now_ms());
        }
        self.read_on_screen();
        let w = self.paint_title();
        cx.spawn(async move |_, cx| to_window(&w, cx)).detach();
    }

    /// The open channel counts as read while it's on screen in a focused window (`chatShown`).
    fn read_on_screen(&self) {
        let v = &self.notify.view;
        if v.away || v.room.is_none() || self.notify.kept.is_some() {
            return;
        }
        let Some(c) = v.channel.as_ref() else { return };
        let unread = v.room.as_ref().is_some_and(|u| {
            self.notify
                .core
                .vm(now_ms())
                .rooms
                .get(u)
                .and_then(|r| r.channels.get(c))
                .is_some_and(|ch| ch.unread > 0)
        });
        if unread {
            self.send_command(Command::MarkRead { channel: c.clone() });
        }
    }

    fn paint_title(&mut self) -> ToWindow {
        let t = title_of(self.notify.core.vm(now_ms()).title_count, APP_NAME);
        let changed = t != self.notify.title;
        self.notify.title.clone_from(&t);
        ToWindow {
            handle: self.notify.window,
            title: changed.then_some(t),
            attention: false,
        }
    }

    /// A chat to take in: the room on screen's (`url` None) or a live room's.
    fn notify_chat(&mut self, url: Option<&str>, chat: &ChatVm, cx: &mut Context<Self>) -> ToWindow {
        let (url, label) = match url {
            Some(u) => (u.to_owned(), self.live_label(u)),
            None if self.entered => (
                self.current_url.clone().unwrap_or_default(),
                self.current.clone().unwrap_or_default(),
            ),
            None => return self.paint_title(),
        };
        let a = self.notify.core.feed(&url, &label, chat, now_ms());
        if a.sound && !self.notify.mute_audio {
            let kind = self.notify.core.vm(now_ms()).sound_kind;
            self.notify.sound.play(kind);
        }
        for t in &a.toasts {
            self.notify.toaster.show(t);
        }
        self.read_on_screen();
        let mut w = self.paint_title();
        w.attention = a.attention;
        cx.notify();
        w
    }

    /// A notification was clicked: open its chat (switching rooms if it's another), then the window comes forward.
    fn toast_clicked(&mut self, t: &Toast, cx: &mut Context<Self>) -> Option<AnyWindowHandle> {
        if self.current_url.as_deref() == Some(t.room.as_str()) {
            if let Target::Channel(c) = &t.target
                && let Some(i) = self.chat.iter().position(|x| &x.name == c)
            {
                self.channel = i;
                self.selected_key = None;
            }
        } else if let Some(r) = self
            .saved
            .rooms
            .iter()
            .find(|r| room_url(&self.server, &r.address).0 == t.room)
            .cloned()
        {
            let name = self.saved.name.clone();
            self.join(&name, &r.address, &r.password, false, cx);
        }
        cx.notify();
        self.notify.window
    }

    fn live_label(&self, url: &str) -> String {
        self.saved
            .rooms
            .iter()
            .find(|r| room_url(&self.server, &r.address).0 == url)
            .map_or_else(|| url.to_owned(), |r| r.address.clone())
    }

    /// Every saved room but the one on screen live (at most 9); the rest (forgotten, now on screen, left) closed.
    pub(super) fn live_sync(&mut self, cx: &mut Context<Self>) {
        let here = self.current.as_deref().filter(|_| self.entered).map(room_id);
        let want: Vec<(String, String, String)> = match here {
            Some(here) => self
                .saved
                .rooms
                .iter()
                .filter(|r| room_id(&r.address) != here)
                .map(|r| {
                    (
                        room_url(&self.server, &r.address).0,
                        r.address.clone(),
                        r.password.clone(),
                    )
                })
                .filter(|(u, ..)| !self.notify.refused.contains(u))
                .take(LIVE_MAX)
                .collect(),
            None => Vec::new(),
        };
        let gone: Vec<String> = self
            .notify
            .live
            .keys()
            .filter(|u| !want.iter().any(|(w, ..)| w == *u))
            .cloned()
            .collect();
        for u in gone {
            self.notify.live.remove(&u);
            if self.current_url.as_deref() != Some(u.as_str()) {
                self.notify.core.apply(NotifyCommand::Forget { url: u }, now_ms());
            }
        }
        for (url, address, password) in want {
            if !self.notify.live.contains_key(&url) {
                self.open_live(url, &address, password, cx);
            }
        }
    }

    fn open_live(&mut self, url: String, address: &str, password: String, cx: &mut Context<Self>) {
        let reads = self.notify.store.clone();
        let (core, task) = pf_core::spawn_with_reads(WsSocket, TokioClock, NoIdentity, reads.clone());
        self.notify.runtime.spawn(task);
        let req = JoinRequest {
            key: self.saved.key_for(&url),
            url: pf_core::RoomUrl(url.clone()),
            name: self.saved.name.clone(),
            password,
            // the messages after what this device read there
            lite: Some(
                pf_core::ReadStore::load(&reads, &pf_core::RoomUrl(url.clone()))
                    .into_iter()
                    .map(|(c, t)| (c, t.0))
                    .collect(),
            ),
            retry: true,
            ..JoinRequest::default()
        };
        drop(core.commands.send(Command::Join(Box::new(req))));
        self.notify.live.insert(url.clone(), core.commands);
        tracing::info!("{address} live in the background");
        let (mut chat, mut room) = (core.chat, core.room);
        let u = url.clone();
        cx.spawn(async move |this, cx| {
            while chat.changed().await.is_ok() {
                let Ok(w) = this.update(cx, |s, cx| s.notify_chat(Some(&u), &chat.borrow_and_update(), cx)) else {
                    break;
                };
                to_window(&w, cx);
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while room.changed().await.is_ok() {
                let refused = matches!(room.borrow_and_update().phase, Phase::Failed(_) | Phase::Removed(_));
                if refused {
                    drop(this.update(cx, |s, cx| {
                        s.notify.refused.push(url.clone());
                        s.live_sync(cx);
                    }));
                    break;
                }
            }
        })
        .detach();
    }
}
