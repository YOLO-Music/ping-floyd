//! The account dialog's job, in Settings › Account (account-dialog.ts, accounts.md): sign in, create an account or
//! reset with the recovery code beside Sign in with Discord; signed in, Link or Unlink Discord, the passphrase for the
//! synced secrets, the password and recovery code, the devices and Server access. The account task does the work.
use crate::widgets::tokens as t;
use gpui::{
    AppContext as _, Context, Entity, FontWeight, ParentElement, StatefulInteractiveElement, Styled, WeakEntity,
    Window, div, prelude::FluentBuilder as _, rgb,
};
use pf_core::AccountCommand;

use super::join::field;
use super::{Shell, button, pal, quiet};
use crate::widgets::TextInput;
use crate::widgets::button::link;

/// What the signed-out form is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Mode {
    #[default]
    SignIn,
    Create,
    Reset,
}

impl Mode {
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
        Self {
            mode: Mode::default(),
            user: cx.new(|cx| TextInput::new("Username", "3 to 32 of a-z 0-9 _ . -", cx).flush()),
            pass: cx.new(|cx| {
                TextInput::new("Password", "10 to 256 characters", cx)
                    .flush()
                    .secret()
                    .on_submit(submit)
            }),
            code: cx.new(|cx| TextInput::new("Recovery code", "the code you saved", cx).flush()),
            current: cx.new(|cx| TextInput::new("Current password", "your password", cx).flush().secret()),
            next: cx.new(|cx| {
                TextInput::new("New password", "10 to 256 characters", cx)
                    .flush()
                    .secret()
            }),
            phrase: cx.new(|cx| {
                TextInput::new("Account password or passphrase", "10 characters or more", cx)
                    .flush()
                    .secret()
            }),
            add: cx.new(|cx| TextInput::new("Add a Discord username", "their Discord username", cx).flush()),
        }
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

