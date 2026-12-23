//! The room rail, a room's menu, invites, "are you sure?" and admin commands (web.md, "Room switcher", "Your rooms").
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Role,
    StatefulInteractiveElement, Styled, Window, div, point, prelude::FluentBuilder as _, px, rgb,
};

use super::{Confirm, Shell, Then, button, pal, quiet};
use crate::rooms::{is_room, room_id};
use crate::settings_nav::Section;
use crate::widgets::modal::question;
use crate::widgets::{MenuItem, TextInput, motion, tokens as t};

/// The red @mention count on a rail icon's corner (99+ past 99), ringed in the rail's colour (today's `.rail-count`).
pub(super) fn mention_badge(n: u32) -> gpui::Div {
    let p = pal();
    div()
        .absolute()
        .right(t::u(-7.))
        .bottom(t::u(-7.))
        .p(t::u(3.))
        .rounded_full()
        .bg(rgb(p.deep))
        .child(super::frame::badge(n.min(99)).when(n > 99, |d| d.child("+")))
}

/// The pill on the rail's edge beside an icon: `v` of its 40 px (unread .2, hover .5, the room you're in 1).
fn pill(key: usize, v: f32) -> impl IntoElement {
    motion::tween(("rail-pill", key), v, motion::T_1, |v| {
        // CSS scales the whole bar, its corners with it
        super::frame::edge_pill(40. * v, 4. * v)
            .left(t::u(-12.))
            .top(t::u(24. - 20. * v))
            .into_any_element()
    })
}

/// Today's `railLabel`: the first letters of the address's first two words that aren't numbers, upper case, then
/// its trailing number's last two digits.
#[must_use]
pub fn rail_icons(rooms: &[String]) -> Vec<String> {
    let sep = |c: char| matches!(c, '-' | '.' | '_') || c.is_whitespace();
    rooms
        .iter()
        .map(|r| {
            let words = r.split(sep).filter(|w| w.chars().any(|c| !c.is_ascii_digit()));
            let letters: String = words.take(2).filter_map(|w| w.chars().next()).collect();
            let digits = r.len() - r.trim_end_matches(|c: char| c.is_ascii_digit()).len();
            letters.to_uppercase() + &r[r.len() - digits.min(2)..]
        })
        .collect()
}

/// A room's face in a square of its parent's size: its picture, else `letter`. `round` is the parent's corner.
pub(super) fn room_face(pic: Option<&str>, letter: String, round: gpui::Rems) -> gpui::AnyElement {
    match pic.and_then(super::people::pic_image) {
        Some(i) => gpui::img(i).size_full().rounded(round).into_any_element(),
        None => letter.into_any_element(),
    }
}

/// The "are you sure?" as drawn, kept while it fades.
#[derive(Clone)]
pub(super) struct Asked {
    text: gpui::SharedString,
    focus: gpui::FocusHandle,
    yes: Option<&'static str>,
    no: &'static str,
    red: bool,
}

const JOIN_ANOTHER: &str = "Join another room";

fn room_dialog(s: &mut Shell, _: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    s.modal_wide = Some(400.);
    // today's: a click outside leaves it up
    s.modal_typed = true;
    s.address.update(cx, |t, _| {
        t.set_placeholder("a room name, or an invite link");
        t.set_labelled(true);
    });
    s.password.update(cx, |t, _| t.set_labelled(true));
    if s.invite_code(s.address.read(cx).text()).is_none() {
        s.password.update(cx, |t, _| t.set_placeholder(""));
    }
    let field = |name: &'static str, input: &gpui::Entity<TextInput>| {
        div()
            .flex()
            .flex_col()
            .gap(t::u(6.))
            .child(
                div()
                    .text_size(t::FS_SM)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(pal().muted))
                    .child(name.to_uppercase()),
            )
            .child(input.clone())
    };
    let error = s.form_error.clone().map(super::join::error_line);
    div()
        .flex()
        .flex_col()
        .gap(t::S_3)
        .child(field("Room", &s.address))
        .child(field("Room password", &s.password))
        // today's empty `#room-error` keeps its gap
        .child(div().children(error))
        .child(
            div()
                .flex()
                .justify_end()
                .gap(t::S_2)
                .child(quiet("room-cancel", "Cancel").on_click(cx.listener(|s, _, w, cx| s.close_modal(w, cx))))
                .child(button("room-join", "Join").on_click(cx.listener(|s, _, _, cx| s.join_another(cx)))),
        )
        .into_any_element()
}

