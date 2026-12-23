//! Your own two dialogs, today's `#profile-dialog` and `#status-dialog` (profiles.ts, me.ts `editStatus`): what friends
//! see of you, and your status with its Clear after.
use gpui::{
    Anchor, AnyElement, Context, Focusable as _, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, anchored, deferred, div, point, prelude::*, px, rgb, rgba,
};
use pf_core::people::{CHAT_FONTS, ClearAfter, NAME_COLORS, NAME_FONTS};
use pf_proto::{Ms, Presence};

use super::Shell;
use super::people::{NAME_COLORS_LIGHT, avatar, next_midnight, now_ms, styled_name};
use super::profile::{ST_DND, ST_IDLE, ST_INVISIBLE, ST_ONLINE};
use super::settings::{beside_picker, dialog_card, named, ruled};
use crate::palette::pal;
use crate::widgets::a11y::focus_ring;
use crate::widgets::button::{face_btn, link};
use crate::widgets::motion::{T_2, tween};
use crate::widgets::picker::{Choice, Content, Face, Picker, Section};
use crate::widgets::tooltip::tip;
use crate::widgets::{EmojiGrid, MenuItem, emoji_grid, icon, tokens as t};

/// Today's `STATUS_OPTS`: key, what it says, the line under it, its symbol.
const STATUSES: [(&str, &str, &str, &str, u32); 4] = [
    ("online", "Online", "", "st-online", ST_ONLINE),
    ("idle", "Idle", "Shown as away", "st-idle", ST_IDLE),
    ("dnd", "Do Not Disturb", "No sounds or pop-ups", "st-dnd", ST_DND),
    (
        "invisible",
        "Invisible",
        "Shown as offline",
        "st-invisible",
        ST_INVISIBLE,
    ),
];

fn presence_of_key(key: &str) -> Option<Presence> {
    match key {
        "idle" => Some(Presence::Idle),
        "dnd" => Some(Presence::Dnd),
        "invisible" => Some(Presence::Invisible),
        _ => None,
    }
}

fn key_of_presence(p: Option<&Presence>) -> &'static str {
    match p {
        Some(Presence::Idle) => "idle",
        Some(Presence::Dnd) => "dnd",
        Some(Presence::Invisible) => "invisible",
        _ => "online",
    }
}

/// Today's names for the font keys.
fn font_label(key: Option<&str>) -> &'static str {
    match key {
        Some("serif") => "Serif",
        Some("mono") => "Mono",
        Some("rounded") => "Rounded",
        Some("hand") => "Handwritten",
        Some("narrow") => "Narrow",
        Some("readable") => "Easy to read",
        _ => "Default",
    }
}

/// A Clear after picker (today's `clearPicker`): `Until <time>` first while one is set (key `keep`), then each choice.
fn clear_content(title: &str, until: Option<u64>, picked: Option<ClearAfter>) -> Content {
    let keep = until.map(|u| ("keep".to_owned(), format!("Until {}", super::time::clock(&Ms(u))), None));
    let all = ClearAfter::ALL.iter().enumerate();
    let rows: Vec<_> = keep
        .into_iter()
        .chain(all.map(|(i, a)| (i.to_string(), a.label().to_owned(), Some(*a))))
        .map(|(key, name, a)| (key, name, String::new(), a == picked))
        .collect();
    picker_content(title, "timer", rows)
}

/// A settings-like picker over `rows` of (key, name, line under it, in use).
fn picker_content(title: &str, mut face: &'static str, rows: Vec<(String, String, String, bool)>) -> Content {
    let (name, note) = (rows.iter().find(|r| r.3)).map_or_else(Default::default, |r| (r.1.clone(), r.2.clone()));
    let mut tint = None;
    if let Some(&(.., symbol, color)) = STATUSES.iter().find(|s| s.1 == name) {
        (face, tint) = (symbol, Some(color));
    }
    Content {
        face: Face {
            label: format!("{title}: {name}"),
            tip: name.clone(),
            lines: (name, note),
            selector: format!("pick-{}", title.to_lowercase().replace(' ', "-")),
            icon: Some(face),
            tint,
            ..Face::default()
        },
        title: title.into(),
        sections: vec![Section {
            rows: rows
                .into_iter()
                .map(|(key, name, note, picked)| Choice {
                    icon: STATUSES.iter().find(|s| s.1 == name).map(|s| s.3),
                    tint: STATUSES.iter().find(|s| s.1 == name).map(|s| s.4),
                    label: format!("{title}: {name}"),
                    key,
                    name,
                    note,
                    picked,
                    ..Choice::default()
                })
                .collect(),
            ..Section::default()
        }],
        ..Content::default()
    }
}

