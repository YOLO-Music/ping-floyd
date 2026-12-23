//! "Or host a server on this computer" (#1179): a dialog with the password and port, an on/off switch, and the
//! addresses to share as chips (a click copies one). The relay itself is `crate::host`.
use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Role, StatefulInteractiveElement, Styled, Window, div, rgb,
};

use super::join::error_line;
use super::settings::{Handler, switch};
use super::{Shell, button, pal, quiet};
use crate::host::{Busy, Host, local_ips, share_addresses};
use crate::widgets::TextInput;
use crate::widgets::button::link;
use crate::widgets::tokens as t;

/// The dialog's state.
pub(super) struct HostUi {
    pub(super) host: Host,
    password: Entity<TextInput>,
    port: Entity<TextInput>,
    error: Option<String>,
    /// What the running host started with (the field may be edited since).
    started_pw: String,
    /// The addresses to share, found when hosting starts.
    addrs: Vec<String>,
}

impl HostUi {
    pub(super) fn new(host: Host, cx: &mut Context<Shell>) -> Self {
        let port = pf_relay::host_port(std::env::var("PF_PORT_OFFSET").ok().as_deref());
        Self {
            host,
            password: cx.new(|cx| TextInput::new("Server password", "friends need it to join", cx).secret()),
            port: cx.new(|cx| {
                let mut t = TextInput::new("Port", "7777", cx);
                t.set_text(&port.to_string(), cx);
                t
            }),
            error: None,
            started_pw: String::new(),
            addrs: Vec::new(),
        }
    }
}

/// The host's one line while its chat can't be saved.
const NOT_SAVED: &str =
    "The room you host can't save its chat: check this computer's free disk space. It keeps trying.";

