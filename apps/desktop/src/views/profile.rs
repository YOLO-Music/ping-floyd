//! You and one person (#998): the status menu from your picture, the custom status and profile dialogs, the person card
//! and a person's right-click menu (people.ts `showPerson`/`cardItems`, me.ts `openStatus`/`editStatus`, profiles.ts).
use std::rc::Rc;

use gpui::{
    AnyElement, ClipboardItem, Context, InteractiveElement, IntoElement, ParentElement, PathPromptOptions, Pixels,
    Point, Role, SharedString, StatefulInteractiveElement, Styled, Window, anchored, deferred, div, prelude::*, px,
    rgb,
};
use pf_core::Command;
use pf_core::people::{
    self, ABOUT_MAX, CHAT_FONTS, ClearAfter, DND_FOR, NAME_COLORS, NAME_FONTS, band_of, chips, presence_of,
};
use pf_proto::{AdminReq, MemberId, Presence, Profile};

use super::people::{avatar, font_family, next_midnight, now_ms, styled_name};
use super::{ERROR, PANEL, Shell};
use crate::me::avatar_from;

const MUTED: u32 = 0x00a6_adc8;
const RAISED: u32 = 0x0024_2536;

type Act = Rc<dyn Fn(&mut Shell, &mut Window, &mut Context<Shell>)>;

/// A menu row: a separator when `text` is empty; `sub` opens a submenu.
#[derive(Clone)]
pub(crate) struct Item {
    text: String,
    check: bool,
    danger: bool,
    act: Option<Act>,
    sub: Vec<Item>,
}

fn item(text: impl Into<String>, act: impl Fn(&mut Shell, &mut Window, &mut Context<Shell>) + 'static) -> Item {
    Item {
        text: text.into(),
        check: false,
        danger: false,
        act: Some(Rc::new(act)),
        sub: Vec::new(),
    }
}

fn sep() -> Item {
    Item {
        text: String::new(),
        check: false,
        danger: false,
        act: None,
        sub: Vec::new(),
    }
}

/// What floats over the room view.
#[derive(Clone, Default)]
pub(crate) enum Overlay {
    #[default]
    None,
    Menu {
        at: Point<Pixels>,
        items: Vec<Item>,
        open_sub: Option<usize>,
    },
    Profile,
    Status,
    /// Kick or Ban someone: asked first.
    Confirm {
        id: MemberId,
        name: String,
        ban: bool,
    },
}

impl Shell {
    fn open_menu_at(&mut self, at: Point<Pixels>, items: Vec<Item>, cx: &mut Context<Self>) {
        self.people_ui.overlay = Overlay::Menu {
            at,
            items,
            open_sub: None,
        };
        cx.notify();
    }

    pub(super) fn close_overlay(&mut self, cx: &mut Context<Self>) {
        if matches!(self.people_ui.overlay, Overlay::Profile) {
            let about = self.people_ui.about.read(cx).text().to_string();
            self.about_typed(&about, cx);
            self.save_profile();
        }
        if matches!(self.people_ui.overlay, Overlay::Status) {
            self.save_custom(cx);
        }
        self.people_ui.overlay = Overlay::None;
        cx.notify();
    }

    /// Your picture: Online, Idle, Do Not Disturb (for a while), Invisible, then your custom status and Edit profile.
    pub(super) fn open_status_menu(&mut self, at: Point<Pixels>, _: &mut Window, cx: &mut Context<Self>) {
        let st = self.people_ui.me.me.status.clone();
        let pick = |p: Option<Presence>, after: ClearAfter| {
            move |s: &mut Shell, _: &mut Window, cx: &mut Context<Shell>| {
                let until = after.at(now_ms(), next_midnight());
                s.my_status().set_presence(p.clone(), until);
                s.save_me();
                s.send_status(false);
                s.close_overlay(cx);
            }
        };
        let mut items = vec![
            Item {
                check: st.presence.is_none(),
                ..item("Online", pick(None, ClearAfter::Never))
            },
            Item {
                check: st.presence == Some(Presence::Idle),
                ..item("Idle: shown as away", pick(Some(Presence::Idle), ClearAfter::Never))
            },
            Item {
                check: st.dnd(),
                sub: DND_FOR
                    .iter()
                    .map(|(after, text)| item(*text, pick(Some(Presence::Dnd), *after)))
                    .collect(),
                ..item("Do Not Disturb: no sounds or pop-ups", |_, _, _| {})
            },
            Item {
                check: st.presence == Some(Presence::Invisible),
                ..item(
                    "Invisible: shown as offline",
                    pick(Some(Presence::Invisible), ClearAfter::Never),
                )
            },
            sep(),
        ];
        items[2].act = None;
        let custom = people::status_line(Some(&st.emoji), Some(&st.text), None);
        let label = if custom.is_empty() {
            "Set a custom status".to_string()
        } else {
            format!("{custom} (Edit)")
        };
        items.push(item(label, |s, _, cx| s.open_status_dialog(cx)));
        items.push(item("Edit profile", |s, _, cx| s.open_profile(cx)));
        self.open_menu_at(at, items, cx);
    }

