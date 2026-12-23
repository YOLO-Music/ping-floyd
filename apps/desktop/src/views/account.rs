//! The account dialog's job, in Settings › Account (account-dialog.ts, accounts.md): sign in, create an account or
//! reset with the recovery code beside Sign in with Discord; signed in, Link or Unlink Discord, the passphrase for the
//! synced secrets, the password and recovery code, the devices and Server access. The account task does the work.
use crate::widgets::tokens as t;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, Focusable as _, FontWeight, InteractiveElement as _,
    IntoElement as _, ParentElement, Role, StatefulInteractiveElement, Styled, WeakEntity, Window, div, rgb,
};
use pf_core::AccountCommand;

use super::join::{error_line, field};
use super::settings::dialog_card;
use super::{Shell, button, pal, quiet};
use crate::widgets::TextInput;
use crate::widgets::button::{danger, discord, link, spinner};

/// The dialog's name in [`Shell::open_modal`]; its title follows what it shows.
const DIALOG: &str = "Account";

/// What the signed-out form is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Mode {
    #[default]
    SignIn,
    Create,
    Reset,
}

impl Mode {
    /// The dialog's title and the line under it.
    fn head(self) -> (&'static str, &'static str) {
        match self {
            Self::SignIn => (
                "Sign in to Ping Floyd",
                "Optional: keeps your name, picture, rooms and settings the same on every device.",
            ),
            Self::Create => (
                "Create your account",
                "Your settings follow you to every device. Rooms still use their own passwords.",
            ),
            Self::Reset => (
                "Reset your password",
                "Use the recovery code you saved when you made your account.",
            ),
        }
    }

    fn go(self) -> &'static str {
        match self {
            Self::SignIn => "Sign in",
            Self::Create => "Create account",
            Self::Reset => "Set the new password",
        }
    }
}

/// The text boxes and mode of the account section.
pub(super) struct AccountUi {
    mode: Mode,
    user: Entity<TextInput>,
    pass: Entity<TextInput>,
    code: Entity<TextInput>,
    current: Entity<TextInput>,
    next: Entity<TextInput>,
    phrase: Entity<TextInput>,
    add: Entity<TextInput>,
    /// The recovery code on screen.
    recovery: Option<String>,
    copied: bool,
    /// "I saved it", focused when the code comes up.
    saved: FocusHandle,
    /// Open (`true`) or close the dialog at the next frame.
    pending: Option<bool>,
}

impl AccountUi {
    pub(super) fn new(cx: &mut Context<Shell>) -> Self {
        let t = cx.weak_entity();
        let submit = move |_: &str, _: &mut gpui::Window, cx: &mut gpui::App| {
            let t = t.clone();
            cx.defer(move |cx| {
                t.update(cx, Shell::account_go).ok();
            });
        };
        let (t1, t2) = (submit.clone(), submit.clone());
        Self {
            mode: Mode::default(),
            user: cx.new(|cx| TextInput::new("Username", "", cx).flush().on_submit(t1)),
            pass: cx.new(|cx| TextInput::new("Password", "", cx).flush().secret().on_submit(submit)),
            code: cx.new(|cx| {
                TextInput::new("Recovery code", "XXXX-XXXX-XXXX-XXXX-XXXX", cx)
                    .flush()
                    .on_submit(t2)
            }),
            current: cx.new(|cx| TextInput::new("Current password", "", cx).flush().secret()),
            next: cx.new(|cx| TextInput::new("New password", "", cx).flush().secret()),
            phrase: cx.new(|cx| {
                TextInput::new("Account password or passphrase", "", cx)
                    .flush()
                    .secret()
            }),
            add: cx.new(|cx| TextInput::new("Add a Discord username", "their Discord username", cx).flush()),
            recovery: None,
            copied: false,
            saved: cx.focus_handle(),
            pending: None,
        }
    }
}

impl AccountUi {
    /// Signed out: the code on screen was theirs.
    pub(super) fn forget_code(&mut self) {
        self.recovery = None;
    }
}

/// Today's rules for what is typed: a username of 3 to 32 `a-z 0-9 _ . -` (lower-cased), a password of 10 to 256.
fn user_error(user: &str) -> Option<&'static str> {
    let ok = (3..=32).contains(&user.len())
        && user
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_.-".contains(c));
    (!ok).then_some("Usernames are 3 to 32 of a-z, 0-9, _ . -")
}