fn click(
    this: &gpui::WeakEntity<Shell>,
    f: impl Fn(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
) -> Handler {
    let this = this.clone();
    Box::new(move |_, w, cx| {
        this.update(cx, |s, cx| f(s, w, cx)).ok();
    })
}

impl Shell {
    pub(super) fn open_host(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.host_ui.error = None;
        self.open_modal("Host a server on this computer", |s, _, cx| s.host_body(cx), w, cx);
    }

    /// The switch: on starts the relay with the password and port typed, off stops it. Both run on the runtime;
    /// the dialog shows Starting or Stopping meanwhile and ignores the switch.
    fn host_toggle(&mut self, cx: &mut Context<Self>) {
        let ui = &mut self.host_ui;
        if ui.host.busy().is_some() {
            return;
        }
        if ui.host.port().is_some() {
            ui.error = None;
            let task = ui.host.stop();
            cx.spawn(async move |this, cx| {
                let _ = task.await;
                this.update(cx, |s, cx| {
                    s.host_ui.host.settled();
                    s.host_ui.password.update(cx, |t, cx| t.set_text("", cx));
                    cx.notify();
                })
                .ok();
            })
            .detach();
        } else {
            let pw = ui.password.read(cx).text().trim().to_string();
            let port = ui.port.read(cx).text().trim().parse::<u16>().ok().filter(|p| *p > 0);
            let Some(p) = port else {
                ui.error = Some("The port is a number from 1 to 65535.".into());
                cx.notify();
                return;
            };
            ui.error = None;
            ui.started_pw.clone_from(&pw);
            let task = ui.host.start(&pw, p);
            cx.spawn(async move |this, cx| {
                let e = task.await.unwrap_or_else(|e| Err(e.to_string()));
                this.update(cx, |s, cx| {
                    let ui = &mut s.host_ui;
                    ui.host.settled();
                    ui.addrs = e
                        .as_ref()
                        .ok()
                        .map_or_else(Vec::new, |&b| share_addresses(local_ips(), b));
                    ui.error = e.err();
                    s.watch_saves(cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    /// Says so while the hosted room's chat can't be saved.
    fn watch_saves(&self, cx: &mut Context<Self>) {
        let Some(mut failed) = self.host_ui.host.save_failed() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            while failed.changed().await.is_ok() {
                let bad = *failed.borrow_and_update();
                if this.update(cx, |s, cx| s.host_saves(bad, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// The line comes when a save fails and goes when one works; another notice since stays.
    fn host_saves(&mut self, bad: bool, cx: &mut Context<Self>) {
        let line = if self.entered { &mut self.notice } else { &mut self.info };
        if bad {
            *line = Some(NOT_SAVED.into());
            self.announcer.say(NOT_SAVED);
        } else {
            for l in [&mut self.notice, &mut self.info] {
                l.take_if(|l| l == NOT_SAVED);
            }
        }
        cx.notify();
    }

    /// Joins the hosted room from this computer (you are its admin).
    fn host_join_own(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(port) = self.host_ui.host.port() else { return };
        let pw = self.host_ui.started_pw.clone();
        self.address
            .update(cx, |t, cx| t.set_text(&format!("127.0.0.1:{port}"), cx));
        self.password.update(cx, |t, cx| t.set_text(&pw, cx));
        self.close_modal(w, cx);
        self.join_another(cx);
    }

    /// Today's `.host-info` atop the channels: while this computer hosts the room we're in, what friends type.
    pub(super) fn host_box(&self) -> Option<gpui::Div> {
        let port = self.host_ui.host.port()?;
        if self.current.as_deref() != Some(&format!("127.0.0.1:{port}")) {
            return None;
        }
        let p = pal();
        let ip = (self.host_ui.addrs.first()).map_or_else(|| "no network found".to_owned(), Clone::clone);
        let copied = ip.clone();
        Some(
            div()
                .m(t::S_2)
                .p(t::S_2)
                .flex()
                .flex_col()
                .items_start()
                .rounded(t::R_SM)
                .bg(rgb(p.panel_2))
                .text_size(t::FS_MD)
                .text_color(rgb(p.muted))
                .child("Friends join with")
                .child(div().text_size(t::FS_BASE).text_color(rgb(p.text)).child(ip))
                .child(link("copy-ip", "Copy").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                }))
                // the host serves ws://
                .child(div().mt(t::u(6.)).child(
                    "Friends on the same Wi-Fi could read the room's traffic: use Tailscale for friends outside your home.",
                )),
        )
    }

    fn host_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let p = pal();
        let ui = &self.host_ui;
        let running = ui.host.port();
        let shown = running.or_else(|| ui.host.busy().and_then(|_| ui.port.read(cx).text().parse().ok()));
        let field = |name: &'static str, input: &Entity<TextInput>| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(gpui::rems(12. / 16.))
                        .text_color(rgb(p.muted))
                        .child(name),
                )
                .child(input.clone())
        };
        let field_text = |name: &'static str, value: String| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(gpui::rems(12. / 16.))
                        .text_color(rgb(p.muted))
                        .child(name),
                )
                .child(div().text_color(rgb(p.muted)).child(value))
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(field("Server password", &ui.password))
            .child(match shown {
                // the port can't change while hosting: show it, not the field
                Some(port) => field_text("Port", port.to_string()),
                None => field("Port", &ui.port),
            })
            .child(switch(
                "host-switch",
                match ui.host.busy() {
                    Some(Busy::Starting) => "Starting\u{2026}",
                    Some(Busy::Stopping) => "Stopping\u{2026}",
                    None => "Hosting",
                },
                "On: friends can join with an address below and the password. You are the room's admin.",
                running.is_some() || ui.host.busy() == Some(Busy::Starting),
                click(&this, |s, _, cx| s.host_toggle(cx)),
            ));
        if ui.host.loopback_only() {
            body = body.child("This test copy hosts on this computer only.");
        }
        if let Some(e) = ui.error.clone() {
            body = body.child(error_line(e));
        }
        if let Some(port) = running {
            let addrs = if ui.host.loopback_only() {
                Vec::new()
            } else {
                ui.addrs.clone()
            };
            let mut chips = div().id("host-addrs").flex().flex_wrap().gap_2();
            for a in addrs.into_iter().chain(std::iter::once(format!("127.0.0.1:{port}"))) {
                let text = a.clone();
                chips = chips.child(
                    quiet(gpui::SharedString::from(format!("host-addr-{a}")), a.clone())
                        .aria_label(format!("Copy {a}"))
                        .on_click(move |_, _, cx: &mut App| {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        }),
                );
            }
            body = body
                .child(
                    div()
                        .text_size(gpui::rems(12. / 16.))
                        .text_color(rgb(p.muted))
                        .child("Friends type one of these in Room (a click copies it). 127.0.0.1 is this computer."),
                )
                .child(chips.role(Role::List).aria_label("Addresses to share"))
                .child(
                    button("host-join", "Join your room")
                        .flex()
                        .justify_center()
                        .on_click(click(&this, Self::host_join_own)),
                );
        }
        body.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::super::harness::shell;
    use super::NOT_SAVED;

    #[gpui::test]
    fn the_host_is_told_while_the_chat_cannot_be_saved(cx: &mut TestAppContext) {
        let h = shell("host-saves", false, cx);
        cx.run_until_parked();
        (h.window)
            .update(cx, |s, _, cx| {
                (s.notice, s.info) = (None, None);
                for entered in [true, false] {
                    s.entered = entered;
                    s.host_saves(true, cx);
                    let line = if entered { &s.notice } else { &s.info };
                    assert_eq!(line.as_deref(), Some(NOT_SAVED));
                    s.host_saves(false, cx);
                    assert_eq!((s.notice.as_deref(), s.info.as_deref()), (None, None));
                }
                s.host_saves(true, cx);
                s.notice = Some("Something newer.".into());
                s.info = Some("Something newer.".into());
                s.host_saves(false, cx);
                assert_eq!(s.notice.as_deref(), Some("Something newer."));
            })
            .unwrap();
    }
}