    /// Right-click a person: Profile, Message, Mention, Copy name; an admin's Make admin, Kick and Ban.
    pub(super) fn person_menu(&mut self, id: &MemberId, at: Point<Pixels>, _: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.person(id).cloned() else { return };
        let mut items = vec![item("Profile", {
            let (id, me) = (p.id.clone(), p.is_me);
            move |s, _, cx| {
                s.people_ui.overlay = Overlay::None;
                if me {
                    s.open_profile(cx);
                } else {
                    s.people_ui.card = Some(id.clone());
                }
            }
        })];
        if !p.is_me {
            let id = p.id.clone();
            items.push(item("Message", move |s, _, cx| {
                s.people_ui.overlay = Overlay::None;
                s.open_dm(&id, cx);
            }));
        }
        items.extend(self.shared_items(&p));
        self.open_menu_at(at, items, cx);
    }

    /// What the card's ⋯ and the right-click menu share: Mention, Copy name and Moderation.
    fn shared_items(&self, p: &pf_core::PersonVm) -> Vec<Item> {
        let name = p.name.clone();
        let mut items = vec![
            item("Mention", {
                let name = name.clone();
                move |s, _, cx| {
                    let text = s.message.read(cx).text().to_string();
                    let gap = if text.is_empty() || text.ends_with(' ') {
                        ""
                    } else {
                        " "
                    };
                    s.message
                        .update(cx, |t, cx| t.set_text(&format!("{text}{gap}@{name} "), cx));
                    s.people_ui.card = None;
                    s.close_overlay(cx);
                }
            }),
            item("Copy name", move |s, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(name.clone()));
                s.close_overlay(cx);
            }),
        ];
        let am_admin = self.me_person().is_some_and(|m| m.admin);
        if am_admin && !p.is_me {
            let (id, admin) = (p.id.clone(), p.admin);
            items.push(sep());
            items.push(item(
                if admin { "Remove admin" } else { "Make admin" },
                move |s, _, cx| {
                    let id = id.clone();
                    s.send_command(Command::Admin(if admin {
                        AdminReq::Unadmin { id }
                    } else {
                        AdminReq::Admin { id }
                    }));
                    s.close_overlay(cx);
                },
            ));
            if !admin {
                for ban in [false, true] {
                    let (id, name) = (p.id.clone(), p.name.clone());
                    items.push(Item {
                        danger: true,
                        ..item(if ban { "Ban…" } else { "Kick" }, move |s, _, cx| {
                            s.people_ui.overlay = Overlay::Confirm {
                                id: id.clone(),
                                name: name.clone(),
                                ban,
                            };
                            cx.notify();
                        })
                    });
                }
            }
        }
        items
    }

    pub(super) fn open_profile(&mut self, cx: &mut Context<Self>) {
        let about = self
            .people_ui
            .me
            .me
            .profile
            .as_ref()
            .and_then(|p| p.about.clone())
            .unwrap_or_default();
        self.people_ui.about.update(cx, |t, cx| t.set_text(&about, cx));
        self.people_ui.card = None;
        self.people_ui.overlay = Overlay::Profile;
        cx.notify();
    }

    fn open_status_dialog(&mut self, cx: &mut Context<Self>) {
        let st = self.people_ui.me.me.status.clone();
        self.people_ui.status_text.update(cx, |t, cx| t.set_text(&st.text, cx));
        self.people_ui
            .status_emoji
            .update(cx, |t, cx| t.set_text(&st.emoji, cx));
        self.people_ui.clear_after = ClearAfter::Never;
        self.people_ui.overlay = Overlay::Status;
        cx.notify();
    }

    /// The custom status as typed, kept until its Clear after (an unchanged one keeps its time).
    fn save_custom(&mut self, cx: &mut Context<Self>) {
        let text = self.people_ui.status_text.read(cx).text().to_string();
        let emoji = self.people_ui.status_emoji.read(cx).text().to_string();
        let st = self.my_status();
        if st.text == text.trim() && st.emoji == emoji.trim() && self.people_ui.clear_after == ClearAfter::Never {
            return;
        }
        let until = self.people_ui.clear_after.at(now_ms(), next_midnight());
        self.my_status().set_custom(&text, &emoji, until);
        self.save_me();
        self.send_status(false);
    }

    /// The Profile dialog closed: keep it and send it (the core sends at most once per 2 s).
    fn save_profile(&mut self) {
        let p = self.people_ui.me.me.profile.clone().unwrap_or(Profile {
            color: None,
            font: None,
            about: None,
        });
        self.save_me();
        self.send_command(Command::SetProfile(p));
    }

    fn edit_profile(&mut self, f: impl FnOnce(&mut Profile), cx: &mut Context<Self>) {
        let p = self.people_ui.me.me.profile.get_or_insert(Profile {
            color: None,
            font: None,
            about: None,
        });
        f(p);
        cx.notify();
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
            this.update(cx, |s, cx| s.set_picture(pic.ok_or(()), cx)).ok();
        })
        .detach();
    }

    /// A picked picture (or `Err` when it couldn't be read), or removing it with `Ok(None)`-like `remove`.
    fn set_picture(&mut self, pic: Result<String, ()>, cx: &mut Context<Self>) {
        match pic {
            Ok(p) => self.apply_picture(Some(p)),
            Err(()) => self.notice = Some("Couldn't read that picture. Try a JPEG or PNG.".into()),
        }
        cx.notify();
    }

    fn apply_picture(&mut self, pic: Option<String>) {
        self.people_ui.me.me.pic.clone_from(&pic);
        self.save_me();
        self.send_command(Command::SetAvatar(pic));
    }

    /// The person card, the menu, the dialogs: drawn over the room view.
    pub(super) fn render_people_overlays(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if let Some(card) = self.people_ui.card.clone().and_then(|id| self.render_card(&id, cx)) {
            out.push(card);
        }
        match self.people_ui.overlay.clone() {
            Overlay::None => {}
            Overlay::Menu { at, items, open_sub } => out.push(Self::render_menu(at, &items, open_sub, cx)),
            Overlay::Profile => out.push(self.render_profile(cx)),
            Overlay::Status => out.push(self.render_status(cx)),
            Overlay::Confirm { id, name, ban } => out.push(Self::render_confirm(&id, &name, ban, cx)),
        }
        out
    }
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