fn pass_error(pass: &str) -> Option<&'static str> {
    (!(10..=256).contains(&pass.chars().count())).then_some("Passwords are 10 to 256 characters.")
}

impl Shell {
    /// Enter or the main button on the signed-out form.
    pub(super) fn account_go(&mut self, cx: &mut Context<Self>) {
        if self.acct.vm.busy {
            return; // today's button is disabled while it works
        }
        let u = &self.acct_ui;
        let (user, pass, code) = (
            u.user.read(cx).text().trim().to_lowercase(),
            u.pass.read(cx).text().to_string(),
            u.code.read(cx).text().trim().to_string(),
        );
        let mode = u.mode;
        let problem = match mode {
            Mode::SignIn if user.is_empty() || pass.is_empty() => Some("Type your username and password."),
            Mode::SignIn => None,
            Mode::Create | Mode::Reset => user_error(&user)
                .or_else(|| pass_error(&pass))
                .or_else(|| (mode == Mode::Reset && code.is_empty()).then_some("Type the recovery code you saved.")),
        };
        if let Some(p) = problem {
            self.acct.error = Some(p.into());
            cx.notify();
            return;
        }
        self.acct.error = None;
        // a Discord-first server is not asked for: a rejoin follows from the toast, as with the Discord path
        self.acct.rejoin = !self.address.read(cx).text().trim().is_empty();
        self.acct.send(match mode {
            Mode::SignIn => AccountCommand::SignIn { user, password: pass },
            Mode::Create => AccountCommand::SignUp { user, password: pass },
            Mode::Reset => AccountCommand::Recover {
                user,
                code,
                password: pass,
            },
        });
        self.acct_ui.pass.update(cx, |t, cx| t.set_text("", cx));
        cx.notify();
    }

