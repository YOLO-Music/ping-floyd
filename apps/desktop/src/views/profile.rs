//! You and one person (#998): the status menu from your picture, the status and profile dialogs, the person card and a
//! person's right-click menu (people.ts `showPerson`/`cardItems`, me.ts `openStatus`/`editStatus`, profiles.ts). Menus
//! and dialogs are the shell's own (`open_menu`, `open_modal`); every choice is a chip or a segment, never a dropdown.
use std::rc::Rc;

use gpui::{
    AnyElement, ClipboardItem, Context, InteractiveElement, IntoElement, ParentElement, PathPromptOptions, Pixels,
    Point, Role, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::*, rgb,
};
use pf_core::people::{
    self, ABOUT_MAX, CHAT_FONTS, ClearAfter, DND_FOR, NAME_COLORS, NAME_FONTS, Shown, band_of, chips, last_seen,
};
use pf_core::{Command, OfflineVm, PersonVm};
use pf_proto::{AdminReq, MemberId, Ms, Presence, Profile};

use super::Shell;
use super::people::{avatar, days_ago, font_family, next_midnight, now_ms, styled_name};
use crate::me::avatar_from;
use crate::palette::pal;
use crate::widgets::MenuItem;
use crate::widgets::a11y::focus_ring;
use crate::widgets::button::icon_btn;
use crate::widgets::button::pick;
use crate::widgets::popover::popover_frame;
use crate::widgets::{EmojiGrid, emoji_grid};

/// A dialog of ours that saves when it closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pending {
    Profile,
    Status,
}

