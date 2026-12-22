//! Notifications in the window (unread.ts today): pf-core's `Notifier` fed every chat, desktop notifications whose click
//! opens the chat, the window title's count, the Dock badge, the bounce/flash, the channel list's unread look and
//! right-click menu, the channel's bell (levels as segments, mutes as chips), the Notifications switches, the mentions
//! inbox, and Esc / Shift+Esc to mark read. The settings are `notify.json` in the settings folder, by today's keys.
mod os;

use gpui::{
    AnyElement, AnyWindowHandle, Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder as _, px, rgb,
};
use pf_core::notify::{MUTES, Notifier, Switch, Target, View, inbox_of, inbox_query, read_all, title_of};
use pf_core::{Command, Level};
use pf_proto::{MemberId, Ms, Search};
use tokio::sync::mpsc;

use super::effects::RoomFx;
use super::people::now_ms;
use super::settings::switch;
use super::{Shell, pal};
use crate::mixer::FileStorage;
use crate::platform;
use crate::rooms::room_id;
use crate::widgets::MenuItem;
use crate::widgets::a11y::focus_ring;
use crate::widgets::button::{icon_btn, quiet};
use crate::widgets::icon;

/// How often due Saved reminders are looked for (as today).
const EVERY: std::time::Duration = std::time::Duration::from_secs(30);