/// A modal card in the middle, the room dimmed; a click outside or Escape closes it.
fn dialog(id: &'static str, title: &str, body: impl IntoElement, cx: &mut Context<Shell>) -> AnyElement {
    let (t1, t2, t3) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
    deferred(
        div()
            .id(id)
            .absolute()
            .inset_0()
            .bg(gpui::rgba(0x0000_0099))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .on_click(move |_, _, cx| {
                t1.update(cx, Shell::close_overlay).ok();
            })
            .child(
                div()
                    .id("dialog-card")
                    .role(Role::Dialog)
                    .aria_label(title.to_string())
                    .w(px(420.))
                    .max_h(px(560.))
                    .overflow_y_scroll()
                    .p_4()
                    .gap_2()
                    .flex()
                    .flex_col()
                    .rounded_lg()
                    .bg(rgb(PANEL))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .on_key_down(move |e, _, cx| {
                        if e.keystroke.key == "escape" {
                            t2.update(cx, Shell::close_overlay).ok();
                        }
                    })
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .child(div().text_size(px(18.)).child(title.to_string()))
                            .child(btn(format!("{id}-x"), "Close", false).on_click(move |_, _, cx| {
                                t3.update(cx, Shell::close_overlay).ok();
                            })),
                    )
                    .child(body),
            ),
    )
    .with_priority(2)
    .into_any_element()
}

