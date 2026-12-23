//! The join screen (web.md, "Your rooms"; accounts.md): your picture and name, Sign in with Discord (the browser's code
//! typed back), Your rooms, room and password, Join, the launch join's quiet "Joining <room>…", and the update button.
mod account;

use crate::widgets::button::{discord, link};
use crate::widgets::motion::{Enter, Motion as _, T_2};
use crate::widgets::tokens as t;

use gpui::{
    Context, Entity, Focusable as _, FontWeight, HighlightStyle, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledImage as _, StyledText, div, rgb, rgba,
};
use pf_core::{AccountCommand, Phase};

use super::rail::{rail_icons, room_face};
use super::{Shell, button, pal, problem_text, quiet, retry_text};
use crate::rooms::room_id;
use crate::settings_nav::Section;
use crate::update::update_box;
use crate::widgets::TextInput;
use crate::widgets::button::ghost;
pub(super) use account::JoinAccount;

/// Today's `radial-gradient(ellipse 80% 60% at 50% 0%, rgba(88,101,242,.22), transparent 70%)`.
const GLOW: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="400"><radialGradient id="g" gradientUnits="userSpaceOnUse" cx="0" cy="0" r="1" gradientTransform="translate(200 0) scale(320 240)"><stop offset="0" stop-color="#5865f2" stop-opacity=".22"/><stop offset=".7" stop-color="#5865f2" stop-opacity="0"/></radialGradient><rect width="400" height="400" fill="url(#g)"/></svg>"##;

pub(super) const ROOM_HINT: &str = "your room name, an invite link, or a host's IP";

impl Shell {
    /// A saved room typed in the Room box fills its password, unless one is typed.
    pub(super) fn fill_saved_password(&mut self, typed: &str, cx: &mut Context<Self>) {
        if self.password.read(cx).text().is_empty()
            && let Some(r) = self.saved.find(typed)
        {
            let pw = r.password.clone();
            self.password.update(cx, |t, cx| t.set_text(&pw, cx));
        }
    }

    /// The room a join is on its way to, or launch's.
    fn joining_room(&self) -> Option<String> {
        self.joining
            .as_ref()
            .map(|j| j.address.clone())
            .or_else(|| self.acct.launch.as_ref().map(|r| r.address.clone()))
    }

    /// Whether the card shows only Sign in with Discord: a private server, signed out, the other way not opened.
    fn join_folded(&self) -> bool {
        let vm = &self.acct.vm;
        vm.signed_in.is_none() && vm.discord_on && vm.private && !self.prefs.join_another_way
    }

    /// The app's version, small, under the card (today shows it on the join card).
    /// Today's `.version-line`: the version, then the update button (and its words).
    fn version_line(&self, update: gpui::Div) -> gpui::Div {
        let version = self.updater.version();
        (div().flex().flex_wrap().justify_center().items_center().gap(t::S_1))
            .child(
                div()
                    .id("join-version")
                    .text_size(t::FS_XS)
                    .text_color(rgb(pal().muted))
                    .child(format!("v{}", version.as_deref().unwrap_or(env!("CARGO_PKG_VERSION")))),
            )
            .child(update)
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn render_join(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        self.password_hint(cx);
        // the rail's dialog says it shorter
        self.address.update(cx, |t, _| {
            t.set_placeholder(ROOM_HINT);
            t.set_labelled(false);
        });
        self.password.update(cx, |t, _| t.set_labelled(false));
        let p = pal();
        let typed = self.address.read(cx).text().trim().to_string();
        let waiting =
            self.acct.launching() || matches!(self.room.phase, Phase::Connecting | Phase::Reconnecting { .. });
        // today's `#connect-form.card`
        let mut card = div()
            .id("join-card")
            .w(t::u(400.))
            .flex()
            .flex_col()
            .gap(t::S_4)
            .p(t::S_6)
            .rounded(t::R_LG)
            .bg(rgb(p.bg))
            .shadow(t::elev_3());
        let update = {
            let t = this.clone();
            update_box(&self.update, move |_, cx| {
                t.update(cx, Self::press_update).ok();
            })
            .items_center()
            .text_center()
        };
        // today's blurple glow from the top: an ellipse 80% wide and 60% tall, drawn once and stretched
        let glow = gpui::img(std::sync::Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::SVG,
            GLOW.as_bytes().to_vec(),
        )))
        .absolute()
        .size_full()
        .object_fit(gpui::ObjectFit::Fill);
        // centred, and scrolled when it's taller than the window (a small window, zoom, a long Your rooms)
        let page = |card: gpui::Stateful<gpui::Div>| {
            let scrolled = crate::widgets::scroll(
                "join-bar",
                div().id("join-page").size_full().overflow_y_scroll().child(
                    div()
                        .w_full()
                        .min_h_full()
                        .py_6()
                        .flex()
                        .justify_center()
                        .items_center()
                        .child(card),
                ),
            );
            div().size_full().relative().bg(rgb(p.deep)).child(glow).child(scrolled)
        };

