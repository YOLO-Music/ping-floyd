//! You and one person (#998): the status menu from your picture, the custom status and profile dialogs, the person card
//! and a person's right-click menu (people.ts `showPerson`/`cardItems`, me.ts `openStatus`/`editStatus`, profiles.ts).
//! Menus and dialogs are the shell's own (`open_menu`, `open_dialog`).
use gpui::{
    AnyElement, ClipboardItem, Context, InteractiveElement, IntoElement, ParentElement, PathPromptOptions, Pixels,
    Point, Role, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::*, px, rgb,
};
use pf_core::people::{self, ABOUT_MAX, CHAT_FONTS, ClearAfter, DND_FOR, NAME_COLORS, NAME_FONTS, band_of, chips};
use pf_core::{Command, PersonVm};
use pf_proto::{AdminReq, MemberId, Presence, Profile};

use super::people::{avatar, font_family, next_midnight, now_ms, styled_name};
use super::{ERROR, PANEL, Shell};
use crate::me::avatar_from;
use crate::widgets::MenuItem;

const MUTED: u32 = 0x00a6_adc8;
const RAISED: u32 = 0x0024_2536;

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

fn btn(id: impl Into<SharedString>, label: impl Into<SharedString>, primary: bool) -> gpui::Stateful<gpui::Div> {
    let label = label.into();
    div()
        .id(gpui::ElementId::Name(id.into()))
        .role(Role::Button)
        .aria_label(label.clone())
        .focusable()
        .tab_stop(true)
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(if primary { 0x0089_b4fa } else { 0x0045_475a }))
        .text_color(rgb(if primary { 0x001e_1e2e } else { 0x00cd_d6f4 }))
        .child(label)
}

fn empty_profile() -> Profile {
    Profile {
        color: None,
        font: None,
        about: None,
    }
}

impl Shell {
    /// Your picture: Online, Idle, Do Not Disturb (for a while), Invisible, then your custom status and Edit profile.
    pub(super) fn open_status_menu(&mut self, at: Point<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        let st = self.people_ui.me.me.status.clone();
        let pick = |p: Option<Presence>, after: ClearAfter| {
            move |s: &mut Shell, _: &mut Window, _: &mut Context<Shell>| {
                let until = after.at(now_ms(), next_midnight());
                s.my_status().set_presence(p.clone(), until);
                s.save_me();
                s.send_status(false);
            }
        };
        let dnd: Vec<MenuItem> = DND_FOR
            .iter()
            .map(|(after, text)| act(cx, *text, pick(Some(Presence::Dnd), *after)))
            .collect();
        let custom = people::status_line(Some(&st.emoji), Some(&st.text), None);
        let custom = if custom.is_empty() {
            act(cx, "Set a custom status", Shell::open_status_dialog)
        } else {
            act(cx, custom, Shell::open_status_dialog).hint("Edit")
        };
        let items = vec![
            act(cx, "Online", pick(None, ClearAfter::Never)).checked(st.presence.is_none()),
            act(cx, "Idle", pick(Some(Presence::Idle), ClearAfter::Never))
                .hint("Shown as away")
                .checked(st.presence == Some(Presence::Idle)),
            MenuItem::sub("Do Not Disturb", dnd)
                .hint("No sounds or pop-ups")
                .checked(st.dnd()),
            act(cx, "Invisible", pick(Some(Presence::Invisible), ClearAfter::Never))
                .hint("Shown as offline")
                .checked(st.presence == Some(Presence::Invisible)),
            custom,
            act(cx, "Edit profile", Shell::open_profile),
        ];
        self.open_menu("Your status", at, items, w, cx);
    }

    /// Right-click a person: Profile, Message, Mention, Copy name; an admin's Make admin, Kick and Ban.
    pub(super) fn person_menu(&mut self, id: &MemberId, at: Point<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.person(id).cloned() else { return };
        let (id, me) = (p.id.clone(), p.is_me);
        let mut items = vec![act(cx, "Profile", move |s, w, cx| {
            if me {
                s.open_profile(w, cx);
            } else {
                s.people_ui.card = Some(id.clone());
                cx.notify();
            }
        })];
        if !p.is_me {
            let id = p.id.clone();
            items.push(act(cx, "Message", move |s, _, cx| s.open_dm(&id, cx)));
        }
        items.extend(self.shared_items(&p, cx));
        self.open_menu(p.name.clone(), at, items, w, cx);
    }