/// Today's `.ui-card`.
fn ui_card() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .py(t::S_1)
        .px(t::S_3)
        .rounded(t::R_MD)
        .bg(rgb(pal().panel))
        .shadow(t::elev_1())
}

/// A field's name over it (today's `.set-section label`).
fn field_name(text: &'static str) -> gpui::Div {
    div()
        .mb(t::u(6.))
        .text_size(t::FS_SM)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(pal().text_2))
        .child(text)
}

impl Shell {
    pub(super) fn status_picked(&mut self, key: &str, cx: &mut Context<Self>) {
        // the time it has stays unless another was picked
        let until = match self.people_ui.presence_after {
            Some(a) => a.at(now_ms(), next_midnight()),
            None => self.people_ui.me.me.status.presence_until,
        };
        self.set_presence(presence_of_key(key), until);
        if self.people_ui.me.me.status.presence_until.is_none() {
            self.people_ui.presence_after = Some(ClearAfter::Never);
        }
        cx.notify();
    }

    pub(super) fn presence_clear_picked(&mut self, key: &str, cx: &mut Context<Self>) {
        let after = key.parse().ok().and_then(|i: usize| ClearAfter::ALL.get(i).copied());
        self.people_ui.presence_after = after;
        if let Some(a) = after {
            let p = self.people_ui.me.me.status.presence.clone();
            self.set_presence(p, a.at(now_ms(), next_midnight()));
        }
        cx.notify();
    }

    pub(super) fn custom_clear_picked(&mut self, key: &str, cx: &mut Context<Self>) {
        self.people_ui.custom_after = key.parse().ok().and_then(|i: usize| ClearAfter::ALL.get(i).copied());
        self.save_custom(cx);
        cx.notify();
    }