        // the picture of the room being joined, or typed, if this device has seen it; else the app's own
        let room = if waiting {
            self.joining_room()
        } else {
            Some(typed.clone())
        };
        let face = room.and_then(|r| self.saved.pic(&r)).and_then(super::people::pic_image);
        card = card
            .children(face.map(|i| {
                div()
                    .flex()
                    .justify_center()
                    .child(gpui::img(i).size(t::u(56.)).flex_none().rounded(t::u(14.)))
            }))
            .child(
                div()
                    .text_center()
                    .text_size(t::u(32.))
                    .line_height(gpui::relative(t::LH_TIGHT))
                    .font_weight(FontWeight::BOLD)
                    .child(crate::APP_NAME),
            )
            .child(
                div()
                    .mt(t::u(-8.))
                    .mb(t::S_1)
                    .text_center()
                    .italic()
                    .text_color(rgb(p.muted))
                    .child("Is there anybody out there?"),
            );

        // a join on its way (launch, a retry, a switch): only its status and Cancel, never the form (no flash of it)
        if waiting {
            let joining = self.joining_room().map_or_else(
                || "Connecting…".into(),
                |r| format!("Joining {}…", self.saved.title(&r)),
            );
            // a server that's down is retried like a reconnect, said under it
            let status = match &self.room.phase {
                Phase::Reconnecting { attempt } => format!("{joining}\n{}", retry_text(*attempt)),
                _ => joining,
            };
            let t = this.clone();
            card = card
                .child(
                    div()
                        .id("join-status")
                        .role(Role::Status)
                        .text_center()
                        .text_color(rgb(p.muted))
                        .aria_label(status.clone())
                        .child(status),
                )
                .child(
                    quiet("cancel", "Cancel")
                        .flex()
                        .justify_center()
                        .on_click(move |_, _, cx| {
                            t.update(cx, Shell::cancel_join).ok();
                        }),
                )
                .child(self.version_line(update));
            return page(card);
        }