impl Shell {
    fn rail_hover(&mut self, i: usize, over: bool, cx: &mut Context<Self>) {
        if over {
            self.rail_over = Some(i);
        } else if self.rail_over == Some(i) {
            self.rail_over = None;
        }
        cx.notify();
    }

    /// What a saved room last said it looks like (#621, #622).
    pub(super) fn keep_look(&mut self, address: &str, name: Option<&str>, pic: Option<&str>) {
        if let Err(e) = self.saved.set_look(address, name, pic) {
            tracing::warn!("saving the room's look: {e}");
        }
    }

    /// In a call: leaving or switching asks first (an unsent riff or a take joins this with the jam room).
    fn in_call(&self) -> bool {
        super::in_voice(&self.people)
    }

    /// Opens the "are you sure?" over everything.
    pub(super) fn ask(
        &mut self,
        text: impl Into<String>,
        yes: &'static str,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.ask_or(text, yes, then, None, cx);
    }

    /// [`Self::ask`] where Cancel (or Escape) also does something: `declined`.
    pub(super) fn ask_or(
        &mut self,
        text: impl Into<String>,
        yes: &'static str,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        declined: Option<Then>,
        cx: &mut Context<Self>,
    ) {
        self.confirm = Some(Confirm {
            declined,
            text: text.into(),
            yes,
            no: "Cancel",
            then: Box::new(then),
            focus: cx.focus_handle(),
            focused: false,
            back: None,
            in_song: false,
            jam: false,
        });
        cx.notify();
    }

    /// Mid-take, leaving the song or the room asks first (today's); Stop ends the take (it's kept and uploads) and
    /// closes the song, and the room stays: leaving is the next click. Another song clicked (`then`) opens instead.
    pub(super) fn ask_stop_take(&mut self, then: Option<String>, cx: &mut Context<Self>) {
        let stop = |s: &mut Self, cx: &mut Context<Self>| {
            if then.is_some() && s.jam_window.is_none() {
                s.pane = super::Pane::Jam;
            }
            s.jam.update(cx, |j, cx| {
                j.stop_take(then, cx);
                cx.notify();
            });
        };
        self.ask("Stop recording? The take so far is kept.", "Stop", stop, cx);
    }