    /// The account dialog (today's `#account-dialog`), from the join screen and from Settings › Account.
    pub(super) fn account_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.account_opened();
        let title = if self.acct.vm.signed_in.is_some() {
            "Account"
        } else {
            "Sign in to Ping Floyd"
        };
        let body = |s: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
            s.modal_light = true; // today's `closedby="any"`
            s.account_section(&cx.weak_entity())
        };
        self.open_modal(title, body, window, cx);
    }

    /// The signed-out form: Sign in, Create an account, or Reset your password.
    fn account_form(&self, this: &WeakEntity<Self>) -> gpui::Div {
        let mode = self.acct_ui.mode;
        let p = pal();
        let (title, sub) = match mode {
            Mode::SignIn => (
                "Sign in with a password",
                "Optional: keeps your name, picture, rooms and settings the same on every device.",
            ),
            Mode::Create => (
                "Create your account",
                "Your settings follow you to every device. Rooms still use their own passwords.",
            ),
            Mode::Reset => (
                "Reset your password",
                "Use the recovery code you saved when you made your account. A reset deletes the direct messages kept on your account: only the ones on your devices stay.",
            ),
        };
        let (t1, t2, t3, t4) = (this.clone(), this.clone(), this.clone(), this.clone());
        let u = &self.acct_ui;
        div()
            .flex()
            .flex_col()
            .gap_2()
            // signing in, the dialog's own title has said it
            .children((mode != Mode::SignIn).then(|| div().font_weight(FontWeight::BOLD).child(title)))
            .child(div().text_color(rgb(p.muted)).child(sub))
            .child(field("Username", &u.user))
            .when(mode == Mode::Create, |d| {
                d.child(div().text_color(rgb(p.muted)).child(
                    "3 to 32 of a-z, 0-9, _ . - (capitals become small). A password of 10 to 256 characters; you will get a recovery code.",
                ))
            })
            .when(mode == Mode::Reset, |d| d.child(field("Recovery code", &u.code)))
            // today's sign-in form: "Forgot your password?" beside the password's label
            .when(mode == Mode::SignIn, |d| {
                let forgot = link("account-forgot", "Forgot your password?").on_click(move |_, _, cx| {
                    t4.update(cx, |s, cx| s.account_mode(Mode::Reset, cx)).ok();
                });
                d.child(
                    div()
                        .relative()
                        .child(field("Password", &u.pass))
                        .child(forgot.absolute().top_0().right_0().text_size(t::FS_SM)),
                )
            })
            .when(mode != Mode::SignIn, |d| d.child(field("New password", &u.pass)))
            .child(
                button("account-go", mode.go())
                    .flex()
                    .justify_center()
                    .on_click(move |_, _, cx| {
                        t1.update(cx, Shell::account_go).ok();
                    }),
            )
            .when(mode != Mode::SignIn, |d| {
                d.child(div().flex().child(link("account-back", "Back to sign in").on_click(move |_, _, cx| {
                    t2.update(cx, |s, cx| s.account_mode(Mode::SignIn, cx)).ok();
                })))
            })
            .when(mode == Mode::SignIn, |d| {
                d.child(
                    div()
                        .flex()
                        .justify_center()
                        .gap_1()
                        .child("New to Ping Floyd?")
                        .child(link("account-new", "Create an account").on_click(move |_, _, cx| {
                            t3.update(cx, |s, cx| s.account_mode(Mode::Create, cx)).ok();
                        })),
                )
                .child(
                    div()
                        .pt_3()
                        .border_t_1()
                        .border_color(gpui::rgba(p.line))
                        .text_center()
                        .text_size(t::FS_SM)
                        .text_color(rgb(p.muted))
                        .child("No account needed to join rooms. Close this to carry on as a guest."),
                )
            })
            .when(self.acct.vm.busy, |d| d.child(div().text_color(rgb(p.muted)).child("Working…")))
    }

    /// Signed in: Discord, the passphrase, the password, the devices and Server access.
    #[allow(clippy::too_many_lines, clippy::many_single_char_names)] // one card per part of the account
    fn account_manage(&self, this: &WeakEntity<Self>) -> gpui::Div {
        let p = pal();
        let Some(s) = self.acct.vm.signed_in.clone() else {
            return div();
        };
        let u = &self.acct_ui;
        let no_pass = s.pass == Some(false);
        let mut col = div().flex().flex_col().gap_3();
        // Discord
        if self.acct.vm.discord_on || s.discord {
            let t = this.clone();
            let status = if !s.discord {
                "Not linked: one click to sign in, no password to type".to_string()
            } else if no_pass {
                "Linked. Set a password below before you unlink it.".to_string()
            } else {
                "Linked".to_string()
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
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().font_weight(FontWeight::BOLD).child("Discord"))
                    .child(div().text_color(rgb(p.muted)).child(status))
                    .child(div().child(b)),
            );
        }
        // the synced secrets' key
        if s.keyless && s.pass.is_some() {
            let t = this.clone();
            let note = if s.pass == Some(true) {
                "Type your account password to sync them, encrypted."
            } else {
                "Choose a passphrase to sync them, encrypted."
            };
            let why = if s.pass == Some(true) {
                "You signed in with Discord, so this device keeps your saved room passwords, admin keys and jam key to itself until you sync them."
            } else {
                "Your saved room passwords, admin keys and jam key stay on this device only. Type the same passphrase on your other devices."
            };
            col = col
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .child("Protect saved room passwords"),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .text_color(rgb(p.muted))
                        .child(note)
                        .child(super::settings::info("sync-help", why)),
                )
                .child(field("Account password or passphrase", &u.phrase))
                .child(quiet("account-unlock", "Sync them").on_click(move |_, _, cx| {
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
                }));
        }
        // the password and the recovery code
        {
            let (t1, t2) = (this.clone(), this.clone());
            col = col
                .child(div().font_weight(FontWeight::BOLD).child(if no_pass {
                    "Set a password"
                } else {
                    "Password and recovery code"
                }))
                .when(!no_pass, |d| d.child(field("Current password", &u.current)))
                .child(field(if no_pass { "Password" } else { "New password" }, &u.next))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            quiet(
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
                        )
                        .when(!no_pass, |d| {
                            d.child(quiet("account-newcode", "New recovery code").on_click(move |_, _, cx| {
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
                            }))
                        }),
                );
        }
        // devices
        col = col.child(div().font_weight(FontWeight::BOLD).child("Devices"));
        for (i, d) in s.devices.iter().enumerate() {
            let (t, id) = (this.clone(), d.id.clone());
            let label = if d.current {
                format!("{} (this device)", d.label)
            } else {
                d.label.clone()
            };
            col = col.child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().child(label))
                    .when(!d.current, |r| {
                        r.child(
                            quiet(("account-dev", i), "Sign out")
                                .aria_label(format!("Sign out {}", d.label))
                                .on_click(move |_, _, cx| {
                                    t.update(cx, |sh, _| sh.acct.send(AccountCommand::SignOutDevice(id.clone())))
                                        .ok();
                                }),
                        )
                    }),
            );
        }
        let t = this.clone();
        col = col.child(
            quiet("account-out-all", "Sign out everywhere").on_click(move |_, _, cx| {
                t.update(cx, |sh, cx| {
                    sh.acct.send(AccountCommand::SignOut { everywhere: true });
                    cx.notify();
                })
                .ok();
            }),
        );
        col = col.children(self.server_access(this).map(|list| {
            (div().flex().flex_col().gap_2())
                .child(div().font_weight(FontWeight::BOLD).child("Server access"))
                .child(list)
        }));
        col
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

    /// What goes under Settings › Account's Discord line: the password form for a guest, the whole account when signed in.
    pub(super) fn account_more(&self, this: &WeakEntity<Self>) -> gpui::Div {
        if self.acct.vm.signed_in.is_some() {
            self.account_manage(this)
        } else {
            self.account_form(this)
        }
    }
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