        // Discord waits in the browser: its code comes back here (accounts.md, the desktop flow)
        if self.acct.vm.discord_waiting && self.settings_ui.is_none() && !self.account_drawn(cx) {
            // (the account dialog shows this same field, as does Settings' page: one focus handle, two a11y nodes, a debug
            // panic)
            let (t1, t2) = (this.clone(), this.clone());
            card = card
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .child("Finish signing in in your browser…"),
                )
                .child(
                    div()
                        .text_color(rgb(p.muted))
                        .child("We opened Discord there. Once you approve it, type the code your browser shows here."),
                )
                .child(
                    div()
                        .debug_selector(|| "join-code".into())
                        .child(field("Code from your browser", &self.acct.code)),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(button("code-go", "Sign in").on_click(move |_, _, cx| {
                            t1.update(cx, Shell::send_code).ok();
                        }))
                        .child(quiet("code-cancel", "Cancel").on_click(move |_, _, cx| {
                            t2.update(cx, Shell::discord_cancel).ok();
                        })),
                )
                .children(self.acct.error.clone().map(error_line))
                .child(self.version_line(update));
            return page(card);
        }

        let mut error = match &self.room.phase {
            Phase::Failed(e) | Phase::Removed(e) => Some(problem_text(&typed, e)),
            _ => self.form_error.clone(),
        };
        let vm = &self.acct.vm;
        let guest = vm.signed_in.is_none();
        // a private server leads with Sign in with Discord (#694)
        if guest && vm.discord_on && vm.private {
            card = card.child(self.who(cx));
        }
        if let Some(name) = &self.acct.not_listed {
            card = card.child(Self::not_listed(name, cx));
        }
        if vm.signed_in.as_ref().is_some_and(|s| s.relink) {
            let t = this.clone();
            card = card.child(
                div()
                    .id("relink")
                    .role(Role::Alert)
                    .p_3()
                    .rounded(gpui::rems(0.25))
                    .bg(rgb(p.row))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .aria_label("Sign in with Discord again to confirm your access")
                    .child("Sign in with Discord again to confirm your access")
                    .child(discord("relink-go", "Sign in with Discord").on_click(move |_, _, cx| {
                        t.update(cx, |s, cx| s.discord_start(true, cx)).ok();
                    })),
            );
        }

        // outside the fold: a failed sign-in must say why on the folded card too
        if let Some(e) = self.acct.error.clone() {
            card = card.child(error_line(e));
        }
        let folded = self.join_folded();

        if !folded {
            card = card.child(self.name_row(cx));
            // the account line: signed in (Manage, Sign out), or the way in (the folded card's own is above)
            if let Some(line) = self.account_line(cx) {
                card = card.child(line);
            }
            if !self.saved.rooms.is_empty() {
                card = card.child(
                    (div().flex().flex_col().gap(t::u(6.)))
                        .child(label("Your rooms"))
                        .child(self.your_rooms(cx)),
                );
            }
            // a failure shows under the fields it is about, over Join
            card = card
                .child(field("Room", &self.address))
                .child(field("Room password", &self.password))
                .children(error.take().map(|e| error_line(e).id("join-error")));
            let t = this.clone();
            card = card.child(
                button("join", "Join")
                    .flex()
                    .justify_center()
                    .py(t::u(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .on_click(move |_, _, cx| {
                        t.update(cx, Shell::join_another).ok();
                    }),
            );
        }
        let mut row = (div().flex().flex_wrap().justify_center().gap_1()).text_size(t::FS_MD);
        let t = this.clone();
        row = row.child(
            ghost(
                "host",
                self.host_ui.host.port().map_or_else(
                    || "Or host a server on this computer".to_string(),
                    |p| format!("Hosting on port {p}"),
                ),
            )
            .on_click(move |_, w, cx| {
                t.update(cx, |s, cx| s.open_host(w, cx)).ok();
            }),
        );
        let t = this.clone();
        row = row.child(ghost("settings", "Settings").on_click(move |_, _, cx| {
            t.update(cx, |s, cx| s.open_settings_menu(Section::Appearance, cx)).ok();
        }));
        card = card.child(row);
        if let Some(i) = &self.info {
            let info = div().id("join-info").role(Role::Status).aria_label(i.clone());
            card = card.child(info.child(i.clone()));
        }
        // only when there are no fields above to say it under
        if let Some(e) = error {
            card = card.child(error_line(e).id("join-error"));
        }
        page(card.child(self.version_line(update)))
    }

    /// A private server's way in (`#who`): Sign in with Discord leads, then the two other ways.
    fn who(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (t1, t2, t3) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        let folded = self.join_folded();
        let mut more = div()
            .flex()
            .flex_wrap()
            .justify_center()
            .items_center()
            .gap_x(t::S_2)
            .text_size(t::FS_MD)
            .text_color(rgb(pal().text_2))
            .child(link("who-user", "Sign in with a username").on_click(move |_, w, cx| {
                t2.update(cx, |s, cx| s.account_dialog(w, cx)).ok();
            }));
        // once the fields are open this device isn't asked again
        if folded {
            more = more
                .child("·")
                .child(link("who-guest", "Join a room another way").on_click(move |_, w, cx| {
                    t3.update(cx, |s, cx| {
                        s.set_prefs(|p| p.join_another_way = true, cx);
                        let name = s.name.focus_handle(cx);
                        w.focus(&name, cx);
                    })
                    .ok();
                }));
        }
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(t::u(10.))
            .text_center()
            .child(
                discord("discord-lead", "Sign in with Discord")
                    .w_full()
                    .min_h(t::u(52.))
                    .text_size(t::FS_LG)
                    .on_click(move |_, _, cx| {
                        t1.update(cx, |s, cx| s.discord_start(false, cx)).ok();
                    }),
            )
            .child(
                div()
                    .mt(t::u(-2.))
                    .text_size(t::FS_MD)
                    .text_color(rgb(pal().text_2))
                    .child("This server is for invited members. Anyone can run their own: Host a room."),
            )
            .child(more)
    }

    /// A Discord sign-in this private server refused: who to ask, or host your own.
    fn not_listed(name: &str, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.weak_entity();
        let text = format!("You're not on this server's list. Ask an admin to add {name}, or host your own room.");
        let at = text.find(" add ").map_or(0, |i| i + 5);
        let bold = HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            ..HighlightStyle::default()
        };
        div()
            .id("not-listed")
            .role(Role::Alert)
            .aria_label(text.clone())
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .p(t::S_3)
            .text_center()
            .rounded(t::R_MD)
            .bg(rgb(pal().panel))
            .shadow(t::elev_1())
            // the name is Discord's: plain text
            .child(StyledText::new(text).with_highlights([(at..at + name.len(), bold)]))
            .child(quiet("not-listed-host", "Host a room").on_click(move |_, w, cx| {
                t.update(cx, |s, cx| {
                    s.set_prefs(|p| p.join_another_way = true, cx);
                    s.open_host(w, cx);
                })
                .ok();
            }))
    }

    /// Your picture (a click picks one) beside your name, and Remove picture under it (`.pic-row`).
    fn name_row(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (t1, t2) = (cx.weak_entity(), cx.weak_entity());
        let pic = self.people_ui.me.me.pic.clone();
        // today's `|| '?'`: no name yet is the blurple "?"
        let name = self.name.read(cx).text().trim();
        let name = if name.is_empty() { "?" } else { name };
        let face = super::people::avatar(name, pic.as_deref(), None, 38.);
        let button = crate::widgets::a11y::focus_ring(div().id("join-pic").flex_none().rounded_full())
            .role(Role::Button)
            .aria_label("Choose a profile picture")
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .border_2()
            .border_color(gpui::transparent_black())
            .m(t::u(-2.))
            .hover(|s| s.border_color(rgba(pal().line_2)))
            .child(face)
            .tooltip(crate::widgets::tooltip::tip("Profile picture"))
            .on_click(move |_, _, cx| {
                t1.update(cx, |_, cx| Self::pick_picture(cx)).ok();
            });
        div()
            .flex()
            .flex_col()
            .gap(t::S_1)
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(t::S_3)
                    .child(button)
                    .child(div().flex_1().child(field("Your name", &self.name))),
            )
            .children(pic.is_some().then(|| {
                link("pic-remove", "Remove picture")
                    .self_start()
                    .ml(t::u(50.)) // under the field
                    .text_size(t::FS_MD)
                    .on_click(move |_, _, cx| {
                        t2.update(cx, |s, cx| {
                            s.apply_picture(None);
                            cx.notify();
                        })
                        .ok();
                    })
            }))
    }

    /// `#acct-line`: who is signed in, or Sign in. A private server's guest has `who` instead.
    fn account_line(&self, cx: &Context<Self>) -> Option<gpui::Div> {
        let vm = &self.acct.vm;
        let (t0, t1) = (cx.weak_entity(), cx.weak_entity());
        let open = move |_: &gpui::ClickEvent, w: &mut gpui::Window, cx: &mut gpui::App| {
            t0.update(cx, |s, cx| s.account_dialog(w, cx)).ok();
        };
        // today's button keeps its side padding, so a long line wraps where today's does
        let line = div()
            .flex()
            .flex_wrap()
            .justify_center()
            .items_center()
            .gap_x(t::S_1)
            .px(t::S_1);
        let Some(s) = &vm.signed_in else {
            if vm.discord_on && vm.private {
                return None;
            }
            let text = "Sign in · optional, keeps your settings on every device".to_string();
            return Some(line.child(account_link(text, 0.."Sign in".len(), false).on_click(open)));
        };
        let text = format!("Signed in as {} · Manage", s.user);
        let strong = "Signed in as ".len().."Signed in as ".len() + s.user.len();
        Some(line.child(account_link(text, strong, s.discord).on_click(open)).child(
            link("sign-out", "Sign out").on_click(move |_, _, cx| {
                t1.update(cx, |s, cx| {
                    s.acct.send(AccountCommand::SignOut { everywhere: false });
                    cx.notify();
                })
                .ok();
            }),
        ))
    }

    /// Your rooms: a row each with the rail's letter icon; a click (or Enter) joins with the name as typed, × forgets.
    fn your_rooms(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let p = pal();
        let addresses: Vec<String> = self.saved.rooms.iter().map(|r| r.address.clone()).collect();
        let mut list = div()
            .id("recent")
            .role(Role::List)
            .aria_label("Your rooms")
            .flex()
            .flex_col()
            .gap(t::u(2.))
            .mx(-t::S_2);
        for (i, (r, icon)) in self.saved.rooms.iter().zip(rail_icons(&addresses)).enumerate() {
            let color = pf_core::people::color_of(&room_id(&r.address));
            let title = self.saved.title_at(&r.address);
            let (t1, t2, room, addr) = (this.clone(), this.clone(), r.clone(), r.address.clone());
            let join = crate::widgets::a11y::focus_ring(
                div()
                    .id(("room-row", i))
                    .role(Role::Button)
                    .aria_label(format!("Join {title}"))
                    .focusable()
                    .tab_stop(true)
                    .flex_1()
                    .min_w(gpui::px(0.))
                    .flex()
                    .items_center()
                    .gap(t::u(10.))
                    .py(t::u(6.))
                    .px(t::S_2)
                    .rounded(t::R_MD)
                    .child(
                        div()
                            .flex_none()
                            .size(gpui::rems(36. / 16.))
                            .rounded_full()
                            .flex()
                            .justify_center()
                            .items_center()
                            .bg(rgb(color))
                            .text_color(rgb(pf_core::people::ink_on(color)))
                            .text_size(t::FS_SM)
                            .font_weight(FontWeight::BOLD)
                            .child(room_face(self.saved.pic(&r.address), icon, gpui::rems(18. / 16.))),
                    )
                    .child(div().min_w(gpui::px(0.)).truncate().child(title.clone()))
                    .on_click(move |_, _, cx| {
                        t1.update(cx, |s, cx| {
                            s.address.update(cx, |t, cx| t.set_text(&room.address, cx));
                            s.password.update(cx, |t, cx| t.set_text(&room.password, cx));
                            s.join_another(cx);
                        })
                        .ok();
                    }),
            );
            let forget = crate::widgets::a11y::focus_ring(
                div()
                    .id(("room-forget", i))
                    .role(Role::Button)
                    .aria_label(format!("Forget {title}"))
                    .focusable()
                    .tab_stop(true)
                    .p_1()
                    .rounded(gpui::rems(0.25))
                    .hover(|s| s.bg(rgb(p.hover)))
                    .child(crate::widgets::icon("x", 16., rgb(p.muted)))
                    .on_click(move |_, _, cx| {
                        t2.update(cx, |s, cx| s.forget_room(&addr, cx)).ok();
                    }),
            );
            list = list.child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(t::S_1)
                    .pr(t::S_1)
                    .rounded(t::R_MD)
                    .hover(|s| s.bg(rgb(p.row)))
                    .child(join)
                    .child(forget),
            );
        }
        list
    }
}

