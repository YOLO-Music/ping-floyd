//! The quick switcher: every place, found by typing.
use super::*;
use crate::widgets::motion::{Enter, Motion as _, T_3};
use crate::widgets::tokens as t;

impl Shell {
    pub(super) fn open_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = &self.switcher {
            let input = s.input.clone();
            window.focus(&input.focus_handle(cx), cx);
            return;
        }
        self.shortcuts = None;
        self.open_dialog(window, cx);
        let (t1, t2) = (cx.weak_entity(), cx.weak_entity());
        let input = cx.new(|cx| {
            TextInput::new("Quick switcher", "Where to?", cx)
                .on_change(move |_, _, cx| {
                    let t = t1.clone();
                    cx.defer(move |cx| {
                        t.update(cx, |s, cx| {
                            if let Some(s) = &mut s.switcher {
                                s.pick = 0;
                            }
                            cx.notify();
                        })
                        .ok();
                    });
                })
                .on_submit(move |_, _, cx| {
                    let t = t2.clone();
                    cx.defer(move |cx| {
                        t.update(cx, Self::go_picked).ok();
                    });
                })
        });
        self.switcher = Some(Switcher { input, pick: 0 });
    }

    pub(super) fn found(&self, cx: &App) -> Vec<Found> {
        let Some(s) = &self.switcher else { return Vec::new() };
        let mut all: Vec<Found> = self
            .chat
            .channels
            .iter()
            .enumerate()
            .map(|(i, c)| Found {
                label: c.name.clone(),
                kind: "Text channel",
                place: Place::Channel(i),
            })
            .collect();
        all.extend(self.room.voice_channels.iter().map(|c| Found {
            label: pf_core::people::voice_title(c),
            kind: "Voice channel",
            place: Place::Voice(c.clone()),
        }));
        all.extend(
            self.people
                .members
                .iter()
                .filter(|p| !p.is_me && !p.ghost)
                .map(|p| Found {
                    label: p.name.clone(),
                    kind: "Person",
                    place: Place::Person(p.id.clone()),
                }),
        );
        all.extend(self.saved.rooms.iter().enumerate().map(|(i, r)| Found {
            label: self.saved.title_at(&r.address), // found by its address too
            kind: "Room",
            place: Place::Room(i),
        }));
        let q = s.input.read(cx).text().to_string();
        let order: Vec<usize> = rank(&q, &all, |f| &f.label)
            .into_iter()
            .map(|f| all.iter().position(|a| std::ptr::eq(a, f)).unwrap_or(0))
            .collect();
        let mut slots: Vec<Option<Found>> = all.into_iter().map(Some).collect();
        order.into_iter().filter_map(|i| slots[i].take()).take(30).collect()
    }

    pub(super) fn go_picked(&mut self, cx: &mut Context<Self>) {
        let found = self.found(cx);
        let Some(pick) = self.switcher.as_ref().map(|s| s.pick) else {
            return;
        };
        let Some(f) = found.get(pick) else { return };
        let place = f.place.clone();
        self.close_dialog(cx);
        // a take under way: no reload or voice move mid-take, so it only asks to stop recording first
        if self
            .jam_vm
            .borrow()
            .open
            .as_ref()
            .is_some_and(|o| o.locks.iter().any(|l| l.mine))
        {
            let ask = "Stop recording before leaving the song.";
            self.notice = Some(ask.into());
            self.announcer.say(ask);
            cx.notify();
            return;
        }
        self.go_place(place, cx);
    }

    pub(in crate::views) fn go_place(&mut self, place: Place, cx: &mut Context<Self>) {
        match place {
            Place::Channel(i) => self.go_channel(i, cx),
            Place::Voice(name) => {
                self.voice_ui.show_chat = false;
                self.send_command(pf_core::Command::SetVoice(Some(name)));
                cx.notify();
            }
            Place::Person(id) => self.open_dm(&id, cx),
            Place::Room(i) => {
                if let Some(r) = self.saved.rooms.get(i).cloned() {
                    self.switch_to(&r.address, cx); // asks first, as the rail does
                }
            }
        }
    }

    pub(in crate::views) fn go_channel(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(c) = self.chat.channels.get(i) {
            let said = format!("{}, {} unread", c.name, c.unread);
            self.announcer.say(if c.unread > 0 { &said } else { &c.name });
        }
        self.show_channel(i, cx);
    }

    /// Alt + ↑ ↓ (and with Shift, the next with unread): not under a dialog, and not while typing in a non-empty box.
    pub(super) fn step(&mut self, by: isize, unread_only: bool, window: &Window, cx: &mut Context<Self>) {
        let typing = self.message.focus_handle(cx).is_focused(window) && !self.message.read(cx).text().is_empty();
        if self.dialog_open() || typing || !self.entered {
            return;
        }
        let unread: Vec<bool> = self.chat.channels.iter().map(|c| c.unread > 0).collect();
        if let Some(i) = step_channel(&unread, self.channel, by, unread_only) {
            self.go_channel(i, cx);
        }
    }

    #[allow(clippy::too_many_lines)] // one panel's look: its field, its rows and its hint
    pub(super) fn render_switcher(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let found = self.found(cx);
        let labels: Vec<SharedString> = found
            .iter()
            .map(|f| format!("{} — {}", f.label, f.kind).into())
            .collect();
        let s = self.switcher.as_ref()?;
        let (input, pick) = (s.input.clone(), s.pick.min(found.len().saturating_sub(1)));
        let t1 = cx.weak_entity();
        // today's rows: a hash or link icon, the name in bold, its kind muted at the right
        let results = div()
            .id("switcher-results")
            .role(Role::ListBox)
            .aria_label("Results")
            .flex()
            .flex_col()
            .children(found.iter().enumerate().map(|(i, f)| {
                let (on, t1) = (i == pick, t1.clone());
                let p = pal();
                div()
                    .id(("switcher-row", i))
                    .role(Role::ListBoxOption)
                    .aria_label(labels[i].clone())
                    .aria_position_in_set(i + 1)
                    .aria_size_of_set(found.len())
                    .aria_selected(on)
                    .px(t::u(10.))
                    .py_2()
                    .min_h(t::u(37.))
                    .gap(t::u(10.))
                    .flex()
                    .items_center()
                    .rounded(t::R_XS)
                    .when(on, |d| d.bg(gpui::rgba(p.wash_2)))
                    .child(match &f.place {
                        Place::Person(id) => {
                            let who = self.people.members.iter().find(|m| &m.id == id);
                            crate::views::people::avatar(
                                &f.label,
                                who.and_then(|m| m.pic.as_deref()),
                                who.map(|m| pf_core::people::presence_of(m.presence.as_ref())),
                                20.,
                            )
                            .into_any_element()
                        }
                        Place::Room(r) => {
                            let address = self.saved.rooms.get(*r).map_or("", |r| r.address.as_str());
                            room_mark(address, self.saved.pic(address)).into_any_element()
                        }
                        place => crate::widgets::icon(
                            match place {
                                Place::Voice(_) => "volume-2",
                                _ => "hash",
                            },
                            18.,
                            rgb(p.muted),
                        )
                        .into_any_element(),
                    })
                    .child(
                        div()
                            .flex_1()
                            .font_weight(gpui::FontWeight::BOLD)
                            .child(f.label.clone()),
                    )
                    .child(div().text_color(rgb(p.muted)).text_size(t::FS_MD).child(f.kind))
                    .on_click(move |_, _, cx| {
                        t1.update(cx, |s, cx| {
                            if let Some(sw) = &mut s.switcher {
                                sw.pick = i;
                            }
                            s.go_picked(cx);
                        })
                        .ok();
                    })
            }));
        let closing = !self.dialog_open();
        Some(
            div()
                .id("switcher")
                .role(Role::Dialog)
                .aria_label("Quick switcher")
                .key_context("Dialog Switcher")
                .on_click(|_, _, cx| cx.stop_propagation())
                .w(t::u(520.))
                .max_h(gpui::rems(420. / 16.))
                .flex()
                .flex_col()
                .gap_2()
                .p(t::S_4)
                .rounded(t::R_LG)
                .shadow(t::elev_3())
                .bg(rgb(pal().bg))
                .child(input)
                .child(results)
                .child(
                    div()
                        .text_size(t::FS_SM)
                        .text_color(rgb(pal().muted))
                        .child("↑ ↓ to pick, Enter to go, Esc to close"),
                )
                .enter(Enter::RISE, T_3)
                .leaving(closing)
                .into_any_element(),
        )
    }
}

/// A room's mark in a row, as the rail draws it (today's `.avatar.mini`).
fn room_mark(address: &str, pic: Option<&str>) -> gpui::Div {
    let color = pf_core::people::color_of(&crate::rooms::room_id(address));
    let letter = crate::views::rail::rail_icons(&[address.to_string()]).concat();
    div()
        .size(t::u(22.))
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(color))
        .text_color(rgb(pf_core::people::ink_on(color)))
        .text_size(t::FS_XS)
        .font_weight(gpui::FontWeight::BOLD)
        .child(crate::views::rail::room_face(pic, letter, t::u(11.)))
}