    pub(super) fn account_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.acct_ui.mode = mode;
        self.acct.error = None;
        cx.notify();
    }

    /// Asks the account for its devices (when Settings › Account opens signed in).
    pub(super) fn account_opened(&mut self) {
        if self.acct.vm.signed_in.is_some() {
            self.acct.send(AccountCommand::Devices);
        }
    }

    /// The account dialog (today's `#account-dialog`), from the join screen, the hint and Settings › Account.
    pub(super) fn account_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.account_opened();
        self.open_modal(DIALOG, |s, _, cx| s.account_body(cx), window, cx);
        if self.acct.vm.signed_in.is_none() && !self.acct.vm.discord_waiting {
            let user = self.acct_ui.user.focus_handle(cx);
            window.focus(&user, cx);
        }
    }

    fn account_is_open(&self) -> bool {
        self.modal.as_ref().is_some_and(|m| m.title == DIALOG)
    }

    /// The account dialog is on screen, leaving included.
    pub(super) fn account_drawn(&self, cx: &gpui::App) -> bool {
        self.account_is_open() || self.left_modal.get(cx).is_some_and(|(m, _)| m.title == DIALOG)
    }

    /// What happens next is behind the dialog: closes it, unless a recovery code is up (it isn't shown again).
    pub(super) fn account_done(&mut self) {
        if self.acct_ui.recovery.is_none() {
            self.acct_ui.pending = Some(false);
        }
    }

    /// What a new recovery code or its "Close" asked for, done here where there is a window.
    pub(super) fn account_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.acct_ui.pending.take() {
            Some(true) => {
                if !self.account_is_open() {
                    self.account_dialog(window, cx);
                }
                window.focus(&self.acct_ui.saved, cx);
            }
            Some(false) if self.account_is_open() => self.close_modal(window, cx),
            _ => {}
        }
    }

    /// The account dialog is being closed; `false` when it has to stay. A recovery code on screen is only let go after
    /// asking (it isn't shown again), and closing stops waiting for Discord.
    pub(super) fn account_closing(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.account_is_open() {
            return true;
        }
        if self.acct_ui.recovery.is_some() {
            self.ask_or(
                "Close without saving your recovery code? It isn't shown again.",
                "Close",
                |s, cx| {
                    (s.acct_ui.recovery, s.acct_ui.pending) = (None, Some(false));
                    cx.notify();
                },
                None,
                cx,
            );
            if let Some(c) = self.confirm.as_mut() {
                c.no = "Show the code";
            }
            return false;
        }
        if self.acct.vm.discord_waiting {
            self.discord_cancel(cx);
        }
        true
    }

    /// The recovery code, shown once, in the dialog.
    pub(super) fn show_recovery(&mut self, code: String, cx: &mut Context<Self>) {
        (self.acct_ui.recovery, self.acct_ui.copied) = (Some(code), false);
        self.acct_ui.pending = Some(true);
        cx.notify();
    }

    fn account_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.modal_wide = Some(400.);
        let this = cx.weak_entity();
        let signed = self.acct.vm.signed_in.as_ref().map(|s| s.user.clone());
        let (title, sub, body) = if let Some(code) = &self.acct_ui.recovery {
            ("Your recovery code", None, self.account_code(code, &this))
        } else if self.acct.vm.discord_waiting {
            (
                "Continue in your browser",
                None,
                self.account_wait(&this, cx.reduce_motion()),
            )
        } else if let Some(user) = signed {
            let sub = format!("Signed in as {user}");
            ("Account", Some(sub.into()), self.account_manage(&this))
        } else {
            let (title, sub) = self.acct_ui.mode.head();
            (title, Some(sub.into()), self.account_form(&this, cx.reduce_motion()))
        };
        self.modal_title = Some(title.into());
        self.modal_light = true; // today's `closedby="any"`; a recovery code still asks first
        // today's `.acct-sub`: the dialog's full width, not the header's `.dialog-sub`
        let sub = sub.map(|s: gpui::SharedString| {
            div()
                .mt(t::u(-6.)) // the close button makes the header taller than its title
                .mb(t::u(20.))
                .text_size(t::FS_MD)
                .text_color(rgb(pal().text_2))
                .child(s)
        });
        div().flex().flex_col().children(sub).child(body).into_any_element()
    }

    /// The signed-out form: Sign in, Create an account, or Reset your password.
    #[allow(clippy::too_many_lines)] // one flat form
    fn account_form(&self, this: &WeakEntity<Self>, still: bool) -> gpui::Div {
        let mode = self.acct_ui.mode;
        let (p, u) = (pal(), &self.acct_ui);
        let (t0, t1, t2, t3) = (this.clone(), this.clone(), this.clone(), this.clone());
        let busy = self.acct.vm.busy;
        let (ask, to, go_to) = match mode {
            Mode::SignIn => ("New to Ping Floyd?", "Create an account", Mode::Create),
            Mode::Create => ("Have an account?", "Sign in", Mode::SignIn),
            Mode::Reset => ("Remembered it?", "Back to sign in", Mode::SignIn),
        };
        let discord_box = (self.acct.vm.discord_on && mode != Mode::Reset).then(|| {
            let line = || div().flex_1().h(gpui::px(1.)).bg(gpui::rgba(pal().line_2));
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    discord("acct-discord", "Continue with Discord")
                        .w_full()
                        .on_click(move |_, _, cx| {
                            t0.update(cx, |s, cx| {
                                if !s.acct.vm.busy {
                                    s.discord_start(false, cx);
                                }
                            })
                            .ok();
                        }),
                )
                .child(note("Opens your browser").text_center())
                .child(
                    div()
                        .mt_2()
                        .flex()
                        .items_center()
                        .gap(t::S_3)
                        .text_size(t::FS_SM)
                        .text_color(rgb(p.text_2))
                        .child(line())
                        .child("OR")
                        .child(line()),
                )
        });
        let pass_label = if mode == Mode::SignIn {
            "Password"
        } else {
            "New password"
        };
        let mut pass = div().mt_2().flex().flex_col().gap_2().child(
            (div().flex().justify_between().items_baseline().gap_2())
                .child(small_label(pass_label))
                .children((mode == Mode::SignIn).then(|| {
                    link("account-forgot", "Forgot your password?")
                        .text_size(t::FS_MD)
                        .on_click(move |_, w, cx| {
                            t3.update(cx, |s, cx| s.account_switch(Mode::Reset, w, cx)).ok();
                        })
                })),
        );
        pass = pass.child(u.pass.clone());
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(discord_box)
            .child(acct_field("Username", &u.user))
            .children((mode == Mode::Create).then(|| {
                note("3 to 32 letters, numbers, dots, dashes or underscores. Friends never see it.")
            }))
            .children((mode == Mode::Reset).then(|| acct_field("Recovery code", &u.code)))
            .child(pass)
            .children((mode != Mode::SignIn).then(|| note("At least 10 characters. A few words you'll remember work well.")))
            .children((mode == Mode::Reset).then(|| {
                note("Your saved room passwords and admin keys are removed from your account. Each device that still has them adds them back when you sign in there. A reset also deletes the direct messages kept on your account: only the ones on your devices stay.")
            }))
            .children(self.acct.error.clone().map(error_line))
            .child(
                primary("account-go", mode.go())
                    .mt_2()
                    .children(busy.then(|| spinner(14., p.on_accent, still)))
                    .on_click(move |_, _, cx| {
                        t1.update(cx, Shell::account_go).ok();
                    }),
            )
            .child(
                div()
                    .mt_1()
                    .flex()
                    .justify_center()
                    .items_center()
                    .gap_1()
                    .text_size(t::FS_MD)
                    .text_color(rgb(p.text_2))
                    .child(ask)
                    .child(link("account-switch", to).on_click(move |_, w, cx| {
                        t2.update(cx, |s, cx| s.account_switch(go_to, w, cx)).ok();
                    })),
            )
            .child(
                div()
                    .mt(t::S_3)
                    .pt(t::S_4)
                    .border_t_1()
                    .border_color(gpui::rgba(p.line))
                    .text_center()
                    .text_size(t::FS_SM)
                    .text_color(rgb(p.text_2))
                    .child("No account needed to join rooms. Close this to carry on as a guest."),
            )
    }

    fn account_switch(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        self.account_mode(mode, cx);
        let user = self.acct_ui.user.focus_handle(cx);
        window.focus(&user, cx);
    }

    /// Waiting for Discord in the browser (`#acct-wait`).
    fn account_wait(&self, this: &WeakEntity<Self>, still: bool) -> gpui::Div {
        let p = pal();
        let (t1, t2) = (this.clone(), this.clone());
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .py(t::S_5)
            .px(t::S_4)
            .text_center()
            .rounded(t::R_MD)
            .bg(rgb(p.panel))
            .child(div().mb_1().child(spinner(28., p.discord, still)))
            .child(
                div()
                    .id("acct-wait-title")
                    .role(Role::Status)
                    .aria_label("Finish signing in in your browser…")
                    .font_weight(FontWeight::BOLD)
                    .child("Finish signing in in your browser…"),
            )
            .child(
                div()
                    .mb_2()
                    .text_size(t::FS_MD)
                    .text_color(rgb(p.text_2))
                    .child("We opened Discord there. Once you approve it, your browser opens Ping Floyd, or shows a code to type here."),
            )
            .child(div().w(t::u(240.)).flex().flex_col().gap(t::u(6.)).child(acct_field("Code from your browser", &self.acct.code)))
            .children(self.acct.error.clone().map(error_line))
            .child(div().w(t::u(240.)).child(primary("acct-code-go", "Sign in").on_click(move |_, _, cx| {
                t1.update(cx, Shell::send_code).ok();
            })))
            .child(quiet("acct-code-cancel", "Cancel").on_click(move |_, _, cx| {
                t2.update(cx, Shell::discord_cancel).ok();
            }))
    }

    /// The recovery code (`#acct-code-view`): the warning, the code, Copy, I saved it.
    fn account_code(&self, code: &str, this: &WeakEntity<Self>) -> gpui::Div {
        const WARN: &str =
            "Save this code now. It's the only way back in if you forget your password, and it won't be shown again.";
        let p = pal();
        let (t1, t2) = (this.clone(), this.clone());
        let (copy, mark) = if self.acct_ui.copied {
            ("Copied", "check")
        } else {
            ("Copy", "copy")
        };
        let bold = gpui::HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            ..gpui::HighlightStyle::default()
        };
        let text = code.to_string();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .id("acct-warn")
                    .role(Role::Note)
                    .aria_label(WARN)
                    .py(t::u(10.))
                    .px(t::S_3)
                    .rounded(t::R_MD)
                    .bg(gpui::rgba(0xf2b3_3d1f))
                    .border_1()
                    .border_color(gpui::rgba(0xf2b3_3d59))
                    .text_size(t::FS_MD)
                    .child(gpui::StyledText::new(WARN).with_highlights([(0.."Save this code now.".len(), bold)])),
            )
            .child(
                div()
                    .id("acct-recovery")
                    .debug_selector(|| "acct-recovery".into())
                    .role(Role::Label)
                    .aria_label(text.clone())
                    .py(t::u(14.))
                    .px(t::S_3)
                    .rounded(t::R_MD)
                    .bg(rgb(p.well))
                    .border_1()
                    .border_color(gpui::rgba(p.line_2))
                    .font_family(super::rich::MONO)
                    .text_size(t::FS_LG)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_center()
                    .child(text.clone()),
            )
            .child(
                div().flex().justify_center().child(
                    quiet("acct-copy", "")
                        .aria_label(copy)
                        .flex()
                        .items_center()
                        .min_h(t::u(36.))
                        .child(crate::widgets::icon(mark, 16., rgb(p.on_accent)).mr(t::u(6.)))
                        .child(copy)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                            t1.update(cx, |_, cx| Self::copied(cx)).ok();
                        }),
                ),
            )
            .child(
                primary("acct-saved", "I saved it")
                    .mt_2()
                    .track_focus(&self.acct_ui.saved)
                    .on_click(move |_, w, cx| {
                        t2.update(cx, |s, cx| {
                            s.acct_ui.recovery = None;
                            s.account_opened();
                            let dialog = s.modal.as_ref().map(|m| m.focus.clone());
                            if let Some(f) = dialog {
                                w.focus(&f, cx);
                            }
                            cx.notify();
                        })
                        .ok();
                    }),
            )
    }

    /// "Copied" on the button for two seconds.
    fn copied(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            this.update(cx, |s, cx| {
                s.acct_ui.copied = true;
                cx.notify();
            })
            .ok();
            cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
            this.update(cx, |s, cx| {
                s.acct_ui.copied = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Signed in: today's cards, in its order.
    #[allow(clippy::too_many_lines, clippy::many_single_char_names)] // one card per part of the account
    fn account_manage(&self, this: &WeakEntity<Self>) -> gpui::Div {
        let Some(s) = self.acct.vm.signed_in.clone() else {
            return div();
        };
        let u = &self.acct_ui;
        let no_pass = s.pass == Some(false);
        let t = this.clone();
        let mut col = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(dialog_card("Signed in").child(row(
                &s.user,
                "Your settings sync to this account",
                quiet("acct-sign-out", "Sign out").on_click(move |_, _, cx| {
                    t.update(cx, |s, cx| {
                        s.acct.send(AccountCommand::SignOut { everywhere: false });
                        cx.notify();
                    })
                    .ok();
                }),
            )));
        if self.acct.vm.discord_on || s.discord {
            let t = this.clone();
            let status = if !s.discord {
                "Not linked: one click to sign in, no password to type"
            } else if no_pass {
                "Linked. Set a password below before you unlink it."
            } else {
                "Linked"
            };
            let mut b = quiet("account-link", if s.discord { "Unlink" } else { "Link Discord" });
            if s.discord && no_pass {
                b = b.opacity(0.5);
            } else {
                let linked = s.discord;
                b = b.on_click(move |_, _, cx| {
                    t.update(cx, |sh, cx| {
                        sh.acct.error = None;
                        sh.acct.send(if linked {
                            AccountCommand::DiscordUnlink
                        } else {
                            AccountCommand::DiscordStart { link: true, web: false }
                        });
                        cx.notify();
                    })
                    .ok();
                });
            }
            col = col.child(dialog_card("Discord").child(row("Sign in with Discord", status, b)));
        }
        // the synced secrets' key
        if s.keyless && s.pass.is_some() {
            let t = this.clone();
            let (note_text, label) = if s.pass == Some(true) {
                (
                    "You signed in with Discord, so this device keeps your saved room passwords, admin keys and jam key to itself. Type your account password to sync them, encrypted.",
                    "Account password",
                )
            } else {
                (
                    "Your saved room passwords, admin keys and jam key stay on this device only. Choose a passphrase to sync them, encrypted, and type the same one on your other devices.",
                    "Passphrase (10 characters or more)",
                )
            };
            col = col.child(
                dialog_card("Protect saved room passwords")
                    .child(note(note_text))
                    .child(acct_field(label, &u.phrase))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .child(button("account-unlock", "Sync them").on_click(move |_, _, cx| {
                                t.update(cx, |sh, cx| {
                                    let phrase = sh.acct_ui.phrase.read(cx).text().to_string();
                                    if let Some(e) = pass_error(&phrase) {
                                        sh.acct.error = Some(e.into());
                                    } else {
                                        sh.acct.error = None;
                                        sh.acct.send(AccountCommand::Unlock(phrase));
                                        sh.acct_ui.phrase.update(cx, |t, cx| t.set_text("", cx));
                                    }
                                    cx.notify();
                                })
                                .ok();
                            })),
                    ),
            );
        }
        col = col.children(
            self.server_access(this)
                .map(|list| dialog_card("Server access").child(list)),
        );
        let mut devices = dialog_card("Devices");
        for (i, d) in s.devices.iter().enumerate() {
            let (t, id, current) = (this.clone(), d.id.clone(), d.current);
            let when = if current {
                "This device".to_string()
            } else {
                format!("Last used {}", super::time::date(&d.last))
            };
            devices = devices.child(row(
                &d.label,
                &when,
                quiet(("account-dev", i), "Sign out")
                    .aria_label(format!("Sign out {}", d.label))
                    .on_click(move |_, _, cx| {
                        let id = id.clone();
                        t.update(cx, |sh, cx| {
                            sh.acct.send(if current {
                                AccountCommand::SignOut { everywhere: false }
                            } else {
                                AccountCommand::SignOutDevice(id)
                            });
                            cx.notify();
                        })
                        .ok();
                    }),
            ));
        }
        let t = this.clone();
        col = col.child(devices.child(div().flex().justify_end().child(
            danger("account-out-all", "Sign out everywhere").on_click(move |_, _, cx| {
                t.update(cx, |sh, cx| {
                    sh.acct.send(AccountCommand::SignOut { everywhere: true });
                    cx.notify();
                })
                .ok();
            }),
        )));
        // the password and the recovery code
        let (t1, t2) = (this.clone(), this.clone());
        col.child(
            dialog_card(if no_pass {
                "Set a password"
            } else {
                "Password and recovery code"
            })
            .children((!no_pass).then(|| acct_field("Current password", &u.current)))
            .child(acct_field(if no_pass { "Password" } else { "New password" }, &u.next))
            .child(note("At least 10 characters."))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .children((!no_pass).then(|| {
                        quiet("account-newcode", "New recovery code").on_click(move |_, _, cx| {
                            t2.update(cx, |sh, cx| {
                                let cur = sh.acct_ui.current.read(cx).text().to_string();
                                if cur.is_empty() {
                                    sh.acct.error =
                                        Some("Type your current password to make a new recovery code.".into());
                                } else {
                                    sh.acct.error = None;
                                    sh.acct.send(AccountCommand::NewRecoveryCode { password: cur });
                                    sh.acct_ui.current.update(cx, |t, cx| t.set_text("", cx));
                                }
                                cx.notify();
                            })
                            .ok();
                        })
                    }))
                    .child(
                        button(
                            "account-change",
                            if no_pass { "Set password" } else { "Change password" },
                        )
                        .on_click(move |_, _, cx| {
                            t1.update(cx, |sh, cx| {
                                let (cur, next) = (
                                    sh.acct_ui.current.read(cx).text().to_string(),
                                    sh.acct_ui.next.read(cx).text().to_string(),
                                );
                                if let Some(e) = pass_error(&next) {
                                    sh.acct.error = Some(e.into());
                                } else if !no_pass && cur.is_empty() {
                                    sh.acct.error = Some("Type your current password.".into());
                                } else {
                                    sh.acct.error = None;
                                    sh.acct.send(AccountCommand::ChangePassword { current: cur, next });
                                    for f in [&sh.acct_ui.current, &sh.acct_ui.next] {
                                        f.update(cx, |t, cx| t.set_text("", cx));
                                    }
                                }
                                cx.notify();
                            })
                            .ok();
                        }),
                    ),
            ),
        )
        .children(self.acct.error.clone().map(error_line))
    }

    /// Who may use a private server (today's Server access), when this account may say: in the account dialog and
    /// Settings › Account.
    #[allow(clippy::many_single_char_names)] // one short card
    pub(super) fn server_access(&self, this: &WeakEntity<Self>) -> Option<gpui::Div> {
        let a = self.acct.vm.signed_in.as_ref()?.access.as_ref()?;
        let (p, u) = (pal(), &self.acct_ui);
        let mut col = div().flex().flex_col().gap_2();
        col = col.child(
            div()
                .text_color(rgb(p.muted))
                .child("Built in: ")
                .child(a.built_in.join(", ")),
        );
        for (i, (name, _)) in a.added.iter().enumerate() {
            let (t, n) = (this.clone(), name.clone());
            col = col.child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().child(name.clone()))
                    .child(
                        quiet(("account-acc", i), "Remove")
                            .aria_label(format!("Remove {name}"))
                            .on_click(move |_, _, cx| {
                                t.update(cx, |sh, _| sh.acct.send(AccountCommand::AccessRemove(n.clone())))
                                    .ok();
                            }),
                    ),
            );
        }
        let t = this.clone();
        col = col
            .child(field("Add a Discord username", &u.add))
            .child(quiet("account-acc-add", "Add").on_click(move |_, _, cx| {
                t.update(cx, |sh, cx| {
                    let n = sh.acct_ui.add.read(cx).text().trim().to_string();
                    if !n.is_empty() {
                        sh.acct.send(AccountCommand::AccessAdd(n));
                        sh.acct_ui.add.update(cx, |t, cx| t.set_text("", cx));
                    }
                })
                .ok();
            }));
        Some(col)
    }
}