impl Shell {
    /// The one-time sign-in hint (parity row 417): a small corner card for a returning guest after joining, never modal
    /// and never on a fresh profile. Sign in opens the account dialog; Not now hides it for good.
    pub(super) fn render_signin_hint(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let vm = &self.acct.vm;
        let show = self.entered
            && self.returning
            && vm.ready
            && vm.signed_in.is_none()
            && !vm.discord_waiting
            && !self.prefs.signin_hint_off
            && !self.signin_hint_seen
            && self.settings_ui.is_none();
        if !show {
            return None;
        }
        let p = pal();
        let (t1, t2) = (cx.weak_entity(), cx.weak_entity());
        let done = |s: &mut Self, cx: &mut Context<Self>| {
            s.signin_hint_seen = true;
            s.set_prefs(|p| p.signin_hint_off = true, cx);
        };
        Some(
            div()
                .id("signin-hint")
                .role(Role::Group)
                .aria_label("New: sign in")
                .absolute()
                .bottom(t::S_4)
                .right(t::S_4)
                .w(t::u(360.))
                .p(t::S_4)
                .flex()
                .flex_col()
                .gap(t::S_3)
                .rounded(t::R_LG)
                .bg(rgb(p.raised))
                .border_1()
                .border_color(rgba(p.line_2))
                .shadow(t::elev_3())
                .child(
                    div()
                        .flex()
                        .gap(t::S_3)
                        .child(div().mt(t::u(2.)).child(crate::widgets::icon("log-in", 20., rgb(p.link))))
                        .child(div().flex_1().min_w(gpui::px(0.)).line_height(gpui::relative(t::LH_READ)).child(
                            "New: sign in with Discord or a password to keep your rooms and settings on every device. Optional.",
                        )),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(quiet("hint-not-now", "Not now").on_click(move |_, _, cx| {
                            t2.update(cx, done).ok();
                        }))
                        .child(button("hint-sign-in", "Sign in").on_click(move |_, w, cx| {
                            t1.update(cx, |s, cx| {
                                done(s, cx);
                                s.account_dialog(w, cx);
                            })
                            .ok();
                        })),
                )
                .enter(Enter::RISE, T_2)
                .into_any_element(),
        )
    }
}