    /// Runs `then` now, or after Yes when there is something to lose. `text` asks about the call, if it would end: it
    /// goes on while you look at another room, and so do the takes going up in its room.
    pub(super) fn unless_busy(
        &mut self,
        text: Option<String>,
        yes: &'static str,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.jam.read(cx).taking() {
            return self.ask_stop_take(None, cx);
        }
        let uploading = if text.is_none() && self.in_call() {
            Vec::new()
        } else {
            self.jam.read(cx).uploading()
        };
        let call = text.filter(|_| self.in_call());
        let Some(text) = leave_question(call, self.riff_unsent(), &uploading) else {
            return then(self, cx);
        };
        let then = move |s: &mut Self, cx: &mut Context<Self>| {
            s.riff_drop();
            then(s, cx);
        };
        self.ask(text, yes, then, cx);
    }

    /// A rail click: switch to a saved room with its password.
    /// The room the rail lights and the sidebar names: the one we are switching to, at once (today's `roomShell`).
    pub(super) fn shown_room(&self) -> Option<&str> {
        self.switching.as_deref().or(self.current.as_deref())
    }

    pub(super) fn switch_to(&mut self, address: &str, cx: &mut Context<Self>) {
        self.phone.went();
        if self.shown_room().is_some_and(|c| room_id(c) == room_id(address)) {
            // back to the room from whatever covers it (a conversation, the jam room, the call), in the channel you were in
            if !self.channel_shown() {
                self.show_channel(self.channel, cx);
            }
            cx.notify();
            return;
        }
        let Some(r) = self.saved.find(address).cloned() else {
            return;
        };
        self.unless_busy(
            None,
            "Switch",
            move |s, cx| {
                s.address.update(cx, |t, cx| t.set_text(&r.address, cx));
                s.password.update(cx, |t, cx| t.set_text(&r.password, cx));
                s.join_typed(cx);
            },
            cx,
        );
    }

    /// Join another room from "+": asks first when in a call.
    pub(super) fn join_another(&mut self, cx: &mut Context<Self>) {
        if self.modal.as_ref().is_some_and(|m| m.title == JOIN_ANOTHER) {
            self.join_from_dialog(cx);
        } else if self.entered {
            let to = self.address.read(cx).text().trim().to_string();
            // this room again starts over, its call too
            let again = (self.current.as_deref()).is_some_and(|c| room_id(c) == room_id(&to));
            let text = again.then(|| format!("You're in a call. Leave it and join {to}?"));
            self.unless_busy(text, "Join", Self::join_typed, cx);
        } else {
            self.join_typed(cx);
        }
    }

    /// The rail's +: today's `#room-dialog`, the join screen's Room and password boxes in a dialog over the room.
    pub(super) fn open_room_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for field in [&self.address, &self.password] {
            field.update(cx, |t, cx| t.set_text("", cx));
        }
        (self.form_error, self.info) = (None, None);
        self.open_modal(JOIN_ANOTHER, room_dialog, window, cx);
        window.focus(&gpui::Focusable::focus_handle(self.address.read(cx), cx), cx);
    }

    fn join_from_dialog(&mut self, cx: &mut Context<Self>) {
        let to = self.address.read(cx).text().trim().to_string();
        let here = (self.current.as_deref()).is_some_and(|c| room_id(c) == room_id(&to));
        self.form_error = (crate::rooms::address_error(&to))
            .or(here.then_some("You're in this room already."))
            .map(Into::into);
        if self.form_error.is_none() {
            // not `close_modal`: the focus goes to the new room, not back to the +
            self.modal = None;
            self.focus = Some(super::Focus::Message);
            self.join_typed(cx);
        }
        cx.notify();
    }

    /// Leave this room (the door icon, the rail's menu, the Danger zone): back to the join screen, nothing auto-joins
    /// again this session. Always asks, as today; mid-take it asks to stop the take instead.
    pub(super) fn leave_room(&mut self, cx: &mut Context<Self>) {
        if self.jam.read(cx).taking() {
            return self.ask_stop_take(None, cx);
        }
        let name = (self.current.as_deref()).map_or_else(String::new, |a| self.saved.title(a));
        let call = if self.in_call() {
            " You'll leave the call too."
        } else {
            ""
        };
        let ask = Some(format!("Leave {name}?{call}"));
        let text = leave_question(ask, self.riff_unsent(), &self.jam.read(cx).uploading()).unwrap_or_default();
        self.ask(
            text,
            "Leave",
            |s, cx| {
                s.riff_drop();
                s.leave_view(cx);
            },
            cx,
        );
    }

    /// Forget a saved room and its password, after asking.
    pub(super) fn forget_room(&mut self, address: &str, cx: &mut Context<Self>) {
        let a = address.to_string();
        self.ask(
            format!("Forget {}? Its saved password goes too.", self.saved.title(&a)),
            "Forget room",
            move |s, cx| {
                if let Err(e) = s.saved.forget(&a) {
                    s.not_saved("your rooms", &e);
                }
                s.acct.forgot(&a); // signed in, it reaches your other devices
                s.lite_sync(cx);
                cx.notify();
            },
            cx,
        );
    }

    /// [`Self::open_settings`] for a gear: a one-column window starts at the list, as today.
    pub(super) fn open_settings_menu(&mut self, section: Section, cx: &mut Context<Self>) {
        self.open_settings(section, cx);
        if let Some(u) = &mut self.settings_ui {
            u.list();
        }
    }

    pub(super) fn open_settings(&mut self, section: Section, cx: &mut Context<Self>) {
        self.drop_news(); // a chat line ("Saved for later…") is not the settings page's
        self.settings_ui = Some(super::settings::SettingsUi::new(section, cx));
        self.enter_section(section, cx);
        cx.notify();
    }

    /// A line from the room: it also keeps a password we changed once the room says it did.
    pub(super) fn got_notice(&mut self, text: &str) {
        self.notice = Some(text.to_owned());
        if text.starts_with("Password changed.")
            && let (Some(p), Some(a)) = (self.new_password.take(), self.current.clone())
        {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64);
            match self.saved.changed(&a, &p, now) {
                Ok(cut) => {
                    self.info = Some("Saved".into());
                    self.rooms_cut(pf_core::rooms_cut(&cut));
                }
                Err(e) => self.not_saved("the new password", &e),
            }
        }
    }

    /// The right-click menu of a room in the rail (Shift+F10 opens it by the icon).
    fn room_menu(
        &mut self,
        room: &str,
        at: gpui::Point<gpui::Pixels>,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        let act = |f: fn(&mut Self, &str, &mut Context<Self>)| {
            let (t, r) = (this.clone(), room.to_string());
            move |_: &mut gpui::Window, cx: &mut gpui::App| {
                t.update(cx, |s, cx| f(s, &r, cx)).ok();
            }
        };
        let current = self.current.as_deref().is_some_and(|c| room_id(c) == room_id(room));
        let mut items = Vec::new();
        if self.lite_live(room) {
            items.push(MenuItem::new("Mark as read", act(Self::lite_mark_read)).icon("check-check"));
        }
        if current {
            let read = MenuItem::new(
                "Mark as read",
                act(|s, _, cx| {
                    // today's markRoomRead: the channels, the song chats and the conversations
                    for c in pf_core::notify::read_all(&s.chat) {
                        s.send_command(c);
                    }
                    cx.notify();
                }),
            );
            items.push(read.icon("check-check"));
        }
        let url = crate::rooms::room_url(&self.server, room).0;
        items.extend(self.room_notify_items(&url, cx));
        items.push(MenuItem::separator());
        if current && self.am_admin() {
            let open = act(|s, _, cx| s.open_settings_menu(Section::Channels, cx));
            items.push(MenuItem::new("Room settings", open).icon("settings"));
        }
        if is_room(room) {
            items.push(MenuItem::new("Copy invite", act(Self::copy_invite)).icon("user-plus"));
        }
        items.push(MenuItem::separator());
        if current {
            let leave = MenuItem::new("Leave room", act(|s, _, cx| s.leave_room(cx)));
            items.push(leave.icon("log-out").danger());
        }
        items.push(
            MenuItem::new("Forget room", act(Self::forget_room))
                .icon("trash-2")
                .danger(),
        );
        self.open_menu(room.to_string(), at, items, window, cx);
    }

    #[allow(clippy::too_many_lines)] // one icon per room, its pill and badge
    pub(super) fn render_rail(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        // by address, not newest first like the join screen: the rail would reshuffle on every switch
        let mut rooms: Vec<String> = self.saved.rooms.iter().map(|r| r.address.clone()).collect();
        rooms.sort_by_key(|r| r.to_lowercase());
        let icons = rail_icons(&rooms);
        let titles: Vec<String> = rooms.iter().map(|r| self.saved.title_at(r)).collect();
        let here = self.shown_room().map(room_id);
        // Aubergine's rail is dark in a light theme
        let _side = crate::palette::side_scope();
        let p = pal();
        let mut rail = div()
            .id("rail")
            .role(Role::List)
            .aria_label("Your rooms")
            .w(gpui::rems(72. / 16.))
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .py_3()
            .bg(rgb(p.deep))
            .text_color(rgb(p.text))
            .child(self.render_inbox_button(cx))
            .overflow_y_scroll();
        for (i, ((addr, title), icon)) in rooms.iter().zip(titles).zip(icons).enumerate() {
            let pic = self.saved.pic(addr);
            let current = here.as_deref() == Some(room_id(addr).as_str());
            let (t0, t1, t2, t3) = (this.clone(), this.clone(), this.clone(), this.clone());
            let (a1, a2, a3) = (addr.clone(), addr.clone(), addr.clone());
            let face = pic.map(str::to_owned);
            // today's rail: the room's colour and letter, a rounded square with a pill on the edge while it's this room
            let color = pf_core::people::color_of(&room_id(addr));
            let (unread, mentions) = if current { (false, 0) } else { self.lite_pill(addr) };
            let call = self.call_in(addr);
            let url = crate::rooms::room_url(&self.server, addr).0;
            let muted = (self.notify_ui.core)
                .muted(&url, None, super::people::now_ms())
                .is_some();
            let label = super::voice_room::with_call(
                call,
                if muted {
                    format!("{title} (muted)")
                } else if current {
                    format!("{title}, this room")
                } else if mentions > 0 {
                    format!("{title}, {mentions} mentions")
                } else if unread {
                    format!("{title}, new messages")
                } else {
                    title.clone()
                },
            );
            let over = self.rail_over == Some(i);
            let size = match () {
                () if current => 1.,
                () if over => 0.5,
                () if unread => 0.2,
                () => 0.,
            };
            // a rounded square while pointed at or open; the corner eases there, the picture's with it
            let square = if current || over { 1. } else { 0. };
            // today's `button:hover { filter: brightness(1.1) }` (a room picture stays as it is)
            let fill = if over {
                crate::palette::brightness(color, 1.1)
            } else {
                color
            };
            let icon_btn = motion::tween(("rail-shape", i), square, motion::T_1, move |v| {
                let round = t::u(24. - 8. * v);
                div()
                    .id(("rail-room", i))
                    .role(Role::Button)
                    .aria_label(label)
                    .tooltip(crate::widgets::tooltip::tip(format!("{title} (right-click for more)")))
                    .focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .size(t::u(48.))
                    .rounded(round)
                    .flex()
                    .justify_center()
                    .items_center()
                    // today's `.rail-room.muted .avatar`: the whole face fades
                    .when(muted, |d| d.opacity(0.45))
                    .bg(rgb(fill))
                    .text_color(rgb(pf_core::people::ink_on(color)))
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(
                        div()
                            .size_full()
                            .flex()
                            .justify_center()
                            .items_center()
                            .child(room_face(face.as_deref(), icon, round)),
                    )
                    .on_hover(move |over, _, cx| {
                        t0.update(cx, |s, cx| s.rail_hover(i, *over, cx)).ok();
                    })
                    .on_click(move |_, _, cx| {
                        t1.update(cx, |s, cx| s.switch_to(&a1, cx)).ok();
                    })
                    .on_mouse_down(MouseButton::Right, move |e, w, cx| {
                        let at = e.position;
                        t2.update(cx, |s, cx| s.room_menu(&a2, at, w, cx)).ok();
                    })
                    .on_key_down(move |e, w, cx| {
                        // Shift+F10 or the menu key opens it by the icon
                        if e.keystroke.key == "f10" && e.keystroke.modifiers.shift || e.keystroke.key == "menu" {
                            t3.update(cx, |s, cx| {
                                s.room_menu(&a3, point(px(64.), px(12. + 56. * i as f32)), w, cx);
                            })
                            .ok();
                        }
                    })
                    .into_any_element()
            });
            rail = rail.child(
                div()
                    .relative()
                    .flex_none()
                    .child(pill(i, size))
                    .child(icon_btn)
                    .when(mentions > 0, |d| d.child(mention_badge(mentions)))
                    // the room on screen says so itself
                    .when(call && !current, |d| d.child(super::voice_room::call_mark())),
            );
        }
        let (t, t0) = (this.clone(), this.clone());
        let plus = self.rail_over == Some(usize::MAX);
        let add = motion::tween("rail-add-shape", if plus { 1. } else { 0. }, motion::T_1, move |v| {
            let green = crate::palette::brightness(pal().green_fill, 1.1);
            let (bg, white) = (pal().bg, pal().on_accent);
            div()
                .id("rail-add")
                .role(Role::Button)
                .aria_label("Join another room")
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .size(t::u(48.))
                .rounded(t::u(24. - 8. * v))
                .flex()
                .justify_center()
                .items_center()
                // the colours change at once, only the corner eases (today's `.rail-add` transition)
                .bg(rgb(if plus { green } else { bg }))
                .child(crate::widgets::icon(
                    "plus",
                    24.,
                    rgb(if plus { white } else { pal().green }),
                ))
                .on_hover(move |over, _, cx| {
                    t0.update(cx, |s, cx| s.rail_hover(usize::MAX, *over, cx)).ok();
                })
                .on_click(move |_, w, cx| {
                    t.update(cx, |s, cx| s.open_room_dialog(w, cx)).ok();
                })
                .into_any_element()
        });
        let rail = rail.child(div().flex_none().child(add));
        crate::widgets::scroll("rail-scroll", rail)
    }

    /// The "are you sure?" over the window: focus goes into it, Escape or Cancel closes it, focus goes back.
    pub(super) fn render_confirm(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if self.confirm.is_none() {
            let Some((a, _)) = self.left_confirm.get(cx) else {
                self.left_confirm.clear();
                return None;
            };
            let a = a.clone();
            return Some(question(a.text, a.no, a.yes, a.red, &a.focus, true, |_, _, _| {}));
        }
        let live = self.confirm.as_ref()?.jam.then(|| self.jam.read(cx).question());
        if let Some(None) = live {
            // what it asked about is gone
            if let Some(back) = self.confirm.take().and_then(|c| c.back) {
                window.focus(&back, cx);
            }
            return None;
        }
        let c = self.confirm.as_mut()?;
        let mut allowed = true;
        if let Some(Some((text, ok))) = live {
            (c.text, allowed) = (text, ok);
        }
        if !c.focused {
            c.focused = true;
            c.back = window.focused(cx);
            window.focus(&c.focus, cx);
        }
        let asked = Asked {
            text: c.text.clone().into(),
            focus: c.focus.clone(),
            yes: allowed.then_some(c.yes),
            no: c.no,
            red: true, // today's `#confirm-yes` is always `.danger`
        };
        let shown = asked.clone();
        let answer = cx.listener(move |s, ok: &bool, w, cx| {
            let Some(c) = s.confirm.take() else { return };
            s.left_confirm.dismiss(shown.clone(), cx);
            if let Some(f) = &c.back {
                w.focus(f, cx);
            }
            cx.notify();
            if *ok {
                (c.then)(s, cx);
            } else if let Some(d) = c.declined {
                d(s, cx);
            }
        });
        let a = asked;
        Some(question(
            a.text,
            a.no,
            a.yes,
            a.red,
            &a.focus,
            false,
            move |ok, w, cx| {
                answer(&ok, w, cx);
            },
        ))
    }
}