impl Shell {
    fn render_menu(at: Point<Pixels>, items: &[Item], open_sub: Option<usize>, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.weak_entity();
        let list = menu_list("menu", items, open_sub, cx);
        deferred(
            anchored().position(at).snap_to_window().child(
                div()
                    .id("menu-wrap")
                    .occlude()
                    .on_mouse_down_out(move |_, _, cx| {
                        t.update(cx, |s, cx| {
                            s.people_ui.overlay = Overlay::None;
                            cx.notify();
                        })
                        .ok();
                    })
                    .flex()
                    .items_start()
                    .child(list)
                    .children(
                        open_sub
                            .and_then(|i| items.get(i))
                            .map(|it| menu_list("submenu", &it.sub, None, cx)),
                    ),
            ),
        )
        .with_priority(3)
        .into_any_element()
    }
}

fn menu_list(id: &'static str, items: &[Item], open_sub: Option<usize>, cx: &mut Context<Shell>) -> AnyElement {
    let rows = items.iter().enumerate().map(|(i, it)| {
        if it.text.is_empty() {
            return div().h(px(1.)).my_1().bg(rgb(0x0045_475a)).into_any_element();
        }
        let (act, has_sub, t) = (it.act.clone(), !it.sub.is_empty(), cx.weak_entity());
        let mark = if it.check { "✓ " } else { "   " };
        let arrow = if has_sub { " ▸" } else { "" };
        div()
            .id((id, i))
            .role(Role::MenuItem)
            .aria_label(it.text.clone())
            .when(has_sub, |d| d.aria_expanded(open_sub == Some(i)))
            .when(it.check, |d| d.aria_selected(true))
            .focusable()
            .tab_stop(true)
            .px_2()
            .py_1()
            .when(it.danger, |d| d.text_color(rgb(ERROR)))
            .when(open_sub == Some(i), |d| d.bg(rgb(0x0045_475a)))
            .hover(|d| d.bg(rgb(0x0045_475a)))
            .on_click(move |_, w, cx| {
                t.update(cx, |s, cx| {
                    if has_sub {
                        if let Overlay::Menu { open_sub, .. } = &mut s.people_ui.overlay {
                            *open_sub = Some(i);
                        }
                        cx.notify();
                    } else if let Some(a) = &act {
                        a(s, w, cx);
                    }
                })
                .ok();
            })
            .child(format!("{mark}{}{arrow}", it.text))
            .into_any_element()
    });
    div()
        .id(id)
        .role(Role::Menu)
        .min_w(px(220.))
        .p_1()
        .rounded_md()
        .bg(rgb(RAISED))
        .border_1()
        .border_color(rgb(0x0045_475a))
        .flex()
        .flex_col()
        .children(rows)
        .into_any_element()
}