/// Today's `.account-link`: centred words, some in bold, underlined under the pointer; with `mark`, Discord's before them.
fn account_link(label: String, strong: std::ops::Range<usize>, mark: bool) -> gpui::Stateful<gpui::Div> {
    let p = pal();
    let bold = HighlightStyle {
        font_weight: Some(FontWeight::SEMIBOLD),
        ..HighlightStyle::default()
    };
    crate::widgets::a11y::focus_ring(div().id("account-open").rounded(t::R_SM))
        .role(Role::Button)
        .aria_label(label.clone())
        .focusable()
        .tab_stop(true)
        .flex()
        .items_center()
        .min_w(t::u(0.))
        .max_w_full()
        .gap(t::u(6.))
        .py(t::u(6.))
        .px(t::u(10.))
        .text_center()
        .text_size(t::FS_MD)
        .text_color(rgb(p.link))
        .cursor_pointer()
        .hover(gpui::Styled::underline)
        .children(mark.then(|| crate::widgets::icon("discord", 16., rgb(p.discord))))
        .child(
            div()
                .min_w(t::u(0.))
                .child(StyledText::new(label).with_highlights([(strong, bold)])),
        )
}

fn label(text: &'static str) -> impl IntoElement {
    div()
        .text_size(t::FS_MD)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(pal().text_2))
        .child(text)
}