impl Shell {
    /// What quitting now would lose, as a question; `None`: nothing, so the app may restart on its own. The one place
    /// that knows (a take under way is asked about by `ask_stop_take`).
    pub(super) fn quit_question(&self, cx: &gpui::App) -> Option<String> {
        self.at_stake(self.host_ui.host.port().is_some(), cx)
    }

    /// ⌘Q and the tray's Quit: asks first when something would be lost. A hosted room counts only with someone else in
    /// it. The computer's own shutdown or logout never comes here: it isn't held up.
    pub(super) fn quit_asked(&mut self, cx: &mut Context<Self>) {
        if self.jam.read(cx).taking() {
            self.show_main(cx);
            return self.ask_stop_take(None, cx);
        }
        let port = self.host_ui.host.port();
        // this window's own place in the hosted room isn't someone else
        let own = port.is_some_and(|p| {
            self.entered && (self.current.as_deref()).is_some_and(|c| c.ends_with(&format!("127.0.0.1:{p}")))
        });
        match self.at_stake(self.host_ui.host.people() > usize::from(own), cx) {
            Some(q) => {
                self.show_main(cx); // the app may be hidden in the tray
                self.ask(q, "Quit", |_, cx| cx.quit(), cx);
            }
            None => cx.quit(),
        }
    }