    pub(super) fn status_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.modal_light = true; // today's `closedby="any"`
        self.modal_wide = Some(400.);
        let st = self.people_ui.me.me.status.clone();
        let now = key_of_presence(st.presence.as_ref());
        let rows = STATUSES.map(|(key, name, note, ..)| (key.into(), name.into(), note.into(), key == now));
        let (status, presence, custom) = (
            self.people_ui.status_pick.clone(),
            self.people_ui.presence_clear.clone(),
            self.people_ui.custom_clear.clone(),
        );
        status.update(cx, |p, _| p.set(picker_content("Status", "st-online", rows.into())));
        let (until, after) = (st.presence_until, self.people_ui.presence_after);
        presence.update(cx, |p, _| p.set(clear_content("Clear the status after", until, after)));
        let (until, after) = (st.status_until, self.people_ui.custom_after);
        custom.update(cx, |p, _| {
            p.set(clear_content("Clear the custom status after", until, after));
        });
        let row =
            |label: &str, picker: gpui::Entity<Picker>| beside_picker(named(label, ""), picker).into_any_element();
        let mut presence_rows = vec![row("Status", status)];
        if st.presence.is_some() {
            presence_rows.push(row("Clear after", presence));
        }
        let pick = self.people_ui.emoji_pick.clone();
        let emoji = face_btn("status-emoji", "Pick an emoji", false)
            .track_focus(&self.people_ui.emoji_button)
            .map(|b| {
                if pick.is_empty() {
                    b.child(icon("smile", 20., rgb(pal().muted)))
                } else {
                    b.child(div().text_size(t::FS_XL).line_height(gpui::relative(1.)).child(pick))
                }
            })
            .on_click(cx.listener(|s, _, w, cx| s.open_emoji_over(w, cx)));
        let clear = face_btn("status-clear", "Clear the custom status", false)
            .child(icon("x", 20., rgb(pal().muted)))
            .on_click(cx.listener(|s, _, _, cx| {
                s.people_ui.status_text.update(cx, |t, cx| t.set_text("", cx));
                s.people_ui.emoji_pick.clear();
                s.people_ui.custom_after = Some(ClearAfter::Never);
                s.save_custom(cx);
                cx.notify();
            }));
        let line = div()
            .flex()
            .items_center()
            .gap(t::S_2)
            .py(t::S_2)
            .child(emoji)
            .child(div().flex_1().min_w(px(0.)).child(self.people_ui.status_text.clone()))
            .child(clear);
        // today's `button.link`: the dialog's own type, 4 px at the sides
        let edit = link("status-profile", "Edit profile")
            .px_1()
            .text_size(t::FS_BASE)
            .font_weight(gpui::FontWeight::NORMAL)
            .on_click(cx.listener(|s, _, w, cx| {
                s.save_custom(cx);
                s.people_ui.pending = None;
                s.close_modal(w, cx);
                s.open_profile(w, cx);
            }));
        let popup = self.emoji_popup(Self::status_emoji_chosen, window, cx);
        div()
            .flex()
            .flex_col()
            .child(ui_card().child(ruled(presence_rows)))
            .child(
                ui_card()
                    .mt(t::S_3)
                    .child(field_name("Custom status").mt(t::S_2).mb_0())
                    .child(line)
                    .child(row("Clear after", custom)),
            )
            .child(div().flex().justify_end().mt(t::u(20.)).child(edit))
            .children(popup)
            .into_any_element()
    }

    pub(super) fn open_emoji_over(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.people_ui.emoji_open = true;
        self.people_ui.emoji_search.update(cx, |t, cx| t.set_text("", cx));
        w.focus(&self.people_ui.emoji_search.focus_handle(cx), cx);
        cx.notify();
    }

    /// Back to the button that opened it: the magic word's Add emoji, else the status's.
    pub(super) fn close_emoji_over(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.people_ui.emoji_open = false;
        self.people_ui.emoji_left.dismiss((), cx);
        let back = (self.modal.as_ref())
            .filter(|m| m.title.ends_with("magic word"))
            .and_then(|_| self.magic_add_focus());
        w.focus(&back.unwrap_or_else(|| self.people_ui.emoji_button.clone()), cx);
        cx.notify();
    }

    pub(super) fn status_emoji_chosen(&mut self, e: &str, w: &mut Window, cx: &mut Context<Self>) {
        e.clone_into(&mut self.people_ui.emoji_pick);
        self.save_custom(cx);
        self.close_emoji_over(w, cx);
    }

    /// The emoji picker over the dialog that is open. Unicode's only, no room ones. Closed, it is drawn on while it
    /// fades, as today's dialogs.
    pub(super) fn emoji_popup(
        &mut self,
        pick: fn(&mut Self, &str, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let closing = !self.people_ui.emoji_open && self.people_ui.emoji_left.get(cx).is_some();
        (self.people_ui.emoji_open || closing).then(|| self.emoji_over(pick, closing, window, cx))
    }

    fn emoji_over(
        &self,
        pick: fn(&mut Self, &str, &mut Window, &mut Context<Self>),
        closing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chosen = cx.weak_entity();
        let typed = self.people_ui.emoji_search.read(cx).text().to_owned();
        let grid = EmojiGrid {
            search: &typed,
            room: &[],
            picked: &self.people_ui.emoji_pick,
            on_pick: std::rc::Rc::new(move |e, w, cx| {
                chosen.update(cx, |s, cx| pick(s, e, w, cx)).ok();
            }),
        };
        let grid = emoji_grid(&grid, std::rc::Rc::new(|_, _| None), window, cx);
        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.people_ui.emoji_search.clone())
            .child(grid)
            .into_any_element();
        let close = cx.listener(|s, (): &(), w, cx| s.close_emoji_over(w, cx));
        let dialog = crate::widgets::modal::modal(
            ("Emoji".into(), None),
            body,
            &self.people_ui.emoji_focus,
            420.,
            true,
            closing,
            move |w, cx| close(&(), w, cx),
        );
        let size = window.viewport_size();
        deferred(
            anchored()
                .anchor(Anchor::TopLeft)
                .position(point(px(0.), px(0.)))
                .child(div().relative().w(size.width).h(size.height).child(dialog)),
        )
        .into_any_element()
    }

    fn swatch(&self, key: Option<&'static str>, color: u32, cx: &mut Context<Self>) -> AnyElement {
        let on = self.people_ui.me.me.profile.as_ref().and_then(|p| p.color.as_deref()) == key;
        let name = key.map_or_else(|| "Default".to_owned(), capital);
        let fill = match key {
            Some(_) => div().size_full().rounded_full().bg(rgb(color)),
            // no color, not silver: today's slashed ring
            None => div()
                .size_full()
                .rounded_full()
                .border_2()
                .border_color(rgba(pal().line_2))
                .relative()
                .child(
                    icon("swatch-none", 28., rgb(pal().muted))
                        .absolute()
                        .top(t::u(-2.))
                        .left(t::u(-2.)),
                ),
        };
        focus_ring(div().id(SharedString::from(format!("color-{name}"))).rounded_full())
            .role(Role::RadioButton)
            .aria_label(name.clone())
            .aria_selected(on)
            .focusable()
            .tab_stop(true)
            .relative()
            .size(t::u(28.))
            .rounded_full()
            .cursor_pointer()
            .child(fill)
            // `.swatch input:checked`: a 2 px ring, 2 px off
            .when(on, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset(t::u(-4.))
                        .rounded_full()
                        .border_2()
                        .border_color(rgb(pal().hi_line)),
                )
            })
            .tooltip(tip(name))
            .on_click(cx.listener(move |s, _, _, cx| s.edit_profile(|p| p.color = key.map(String::from), cx)))
            .into_any_element()
    }

    /// Today's font `<select>`; `chat`: the chat font (this device only), else the name font.
    fn font_field(&self, chat: bool, cx: &mut Context<Self>) -> AnyElement {
        let me = &self.people_ui.me.me;
        let now = if chat {
            me.chat_font.clone()
        } else {
            me.profile.as_ref().and_then(|p| p.font.clone())
        };
        let (title, id) = if chat {
            ("Chat font", "chat-font")
        } else {
            ("Name font", "name-font")
        };
        let shown = font_label(now.as_deref());
        focus_ring(div().id(id).rounded(t::R_XS))
            .role(Role::Button)
            .aria_label(format!("{title}: {shown}"))
            .focusable()
            .tab_stop(true)
            .flex()
            .items_center()
            .justify_between()
            .h(t::u(36.))
            .px(t::u(10.))
            .rounded(t::R_XS)
            .bg(rgb(pal().deep))
            .text_size(t::FS_SM)
            .cursor_pointer()
            .child(shown)
            .child(icon("chevron-down", 14., rgb(pal().text)))
            .on_click(cx.listener(move |s, e: &gpui::ClickEvent, w, cx| {
                let keys: &[&'static str] = if chat { &CHAT_FONTS } else { &NAME_FONTS };
                let items = std::iter::once(None)
                    .chain(keys.iter().copied().map(Some))
                    .map(|key| {
                        let to = cx.weak_entity();
                        MenuItem::new(font_label(key), move |_, cx| {
                            to.update(cx, |s, cx| s.set_font(chat, key, cx)).ok();
                        })
                        .checked(now.as_deref() == key)
                    })
                    .collect();
                s.open_menu(title, e.position(), items, w, cx);
            }))
            .into_any_element()
    }

    fn set_font(&mut self, chat: bool, key: Option<&str>, cx: &mut Context<Self>) {
        if chat {
            self.people_ui.me.me.chat_font = key.map(String::from);
            self.save_me();
            cx.notify();
        } else {
            self.edit_profile(|p| p.font = key.map(String::from), cx);
        }
    }

    /// Your picture in the profile: a click changes it, and a camera over it on hover or focus says so.
    fn picture_button(&self, name: &str, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let lit = self.people_ui.pic_hover || self.people_ui.pic_button.is_focused(window);
        let shade = tween("pic-camera", if lit { 1. } else { 0. }, T_2, |v| {
            div()
                .absolute()
                .inset_0()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x0000_0080))
                .opacity(v)
                .child(icon("camera", 20., rgb(0x00ff_ffff)))
                .into_any_element()
        });
        focus_ring(div().id("profile-pic").rounded_full())
            .role(Role::Button)
            .aria_label("Change your profile picture")
            .track_focus(&self.people_ui.pic_button)
            .focusable()
            .tab_stop(true)
            .relative()
            .flex_none()
            .size(t::u(56.))
            .rounded_full()
            .cursor_pointer()
            .child(avatar(name, self.people_ui.me.me.pic.as_deref(), None, 56.))
            .child(div().absolute().inset_0().child(shade))
            .tooltip(tip("Change your picture"))
            .on_hover(cx.listener(|s, on: &bool, _, cx| {
                s.people_ui.pic_hover = *on;
                cx.notify();
            }))
            .on_click(cx.listener(|_, _, _, cx| Self::pick_picture(cx)))
            .into_any_element()
    }

    pub(super) fn profile_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // `.settings-dialog` is after `.profile-dialog` in today's sheet: 480, not 440
        self.modal_wide = Some(480.);
        let me = self.people_ui.me.me.clone();
        let name = self
            .me_person()
            .map_or_else(|| self.saved.name.clone(), |p| p.name.clone());
        let mut colors = vec![self.swatch(None, pal().text, cx)];
        // the theme's own, as your name is drawn in them
        let shades = if pal().light() { NAME_COLORS_LIGHT } else { NAME_COLORS };
        for (k, c) in shades {
            colors.push(self.swatch(Some(k), c, cx));
        }
        let preview = div()
            .flex()
            .flex_col()
            .items_start()
            .min_w(px(0.))
            .child(
                styled_name(&name, me.profile.as_ref())
                    .mb(t::u(2.))
                    .text_size(t::FS_LG)
                    .font_weight(gpui::FontWeight::SEMIBOLD),
            )
            .when(me.pic.is_some(), |d| {
                d.child(
                    link("pic-remove", "Remove picture").on_click(cx.listener(|s, _, _, cx| {
                        s.apply_picture(None);
                        cx.notify();
                    })),
                )
            });
        let head = div()
            .flex()
            .items_center()
            .gap(t::S_3)
            .mb(t::u(4.))
            .child(self.picture_button(&name, window, cx))
            .child(preview);
        // 7 columns of 28 px: 13 swatches as 7 and 6
        let swatches = div()
            .flex()
            .flex_wrap()
            .gap(t::S_2)
            .w(t::u(7. * 28. + 6. * 8.))
            .mb(t::u(4.))
            .children(colors);
        let about = div()
            .rounded(t::R_XS)
            .bg(rgb(pal().deep))
            .min_h(t::u(76.))
            .text_size(t::FS_SM)
            .child(self.people_ui.about.clone());
        let everyone = dialog_card("Everyone sees")
            .child(head)
            .child(div().child(field_name("Name color")).child(swatches))
            .child(
                div()
                    .mb(t::u(4.))
                    .child(field_name("Name font"))
                    .child(self.font_field(false, cx)),
            )
            .child(div().child(field_name("About me")).child(about))
            .child(
                div()
                    .text_size(t::FS_SM)
                    .text_color(rgb(pal().muted))
                    .child("Everyone in the room sees these."),
            );
        let you =
            dialog_card("Only for you").child(div().child(field_name("Chat font")).child(self.font_field(true, cx)));
        div()
            .flex()
            .flex_col()
            .gap(t::S_3)
            .child(everyone)
            .child(you)
            .into_any_element()
    }
}

