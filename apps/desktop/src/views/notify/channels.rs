//! The channel list, a row's menu and the header's tools.
use super::*;
use crate::widgets::button::face_btn;
use crate::widgets::motion::{Eased, Motion as _};

impl Shell {
    /// The channel list: each row bold and bright with a pill when unread, its @mention count, dimmed with a bell-off
    /// when muted; a click opens it, a right-click (or Shift+F10) opens its menu, ↑ ↓ move.
    #[allow(clippy::too_many_lines)] // one row's look, its menu and the list's keys
    pub(in crate::views) fn render_channels(&mut self, cx: &mut Context<Self>) -> AnyElement {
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
                    .py(gpui::rems(6. / 16.))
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
            crate::views::frame::channel_row(("channel", i), picked == Some(i))
                .role(Role::ListBoxOption)
                .aria_label(SharedString::from(label))
                .aria_position_in_set(i + 1)
                .aria_size_of_set(count)
                .aria_selected(picked == Some(i))
                .relative()
                // today's `.channel.unread`: the scheme's brightest text
                .text_color(rgb(if unread {
                    pal().hi_line
                } else if picked == Some(i) {
                    pal().text
                } else {
                    pal().channel_name()
                }))
                .when(muted, |d| d.opacity(0.45))
                .when(unread, |d| {
                    d.font_weight(gpui::FontWeight::SEMIBOLD).child(
                        div()
                            .absolute()
                            .left(gpui::rems(-8. / 16.))
                            .top(gpui::relative(0.5))
                            .mt(gpui::rems(-4. / 16.))
                            .w(gpui::rems(4. / 16.))
                            .h(gpui::rems(8. / 16.))
                            .rounded_r(gpui::rems(4. / 16.))
                            .bg(rgb(pal().hi_line)),
                    )
                })
                .child(icon("hash", 18., rgb(pal().muted)))
                .child(div().flex_1().min_w(px(0.)).truncate().child(c.name.clone()))
                .when(draft, |d| d.child(icon("pencil", 14., rgb(pal().muted))))
                .when(muted, |d| d.child(icon("bell-off", 14., rgb(pal().muted))))
                .when(mentions > 0, |d| d.child(crate::views::frame::badge(mentions)))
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
        .gap(gpui::rems(1. / 16.))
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
    pub(super) fn channel_menu(
        &mut self,
        channel: &str,
        at: gpui::Point<gpui::Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(url) = self.here_url() else { return };
        let level = self.notify_ui.core.level_of(&url, channel);
        let mut items = Vec::new();
        let c = channel.to_owned();
        let t = cx.weak_entity();
        items.push(
            MenuItem::new("Mark as read", move |_, cx| {
                t.update(cx, |s, _| s.send_command(Command::MarkRead { channel: c.clone() }))
                    .ok();
            })
            .icon("check-check"),
        );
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
        items.push(level_row(level, levels));
        items.push(self.mute_item(&url, Some(channel), cx));
        items.push(MenuItem::separator());
        let link = format!("pf:{channel}");
        items.push(
            MenuItem::new("Copy link", move |_, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(link.clone()));
            })
            .icon("link"),
        );
        if self.am_admin() {
            items.push(MenuItem::separator());
            let (t, c) = (cx.weak_entity(), channel.to_owned());
            items.push(
                MenuItem::new("Rename channel", move |w, cx| {
                    t.update(cx, |s, cx| s.start_channel_rename(false, c.clone(), w, cx))
                        .ok();
                })
                .icon("pencil"),
            );
            let (t, c) = (cx.weak_entity(), channel.to_owned());
            items.push(
                MenuItem::new("Delete channel", move |_, cx| {
                    let name = c.clone();
                    let text = format!("Delete #{name}? Its messages are deleted too.");
                    t.update(cx, |s, cx| {
                        s.ask(
                            text,
                            "Delete",
                            move |s, _| s.admin(pf_proto::AdminReq::DeleteChannel { name }),
                            cx,
                        );
                    })
                    .ok();
                })
                .icon("trash-2")
                .danger(),
            );
        }
        self.open_menu(format!("#{channel}"), at, items, w, cx);
    }

    /// A conversation's right-click menu: Mark as read while it has news, and Close conversation.
    pub(in crate::views) fn dm_menu(
        &mut self,
        (key, who): (&str, &str),
        unread: Option<&MemberId>,
        at: gpui::Point<gpui::Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut items = Vec::new();
        if let Some(with) = unread {
            let (t, with) = (cx.weak_entity(), with.clone());
            items.push(
                MenuItem::new("Mark as read", move |_, cx| {
                    t.update(cx, |s, _| s.send_command(Command::ReadDm { with: with.clone() }))
                        .ok();
                })
                .icon("check-check"),
            );
        }
        let (t, key, who) = (cx.weak_entity(), key.to_owned(), who.to_owned());
        items.push(
            MenuItem::new("Close conversation", move |_, cx| {
                t.update(cx, |s, cx| s.ask_close(key.clone(), &who, cx)).ok();
            })
            .icon("x"),
        );
        self.open_menu("Conversation", at, items, w, cx);
    }

    /// The room's default level as radio rows.
    pub(super) fn level_items(url: &str, level: Level, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let levels = Level::ALL.iter().map(|&l| {
            let (t, url) = (cx.weak_entity(), url.to_owned());
            MenuItem::new(l.name(), move |_, cx| {
                t.update(cx, |s, cx| {
                    s.notify_ui.core.set_room_level(&url, l);
                    cx.notify();
                })
                .ok();
            })
            .checked(l == level)
        });
        levels.collect()
    }

    /// A room's own Notifications ▸ (its level for channels with none of their own) and Mute room ▸, for the rail's menu.
    pub(in crate::views) fn room_notify_items(&self, url: &str, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let level = self.notify_ui.core.room_level(url);
        let levels = Self::level_items(url, level, cx);
        vec![level_row(level, levels), self.mute_item(url, None, cx)]
    }

    /// Mute channel ▸ (or room) with today's durations, or Unmute with when it ends.
    pub(super) fn mute_item(&self, url: &str, channel: Option<&str>, cx: &mut Context<Self>) -> MenuItem {
        let what = match channel {
            Some(c) if c.starts_with("jam:") => "song chat",
            Some(_) => "channel",
            None => "room",
        };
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
            Some(end) => MenuItem::new(format!("Unmute {what}"), mute(None, cx))
                .icon("bell-ring")
                .hint(until(end)),
            None => MenuItem::sub(
                format!("Mute {what}"),
                MUTES
                    .iter()
                    .map(|&(label, ms)| MenuItem::new(label, mute(Some(ms), cx)))
                    .collect(),
            )
            .icon("bell-off"),
        }
    }

    /// The header's tools, in today's order: baby talk's chip, pins, mentions, saved, the bell (its icon the level)
    /// and search.
    pub(in crate::views) fn render_header_tools(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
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
        let bell = format!("Notifications: {says}{}", if dnd { ", Do Not Disturb" } else { "" });
        // a phone keeps Search and puts the rest behind ⋯, as today
        if self.phone.narrow {
            let amber = muted.is_some();
            return div()
                .flex()
                .flex_none()
                .items_center()
                .child(
                    icon_btn("search-btn", "search", "Search", None)
                        .on_click(cx.listener(|s, _, w, cx| s.search_dialog(w, cx))),
                )
                .child(
                    face_btn("head-more", "Pins, mentions, saved and notifications", false)
                        .child(crate::widgets::icon(
                            "ellipsis",
                            20.,
                            rgb(if amber { crate::palette::AMBER } else { pal().muted }),
                        ))
                        .on_click(cx.listener(|s, _, w, cx| {
                            let focus = cx.focus_handle();
                            w.focus(&focus, cx);
                            s.phone.sheet = Some(focus);
                            cx.notify();
                        })),
                )
                .into_any_element();
        }
        // today's `.head-btn:hover`: the fainter --line wash
        let head = |b: Eased| b.hover_ease(|s| s.bg(rgba(pal().line)).text_color(rgb(pal().text)));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(gpui::rems(2. / 16.))
            .when(self.room.babytalk, |d| {
                // today's .baby-chip
                d.child(
                    div()
                        .id("babytalk-chip")
                        .role(Role::Status)
                        .mr(gpui::rems(6. / 16.))
                        .py(gpui::rems(2. / 16.))
                        .px_2()
                        .rounded_full()
                        .bg(rgba(pal().wash_2))
                        .text_size(gpui::rems(12. / 16.))
                        .whitespace_nowrap()
                        .aria_label("Baby talk is on")
                        .child("🍼 Baby talk"),
                )
            })
            .child(head(
                icon_btn("pins-btn", "pin", "Pinned messages", None)
                    .on_click(cx.listener(|s, _, w, cx| s.pins_dialog(w, cx))),
            ))
            .child(head(
                icon_btn("inbox-btn", "at-sign", "Mentions", None)
                    .on_click(cx.listener(|s, _, w, cx| s.inbox_dialog(w, cx))),
            ))
            .child(head(
                icon_btn("saved-btn", "bookmark", "Saved", None)
                    .on_click(cx.listener(|s, _, w, cx| s.saved_dialog(w, cx))),
            ))
            .child(head(
                icon_btn("notify-btn", icon, bell, None)
                    .relative()
                    .when(dnd, |d| {
                        d.child(
                            div()
                                .absolute()
                                .right(gpui::rems(4. / 16.))
                                .top(gpui::rems(4. / 16.))
                                .size(gpui::rems(8. / 16.))
                                .rounded_full()
                                .bg(rgb(pal().red)),
                        )
                    })
                    .on_click(cx.listener(Self::bell_menu)),
            ))
            .child(head(
                icon_btn("search-btn", "search", "Search", None)
                    .on_click(cx.listener(|s, _, w, cx| s.search_dialog(w, cx))),
            ))
            .into_any_element()
    }

    /// The current channel's notification level, as words.
    pub(in crate::views) fn level_name(&self) -> &'static str {
        let url = self.here_url().unwrap_or_default();
        let channel = self.chat.channels.get(self.channel).map_or("", |c| c.name.as_str());
        self.notify_ui.core.level_of(&url, channel).name()
    }
}

/// Today's short name for a level.
pub(super) fn short(level: Level) -> &'static str {
    match level {
        Level::All => "All",
        Level::Mentions => "@mentions",
        Level::Nothing => "Nothing",
    }
}

/// Notifications ▸, as today's row: the level's bell, and its short name.
fn level_row(level: Level, levels: Vec<MenuItem>) -> MenuItem {
    let icon = match level {
        Level::All => "bell-ring",
        Level::Mentions => "bell",
        Level::Nothing => "bell-off",
    };
    MenuItem::sub("Notifications", levels).icon(icon).hint(short(level))
}