pub(super) fn field(name: &'static str, input: &Entity<TextInput>) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(t::u(6.))
        .child(label(name))
        .child(input.clone())
}

pub(super) fn error_line(e: String) -> gpui::Stateful<gpui::Div> {
    div()
        .id("account-error")
        .debug_selector(|| "account-error".into())
        .role(Role::Alert)
        // a child's text isn't in the accessibility tree: the line says it itself
        .aria_label(SharedString::from(e.clone()))
        .text_color(rgb(pal().error))
        .child(SharedString::from(e))
}

#[cfg(test)]
mod shell_tests {
    use gpui::TestAppContext;
    use pf_core::{AccountVm, Command};

    use super::super::harness::shell;

    #[gpui::test]
    fn a_private_servers_card_folds_the_room_fields_and_remembers_opening_them(cx: &mut TestAppContext) {
        let h = shell("fold", false, cx);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                s.acct.vm = AccountVm {
                    discord_on: true,
                    private: true,
                    ..AccountVm::default()
                };
                assert!(s.join_folded());
                s.set_prefs(|p| p.join_another_way = true, cx);
                assert!(!s.join_folded());
                assert!(crate::prefs::load(&s.settings).join_another_way);
                s.acct.vm.private = false;
                s.prefs.join_another_way = false;
                assert!(!s.join_folded(), "an open server never folds");
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_folded_card_still_says_why_a_sign_in_failed(cx: &mut TestAppContext) {
        let h = shell("fold-error", false, cx);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                s.acct.vm = AccountVm {
                    discord_on: true,
                    private: true,
                    ..AccountVm::default()
                };
                s.acct.error = Some("Discord said no.".into());
                cx.notify();
            })
            .unwrap();
        let mut window = gpui::VisualTestContext::from_window(h.window.into(), cx);
        window.run_until_parked();
        assert!(window.debug_bounds("account-error").is_some());
    }

    #[gpui::test]
    fn a_long_update_failure_stays_inside_the_card(cx: &mut TestAppContext) {
        let h = shell("update-wrap", false, cx);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                s.update = crate::update::UpdateState::Failed {
                    reason: "Couldn't reach the update server. Check your internet connection and try again.".into(),
                    download: None,
                };
                cx.notify();
            })
            .unwrap();
        let mut window = gpui::VisualTestContext::from_window(h.window.into(), cx);
        window.run_until_parked();
        let text = window.debug_bounds("update-status").unwrap();
        assert!(text.size.width <= gpui::px(420. - 2. * 24.), "{text:?}");
    }

    #[gpui::test]
    fn restarting_to_update_hangs_up_first_and_rejoins_when_it_fails(cx: &mut TestAppContext) {
        let mut h = shell("restart", false, cx);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                s.update = crate::update::UpdateState::Ready {
                    version: "9.0.0".into(),
                };
                s.room.call.voice = Some("lounge".into());
                s.press_update(cx);
            })
            .unwrap();
        let sent: Vec<_> = std::iter::from_fn(|| h.commands.try_recv().ok()).collect();
        let voice: Vec<_> = sent
            .iter()
            .filter_map(|c| match c {
                Command::SetVoice(v) => Some(v.as_deref()),
                _ => None,
            })
            .collect();
        // the fake's restart returns, as a failed one does
        assert_eq!(voice, [None, Some("lounge")], "{sent:?}");
    }

    #[gpui::test]
    fn restarting_to_update_mid_take_asks_to_stop_it_first(cx: &mut TestAppContext) {
        let mut h = shell("restart-take", false, cx);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                s.update = crate::update::UpdateState::Ready {
                    version: "9.0.0".into(),
                };
                s.room.call.voice = Some("lounge".into());
                s.jam.update(cx, |j, _| j.pretend_taking());
                s.press_update(cx);
                assert!(s.confirm.is_some());
            })
            .unwrap();
        let sent: Vec<_> = std::iter::from_fn(|| h.commands.try_recv().ok()).collect();
        assert!(!sent.iter().any(|c| matches!(c, Command::SetVoice(_))), "{sent:?}");
    }

    #[gpui::test]
    fn joining_a_room_past_the_limit_names_the_one_dropped(cx: &mut TestAppContext) {
        let h = shell("rooms-full", false, cx);
        h.window
            .update(cx, |s, _, cx| {
                std::fs::create_dir_all(&s.settings).unwrap();
                for i in 0..pf_core::ROOMS_MAX {
                    s.saved.remember(&format!("r{i}"), "pw", "Ann", i as u64).unwrap();
                    s.lite.refused.insert(format!("r{i}")); // the harness opens none in the background
                }
                s.join("Ann", "one-more", "pw", false, cx);
                let joined = pf_core::RoomVm {
                    phase: pf_core::Phase::Joined,
                    ..pf_core::RoomVm::default()
                };
                s.set_room(joined, cx);
                assert!(
                    s.notice.as_ref().is_some_and(|n| n.contains("so r0 was dropped")),
                    "{:?}",
                    s.notice
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_save_that_fails_is_said_and_saved_is_not(cx: &mut TestAppContext) {
        let h = shell("not-saved", false, cx);
        h.window
            .update(cx, |s, _, _| {
                std::fs::create_dir_all(&s.settings).unwrap();
                std::fs::create_dir_all(s.settings.join("rooms.json")).unwrap(); // nothing can be written there
                s.entered = true;
                s.current = Some("jam".into());
                s.new_password = Some("new".into());
                s.info = None;
                s.got_notice("Password changed. People here stay.");
                assert!(s.notice.as_ref().unwrap().starts_with("Couldn't save the new password"));
                assert_eq!(s.info, None);
            })
            .unwrap();
    }
}