/// `red` → `Red`.
fn capital(key: &str) -> String {
    let mut c = key.chars();
    c.next()
        .map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::super::harness::shell;
    use super::*;

    /// Another status keeps the time the old one had, as today's `clear.value === 'keep'`.
    #[gpui::test]
    fn a_status_keeps_its_time_until_another_is_picked(cx: &mut TestAppContext) {
        let h = shell("status-keep", false, cx);
        h.window
            .update(cx, |s, w, cx| {
                s.status_picked("dnd", cx);
                s.presence_clear_picked("2", cx);
                let until = s.people_ui.me.me.status.presence_until;
                assert!(until.is_some());
                s.open_status_dialog(w, cx);
                s.status_picked("idle", cx);
                assert_eq!(s.people_ui.me.me.status.presence, Some(Presence::Idle));
                assert_eq!(s.people_ui.me.me.status.presence_until, until);
                s.status_picked("online", cx);
                s.status_picked("idle", cx);
                assert_eq!(s.people_ui.me.me.status.presence_until, None);
            })
            .unwrap();
    }

    /// The emoji dialog is over the status one: Tab goes round in it, not into what is behind.
    #[gpui::test]
    fn tab_stays_in_the_emoji_dialog_over_the_status_one(cx: &mut TestAppContext) {
        let h = shell("status-emoji-tab", false, cx);
        h.window.update(cx, Shell::open_status_dialog).unwrap();
        let mut v = VisualTestContext::from_window(h.window.into(), cx);
        v.run_until_parked();
        h.window
            .update(&mut v, |s, w, cx| {
                s.people_ui.emoji_open = true;
                w.focus(&s.people_ui.emoji_search.focus_handle(cx), cx);
                cx.notify();
            })
            .unwrap();
        v.run_until_parked();
        // back first: the search box is near the top
        for back in [true, false] {
            for n in 0..30 {
                h.window.update(&mut v, |s, w, cx| s.tab(back, w, cx)).unwrap();
                v.run_until_parked();
                let inside = h
                    .window
                    .update(&mut v, |s, w, cx| s.people_ui.emoji_focus.contains_focused(w, cx))
                    .unwrap();
                assert!(inside, "back {back}, step {n}");
            }
        }
    }

    /// Escape closes the emoji picker first (focus back on its button), then the dialog.
    #[gpui::test]
    fn escape_closes_the_emoji_picker_before_the_status_dialog(cx: &mut TestAppContext) {
        let h = shell("status-emoji", false, cx);
        cx.update(|cx| cx.bind_keys(Vec::<gpui::KeyBinding>::new()));
        h.window.update(cx, Shell::open_status_dialog).unwrap();
        let mut v = VisualTestContext::from_window(h.window.into(), cx);
        v.run_until_parked();
        h.window
            .update(&mut v, |s, w, cx| {
                s.people_ui.emoji_open = true;
                w.focus(&s.people_ui.emoji_search.focus_handle(cx), cx);
                cx.notify();
            })
            .unwrap();
        v.run_until_parked();
        v.simulate_keystrokes("escape");
        h.window
            .update(&mut v, |s, w, _| {
                assert!(!s.people_ui.emoji_open && s.modal.is_some());
                assert!(s.people_ui.emoji_button.is_focused(w));
            })
            .unwrap();
        v.run_until_parked();
        v.simulate_keystrokes("escape");
        h.window.update(&mut v, |s, _, _| assert!(s.modal.is_none())).unwrap();
    }

    /// About me is a textarea: Enter is a new line, and no more than 190 characters are kept.
    #[gpui::test]
    fn about_me_takes_new_lines_and_stops_at_its_length(cx: &mut TestAppContext) {
        let h = shell("about-box", true, cx);
        cx.update(crate::widgets::bind_editor_keys);
        h.window
            .update(cx, |s, w, cx| {
                s.open_profile(w, cx);
            })
            .unwrap();
        let mut v = VisualTestContext::from_window(h.window.into(), cx);
        v.run_until_parked();
        h.window
            .update(&mut v, |s, w, cx| w.focus(&s.people_ui.about.focus_handle(cx), cx))
            .unwrap();
        v.simulate_keystrokes("a enter b");
        h.window
            .update(&mut v, |s, _, cx| assert_eq!(s.people_ui.about.read(cx).text(), "a\nb"))
            .unwrap();
        v.simulate_input(&"x".repeat(300));
        v.run_until_parked();
        h.window
            .update(&mut v, |s, w, cx| {
                assert_eq!(
                    s.people_ui.about.read(cx).text().chars().count(),
                    pf_core::people::ABOUT_MAX
                );
                s.close_modal(w, cx);
                // what the room view does as it draws (the harness is in no room)
                s.render_people_overlays(w, cx);
            })
            .unwrap();
        h.window
            .update(&mut v, |s, _, _| {
                let about = s
                    .people_ui
                    .me
                    .me
                    .profile
                    .as_ref()
                    .and_then(|p| p.about.clone())
                    .unwrap();
                assert!(about.starts_with("a\nbxx"));
            })
            .unwrap();
    }

    #[test]
    fn fonts_and_statuses_are_said_as_today() {
        let names: Vec<_> = NAME_FONTS.iter().map(|k| font_label(Some(k))).collect();
        assert_eq!(names, ["Serif", "Mono", "Rounded", "Handwritten", "Narrow"]);
        assert_eq!(font_label(Some("readable")), "Easy to read");
        assert_eq!((font_label(None), capital("teal")), ("Default", "Teal".to_owned()));
        for (key, ..) in STATUSES {
            assert_eq!(key_of_presence(presence_of_key(key).as_ref()), key);
        }
    }

    #[test]
    fn a_time_that_is_set_is_offered_and_kept() {
        let rows = |c: &Content| {
            c.sections[0]
                .rows
                .iter()
                .map(|r| (r.key.clone(), r.picked))
                .collect::<Vec<_>>()
        };
        let kept = clear_content("Clear", Some(0), None);
        assert_eq!(rows(&kept)[0], ("keep".to_owned(), true));
        assert!(kept.face.lines.0.starts_with("Until "));
        let none = clear_content("Clear", None, Some(ClearAfter::Never));
        assert_eq!(rows(&none)[0], ("0".to_owned(), true));
        assert_eq!(none.face.lines.0, "Never");
    }
}