/// What the shell keeps for notifications and the room effects.
pub(crate) struct NotifyUi {
    pub core: Notifier<FileStorage>,
    pub fx: RoomFx,
    /// The message sound's file of our own, decoded once it's first played (empty: it won't decode, so Uh-oh).
    pub custom: Option<Vec<f32>>,
    /// No part of the window shows (minimized or covered): room effects are skipped, sound and all, as today's hidden
    /// tab.
    pub hidden: bool,
    visibility: Option<Subscription>,
    /// Why the last picked file was refused.
    pub sound_error: Option<String>,
    pub(super) clicks: mpsc::UnboundedSender<Target>,
    window: Option<AnyWindowHandle>,
    /// The main window is in the background (`core.view.away` also counts the song's window).
    main_away: bool,
    activation: Option<Subscription>,
    title: String,
    badge: Option<platform::Badge>,
    /// The inbox's "new" line: when it was last opened, as it was when this opening began.
    inbox_since: Option<u64>,
    /// A clicked notification of another room's channel: open it once that room's channels are here.
    want: Option<(String, String)>,
    /// What the OS says about our notifications, and when it was read (a few seconds are reused).
    os_access: std::cell::Cell<Option<std::time::Instant>>,
    /// 1 when the OS has notifications off for the app (read off the UI thread: the system may take a moment).
    os_blocked: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl NotifyUi {
    /// Reads the settings, and starts the watchers: notification clicks, and the Saved reminders every 30 s.
    pub fn new(store: FileStorage, cx: &mut Context<Shell>) -> Self {
        let (clicks, mut rx) = mpsc::unbounded_channel::<Target>();
        cx.spawn(async move |this, cx| {
            while let Some(t) = rx.recv().await {
                if this.update(cx, |s, cx| s.notify_clicked(&t, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            // also right away: reminders missed while the app was closed
            while this.update(cx, Shell::remind_due).is_ok() {
                cx.background_executor().timer(EVERY).await;
            }
        })
        .detach();
        Self {
            core: Notifier::new(store),
            fx: RoomFx::default(),
            os_access: std::cell::Cell::new(None),
            os_blocked: std::sync::Arc::default(),
            custom: None,
            sound_error: None,
            hidden: false,
            visibility: None,
            clicks,
            window: None,
            activation: None,
            main_away: false,
            title: crate::APP_NAME.into(),
            badge: None,
            inbox_since: None,
            want: None,
        }
    }

    /// The unread mark last put on the Dock (the tray shows it too).
    pub fn badge(&self) -> Option<platform::Badge> {
        self.badge
    }

    /// The window is in the background (or hidden): chat on screen doesn't count as read.
    pub fn away(&self) -> bool {
        self.core.view.away
    }

    /// The main window itself is in the background, whatever the song's window does.
    pub(super) fn main_away(&self) -> bool {
        self.main_away
    }

    /// Shows a desktop notification whose click opens `target` (a reminder: shown even with the switch off, as today).
    pub fn remind(&self, title: &str, body: &str, target: Target) {
        os::show(title, body, &self.clicks, target);
    }
}

/// A segment of a segmented control: a pressed toggle that keeps its one name.
fn segment(id: impl Into<gpui::ElementId>, label: &'static str, on: bool) -> gpui::Stateful<gpui::Div> {
    crate::widgets::button::pick(id, label, on).aria_toggled(on.into())
}

/// "until 3:40 PM", or "until you turn it back on".
fn until(t: u64) -> String {
    if t == 0 {
        "until you turn it back on".into()
    } else {
        format!("until {}", super::time::full(&Ms(t)))
    }
}

impl Shell {
    pub(super) fn here_url(&self) -> Option<String> {
        self.current_url.clone().filter(|_| self.entered)
    }

    fn my_name(&self) -> Option<String> {
        self.people.members.iter().find(|p| p.is_me).map(|p| p.name.clone())
    }

    /// The chat column is showing (not the jam room, nor the call in place of the chat).
    pub(super) fn chat_shown(&self) -> bool {
        // a jam popped out into its own window leaves the column to the chat
        !(self.pane == super::Pane::Jam && self.jam_window.is_none())
            && (self.voice_ui.show_chat || !super::in_voice(&self.people))
    }

    /// The open channel is what's on screen (no conversation over it).
    pub(super) fn channel_shown(&self) -> bool {
        self.chat_shown() && !self.inbox.shown
    }

    /// Shows channel `i`: out of a conversation, the jam room or the call.
    pub(super) fn show_channel(&mut self, i: usize, cx: &mut Context<Self>) {
        self.inbox.shown = false;
        self.voice_ui.show_chat = true;
        self.pane = super::Pane::Chat;
        self.open_channel(i, cx);
    }

    /// Where the user looks now, and Do Not Disturb and Deafen, for the next feed.
    pub(super) fn notify_view(&mut self, cx: &gpui::App) {
        let channel = self.chat.channels.get(self.channel).map(|c| c.name.clone());
        // the song chat beside the tracks counts as read while it is open; in the song's own window, while that
        // window is the one in use (the chat in the main one is then in the background)
        let in_song = self.jam_window.is_some_and(|h| cx.active_window() == Some(h.into()));
        let song = (in_song || self.pane == super::Pane::Jam && self.jam_window.is_none())
            .then(|| self.jam.read(cx).song_chat_open())
            .flatten();
        let view = View {
            away: self.notify_ui.main_away && !in_song,
            channel: song.or_else(|| channel.filter(|_| !in_song && self.channel_shown())),
            dm: self.dm_here().filter(|_| !in_song && self.chat_shown()),
        };
        let n = &mut self.notify_ui.core;
        n.view = view;
        n.dnd = self.people_ui.me.me.status.dnd();
        n.deafened = self.room.call.deafened;
    }

    /// Jam activity while away (#1169): a desktop notification when the `Notifier` lets it through.
    pub(super) fn jam_alert(&mut self, a: &pf_core::jam::alerts::JamAlert, cx: &gpui::App) {
        self.notify_view(cx);
        if let Some(t) = self.notify_ui.core.jam(a, now_ms()) {
            os::show(&t.title, &t.body, &self.notify_ui.clicks, t.target);
        }
    }

    /// The chat changed: count it, and alert for what's new.
    pub(super) fn notify_chat(&mut self, cx: &mut Context<Self>) {
        self.notify_view(cx);
        let url = self.here_url().unwrap_or_default();
        let a = self.notify_ui.core.feed(&url, &self.chat, now_ms());
        if a.sound {
            self.message_sound();
        }
        self.open_wanted(cx);
        for t in a.toasts {
            os::show(&t.title, &t.body, &self.notify_ui.clicks, t.target);
        }
        self.paint_unread(a.attention, cx);
    }

    /// The title count, the Dock badge and a bounce, on the window outside this update.
    pub(super) fn paint_unread(&mut self, attention: bool, cx: &mut Context<Self>) {
        // a muted song chat never looks unread in the Songs list (#998)
        let url = self.here_url().unwrap_or_default();
        let n = &self.notify_ui.core;
        let muted: std::collections::BTreeSet<String> = (self.jam.read(cx).song_chats().into_iter())
            .filter(|c| n.muted(&url, Some(c), now_ms()).is_some())
            .collect();
        self.jam.update(cx, |j, cx| {
            if j.muted_songs != muted {
                j.muted_songs = muted;
                cx.notify();
            }
        });
        let vm = self.notify_ui.core.vm(now_ms());
        let badge = platform::Badge::from_unread(vm.badge.count, vm.badge.dot);
        if self.notify_ui.badge != Some(badge) {
            self.notify_ui.badge = Some(badge);
            platform::set_badge(badge);
        }
        let title = title_of(vm.title_count, crate::APP_NAME);
        let retitle = (title != self.notify_ui.title).then(|| title.clone());
        self.notify_ui.title = title;
        let Some(handle) = self.notify_ui.window.filter(|_| retitle.is_some() || attention) else {
            return;
        };
        cx.defer(move |cx| {
            drop(handle.update(cx, |_, w, _| {
                if let Some(t) = &retitle {
                    w.set_window_title(t);
                }
                if attention {
                    w.request_attention();
                    platform::flash_taskbar();
                }
            }));
        });
    }

    /// A ring while the window is away: the Dock bounce or taskbar flash, and a notification whose click opens the
    /// caller's DM. Not with Do Not Disturb or a silenced ring (`tone` is false then).
    pub(super) fn ring_attention(&mut self, title: &str, from: pf_proto::MemberId, cx: &mut Context<Self>) {
        // worked out now: you may have left from the song's window since the last message
        self.notify_view(cx);
        if !self.notify_ui.away() {
            return;
        }
        self.notify_ui
            .remind(title, &format!("Open {} to answer", crate::APP_NAME), Target::Dm(from));
        if let Some(handle) = self.notify_ui.window {
            cx.defer(move |cx| {
                drop(handle.update(cx, |_, w, _| {
                    w.request_attention();
                    platform::flash_taskbar();
                }));
            });
        }
    }

    /// Every frame: the window's handle and its focus changes, once.
    pub(super) fn notify_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.notify_ui.activation.is_some() {
            return;
        }
        self.notify_ui.window = Some(window.window_handle());
        self.notify_ui.main_away = !window.is_window_active();
        self.notify_ui.core.view.away = self.notify_ui.main_away;
        self.notify_ui.activation = Some(cx.observe_window_activation(window, |s, w, cx| {
            s.notify_ui.main_away = !w.is_window_active();
            s.notify_ui.core.view.away = s.notify_ui.main_away;
            // back: what's on screen is read now
            s.mark_read();
            cx.notify();
        }));
        self.notify_ui.hidden = !window.is_visible();
        self.notify_ui.visibility = Some(cx.observe_window_visibility(window, |s, v, _, _| {
            s.notify_ui.hidden = v == gpui::WindowVisibility::Hidden;
        }));
    }

    /// The clicked notification's channel, once the room it came from is the one on screen and has it.
    fn open_wanted(&mut self, cx: &mut Context<Self>) {
        let Some((room, channel)) = self.notify_ui.want.clone() else {
            return;
        };
        if self.current.as_deref().is_none_or(|c| room_id(c) != room_id(&room)) {
            return;
        }
        if let Some(i) = self.chat.channels.iter().position(|x| x.name == channel) {
            self.notify_ui.want = None;
            self.show_channel(i, cx);
        }
    }

    /// A notification (or reminder) was clicked: its chat opens and the window comes forward.
    fn notify_clicked(&mut self, t: &Target, cx: &mut Context<Self>) {
        match t {
            Target::Channel(c) => {
                if let Some(i) = self.chat.channels.iter().position(|x| &x.name == c) {
                    self.show_channel(i, cx);
                }
            }
            Target::Dm(with) => {
                self.pane = super::Pane::Chat;
                self.voice_ui.show_chat = true;
                self.open_dm(with, cx);
            }
            Target::Room(a) => self.switch_to(a, cx),
            Target::RoomChannel(a, c) => {
                self.notify_ui.want = Some((a.clone(), c.clone()));
                self.switch_to(a, cx);
                self.open_wanted(cx);
            }
            Target::Schedule => self.events_ui.want = true,
            Target::Song(id) => {
                if self.open_song(id, cx) {
                    cx.notify();
                    return; // the song's own window, not the main one over it
                }
            }
        }
        self.show_main(cx); // from the tray too
        cx.notify();
    }

    /// Esc marks the open channel read, Shift+Esc the whole room (when nothing else took the key).
    pub(super) fn notify_key(&mut self, e: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        if e.keystroke.key != "escape" || self.menu.is_some() || self.modal.is_some() {
            return;
        }
        if e.keystroke.modifiers.shift {
            for c in read_all(&self.chat) {
                self.send_command(c);
            }
        } else if let Some(c) = self
            .chat
            .channels
            .get(self.channel)
            .filter(|c| c.unread > 0 && self.channel_shown())
        {
            self.send_command(Command::MarkRead {
                channel: c.name.clone(),
            });
            self.new_since = None;
            self.relayout(true);
        }
        cx.notify();
    }

    /// The channel list: each row bold and bright with a pill when unread, its @mention count, dimmed with a bell-off
    /// when muted; a click opens it, a right-click (or Shift+F10) opens its menu, ↑ ↓ move.
    #[allow(clippy::too_many_lines)] // one row's look, its menu and the list's keys
    pub(super) fn render_channels(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let vm = self.notify_ui.core.vm(now_ms());
        let count = self.chat.channels.len();
        let selected = self.channel;
        let picked = self.channel_shown().then_some(selected);
        let rows = self.chat.channels.iter().enumerate().map(|(i, c)| {
            if let Some(field) = self.renaming(false, &c.name) {
                return div()
                    .id(("channel", i))
                    .flex()
                    .items_center()
                    .gap(gpui::rems(6. / 16.))
                    .px_2()
                    .py(gpui::rems(5. / 16.))
                    .child(icon("hash", 18., rgb(pal().muted)))
                    .child(field.element())
                    .into_any_element();
            }
            let n = vm.channels.get(&c.name);
            let unread = n.is_some_and(pf_core::notify::ChannelNotifyVm::looks_unread);
            let muted = n.is_some_and(|n| n.muted.is_some());
            let mentions = n.map_or(0, pf_core::notify::ChannelNotifyVm::badge);
            let state = if mentions > 0 {
                format!(", {mentions} mentioning you")
            } else if unread {
                ", unread".into()
            } else {
                String::new()
            };
            let label = format!("# {}{state}{}", c.name, if muted { ", muted" } else { "" });
            let name = c.name.clone();
            let draft = self.has_draft(&c.name);
            div()
                .id(("channel", i))
                .role(Role::ListBoxOption)
                .aria_label(SharedString::from(label))
                .aria_position_in_set(i + 1)
                .aria_size_of_set(count)
                .aria_selected(picked == Some(i))
                .relative()
                .py(gpui::rems(5. / 16.))
                .rounded(gpui::rems(4. / 16.))
                .px_2()
                .flex()
                .items_center()
                .gap(gpui::rems(6. / 16.))
                .hover(|s| s.bg(rgb(pal().row)))
                .when(picked == Some(i), |d| d.bg(rgb(pal().row)))
                .text_color(rgb(if unread || picked == Some(i) {
                    pal().text
                } else {
                    pal().muted
                }))
                .when(muted, |d| d.opacity(0.6))
                .when(unread, |d| {
                    d.font_weight(gpui::FontWeight::BOLD).child(
                        div()
                            .absolute()
                            .left(gpui::rems(-8. / 16.))
                            .top(gpui::rems(12. / 16.))
                            .w(gpui::rems(4. / 16.))
                            .h(gpui::rems(8. / 16.))
                            .rounded_r(gpui::rems(4. / 16.))
                            .bg(rgb(pal().text)),
                    )
                })
                .child(icon("hash", 18., rgb(pal().muted)))
                .child(div().flex_1().min_w(px(0.)).truncate().child(c.name.clone()))
                .when(draft, |d| d.child(icon("pencil", 14., rgb(pal().muted))))
                .when(muted, |d| d.child(icon("bell-off", 14., rgb(pal().muted))))
                .when(mentions > 0, |d| d.child(super::frame::badge(mentions)))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.show_channel(i, cx);
                }))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |s, e: &gpui::MouseDownEvent, w, cx| s.channel_menu(&name, e.position, w, cx)),
                )
                .into_any_element()
        });
        focus_ring(
            div()
                .id("channels")
                .role(Role::ListBox)
                .aria_label("Channels")
                .aria_size_of_set(count)
                .focusable()
                .tab_stop(true),
        )
        .flex()
        .flex_col()
        .on_key_down(cx.listener(move |s, e: &gpui::KeyDownEvent, w, cx| {
            let k = e.keystroke.key.as_str();
            let next = match k {
                "down" => Some((selected + 1).min(count.saturating_sub(1))),
                "up" => Some(selected.saturating_sub(1)),
                _ => None,
            };
            if let Some(i) = next.filter(|_| count > 0) {
                s.show_channel(i, cx); // as a click: out of the call or the jam, so the pick is seen
                cx.stop_propagation();
            } else if ((k == "f10" && e.keystroke.modifiers.shift) || k == "menu")
                && let Some(name) = s.chat.channels.get(selected).map(|c| c.name.clone())
            {
                #[allow(clippy::cast_precision_loss)] // a row index
                let at = gpui::point(px(40.), px(120.) + px(24.) * selected as f32);
                s.channel_menu(&name, at, w, cx);
                cx.stop_propagation();
            }
        }))
        .children(rows)
        .into_any_element()
    }

    /// A channel's right-click menu: Mark as read, Notifications ▸ (its level shown) and Mute channel ▸ (or Unmute).
    fn channel_menu(&mut self, channel: &str, at: gpui::Point<gpui::Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(url) = self.here_url() else { return };
        let level = self.notify_ui.core.level_of(&url, channel);
        let mut items = Vec::new();
        let c = channel.to_owned();
        let t = cx.weak_entity();
        items.push(MenuItem::new("Mark as read", move |_, cx| {
            t.update(cx, |s, _| s.send_command(Command::MarkRead { channel: c.clone() }))
                .ok();
        }));
        let levels = Level::ALL
            .iter()
            .map(|&l| {
                let (t, url, c) = (cx.weak_entity(), url.clone(), channel.to_owned());
                MenuItem::new(l.name(), move |_, cx| {
                    t.update(cx, |s, cx| {
                        s.notify_ui.core.set_level(&url, &c, l);
                        cx.notify();
                    })
                    .ok();
                })
                .checked(l == level)
            })
            .collect();
        items.push(MenuItem::sub("Notifications", levels).hint(level.name()));
        items.push(self.mute_item(&url, Some(channel), cx));
        if self.am_admin() {
            let (t, c) = (cx.weak_entity(), channel.to_owned());
            items.push(MenuItem::new("Rename channel", move |w, cx| {
                t.update(cx, |s, cx| s.start_channel_rename(false, c.clone(), w, cx))
                    .ok();
            }));
        }
        self.open_menu(format!("#{channel}"), at, items, w, cx);
    }

    /// A conversation's right-click menu: Mark as read.
    pub(super) fn dm_menu(
        &mut self,
        with: &MemberId,
        at: gpui::Point<gpui::Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (t, with) = (cx.weak_entity(), with.clone());
        let item = MenuItem::new("Mark as read", move |_, cx| {
            t.update(cx, |s, _| s.send_command(Command::ReadDm { with: with.clone() }))
                .ok();
        });
        self.open_menu("Conversation", at, vec![item], w, cx);
    }

    /// A room's own Notifications ▸ (its level for channels with none of their own) and Mute room ▸, for the rail's menu.
    pub(super) fn room_notify_items(&self, url: &str, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let level = self.notify_ui.core.room_level(url);
        let levels = Level::ALL
            .iter()
            .map(|&l| {
                let (t, url) = (cx.weak_entity(), url.to_owned());
                MenuItem::new(l.name(), move |_, cx| {
                    t.update(cx, |s, cx| {
                        s.notify_ui.core.set_room_level(&url, l);
                        cx.notify();
                    })
                    .ok();
                })
                .checked(l == level)
            })
            .collect();
        vec![
            MenuItem::sub("Notifications", levels).hint(level.name()),
            self.mute_item(url, None, cx),
        ]
    }

    /// Mute channel ▸ (or room) with today's durations, or Unmute with when it ends.
    fn mute_item(&self, url: &str, channel: Option<&str>, cx: &mut Context<Self>) -> MenuItem {
        let what = if channel.is_some() { "channel" } else { "room" };
        let (url, c) = (url.to_owned(), channel.map(str::to_owned));
        let mute = |ms: Option<u64>, cx: &mut Context<Self>| {
            let (t, url, c) = (cx.weak_entity(), url.clone(), c.clone());
            move |_: &mut Window, cx: &mut gpui::App| {
                t.update(cx, |s, cx| {
                    s.notify_ui.core.mute(&url, c.as_deref(), ms, now_ms());
                    s.paint_unread(false, cx);
                    cx.notify();
                })
                .ok();
            }
        };
        let own = if channel.is_some() {
            self.notify_ui
                .core
                .muted(&url, channel, now_ms())
                .filter(|_| self.notify_ui.core.muted(&url, None, now_ms()).is_none())
        } else {
            self.notify_ui.core.muted(&url, None, now_ms())
        };
        match own {
            Some(end) => MenuItem::new(format!("Unmute {what}"), mute(None, cx)).hint(until(end)),
            None => MenuItem::sub(
                format!("Mute {what}"),
                MUTES
                    .iter()
                    .map(|&(label, ms)| MenuItem::new(label, mute(Some(ms), cx)))
                    .collect(),
            ),
        }
    }

    /// The header's tools: baby talk's chip, the mentions inbox, the bell (its icon the level) and Saved.
    pub(super) fn render_header_tools(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let url = self.here_url().unwrap_or_default();
        let channel = self
            .chat
            .channels
            .get(self.channel)
            .map_or_else(String::new, |c| c.name.clone());
        let level = self.notify_ui.core.level_of(&url, &channel);
        let muted = self.notify_ui.core.muted(&url, Some(&channel), now_ms());
        let dnd = self.people_ui.me.me.status.dnd();
        let (icon, says) = match (muted, level) {
            (Some(_), _) => ("bell-off", "Muted".to_owned()),
            (None, Level::Nothing) => ("bell-off", Level::Nothing.name().to_owned()),
            (None, Level::Mentions) => ("bell", Level::Mentions.name().to_owned()),
            (None, Level::All) => ("bell", "All messages".to_owned()),
        };
        let tool = |id: &'static str, label: String| {
            focus_ring(
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label(SharedString::from(label))
                    .focusable()
                    .tab_stop(true),
            )
            .px_2()
            .relative()
        };
        div()
            .flex()
            .items_center()
            .gap_1()
            .when(self.room.babytalk, |d| {
                d.child(
                    div()
                        .id("babytalk-chip")
                        .role(Role::Status)
                        .px_2()
                        .rounded(gpui::rems(10. / 16.))
                        .bg(rgb(pal().row))
                        .aria_label("Baby talk is on")
                        .child("🍼 Baby talk"),
                )
            })
            .child(
                tool("inbox-btn", "Mentions".into())
                    .child(crate::widgets::icon("at-sign", 18., rgb(pal().muted)))
                    .on_click(cx.listener(|s, _, w, cx| s.inbox_dialog(w, cx))),
            )
            .child(
                tool(
                    "notify-btn",
                    format!("Notifications: {says}{}", if dnd { ", Do Not Disturb" } else { "" }),
                )
                .child(crate::widgets::icon(icon, 18., rgb(pal().muted)))
                .when(dnd, |d| {
                    d.child(
                        div()
                            .absolute()
                            .right_0()
                            .top_0()
                            .size(gpui::rems(7. / 16.))
                            .rounded_full()
                            .bg(rgb(crate::palette::DND)),
                    )
                })
                .on_click(cx.listener(|s, _, w, cx| s.bell_dialog(w, cx))),
            )
            .child(
                tool("saved-btn", "Saved".into())
                    .child(crate::widgets::icon("bookmark", 18., rgb(pal().muted)))
                    .on_click(cx.listener(|s, _, w, cx| s.saved_dialog(w, cx))),
            )
            .child(
                tool("search-btn", "Search".into())
                    .child(crate::widgets::icon("search", 18., rgb(pal().muted)))
                    .on_click(cx.listener(|s, _, w, cx| s.search_dialog(w, cx))),
            )
    }

    /// The bell: the channel's level as segments, its mute as chips (or Unmute), the same for the room, and the
    /// notification settings. Everything takes effect at once; the dialog stays open.
    fn bell_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.chat.channels.get(self.channel).map(|c| c.name.clone()) else {
            return;
        };
        self.open_modal(
            format!("Notifications for #{channel}"),
            move |s, _, cx| {
                let url = s.here_url().unwrap_or_default();
                let n = &s.notify_ui.core;
                let now = now_ms();
                let own = n
                    .muted(&url, Some(&channel), now)
                    .filter(|_| n.muted(&url, None, now).is_none());
                let col = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(Self::levels_row(
                        "chan",
                        &url,
                        Some(&channel),
                        n.level_of(&url, &channel),
                        cx,
                    ))
                    .child(Self::mutes_row("chan-mute", &url, Some(&channel), own, cx))
                    .child(div().pt_2().font_weight(gpui::FontWeight::BOLD).child("This room"))
                    .child(Self::levels_row("room", &url, None, n.room_level(&url), cx))
                    .child(Self::mutes_row("room-mute", &url, None, n.muted(&url, None, now), cx))
                    .child(
                        quiet("notify-settings", "Notification settings").on_click(cx.listener(|s, _, w, cx| {
                            s.close_modal(w, cx);
                            s.open_settings(crate::settings_nav::Section::Notifications, cx);
                        })),
                    );
                col.into_any_element()
            },
            window,
            cx,
        );
    }

    /// The song's bell (the jam room's chat and notes panels): its level and mute, as a channel's (#1194).
    pub(super) fn song_bell(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.notify_ui.window else { return };
        // asked from the song's own window: the dialog is the main window's
        if self.jam_window.is_some() {
            self.show_main(cx);
        }
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            drop(h.update(cx, |_, w, cx| {
                this.update(cx, |s, cx| s.song_bell_dialog(w, cx)).ok();
            }));
        });
    }

    fn song_bell_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, name)) = self.jam.read(cx).song_label() else {
            return;
        };
        let channel = format!("jam:{id}");
        self.open_modal(
            format!("Notifications for ♫ {name}"),
            move |s, _, cx| {
                let url = s.here_url().unwrap_or_default();
                let n = &s.notify_ui.core;
                let own = n.muted(&url, Some(&channel), now_ms());
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_color(rgb(pal().muted))
                            .child("The song's chat and its notes."),
                    )
                    .child(Self::levels_row(
                        "song",
                        &url,
                        Some(&channel),
                        n.level_of(&url, &channel),
                        cx,
                    ))
                    .child(Self::mutes_row("song-mute", &url, Some(&channel), own, cx))
                    .into_any_element()
            },
            window,
            cx,
        );
    }

    /// All / Only @mentions / Nothing as segments (a channel's own, or the room's default with `channel` None).
    fn levels_row(
        id: &'static str,
        url: &str,
        channel: Option<&str>,
        level: Level,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let segs = Level::ALL.iter().enumerate().map(|(i, &l)| {
            let (url, c) = (url.to_owned(), channel.map(str::to_owned));
            segment((id, i), l.name(), l == level).on_click(cx.listener(move |s, _, _, cx| {
                match &c {
                    Some(c) => s.notify_ui.core.set_level(&url, c, l),
                    None => s.notify_ui.core.set_room_level(&url, l),
                }
                s.paint_unread(false, cx);
                cx.notify();
            }))
        });
        div()
            .id(id)
            .flex()
            .gap_1()
            .role(Role::Group)
            .aria_label(if channel.is_some() {
                "Notify me of"
            } else {
                "This room's default"
            })
            .children(segs)
    }

    /// Mute chips (15 minutes … until turned back on), or "Muted until …" with Unmute.
    fn mutes_row(
        id: &'static str,
        url: &str,
        channel: Option<&str>,
        muted: Option<u64>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let what = if channel.is_some() { "channel" } else { "room" };
        let (url, c) = (url.to_owned(), channel.map(str::to_owned));
        let set = move |ms: Option<u64>| {
            let (url, c) = (url.clone(), c.clone());
            move |s: &mut Self, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                s.notify_ui.core.mute(&url, c.as_deref(), ms, now_ms());
                s.paint_unread(false, cx);
                cx.notify();
            }
        };
        if let Some(end) = muted {
            return div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_color(rgb(pal().muted))
                        .child(crate::widgets::icon("bell-off", 16., rgb(pal().muted)))
                        .child(format!("Muted {}", until(end))),
                )
                .child(
                    quiet(
                        id,
                        if channel.is_some() {
                            "Unmute channel"
                        } else {
                            "Unmute room"
                        },
                    )
                    .on_click(cx.listener(set(None))),
                )
                .into_any_element();
        }
        let chips = MUTES.iter().enumerate().map(|(i, &(label, ms))| {
            focus_ring(
                div()
                    .id((id, i))
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("Mute {what}: {label}")))
                    .focusable()
                    .tab_stop(true),
            )
            .px_2()
            .rounded(gpui::rems(10. / 16.))
            .bg(rgb(pal().row))
            .child(label)
            .on_click(cx.listener(set(Some(ms))))
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(div().text_color(rgb(pal().muted)).child(format!("Mute {what}:")))
            .children(chips)
            .into_any_element()
    }

    /// User settings > Notifications: Do Not Disturb and every switch, each a toggle, and Send a test notification.
    pub(super) fn notify_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let n = &self.notify_ui.core;
        let dnd = self.people_ui.me.me.status.dnd();
        let mut col = div().flex().flex_col().gap_2().child(switch(
            "dnd-btn",
            "Do Not Disturb",
            "No notifications, sounds or flashes; the badge stays.",
            dnd,
            Box::new(cx.listener(move |s, _, _, cx| {
                s.set_presence((!dnd).then_some(pf_proto::Presence::Dnd), None);
                cx.notify();
            })),
        ));
        col = col.child(switch(
            "dms-on",
            "Direct messages",
            "Off: nothing anyone sends you is shown or kept, in any room, and nothing of yours is sent.",
            !self.inbox.core.off(),
            cx.listener(|s, _, _, cx| s.set_dms_off(!s.inbox.core.off(), cx)),
        ));
        // the OS has notifications off for the app: a quiet line saying how to allow them (read only, never asked)
        if n.switch(Switch::Toast) && self.notifications_blocked(cx) {
            col = col.child(
                div()
                    .id("notify-blocked")
                    .role(Role::Status)
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_color(rgb(pal().muted))
                    .child(crate::widgets::icon("bell-off", 16., rgb(pal().muted)))
                    .child(
                        div()
                            .flex_1()
                            .child(platform::how_to_allow(platform::Permission::Notifications)),
                    )
                    .when(cfg!(any(target_os = "macos", windows)), |d| {
                        d.child(quiet("notify-open-settings", "Open settings").on_click(|_, _, cx| {
                            platform::open_settings(platform::Permission::Notifications, cx);
                        }))
                    }),
            );
        }
        // shortcut: the join switch is stored (today's key, synced) but nothing reads it until the voice cues' rules
        // take it
        for (i, &sw) in Switch::ALL.iter().enumerate() {
            let head = match sw {
                Switch::MessageSound => Some("Sounds"),
                Switch::JamVoice => Some("Jam activity"),
                _ => None,
            };
            if let Some(h) = head {
                col = col.child(div().pt_2().font_weight(gpui::FontWeight::BOLD).child(h));
            }
            col = col.child(switch(
                ("notify-switch", i),
                sw.label(),
                "",
                n.switch(sw),
                Box::new(cx.listener(move |s, _, _, cx| {
                    let on = s.notify_ui.core.switch(sw);
                    s.notify_ui.core.set_switch(sw, !on);
                    s.paint_unread(false, cx);
                    cx.notify();
                })),
            ));
            if sw == Switch::MessageSound {
                col = col.child(self.msg_sound_row(cx));
            }
            if sw == Switch::Toast {
                col = col.child(
                    quiet("notify-test", "Send a test notification")
                        .self_start()
                        .on_click(cx.listener(|s, _, _, _| {
                            let general = s.chat.channels.first().map_or_else(String::new, |c| c.name.clone());
                            os::show(
                                crate::APP_NAME,
                                "Notifications are on.",
                                &s.notify_ui.clicks,
                                Target::Channel(general),
                            );
                        })),
                );
            }
        }
        col.into_any_element()
    }

    /// The OS turned notifications off for the app (read at most every 3 s: the answer comes from the system).
    fn notifications_blocked(&self, cx: &mut Context<Self>) -> bool {
        let stale = self
            .notify_ui
            .os_access
            .get()
            .is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(3));
        if stale {
            self.notify_ui.os_access.set(Some(std::time::Instant::now()));
            let flag = self.notify_ui.os_blocked.clone();
            let (tx, rx) = tokio::sync::oneshot::channel();
            std::thread::spawn(move || {
                let _ = tx.send(platform::permission(platform::Permission::Notifications) == platform::Access::Denied);
            });
            // a change made in System Settings shows on the next look; the line repaints when the answer differs
            cx.spawn(async move |this, cx| {
                if let Ok(now) = rx.await
                    && flag.swap(now, std::sync::atomic::Ordering::Relaxed) != now
                {
                    this.update(cx, |_, cx| cx.notify()).ok();
                }
            })
            .detach();
        }
        self.notify_ui.os_blocked.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The message sound's choice as segments (Uh-oh, Classic, Custom file), Choose file… and ▶, and why a file was
    /// refused.
    fn msg_sound_row(&self, cx: &mut Context<Self>) -> AnyElement {
        use super::sounds::Kind;
        let kind = self.msg_kind();
        let file = self.msg_file_name();
        let mut row = div().flex().flex_wrap().items_center().gap_1();
        for (i, k) in Kind::ALL.into_iter().enumerate() {
            let has = file.is_some();
            row = row.child(segment(("msg-sound", i), k.label(), k == kind).on_click(cx.listener(
                move |s, _, _, cx| {
                    s.notify_ui.sound_error = None;
                    if k == Kind::Custom && !has {
                        return Shell::pick_msg_file(cx);
                    }
                    s.set_msg_kind(k);
                    cx.notify();
                },
            )));
        }
        if kind == Kind::Custom {
            row = row.child(
                quiet("msg-sound-pick", "Choose file…").on_click(cx.listener(|_, _, _, cx| Shell::pick_msg_file(cx))),
            );
        }
        row = row.child(
            icon_btn("msg-sound-play", "play", "Play the message sound", None)
                .on_click(cx.listener(|s, _, _, _| s.message_sound())),
        );
        let note = match (&file, kind) {
            (Some(n), Kind::Custom) => format!("Using {n}. It stays on this device only."),
            _ => "Your own file stays on this device only (up to 200 KB, 3 seconds).".into(),
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(row)
            .child(div().text_color(rgb(pal().muted)).child(note))
            .when_some(self.notify_ui.sound_error.clone(), |d, e| {
                d.child(
                    div()
                        .id("msg-sound-error")
                        .role(Role::Alert)
                        .text_color(rgb(pal().error))
                        .child(e),
                )
            })
            .into_any_element()
    }

    /// The mentions inbox: a search for @you, every message that mentioned you, the new ones lit; a click opens its
    /// channel.
    fn inbox_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(name), Some(url)) = (self.my_name(), self.here_url()) else {
            return;
        };
        self.notify_ui.inbox_since = Some(self.notify_ui.core.inbox_since(&url));
        let q = inbox_query(&name);
        self.send_command(Command::Search(Search {
            q: q.clone(),
            from: None,
            in_: None,
            has: None,
            before: None,
            after: None,
        }));
        self.open_modal(
            "Mentions",
            move |s, _, cx| {
                let Some(found) = s.chat.search.as_ref().filter(|f| f.q == q) else {
                    return div().child("Looking…").into_any_element();
                };
                if found.loading {
                    return div().child("Looking…").into_any_element();
                }
                let rows = inbox_of(&found.hits, &name, s.notify_ui.inbox_since.unwrap_or(0));
                if let Some(newest) = rows.iter().map(|r| r.hit.ts.0).max() {
                    s.notify_ui.core.inbox_seen(&url, newest);
                }
                if rows.is_empty() {
                    return div()
                        .text_color(rgb(pal().muted))
                        .child("Nobody has mentioned you here yet.")
                        .into_any_element();
                }
                let list = rows.into_iter().enumerate().map(|(i, r)| {
                    let label = format!("{} in #{}: {}", r.hit.name, r.hit.channel, r.hit.text);
                    let channel = r.hit.channel.clone();
                    focus_ring(
                        div()
                            .id(("inbox", i))
                            .role(Role::Button)
                            .aria_label(SharedString::from(if r.new {
                                format!("New: {label}")
                            } else {
                                label.clone()
                            }))
                            .focusable()
                            .tab_stop(true),
                    )
                    .p_1()
                    .rounded(gpui::rems(6. / 16.))
                    .when(r.new, |d| d.bg(rgb(pal().row)).font_weight(gpui::FontWeight::BOLD))
                    .child(label)
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.close_modal(w, cx);
                        s.notify_clicked(&Target::Channel(channel.clone()), cx);
                    }))
                });
                div().flex().flex_col().gap_1().children(list).into_any_element()
            },
            window,
            cx,
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod shown_tests {
    use std::rc::Rc;

    use gpui::TestAppContext;
    use pf_core::{PeopleVm, PersonVm};
    use pf_proto::{MemberId, Voice};

    use crate::views::{Pane, harness};

    /// #1399: the sidebar's picked channel is `channel_shown`.
    #[gpui::test]
    fn a_channel_looks_picked_only_while_it_is_on_screen(cx: &mut TestAppContext) {
        let h = harness::shell("channel-shown", false, cx);
        h.window
            .update(cx, |s, _, cx| {
                assert!(s.channel_shown(), "the chat");
                s.pane = Pane::Jam;
                assert!(!s.channel_shown(), "the jam room has the column");
                s.pane = Pane::Chat;
                let me = PersonVm {
                    id: MemberId(1),
                    name: "alice".into(),
                    is_me: true,
                    voice: Voice::In("lounge".into()),
                    admin: false,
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
                    ears: pf_core::Ears::default(),
                    devices: Vec::new(),
                    who: None,
                    lite: false,
                };
                s.people = Rc::new(PeopleVm {
                    members: vec![me],
                    ..PeopleVm::default()
                });
                assert!(!s.channel_shown(), "the call has the column");
                s.voice_ui.show_chat = true;
                assert!(s.channel_shown(), "a channel picked during the call");
                // Alt+↑↓ and the quick switcher (#1405 review)
                s.voice_ui.show_chat = false;
                s.go_channel(0, cx);
                assert!(s.channel_shown(), "a channel gone to during the call");
                // a #channel link clicked in a DM or a song's chat (#1399)
                let channel = |name: &str| pf_core::ChannelVm {
                    was: None,
                    name: name.into(),
                    topic: String::new(),
                    messages: Vec::new(),
                    read: pf_proto::Ms(0),
                    unread: 0,
                    mentions: 0,
                    typing: Vec::new(),
                    pins: Vec::new(),
                };
                s.chat = Rc::new(pf_core::ChatVm {
                    channels: vec![channel("general"), channel("random")],
                    ..pf_core::ChatVm::default()
                });
                for name in ["random", "random"] {
                    s.inbox.shown = true;
                    s.pane = Pane::Jam;
                    assert!(s.open_channel_link(name, cx));
                    assert!(s.channel_shown() && s.channel == 1, "the link shows its channel");
                }
            })
            .unwrap();
    }
}