    /// What the card's ⋯ and the right-click menu share: Mention, Copy name and an admin's moderation.
    fn shared_items(&self, p: &PersonVm, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let (name, n2) = (p.name.clone(), p.name.clone());
        let mut items = vec![
            act(cx, "Mention", move |s, _, cx| {
                let text = s.message.read(cx).text().to_string();
                let gap = if text.is_empty() || text.ends_with(' ') {
                    ""
                } else {
                    " "
                };
                s.message
                    .update(cx, |t, cx| t.set_text(&format!("{text}{gap}@{name} "), cx));
                s.people_ui.card = None;
                s.people_ui.dm = None;
                cx.notify();
            }),
            act(cx, "Copy name", move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(n2.clone()));
            }),
        ];
        if !self.am_admin() || p.is_me {
            return items;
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
                let label = if ban { "Ban…" } else { "Kick" };
                items.push(act(cx, label, move |s, w, cx| s.confirm_remove(&id, &name, ban, w, cx)).danger());
            }
        }
        items
    }

    /// Kick and Ban ask first.
    fn confirm_remove(&mut self, id: &MemberId, name: &str, ban: bool, w: &mut Window, cx: &mut Context<Self>) {
        let id = id.clone();
        let title = if ban {
            format!("Ban {name}?")
        } else {
            format!("Kick {name}?")
        };
        let body = move |_: &mut Shell, _: &mut Window, cx: &mut Context<Shell>| {
            let line = if ban {
                "They can't come back until an admin unbans them."
            } else {
                "They can join again."
            };
            let id = id.clone();
            let go = btn("confirm-go", if ban { "Ban" } else { "Kick" }, true)
                .bg(rgb(ERROR))
                .on_click(cx.listener(move |s, _, w, cx| {
                    let id = id.clone();
                    s.send_command(Command::Admin(if ban {
                        AdminReq::Ban { id }
                    } else {
                        AdminReq::Kick { id }
                    }));
                    s.people_ui.card = None;
                    s.close_dialog(w, cx);
                }));
            let cancel =
                btn("confirm-cancel", "Cancel", false).on_click(cx.listener(|s, _, w, cx| s.close_dialog(w, cx)));
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(line)
                .child(div().flex().justify_end().gap_2().child(cancel).child(go))
                .into_any_element()
        };
        self.open_dialog(title, body, w, cx);
    }

    pub(super) fn open_profile(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let me = &self.people_ui.me.me;
        let about = me.profile.as_ref().and_then(|p| p.about.clone()).unwrap_or_default();
        self.people_ui.about.update(cx, |t, cx| t.set_text(&about, cx));
        self.people_ui.card = None;
        self.people_ui.pending = Some(Pending::Profile);
        self.open_dialog("Your profile", |s, _, cx| s.profile_body(cx), w, cx);
    }

    fn open_status_dialog(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let st = self.people_ui.me.me.status.clone();
        self.people_ui.status_text.update(cx, |t, cx| t.set_text(&st.text, cx));
        self.people_ui
            .status_emoji
            .update(cx, |t, cx| t.set_text(&st.emoji, cx));
        self.people_ui.clear_after = ClearAfter::Never;
        self.people_ui.pending = Some(Pending::Status);
        self.open_dialog("Custom status", |s, _, cx| s.status_body(cx), w, cx);
    }

    /// Our dialogs save when they close (×, Escape, a click outside), whichever way that was.
    fn people_dialog_closed(&mut self, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
        match self.people_ui.pending.take() {
            Some(Pending::Profile) => {
                let about = self.people_ui.about.read(cx).text().to_string();
                self.about_typed(&about, cx);
                self.save_profile();
            }
            Some(Pending::Status) => self.save_custom(cx),
            None => {}
        }
    }

    /// The custom status as typed, kept until its Clear after (unchanged and Never keeps its time).
    pub(super) fn save_custom(&mut self, cx: &mut Context<Self>) {
        let text = self.people_ui.status_text.read(cx).text().to_string();
        let emoji = self.people_ui.status_emoji.read(cx).text().to_string();
        let after = self.people_ui.clear_after;
        let st = self.my_status();
        if st.text == text.trim() && st.emoji == emoji.trim() && after == ClearAfter::Never {
            return;
        }
        self.my_status()
            .set_custom(&text, &emoji, after.at(now_ms(), next_midnight()));
        self.save_me();
        self.send_status(false);
    }

    /// Keeps the profile and sends it (the core sends at most once per 2 s).
    fn save_profile(&mut self) {
        let p = self.people_ui.me.me.profile.clone().unwrap_or_else(empty_profile);
        self.save_me();
        self.send_command(Command::SetProfile(p));
    }

    fn edit_profile(&mut self, f: impl FnOnce(&mut Profile), cx: &mut Context<Self>) {
        f(self.people_ui.me.me.profile.get_or_insert_with(empty_profile));
        cx.notify();
    }

    /// About me as typed, cut to its length.
    pub(super) fn about_typed(&mut self, text: &str, cx: &mut Context<Self>) {
        let about: String = text.chars().take(ABOUT_MAX).collect();
        let about = about.trim().to_string();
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

    /// The chat font chosen on this device, as a family name (chat rows are drawn in it).
    pub(crate) fn chat_font(&self) -> Option<&'static str> {
        self.people_ui.me.me.chat_font.as_deref().map(font_family)
    }

    /// Saves a closed dialog of ours; the person card over the room view, when one is open.
    pub(super) fn render_people_overlays(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.people_dialog_closed(cx);
        let id = self.people_ui.card.clone();
        id.and_then(|id| self.render_card(&id, cx)).into_iter().collect()
    }

    /// The person card: a band in their colour, a bigger picture with its dot, name, status, about me, chips; Message and ⋯.
    fn render_card(&mut self, id: &MemberId, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.person(id)?.clone();
        let shown = people::presence_of(p.presence.as_ref());
        let about = p.profile.as_ref().and_then(|x| x.about.clone()).unwrap_or_default();
        // shortcut: no delay chip or Muted for you yet; they come with calls (#994)
        let chip_row = chips(&p, None, false).into_iter().map(|c| {
            let fg = match c.tone {
                people::Tone::Green => 0x00a6_e3a1,
                people::Tone::Amber => 0x00f9_e2af,
                people::Tone::Red => ERROR,
                people::Tone::Plain | people::Tone::Low => MUTED,
            };
            div()
                .px_2()
                .rounded_md()
                .bg(rgb(RAISED))
                .text_color(rgb(fg))
                .text_size(px(12.))
                .child(c.text)
        });
        let line = people::shown_line(&p);
        let (id1, p2) = (p.id.clone(), p.clone());
        let more = btn("card-more", "⋯", false)
            .aria_label(SharedString::from(format!("More for {}", p.name)))
            .on_click(cx.listener(move |s, e: &gpui::ClickEvent, w, cx| {
                let items = s.shared_items(&p2, cx);
                s.open_menu(p2.name.clone(), e.position(), items, w, cx);
            }));
        let message = btn("card-message", "Message", true)
            .flex_1()
            .on_click(cx.listener(move |s, _, _, cx| s.open_dm(&id1, cx)));
        let ring = div().p_1().rounded_full().bg(rgb(PANEL)).w(px(80.)).child(avatar(
            &p.name,
            p.pic.as_deref(),
            Some(shown),
            72.,
        ));
        let body = div()
            .px_3()
            .mt(px(-36.))
            .flex()
            .flex_col()
            .gap_1()
            .child(ring)
            .child(styled_name(&p.name, p.profile.as_ref()).text_size(px(18.)))
            .when(!line.is_empty(), |d| d.child(div().text_color(rgb(MUTED)).child(line)))
            .when(!about.is_empty(), |d| d.child(div().child(about)))
            .child(div().flex().flex_wrap().gap_1().children(chip_row))
            .when(!p.is_me, |d| {
                d.child(div().flex().gap_2().py_2().child(message).child(more))
            });
        let card = div()
            .id("person-card")
            .role(Role::Dialog)
            .aria_label(p.name.clone())
            .absolute()
            .top(px(48.))
            .left(px(210.))
            .w(px(300.))
            .pb_2()
            .rounded_lg()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(0x0045_475a))
            .occlude()
            .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                if s.menu.is_none() && s.dialog.is_none() {
                    s.people_ui.card = None;
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|s, e: &gpui::KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    s.people_ui.card = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .h(px(48.))
                    .rounded_t_lg()
                    .bg(rgb(band_of(&p.name, p.profile.as_ref()))),
            )
            .child(body);
        Some(card.into_any_element())
    }

    fn status_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let after = self.people_ui.clear_after;
        let keeps = after == ClearAfter::Never && self.people_ui.me.me.status.status_until.is_some();
        let i = ClearAfter::ALL.iter().position(|a| *a == after).unwrap_or(0);
        let next = ClearAfter::ALL[(i + 1) % ClearAfter::ALL.len()];
        let label = if keeps {
            "Clear after: keep its time".to_string()
        } else {
            format!("Clear after: {}", after.label())
        };
        let hint = format!("Up to {} characters", people::STATUS_MAX);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().w(px(80.)).child(self.people_ui.status_emoji.clone()))
            .child(self.people_ui.status_text.clone())
            .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(hint))
            .child(
                btn("status-clear-after", label, false).on_click(cx.listener(move |s, _, _, cx| {
                    s.people_ui.clear_after = next;
                    cx.notify();
                })),
            )
            .child(
                btn("status-clear", "Clear status", false).on_click(cx.listener(|s, _, w, cx| {
                    s.people_ui.status_text.update(cx, |t, cx| t.set_text("", cx));
                    s.people_ui.status_emoji.update(cx, |t, cx| t.set_text("", cx));
                    s.close_dialog(w, cx);
                })),
            )
            .into_any_element()
    }

    fn swatch(&self, key: Option<&'static str>, color: u32, cx: &mut Context<Self>) -> AnyElement {
        let on = self.people_ui.me.me.profile.as_ref().and_then(|p| p.color.as_deref()) == key;
        div()
            .id(SharedString::from(format!("color-{}", key.unwrap_or("none"))))
            .role(Role::RadioButton)
            .aria_label(key.unwrap_or("Default colour").to_string())
            .aria_selected(on)
            .focusable()
            .tab_stop(true)
            .size(px(24.))
            .rounded_full()
            .bg(rgb(color))
            .when(on, |d| d.border_2().border_color(rgb(0x00ff_ffff)))
            .on_click(cx.listener(move |s, _, _, cx| s.edit_profile(|p| p.color = key.map(String::from), cx)))
            .into_any_element()
    }

    /// A row of font choices, each drawn in its own font; `chat`: the chat font, else the name font.
    fn font_row(&self, chat: bool, cx: &mut Context<Self>) -> AnyElement {
        let me = &self.people_ui.me.me;
        let now = if chat {
            me.chat_font.clone()
        } else {
            me.profile.as_ref().and_then(|p| p.font.clone())
        };
        let keys: &[&'static str] = if chat { &CHAT_FONTS } else { &NAME_FONTS };
        let all = std::iter::once(None).chain(keys.iter().map(|k| Some(*k)));
        let buttons: Vec<AnyElement> = all
            .map(|key| {
                let on = now.as_deref() == key;
                let label = key.unwrap_or("Default");
                let id = format!("{}-font-{label}", if chat { "chat" } else { "name" });
                btn(id, label, on)
                    .aria_selected(on)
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
        div().flex().flex_wrap().gap_1().children(buttons).into_any_element()
    }

    fn profile_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let me = self.people_ui.me.me.clone();
        let name = self
            .me_person()
            .map_or_else(|| self.saved.name.clone(), |p| p.name.clone());
        let mut colors = vec![self.swatch(None, 0x00cd_d6f4, cx)];
        for (k, c) in NAME_COLORS {
            colors.push(self.swatch(Some(k), c, cx));
        }
        let daw_on = me.status.show_daw;
        let section = |title: String| div().pt_2().text_color(rgb(MUTED)).text_size(px(12.)).child(title);
        let choose =
            btn("pic-pick", "Choose picture…", true).on_click(cx.listener(|_, _, _, cx| Self::pick_picture(cx)));
        let picture = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(styled_name(&name, me.profile.as_ref()).text_size(px(18.)))
            .child(choose)
            .when(me.pic.is_some(), |d| {
                d.child(
                    btn("pic-remove", "Remove picture", false).on_click(cx.listener(|s, _, _, cx| {
                        s.apply_picture(None);
                        cx.notify();
                    })),
                )
            });
        let daw = btn("show-daw", "Show the DAW you're in", daw_on)
            .role(Role::Switch)
            .aria_toggled(daw_on.into())
            .on_click(cx.listener(|s, _, _, cx| {
                let st = s.my_status();
                st.show_daw = !st.show_daw;
                s.save_me();
                s.send_status(false);
                cx.notify();
            }));
        div()
            .id("profile-body")
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(avatar(&name, me.pic.as_deref(), None, 80.))
                    .child(picture),
            )
            .child(section("Name colour".into()))
            .child(div().flex().flex_wrap().gap_1().children(colors))
            .child(section("Name font".into()))
            .child(self.font_row(false, cx))
            .child(section(format!("About me (up to {ABOUT_MAX} characters)")))
            .child(self.people_ui.about.clone())
            .child(section("Chat font (only you see it)".into()))
            .child(self.font_row(true, cx))
            .child(section("Status".into()))
            .child(daw)
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .child("Friends see \"In Reaper\" (or whichever known DAW is open) under your name."),
            )
            .into_any_element()
    }
}