impl Shell {
    /// The person card: a band in their colour, a bigger picture with its dot, name, status, about me, chips; Message and ⋯.
    fn render_card(&mut self, id: &MemberId, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.person(id)?.clone();
        let shown = presence_of(p.presence.as_ref());
        let band = band_of(&p.name, p.profile.as_ref());
        let about = p.profile.as_ref().and_then(|x| x.about.clone()).unwrap_or_default();
        // shortcut: no delay or Muted for you yet; they come with calls (#994)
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
        let (t1, t2, t3, id1) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity(), p.id.clone());
        let more = self.shared_items(&p);
        let line = people::shown_line(&p);
        let card = div()
            .id("person-card")
            .role(Role::Dialog)
            .aria_label(p.name.clone())
            .absolute()
            .top(px(48.))
            .left(px(210.))
            .w(px(300.))
            .rounded_lg()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(0x0045_475a))
            .occlude()
            .on_mouse_down_out(move |_, _, cx| {
                t1.update(cx, |s, cx| {
                    if matches!(s.people_ui.overlay, Overlay::None) {
                        s.people_ui.card = None;
                        cx.notify();
                    }
                })
                .ok();
            })
            .on_key_down(move |e, _, cx| {
                if e.keystroke.key == "escape" {
                    t2.update(cx, |s, cx| {
                        s.people_ui.card = None;
                        cx.notify();
                    })
                    .ok();
                }
            })
            .child(div().h(px(48.)).rounded_t_lg().bg(rgb(band)))
            .child(
                div()
                    .px_3()
                    .mt(px(-36.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().p_1().rounded_full().bg(rgb(PANEL)).w(px(80.)).child(avatar(
                        &p.name,
                        p.pic.as_deref(),
                        Some(shown),
                        72.,
                    )))
                    .child(styled_name(&p.name, p.profile.as_ref()).text_size(px(18.)))
                    .when(!line.is_empty(), |d| d.child(div().text_color(rgb(MUTED)).child(line)))
                    .when(!about.is_empty(), |d| d.child(div().child(about)))
                    .child(div().flex().flex_wrap().gap_1().children(chip_row))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .py_2()
                            .child(btn("card-message", "Message", true).flex_1().on_click(move |_, _, cx| {
                                t3.update(cx, |s, cx| s.open_dm(&id1, cx)).ok();
                            }))
                            .child(
                                btn("card-more", format!("More for {}", p.name), false).on_click(cx.listener(
                                    move |s, e: &gpui::ClickEvent, _, cx| {
                                        s.open_menu_at(e.position(), more.clone(), cx);
                                    },
                                )),
                            ),
                    ),
            );
        Some(card.into_any_element())
    }

    fn render_confirm(id: &MemberId, name: &str, ban: bool, cx: &mut Context<Self>) -> AnyElement {
        let (t1, t2, id) = (cx.weak_entity(), cx.weak_entity(), id.clone());
        let what = if ban { "Ban" } else { "Kick" };
        let line = if ban {
            format!("Ban {name}? They can't come back until an admin unbans them.")
        } else {
            format!("Kick {name}? They can join again.")
        };
        let body = div().flex().flex_col().gap_2().child(line).child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(btn("confirm-cancel", "Cancel", false).on_click(move |_, _, cx| {
                    t1.update(cx, Shell::close_overlay).ok();
                }))
                .child(btn("confirm-go", what, true).bg(rgb(ERROR)).on_click(move |_, _, cx| {
                    t2.update(cx, |s, cx| {
                        let id = id.clone();
                        s.send_command(Command::Admin(if ban {
                            AdminReq::Ban { id }
                        } else {
                            AdminReq::Kick { id }
                        }));
                        s.people_ui.card = None;
                        s.close_overlay(cx);
                    })
                    .ok();
                })),
        );
        dialog("confirm", what, body, cx)
    }

    fn render_status(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (t1, t2) = (cx.weak_entity(), cx.weak_entity());
        let after = self.people_ui.clear_after;
        let until = self.people_ui.me.me.status.status_until;
        let next = ClearAfter::ALL
            [(ClearAfter::ALL.iter().position(|a| *a == after).unwrap_or(0) + 1) % ClearAfter::ALL.len()];
        let label = match (after, until) {
            (ClearAfter::Never, Some(_)) => "Clear after: keep its time".to_string(),
            _ => format!("Clear after: {}", after.label()),
        };
        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().w(px(80.)).child(self.people_ui.status_emoji.clone()))
            .child(self.people_ui.status_text.clone())
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .child(format!("Up to {} characters", people::STATUS_MAX)),
            )
            .child(btn("status-clear-after", label, false).on_click(move |_, _, cx| {
                t1.update(cx, |s, cx| {
                    s.people_ui.clear_after = next;
                    cx.notify();
                })
                .ok();
            }))
            .child(btn("status-clear", "Clear status", false).on_click(move |_, _, cx| {
                t2.update(cx, |s, cx| {
                    s.people_ui.status_text.update(cx, |t, cx| t.set_text("", cx));
                    s.people_ui.status_emoji.update(cx, |t, cx| t.set_text("", cx));
                    s.close_overlay(cx);
                })
                .ok();
            }));
        dialog("status-dialog", "Custom status", body, cx)
    }

    #[allow(clippy::too_many_lines)] // one dialog's rows
    fn render_profile(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let me = self.people_ui.me.me.clone();
        let name = self
            .me_person()
            .map_or_else(|| self.saved.name.clone(), |p| p.name.clone());
        let profile = me.profile.clone();
        let color = profile.as_ref().and_then(|p| p.color.clone());
        let font = profile.as_ref().and_then(|p| p.font.clone());
        let swatch = |key: Option<&'static str>, rgb_: u32, cx: &mut Context<Self>| {
            let on = color.as_deref() == key;
            div()
                .id(SharedString::from(format!("color-{}", key.unwrap_or("none"))))
                .role(Role::RadioButton)
                .aria_label(key.unwrap_or("Default colour").to_string())
                .aria_selected(on)
                .focusable()
                .tab_stop(true)
                .size(px(24.))
                .rounded_full()
                .bg(rgb(rgb_))
                .when(on, |d| d.border_2().border_color(rgb(0x00ff_ffff)))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.edit_profile(|p| p.color = key.map(String::from), cx);
                }))
        };
        let mut colors = vec![swatch(None, 0x00cd_d6f4, cx).into_any_element()];
        for (k, c) in NAME_COLORS {
            colors.push(swatch(Some(k), c, cx).into_any_element());
        }
        let font_btn = |key: Option<&'static str>, label: &'static str, cx: &mut Context<Self>| {
            let on = font.as_deref() == key;
            let d = btn(format!("font-{label}"), label, on)
                .aria_selected(on)
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.edit_profile(|p| p.font = key.map(String::from), cx);
                }));
            match key {
                Some(k) => d.font_family(font_family(k)).into_any_element(),
                None => d.into_any_element(),
            }
        };
        let mut fonts = vec![font_btn(None, "Default", cx)];
        for k in NAME_FONTS {
            fonts.push(font_btn(Some(k), k, cx));
        }
        let chat_btn = |key: Option<&'static str>, cx: &mut Context<Self>| {
            let on = me.chat_font.as_deref() == key;
            let label = key.unwrap_or("Default");
            let d = btn(format!("chat-font-{label}"), label, on)
                .aria_selected(on)
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.people_ui.me.me.chat_font = key.map(String::from);
                    s.save_me();
                    cx.notify();
                }));
            match key {
                Some(k) => d.font_family(font_family(k)).into_any_element(),
                None => d.into_any_element(),
            }
        };
        let mut chat_fonts = vec![chat_btn(None, cx)];
        for k in CHAT_FONTS {
            chat_fonts.push(chat_btn(Some(k), cx));
        }
        let daw_on = me.status.show_daw;
        let section = |title: &str| {
            div()
                .pt_2()
                .text_color(rgb(MUTED))
                .text_size(px(12.))
                .child(title.to_string())
        };
        let body = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(avatar(&name, me.pic.as_deref(), None, 80.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(styled_name(&name, profile.as_ref()).text_size(px(18.)))
                            .child(
                                btn("pic-pick", "Choose picture…", true)
                                    .on_click(cx.listener(|_, _, _, cx| Shell::pick_picture(cx))),
                            )
                            .when(me.pic.is_some(), |d| {
                                d.child(btn("pic-remove", "Remove picture", false).on_click(cx.listener(
                                    |s, _, _, cx| {
                                        s.apply_picture(None);
                                        cx.notify();
                                    },
                                )))
                            }),
                    ),
            )
            .child(section("Name colour"))
            .child(div().flex().flex_wrap().gap_1().children(colors))
            .child(section("Name font"))
            .child(div().flex().flex_wrap().gap_1().children(fonts))
            .child(section(&format!("About me (up to {ABOUT_MAX} characters)")))
            .child(self.people_ui.about.clone())
            .child(section("Chat font (only you see it)"))
            .child(div().flex().flex_wrap().gap_1().children(chat_fonts))
            .child(section("Status"))
            .child(
                btn("show-daw", "Show the DAW you're in", daw_on)
                    .role(Role::Switch)
                    .aria_toggled(daw_on.into())
                    .on_click(cx.listener(|s, _, _, cx| {
                        let st = s.my_status();
                        st.show_daw = !st.show_daw;
                        s.save_me();
                        s.send_status(false);
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .child("Friends see \"In Reaper\" (or whichever known DAW is open) under your name."),
            );
        dialog("profile-dialog", "Your profile", body, cx)
    }

    /// About me as typed, cut to its length, into the profile (sent when the dialog closes).
    pub(super) fn about_typed(&mut self, text: &str, cx: &mut Context<Self>) {
        let about: String = text.chars().take(ABOUT_MAX).collect();
        let about = about.trim().to_string();
        self.edit_profile(|p| p.about = (!about.is_empty()).then_some(about), cx);
    }

    /// The chat font chosen for this device, as a family name (the chat view draws messages in it).
    #[allow(dead_code)] // the chat view's (views/chat.rs) to call
    pub(crate) fn chat_font(&self) -> Option<&'static str> {
        self.people_ui.me.me.chat_font.as_deref().map(font_family)
    }
}