    fn at_stake(&self, hosting: bool, cx: &gpui::App) -> Option<String> {
        let jam = self.jam.read(cx);
        let parts: Vec<String> = [
            leave_question(None, self.riff_unsent(), &jam.uploading()),
            hosting.then(|| "The room you're hosting closes with the app.".to_owned()),
            jam.exporting(cx)
                .then(|| "Your export isn't finished and will be lost.".to_owned()),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!parts.is_empty()).then(|| parts.join(" "))
    }
}

/// What to ask before leaving or switching rooms, if anything: the call's question, then what would be lost or left
/// waiting (today's rooms.ts).
fn leave_question(call: Option<String>, unsent_riff: bool, uploading: &[String]) -> Option<String> {
    let riff = unsent_riff.then(|| "Your unsent riff will be lost.".to_owned());
    let takes = match uploading {
        [] => None,
        [one] => Some(format!(
            "Your take “{one}” is still uploading: it waits on this computer until you're back in this room."
        )),
        many => Some(format!(
            "Your takes “{}” are still uploading: they wait on this computer until you're back in this room.",
            many.join("”, “")
        )),
    };
    let parts: Vec<String> = [call, riff, takes].into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Today's `#room-form`: a bad name or this room keeps the dialog up with why; another room closes it and joins.
    #[gpui::test]
    fn join_another_room_says_why_not_and_closes_to_join(cx: &mut gpui::TestAppContext) {
        let h = super::super::harness::shell("room-dialog", false, cx);
        h.window
            .update(cx, |s, w, cx| {
                s.name.update(cx, |t, cx| t.set_text("Alex", cx));
                (s.entered, s.current) = (true, Some("band".into()));
                s.open_room_dialog(w, cx);
                for (typed, why) in [("no good", "Room names use"), ("Band", "in this room already")] {
                    s.address.update(cx, |t, cx| t.set_text(typed, cx));
                    s.join_another(cx);
                    assert!(s.form_error.as_ref().is_some_and(|e| e.contains(why)), "{typed}");
                    assert!(s.modal.is_some());
                }
                s.address.update(cx, |t, cx| t.set_text("garage", cx));
                s.join_another(cx);
                assert!(s.modal.is_none() && s.form_error.is_none());
                assert_eq!(s.joining.as_ref().map(|j| j.address.as_str()), Some("garage"));
            })
            .unwrap();
    }

    #[gpui::test]
    fn the_rooms_own_icon_brings_the_room_back(cx: &mut gpui::TestAppContext) {
        use super::super::Pane;
        let h = super::super::harness::shell("rail-back", false, cx);
        h.window
            .update(cx, |s, _, cx| {
                (s.entered, s.current) = (true, Some("band".into()));
                // a conversation, the jam room and the call
                for (dm, pane, chat) in [
                    (true, Pane::Chat, true),
                    (false, Pane::Jam, true),
                    (false, Pane::Chat, false),
                ] {
                    (s.inbox.shown, s.pane, s.voice_ui.show_chat) = (dm, pane, chat);
                    s.switch_to("band", cx);
                    assert!(s.channel_shown(), "from {dm} {chat}");
                }
            })
            .unwrap();
    }

    #[test]
    fn a_rooms_letters_are_its_words_and_number() {
        let r = |v: &[&str]| rail_icons(&v.iter().map(ToString::to_string).collect::<Vec<_>>());
        assert_eq!(
            r(&["warehouse", "the-band", "w2", "room 123", "10.0.0.2"]),
            ["W", "TB", "W2", "R23", "2"]
        );
    }

    #[test]
    fn leaving_names_the_riff_and_the_takes_still_uploading() {
        assert_eq!(leave_question(None, false, &[]), None);
        assert_eq!(
            leave_question(Some("Leave?".into()), false, &[]).as_deref(),
            Some("Leave?")
        );
        let one = leave_question(Some("Leave?".into()), true, &["Ann 1".into()]).unwrap();
        assert!(
            one.starts_with("Leave? Your unsent riff will be lost. Your take “Ann 1” is still uploading"),
            "{one}"
        );
        let two = leave_question(None, false, &["a".into(), "b".into()]).unwrap();
        assert!(two.starts_with("Your takes “a”, “b” are still uploading"), "{two}");
    }
}