/// A menu row that runs `f` on the shell.
fn act(
    cx: &mut Context<Shell>,
    label: impl Into<SharedString>,
    f: impl Fn(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
) -> MenuItem {
    let t = cx.weak_entity();
    MenuItem::new(label, move |w, cx| {
        t.update(cx, |s, cx| f(s, w, cx)).ok();
    })
}

fn btn(id: impl Into<SharedString>, label: impl Into<SharedString>, primary: bool) -> crate::widgets::motion::Eased {
    pick(gpui::ElementId::Name(id.into()), label.into(), primary)
}

/// A card's picture, over the band's edge, and name.
fn card_body(name: &str, pic: Option<&str>, shown: Shown, profile: Option<&Profile>) -> gpui::Div {
    let ring = div()
        .p_1()
        .rounded_full()
        .bg(rgb(pal().panel))
        .w(gpui::rems(80. / 16.))
        .child(avatar(name, pic, Some(shown), 72.));
    div()
        .px_3()
        .mt(gpui::rems(-36. / 16.))
        .flex()
        .flex_col()
        .gap_1()
        .child(ring)
        .child(styled_name(name, profile).text_size(gpui::rems(18. / 16.)))
}

/// One segment of a row of choices: lit when picked.
fn segment(id: String, label: impl Into<SharedString>, on: bool) -> crate::widgets::motion::Eased {
    btn(id, label, on).role(Role::RadioButton).aria_selected(on)
}

fn section(title: impl Into<SharedString>) -> gpui::Div {
    div()
        .pt_2()
        .text_color(rgb(pal().muted))
        .text_size(gpui::rems(12. / 16.))
        .child(title.into())
}

/// The Clear after segments: `Until <time>` while one is set (keeps it: `None`), then each choice.
fn clear_row(
    id: &'static str,
    until: Option<u64>,
    picked: Option<ClearAfter>,
    pick: impl Fn(&mut Shell, Option<ClearAfter>) + 'static,
    cx: &mut Context<Shell>,
) -> gpui::Div {
    let pick = Rc::new(pick);
    let keep = until.map(|t| (None, format!("Until {}", super::time::clock(&Ms(t)))));
    let all = keep
        .into_iter()
        .chain(ClearAfter::ALL.iter().map(|a| (Some(*a), a.label().to_string())));
    div().flex().flex_wrap().gap_1().children(all.map(|(a, label)| {
        let p = pick.clone();
        segment(format!("{id}-{label}"), label, picked == a).on_click(cx.listener(move |s, _, _, cx| {
            p(s, a);
            cx.notify();
        }))
    }))
}

impl Shell {
    /// Your picture: Online, Idle, Do Not Disturb (for a while), Invisible, then your custom status and Edit profile.
    pub(super) fn open_status_menu(&mut self, at: Point<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        let st = self.people_ui.me.me.status.clone();
        let pick = |p: Option<Presence>, after: ClearAfter| {
            move |s: &mut Shell, _: &mut Window, cx: &mut Context<Shell>| {
                s.set_presence(p.clone(), after.at(now_ms(), next_midnight()));
                cx.notify();
            }
        };
        let mut dnd: Vec<MenuItem> = DND_FOR
            .iter()
            .map(|(after, text)| act(cx, *text, pick(Some(Presence::Dnd), *after)))
            .collect();
        dnd.push(act(cx, "Custom…", |s, w, cx| {
            if !s.people_ui.me.me.status.dnd() {
                s.set_presence(Some(Presence::Dnd), None);
            }
            s.open_status_dialog(w, cx);
        }));
        let until = st
            .presence_until
            .map(|t| format!("Until {}", super::time::clock(&Ms(t))));
        let desc = |p: Option<Presence>, d: &'static str| {
            if st.presence == p && p.is_some() {
                until.clone().unwrap_or_else(|| d.into())
            } else {
                d.into()
            }
        };
        let custom = people::status_line(Some(&st.emoji), Some(&st.text), None);
        let custom = if custom.is_empty() {
            act(cx, "Set a custom status", Shell::open_status_dialog)
        } else {
            act(cx, custom, Shell::open_status_dialog).hint("Edit")
        };
        let items = vec![
            act(cx, "Online", pick(None, ClearAfter::Never)).checked(st.presence.is_none()),
            act(cx, "Idle", pick(Some(Presence::Idle), ClearAfter::Never))
                .hint(desc(Some(Presence::Idle), "Shown as away"))
                .checked(st.presence == Some(Presence::Idle)),
            MenuItem::sub("Do Not Disturb", dnd)
                .hint(desc(Some(Presence::Dnd), "No sounds or pop-ups"))
                .checked(st.dnd()),
            act(cx, "Invisible", pick(Some(Presence::Invisible), ClearAfter::Never))
                .hint(desc(Some(Presence::Invisible), "Shown as offline"))
                .checked(st.presence == Some(Presence::Invisible)),
            custom,
            act(cx, "Edit profile", Shell::open_profile),
        ];
        self.open_menu("Your status", at, items, w, cx);
    }

    pub(super) fn set_presence(&mut self, p: Option<Presence>, until: Option<u64>) {
        self.my_status().set_presence(p, until);
        self.save_me();
        self.send_status(false);
    }

    /// Right-click a person: Profile, Message, Mention, Copy name, Volume, Mute for me; an admin's Make admin, Kick and
    /// Ban.
    pub(super) fn person_menu(&mut self, id: &MemberId, at: Point<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.person(id).cloned() else { return };
        let id = p.id.clone();
        let mut items = vec![act(cx, "Profile", move |s, w, cx| s.open_person(&id, w, cx))];
        if !p.is_me {
            let id = p.id.clone();
            items.push(act(cx, "Message", move |s, _, cx| s.open_dm(&id, cx)));
            let id = p.id.clone();
            let block = if self.is_blocked(&p) { "Unblock" } else { "Block" };
            items.push(act(cx, block, move |s, _, cx| s.toggle_block(&id, cx)));
        }
        items.extend(self.shared_items(&p, true, cx));
        self.open_menu(p.name.clone(), at, items, w, cx);
    }

    /// What the card's ⋯ and the right-click menu share: Mention, Copy name, Mute for me and an admin's moderation.
    /// `volume`: a Volume row opening the card (its fader), for the right-click menu.
    fn shared_items(&self, p: &PersonVm, volume: bool, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let (name, n2) = (p.name.clone(), p.name.clone());
        let mut items = vec![
            act(cx, "Mention", move |s, w, cx| {
                let text = s.message.read(cx).text().to_string();
                let gap = if text.is_empty() || text.ends_with(' ') {
                    ""
                } else {
                    " "
                };
                let value = format!("{text}{gap}@{name} ");
                // as typed: the draft keeps it
                s.message.update(cx, |t, cx| {
                    t.apply(
                        pf_core::chat::compose::Edit::new(&value, value.len(), value.len()),
                        w,
                        cx,
                    );
                });
                s.close_card(cx);
                s.inbox.shown = false;
                s.focus = Some(super::Focus::Message);
            }),
            act(cx, "Copy name", move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(n2.clone()));
            }),
        ];
        items.extend(self.invite_items(p, cx));
        if !p.is_me {
            if volume && p.voice != pf_proto::Voice::Out {
                let id = p.id.clone();
                items.push(act(cx, "Volume…", move |s, w, cx| s.open_person(&id, w, cx)));
            }
            let (name, ears) = (p.name.clone(), p.ears);
            items.push(
                act(cx, "Mute for me", move |s, _, _| {
                    let ears = pf_core::Ears {
                        muted: !ears.muted,
                        ..ears
                    };
                    s.send_command(Command::SetEars {
                        name: name.clone(),
                        ears,
                    });
                })
                .checked(p.ears.muted),
            );
        }
        if !self.am_admin() || p.is_me {
            return items;
        }
        if p.voice != pf_proto::Voice::Out {
            let id = self.voice_people().call_id(&p.id).clone();
            items.push(act(cx, "Disconnect from voice", move |s, _, _| {
                s.send_command(Command::Admin(AdminReq::Disconnect { id: id.clone() }));
            }));
        }
        let (id, admin) = (p.id.clone(), p.admin);
        items.push(act(
            cx,
            if admin { "Remove admin" } else { "Make admin" },
            move |s, _, _| {
                let id = id.clone();
                s.send_command(Command::Admin(if admin {
                    AdminReq::Unadmin { id }
                } else {
                    AdminReq::Admin { id }
                }));
            },
        ));
        if !admin {
            for ban in [false, true] {
                let (id, name) = (p.id.clone(), p.name.clone());
                let label = if ban { "Ban…" } else { "Kick…" };
                items.push(act(cx, label, move |s, _, cx| s.confirm_remove(&id, &name, ban, cx)).danger());
            }
        }
        items
    }

    /// Kick and Ban ask first, in Settings' words.
    fn confirm_remove(&mut self, id: &MemberId, name: &str, ban: bool, cx: &mut Context<Self>) {
        let id = id.clone();
        let then = move |s: &mut Self, cx: &mut Context<Self>| {
            s.send_command(Command::Admin(if ban {
                AdminReq::Ban { id }
            } else {
                AdminReq::Kick { id }
            }));
            s.close_card(cx);
        };
        self.ask(remove_question(name, ban), if ban { "Ban" } else { "Kick" }, then, cx);
    }

    pub(super) fn open_profile(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let about = self
            .people_ui
            .me
            .me
            .profile
            .as_ref()
            .and_then(|p| p.about.clone())
            .unwrap_or_default();
        self.people_ui.about.update(cx, |t, cx| t.set_text(&about, cx));
        self.close_card(cx);
        self.people_ui.pending = Some(Pending::Profile);
        self.open_modal("Your profile", |s, _, cx| s.profile_body(cx), w, cx);
    }

    pub(super) fn open_status_dialog(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let st = self.people_ui.me.me.status.clone();
        self.people_ui.status_text.update(cx, |t, cx| t.set_text(&st.text, cx));
        self.people_ui.emoji_search.update(cx, |t, cx| t.set_text("", cx));
        self.people_ui.emoji_pick.clone_from(&st.emoji);
        // a time it has is kept unless another is picked
        self.people_ui.presence_after = st.presence_until.is_none().then_some(ClearAfter::Never);
        self.people_ui.custom_after = st.status_until.is_none().then_some(ClearAfter::Never);
        self.people_ui.pending = Some(Pending::Status);
        self.open_modal("Your status", |s, _, cx| s.status_body(cx), w, cx);
    }

    /// Our dialogs save when they close (×, Escape, a click outside), whichever way that was.
    fn people_dialog_closed(&mut self, cx: &mut Context<Self>) {
        if self.modal.is_some() {
            return;
        }
        match self.people_ui.pending.take() {
            Some(Pending::Profile) => {
                let about = self.people_ui.about.read(cx).text().to_string();
                self.about_typed(&about, cx);
            }
            Some(Pending::Status) => self.save_custom(cx),
            None => {}
        }
    }

    /// The custom status as typed, kept until its Clear after.
    pub(super) fn save_custom(&mut self, cx: &mut Context<Self>) {
        let text = self.people_ui.status_text.read(cx).text().to_string();
        let emoji = self.people_ui.emoji_pick.clone();
        let after = self.people_ui.custom_after;
        let st = self.my_status();
        if st.text == text.trim() && st.emoji == emoji.trim() && after.is_none() {
            return;
        }
        let until = after.map_or(st.status_until, |a| a.at(now_ms(), next_midnight()));
        st.set_custom(&text, &emoji, until);
        self.save_me();
        self.send_status(false);
    }

    /// Keeps the profile and sends it (the core sends at most once per 2.1 s).
    fn edit_profile(&mut self, f: impl FnOnce(&mut Profile), cx: &mut Context<Self>) {
        let p = self.people_ui.me.me.profile.get_or_insert(Profile {
            color: None,
            font: None,
            about: None,
        });
        let was = p.clone();
        f(p);
        if *p != was {
            let p = p.clone();
            self.save_me();
            self.send_command(Command::SetProfile(p));
        }
        cx.notify();
    }

    /// About me as typed, cut to its length.
    pub(super) fn about_typed(&mut self, text: &str, cx: &mut Context<Self>) {
        let about: String = text.trim().chars().take(ABOUT_MAX).collect();
        self.edit_profile(|p| p.about = (!about.is_empty()).then_some(about), cx);
    }

    fn pick_picture(cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let pic = cx
                .background_spawn(async move { std::fs::read(&path).ok().and_then(|b| avatar_from(&b).ok()) })
                .await;
            this.update(cx, |s, cx| {
                match pic {
                    Some(p) => s.apply_picture(Some(p)),
                    None => s.notice = Some("Couldn't read that picture. Try a JPEG or PNG.".into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn apply_picture(&mut self, pic: Option<String>) {
        self.people_ui.me.me.pic.clone_from(&pic);
        self.save_me();
        self.send_command(Command::SetAvatar(pic));
    }

    /// The chat font chosen on this device, as a family name (the message list is drawn in it).
    pub(crate) fn chat_font(&self) -> Option<&'static str> {
        self.people_ui.me.me.chat_font.as_deref().map(font_family)
    }

    /// Saves a closed dialog of ours; the person card over the room view, when one is open.
    pub(super) fn render_people_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.people_dialog_closed(cx);
        let card = self.people_ui.card.clone();
        // they left: the card goes
        if card.as_ref().is_some_and(|id| self.person(id).is_none()) {
            self.close_card(cx);
        }
        let offline = (self.people_ui.offline_card.as_ref())
            .and_then(|who| self.people.offline.iter().find(|o| o.who == *who))
            .cloned();
        // they came in: their card is the member list's now
        if offline.is_none() && self.people_ui.offline_card.is_some() {
            self.close_card(cx);
        }
        let open = self.people_ui.card.is_some() || offline.is_some();
        let first = self.people_ui.card_focus.first.clone();
        self.people_ui.card_focus.settle(window, cx, open, Some(&first));
        if let Some(o) = offline {
            return Some(self.render_offline_card(&o, cx));
        }
        let id = self.people_ui.card.clone()?;
        self.render_card(&id, window, cx)
    }

    /// The card of someone in the Offline list: Message, and Invite to… (the invite waits for them, #548).
    fn render_offline_card(&mut self, o: &OfflineVm, cx: &mut Context<Self>) -> AnyElement {
        let (who, name) = (o.who.clone(), o.name.clone());
        let message = btn("card-message", "Message", true)
            .flex_1()
            .on_click(cx.listener(move |s, _, _, cx| {
                // an account's inbox key is its who
                s.inbox.core.open(&who, &name);
                s.open_conversation(Some(who.clone()), cx);
            }));
        let (who, name) = (o.who.clone(), o.name.clone());
        let invite = (!self.invite_rooms(&o.who, cx).is_empty()).then(|| {
            btn("card-invite", "Invite to…", false).on_click(cx.listener(move |s, e: &gpui::ClickEvent, w, cx| {
                let items = s.invite_rooms(&who, cx);
                s.open_menu(format!("Invite {name} to…"), e.position(), items, w, cx);
            }))
        });
        let body = card_body(&o.name, o.pic.as_deref(), Shown::Offline, None)
            .child(div().text_color(rgb(pal().muted)).child(last_seen(days_ago(o.seen.0))))
            .child(div().flex().gap_2().py_2().child(message).children(invite));
        self.card_shell(&o.name, None, body, cx)
    }

    /// The person card: a band in their colour, a bigger picture with its dot, name, status, about me, chips; Message
    /// and ⋯; the voice part (#1011's: delay, Volume, Ring).
    /// Their ring lasts `RING_MS`: the card says it's ringing for that long, then offers it again.
    fn said_ringing(&mut self, to: MemberId, cx: &mut Context<Self>) {
        let ringing = std::time::Duration::from_millis(super::call_model::RING_MS);
        self.rang = Some((to, std::time::Instant::now() + ringing));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ringing).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn render_card(&mut self, id: &MemberId, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.person(id)?.clone();
        let shown = people::presence_of(p.presence.as_ref());
        let about = p.profile.as_ref().and_then(|x| x.about.clone()).unwrap_or_default();
        let chip_row = chips(&p).into_iter().map(chip);
        let line = people::shown_line(&p);
        let (id1, p2) = (p.id.clone(), p.clone());
        let more = icon_btn("card-more", "ellipsis", format!("More for {}", p.name), None)
            .bg(rgb(pal().row))
            .on_click(cx.listener(move |s, e: &gpui::ClickEvent, w, cx| {
                let items = s.shared_items(&p2, false, cx);
                s.open_menu(p2.name.clone(), e.position(), items, w, cx);
            }));
        let message = btn("card-message", "Message", true)
            .flex_1()
            .on_click(cx.listener(move |s, _, _, cx| s.open_dm(&id1, cx)));
        let t = cx.weak_entity();
        let on: super::call_view::OnAction = Rc::new(move |a, _, cx| {
            t.update(cx, |s, cx| {
                if let super::call_model::CallAction::Ring(to) = &a {
                    s.said_ringing(to.clone(), cx);
                }
                if let Some(c) = a.command() {
                    s.send_command(c);
                }
                cx.notify();
            })
            .ok();
        });
        let voice = super::ears::card_voice(&self.people, self.view_feed(), &p.id, now_ms()).map(|mut vm| {
            let now = std::time::Instant::now();
            vm.ringing = (self.rang.as_ref()).is_some_and(|(id, until)| *id == p.id && now < *until);
            super::ears::draw_card_voice(&vm, &p.id, &p.name, &on, window, cx)
        });
        let body = card_body(&p.name, p.pic.as_deref(), shown, p.profile.as_ref())
            .when(!line.is_empty() && shown != Shown::Offline, |d| {
                d.child(div().text_color(rgb(pal().muted)).child(line))
            })
            .when(!about.is_empty(), |d| d.child(div().child(about)))
            .child(div().flex().flex_wrap().gap_1().children(chip_row))
            .children(self.render_also_in(&p, cx))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .py_2()
                    .child(message)
                    .children(self.camera_full_screen(&p.id, cx))
                    .child(more),
            )
            .children(voice);
        Some(self.card_shell(&p.name, p.profile.as_ref(), body, cx))
    }

    /// The card's frame: a band in their colour over `body`, where it was opened; a press outside or Escape closes it.
    fn card_shell(&self, name: &str, profile: Option<&Profile>, body: gpui::Div, cx: &mut Context<Self>) -> AnyElement {
        let card = popover_frame("person-card", name.to_owned())
            .track_focus(&self.people_ui.card_focus.first)
            .w(gpui::rems(300. / 16.))
            .text_size(gpui::rems(1.))
            .pb_2()
            .border_1()
            .border_color(rgb(pal().row))
            .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                if s.menu.is_none() && s.modal.is_none() && s.confirm.is_none() {
                    s.close_card(cx);
                }
            }))
            .on_key_down(cx.listener(|s, e: &gpui::KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && s.menu.is_none() {
                    s.close_card(cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .h(gpui::rems(48. / 16.))
                    .rounded_t_lg()
                    .bg(rgb(band_of(name, profile))),
            )
            .child(body);
        match self.people_ui.card_at {
            Some(at) => gpui::anchored()
                .position(at)
                .snap_to_window()
                .child(card)
                .into_any_element(),
            None => card
                .absolute()
                .top(gpui::rems(48. / 16.))
                .left(gpui::rems(210. / 16.))
                .into_any_element(),
        }
    }

    fn status_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let st = self.people_ui.me.me.status.clone();
        let presences = [
            (None, "Online"),
            (Some(Presence::Idle), "Idle"),
            (Some(Presence::Dnd), "Do Not Disturb"),
            (Some(Presence::Invisible), "Invisible"),
        ];
        let status = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .children(presences.into_iter().map(|(p, label)| {
                let on = st.presence == p;
                segment(format!("presence-{label}"), label, on).on_click(cx.listener(move |s, _, _, cx| {
                    let after = s.people_ui.presence_after.unwrap_or(ClearAfter::Never);
                    s.people_ui.presence_after = Some(after);
                    s.set_presence(p.clone(), after.at(now_ms(), next_midnight()));
                    cx.notify();
                }))
            }));
        let presence_clear = clear_row(
            "presence-after",
            st.presence_until,
            self.people_ui.presence_after,
            |s, a| {
                if let Some(a) = a {
                    s.people_ui.presence_after = Some(a);
                    let p = s.people_ui.me.me.status.presence.clone();
                    s.set_presence(p, a.at(now_ms(), next_midnight()));
                }
            },
            cx,
        );
        let custom_clear = clear_row(
            "custom-after",
            st.status_until,
            self.people_ui.custom_after,
            |s, a| s.people_ui.custom_after = a,
            cx,
        );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(section("Status"))
            .child(status)
            .when(st.presence.is_some(), |d| {
                d.child(section("Clear after")).child(presence_clear)
            })
            .child(section(format!(
                "Custom status (up to {} characters)",
                people::STATUS_MAX
            )))
            .child(self.people_ui.status_text.clone())
            .child(self.status_emoji_picker(cx))
            .child(section("Clear after"))
            .child(custom_clear)
            .child(
                btn("status-clear", "Clear the custom status", false).on_click(cx.listener(|s, _, w, cx| {
                    s.people_ui.status_text.update(cx, |t, cx| t.set_text("", cx));
                    s.people_ui.emoji_pick.clear();
                    s.close_modal(w, cx);
                })),
            )
            .into_any_element()
    }

    /// The custom status's emoji: None or one picked from a searchable grid (never typed text).
    fn status_emoji_picker(&self, cx: &mut Context<Self>) -> gpui::Div {
        let pick = self.people_ui.emoji_pick.clone();
        let none =
            segment("status-emoji-none".into(), "No emoji", pick.is_empty()).on_click(cx.listener(|s, _, _, cx| {
                s.people_ui.emoji_pick.clear();
                cx.notify();
            }));
        let (tabbed, chosen) = (cx.weak_entity(), cx.weak_entity());
        // a status's emoji is one of Unicode's, so no room ones
        let grid = EmojiGrid {
            search: self.people_ui.emoji_search.read(cx).text(),
            room: &[],
            tab: self.people_ui.emoji_tab,
            picked: &pick,
            on_tab: Rc::new(move |i, _, cx| {
                tabbed
                    .update(cx, |s, cx| {
                        s.people_ui.emoji_tab = i;
                        cx.notify();
                    })
                    .ok();
            }),
            on_pick: Rc::new(move |e, _, cx| {
                chosen
                    .update(cx, |s, cx| {
                        s.people_ui.emoji_pick = e.to_string();
                        cx.notify();
                    })
                    .ok();
            }),
        };
        let grid = emoji_grid(&grid, |_| None);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children((!pick.is_empty()).then(|| div().text_size(gpui::rems(24. / 16.)).child(pick)))
                    .child(none),
            )
            .child(self.people_ui.emoji_search.clone())
            .child(grid)
    }

    fn swatch(&self, key: Option<&'static str>, color: u32, cx: &mut Context<Self>) -> AnyElement {
        let on = self.people_ui.me.me.profile.as_ref().and_then(|p| p.color.as_deref()) == key;
        focus_ring(
            div()
                .id(SharedString::from(format!("color-{}", key.unwrap_or("none"))))
                .role(Role::RadioButton)
                .aria_label(key.unwrap_or("Default colour").to_string())
                .aria_selected(on)
                .focusable()
                .tab_stop(true),
        )
        .size(gpui::rems(24. / 16.))
        .rounded_full()
        .bg(rgb(color))
        .when(on, |d| d.border_2().border_color(rgb(pal().text)))
        .on_click(cx.listener(move |s, _, _, cx| s.edit_profile(|p| p.color = key.map(String::from), cx)))
        .into_any_element()
    }

    /// A row of font chips, each drawn in its own font; `chat`: the chat font (this device only), else the name font.
    fn font_row(&self, chat: bool, cx: &mut Context<Self>) -> AnyElement {
        let me = &self.people_ui.me.me;
        let now = if chat {
            me.chat_font.clone()
        } else {
            me.profile.as_ref().and_then(|p| p.font.clone())
        };
        let keys: &[&'static str] = if chat { &CHAT_FONTS } else { &NAME_FONTS };
        let all = std::iter::once(None).chain(keys.iter().map(|k| Some(*k)));
        let chips: Vec<AnyElement> = all
            .map(|key| {
                let label = key.unwrap_or("Default");
                let id = format!("{}-font-{label}", if chat { "chat" } else { "name" });
                segment(id, label, now.as_deref() == key)
                    .when_some(key, |d, k| d.font_family(font_family(k)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if chat {
                            s.people_ui.me.me.chat_font = key.map(String::from);
                            s.save_me();
                            cx.notify();
                        } else {
                            s.edit_profile(|p| p.font = key.map(String::from), cx);
                        }
                    }))
                    .into_any_element()
            })
            .collect();
        div().flex().flex_wrap().gap_1().children(chips).into_any_element()
    }

    fn profile_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let me = self.people_ui.me.me.clone();
        let name = self
            .me_person()
            .map_or_else(|| self.saved.name.clone(), |p| p.name.clone());
        let mut colors = vec![self.swatch(None, pal().text, cx)];
        for (k, c) in NAME_COLORS {
            colors.push(self.swatch(Some(k), c, cx));
        }
        let choose =
            btn("pic-pick", "Choose picture…", true).on_click(cx.listener(|_, _, _, cx| Self::pick_picture(cx)));
        let picture = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(styled_name(&name, me.profile.as_ref()).text_size(gpui::rems(18. / 16.)))
            .child(choose)
            .when(me.pic.is_some(), |d| {
                d.child(
                    btn("pic-remove", "Remove picture", false).on_click(cx.listener(|s, _, _, cx| {
                        s.apply_picture(None);
                        cx.notify();
                    })),
                )
            });
        let daw = super::settings::switch(
            "show-daw",
            "Show the DAW you're in",
            "",
            me.status.show_daw,
            Box::new(cx.listener(|s, _, _, cx| {
                let st = s.my_status();
                st.show_daw = !st.show_daw;
                s.save_me();
                s.send_status(false);
                cx.notify();
            })),
        );
        div()
            .id("profile-body")
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(avatar(&name, me.pic.as_deref(), Some(self.my_shown()), 80.))
                    .child(picture),
            )
            .child(section("Name colour"))
            .child(div().flex().flex_wrap().gap_1().children(colors))
            .child(section("Name font"))
            .child(self.font_row(false, cx))
            .child(section(format!("About me (up to {ABOUT_MAX} characters)")))
            .child(self.people_ui.about.clone())
            .child(section("Chat font (only you see it)"))
            .child(self.font_row(true, cx))
            .child(section("Status"))
            .child(daw)
            .child(
                div()
                    .text_size(gpui::rems(12. / 16.))
                    .text_color(rgb(pal().muted))
                    .child("Friends see \"In Reaper\" (or whichever known DAW is open) under your name."),
            )
            .into_any_element()
    }
}

/// One of the card's chips (voice, delay, Admin).
fn chip(c: people::Chip) -> gpui::Div {
    let fg = match c.tone {
        people::Tone::Green => pal().positive,
        people::Tone::Amber => pal().caution,
        people::Tone::Red => pal().error,
        people::Tone::Plain | people::Tone::Low => pal().muted,
    };
    div()
        .px_2()
        .rounded_md()
        .bg(rgb(pal().bg))
        .text_color(rgb(fg))
        .text_size(gpui::rems(12. / 16.))
        .child(c.text)
}

/// What Kick and Ban do, said the same way everywhere.
pub(super) fn remove_question(name: &str, ban: bool) -> String {
    if ban {
        format!("Ban {name}? Nobody on their internet connection can join until you let everyone banned back in.")
    } else {
        format!("Kick {name}? They can rejoin with the password.")
    }
}