/// `.us-row`: the words shrink, the button stays on the right.
fn row(label: &str, help: &str, control: impl gpui::IntoElement) -> gpui::Div {
    crate::widgets::found::note(label, help);
    div()
        .flex()
        .items_center()
        .gap(t::S_3)
        .py(t::S_2)
        .child(
            (div()
                .flex_1()
                .min_w(gpui::px(0.))
                .line_height(gpui::relative(t::LH_TIGHT)))
            .child(div().text_size(t::FS_MD).child(label.to_string()))
            .child(
                div()
                    .mt(t::u(2.))
                    .text_size(t::FS_SM)
                    .text_color(rgb(pal().muted))
                    .child(help.to_string()),
            ),
        )
        .child(div().flex_none().child(control))
}

fn small_label(text: &'static str) -> gpui::Div {
    div()
        .text_size(t::FS_SM)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(pal().text_2))
        .child(text)
}

/// A field as the account dialog labels it.
fn acct_field(label: &'static str, input: &Entity<TextInput>) -> gpui::Div {
    (div().mt_2().flex().flex_col().gap_2())
        .child(small_label(label))
        .child(input.clone())
}

/// `.field-hint` and `.acct-note`.
fn note(text: &'static str) -> gpui::Div {
    div().text_size(t::FS_SM).text_color(rgb(pal().text_2)).child(text)
}

/// `.acct-primary`: the form's main button, across it, 44 px.
fn primary(id: &'static str, label: &'static str) -> crate::widgets::motion::Eased {
    button(id, label)
        .w_full()
        .min_h(t::u(44.))
        .flex()
        .items_center()
        .justify_center()
        .gap_2()
        .font_weight(FontWeight::SEMIBOLD)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usernames_and_passwords_follow_todays_rules() {
        assert!(user_error("ann").is_none());
        assert!(user_error("a_b.c-9").is_none());
        assert!(user_error("an").is_some());
        assert!(user_error("Ann").is_some());
        assert!(user_error("a b").is_some());
        assert!(user_error(&"a".repeat(33)).is_some());
        assert!(pass_error("0123456789").is_none());
        assert!(pass_error("short").is_some());
        assert!(pass_error(&"x".repeat(257)).is_some());
    }
}
