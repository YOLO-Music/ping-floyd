//! The account, as the join card and Settings › Account use it: what its task says and asks (the dialogs, the recovery
//! code), what a sync brought, and signing in with Discord.

use gpui::{
    Context, Entity, FocusHandle, Focusable as _, FontWeight, ParentElement, Styled, WeakEntity, div, prelude::*, rgb,
};
use pf_core::{AccountCommand, AccountCore, AccountEvent, AccountVm};
use tokio::sync::mpsc;

use super::super::{Focus, Shell, button, pal, quiet};
use super::{error_line, field};
use crate::account_store::SyncStorage;
use crate::rooms::{SavedRoom, room_id};
use crate::widgets::TextInput;

/// The only page Sign in with Discord may open in the browser (today's `open-discord` check in main.js).
const DISCORD_AUTHORIZE: &str = "https://discord.com/oauth2/authorize?";

/// The account as the join screen uses it.
pub(in crate::views) struct JoinAccount {
    pub(in crate::views) tx: mpsc::UnboundedSender<AccountCommand>,
    pub(in crate::views) vm: AccountVm,
    /// The code field while Discord waits in the browser.
    pub(super) code: Entity<TextInput>,
    /// The account's own error line.
    pub(in crate::views) error: Option<String>,
    /// A private server refused this Discord name: "Ask an admin to add <name>".
    pub(super) not_listed: Option<String>,
    /// A Discord sign-in started here with a room typed: join it once signed in (#692).
    pub(in crate::views) rejoin: bool,
    /// Launch's room, joined once the account's launch sync is done (it may bring a new identity).
    pub(super) launch: Option<SavedRoom>,
    /// Where the account keeps what it syncs (rooms, name): a forgotten room is noted there.
    pub(in crate::views) store: SyncStorage,
}

impl JoinAccount {
    /// Watches the account's view model and events, and makes the code field.
    pub(in crate::views) fn start(
        account: AccountCore,
        store: SyncStorage,
        launch: Option<SavedRoom>,
        cx: &mut Context<Shell>,
    ) -> Self {
        let AccountCore {
            commands,
            mut vm,
            mut events,
        } = account;
        cx.spawn(async move |this, cx| {
            loop {
                let v = vm.borrow_and_update().clone();
                if this.update(cx, |s, cx| s.set_account(v, cx)).is_err() || vm.changed().await.is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while let Some(e) = events.recv().await {
                if this.update(cx, |s, cx| s.account_event(e, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let t = cx.weak_entity();
        let code = cx.new(|cx| {
            TextInput::new("Code from your browser", "6 digits", cx)
                .tall()
                .on_submit(move |_, _, cx| {
                    let t = t.clone();
                    cx.defer(move |cx| {
                        t.update(cx, Shell::send_code).ok();
                    });
                })
        });
        Self {
            tx: commands,
            vm: AccountVm::default(),
            code,
            error: None,
            not_listed: None,
            rejoin: false,
            launch,
            store,
        }
    }

    /// The launch join is still waiting for the account.
    pub(in crate::views) fn launching(&self) -> bool {
        self.launch.is_some()
    }

    /// Cancel: no launch join after all.
    pub(in crate::views) fn cancel_launch(&mut self) {
        self.launch = None;
    }

    pub(in crate::views) fn code_focus(&self, cx: &gpui::App) -> FocusHandle {
        self.code.focus_handle(cx)
    }

    /// A room forgotten here while signed in is forgotten on the account's other devices too.
    pub(in crate::views) fn forgot(&self, address: &str) {
        if self.vm.signed_in.is_some() {
            self.store.forgot(&room_id(address), super::super::people::now_ms());
        }
    }

    /// `user`'s id in rooms, while they are who is signed in here.
    pub(in crate::views) fn who(&self, user: &str) -> Option<String> {
        pf_core::account_who(&self.store, user)
    }

    pub(in crate::views) fn send(&self, c: AccountCommand) {
        // the account task ends only with the app
        let _ = self.tx.send(c);
    }
}

/// Opens Discord's page in the browser: only Discord's authorize page (anything else is refused).
fn open_discord(url: &str, cx: &mut gpui::App) {
    if url.starts_with(DISCORD_AUTHORIZE) {
        crate::platform::open_url(url, cx);
    } else {
        tracing::warn!("refused to open a sign-in page that isn't Discord's");
    }
}

/// What "Remove them" loses of the direct messages: the ones the account isn't known to hold, and what may happen to
/// the rest later.
fn dms_gone(lost: usize) -> String {
    let lost = match lost {
        0 => String::new(),
        1 => " 1 direct message isn't known to be on your account and will be gone for good.".into(),
        n => format!(" {n} direct messages aren't known to be on your account and will be gone for good."),
    };
    format!("{lost} Changing or resetting your password on another device can delete your account's copy too.")
}

impl Shell {
    pub(in crate::views) fn set_account(&mut self, v: AccountVm, cx: &mut Context<Self>) {
        let waiting_now = v.discord_waiting && !self.acct.vm.discord_waiting;
        self.acct.vm = v;
        self.inbox_owner(cx);
        // "Signed out." must not outlive the next sign-in
        if self.acct.vm.signed_in.is_some() && self.info.as_deref() == Some("Signed out.") {
            self.info = None;
        }
        if waiting_now {
            self.acct.code.update(cx, |t, cx| t.set_text("", cx));
            self.focus = Some(Focus::Code);
        }
        // launch opens the last named room (owner: no login page every time), filling the form so a failure shows
        // its error over the room and password, and retries like a reconnect (boot.js)
        if self.acct.vm.ready
            && let Some(r) = self.acct.launch.take()
        {
            // the sync may have brought a new password, or forgotten the room elsewhere: then the join screen stays
            self.reload_saved(cx);
            if let Some(r) = self.saved.find(&r.address).cloned() {
                let name = self.saved.name.clone();
                self.join(&name, &r.address, &r.password, true, cx);
            }
        }
        cx.notify();
    }

    #[allow(clippy::too_many_lines)] // one arm per event
    fn account_event(&mut self, e: AccountEvent, cx: &mut Context<Self>) {
        match e {
            AccountEvent::Error(m) => self.acct.error = Some(m),
            AccountEvent::DiscordWrongCode => {
                self.acct.error = Some("That code doesn't match. Check the one in your browser.".into());
            }
            AccountEvent::NotListed(name) => {
                self.acct.rejoin = false;
                self.acct.not_listed = Some(name);
            }
            AccountEvent::OpenDiscord { url, .. } => open_discord(&url, cx),
            // the account waits for the answers (accounts.md: a first sign-in asks before this device's rooms go up)
            AccountEvent::AskAddRooms => {
                let (yes, no) = (self.acct.tx.clone(), self.acct.tx.clone());
                self.ask_or(
                    "Add this device's rooms and admin keys to this account? If not, they stay on this device only.",
                    "Add them",
                    move |_, _| drop(yes.send(AccountCommand::AddRooms(true))),
                    Some(Box::new(move |_, _| drop(no.send(AccountCommand::AddRooms(false))))),
                    cx,
                );
                if let Some(c) = self.confirm.as_mut() {
                    c.no = "Keep them here";
                    c.calm = true;
                }
            }
            AccountEvent::AskRemoveSecrets {
                some_stay,
                dms,
                dms_lost,
            } => {
                let (yes, no) = (self.acct.tx.clone(), self.acct.tx.clone());
                let stay = if some_stay {
                    " Rooms and admin keys only on this device stay, so you don't lose admin."
                } else {
                    ""
                };
                self.ask_or(
                    format!(
                        "Also remove your rooms, admin keys{} jam key from this device?{stay}{}",
                        if dms { ", direct messages and" } else { " and" },
                        if dms { dms_gone(dms_lost) } else { String::new() }
                    ),
                    "Remove them",
                    move |_, _| drop(yes.send(AccountCommand::RemoveSecrets(true))),
                    Some(Box::new(move |_, _| {
                        drop(no.send(AccountCommand::RemoveSecrets(false)));
                    })),
                    cx,
                );
                if let Some(c) = self.confirm.as_mut() {
                    c.no = "Keep them";
                }
            }
            AccountEvent::AskSignOutUnsaved => {
                let (yes, no) = (self.acct.tx.clone(), self.acct.tx.clone());
                self.ask_or(
                    "The racks you saved haven't reached your account yet. Sign out and lose that save?",
                    "Sign out anyway",
                    move |_, _| {
                        drop(yes.send(AccountCommand::SignOutUnsaved(true)));
                    },
                    Some(Box::new(move |_, _| {
                        drop(no.send(AccountCommand::SignOutUnsaved(false)));
                    })),
                    cx,
                );
                if let Some(c) = self.confirm.as_mut() {
                    c.no = "Stay signed in";
                }
            }
            AccountEvent::AskPasswordDms => {
                let (yes, no) = (self.acct.tx.clone(), self.acct.tx.clone());
                self.ask_or(
                    "Not all direct messages on your account could be copied to this device. Changing the password deletes them from your account, so any that aren't on one of your devices are gone for good. Change it anyway?",
                    "Change it anyway",
                    move |_, _| drop(yes.send(AccountCommand::PasswordAnyway(true))),
                    Some(Box::new(move |_, _| drop(no.send(AccountCommand::PasswordAnyway(false))))),
                    cx,
                );
            }
            AccountEvent::DmsArrived => {
                self.inbox.core.take_in();
                self.dms_changed();
            }
            AccountEvent::DmsUnreadable => {
                let said = "Some direct messages on your account can't be read by this app. They were left as they are. Updating the app may help.";
                self.announcer.say(said);
                self.notice = Some(said.into());
            }
            AccountEvent::Recovery { code } => self.show_recovery(code, cx),
            AccountEvent::SettingsChanged => self.reload_synced(cx),
            AccountEvent::ListsChanged => self.lists_changed(cx),
            AccountEvent::RoomsCut(said) => self.rooms_cut(Some(said)),
            AccountEvent::Invites(waited) => self.invites_waited(waited),
            AccountEvent::SignedOut => {
                self.inviting.cards.clear(); // theirs, not the next person's
                self.reload_synced(cx); // "remove my rooms" may have emptied them
                self.account_mode(super::super::account::Mode::SignIn, cx); // not left on Create account
                self.info = Some("Signed out.".into());
            }
            AccountEvent::Toast(t) => {
                self.announcer.say(&t);
                self.info = Some(t);
                // a newcomer with no name yet goes by the account's (#692)
                if self.name.read(cx).text().trim().is_empty()
                    && let Some(s) = &self.acct.vm.signed_in
                {
                    let user = s.user.clone();
                    self.name.update(cx, |t, cx| t.set_text(&user, cx));
                }
                // signed in (or linked again) from the join card with a room typed: that room (accounts.md, #692)
                if std::mem::take(&mut self.acct.rejoin) {
                    self.join_typed(cx);
                }
            }
        }
        cx.notify();
    }

    /// The recovery code is shown once: copied for you, since text here can't be selected. Escape asks before it goes.
    fn show_recovery(&mut self, code: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(code.clone()));
        let text = format!(
            "Your recovery code: {code}. It's copied to your clipboard. Save it somewhere safe: it is the only way back if you forget your password, and it isn't shown again."
        );
        let closed = move |s: &mut Self, cx: &mut Context<Self>| {
            let back = move |s: &mut Self, cx: &mut Context<Self>| s.show_recovery(code, cx);
            s.ask_or(
                "Close without saving your recovery code? It isn't shown again.",
                "Close",
                |_, _| {},
                Some(Box::new(back)),
                cx,
            );
            if let Some(c) = s.confirm.as_mut() {
                c.no = "Show the code";
            }
        };
        self.ask_or(text, "I saved it", |_, _| {}, Some(Box::new(closed)), cx);
        if let Some(c) = self.confirm.as_mut() {
            (c.no, c.calm) = ("Close", true);
        }
    }

    /// Says which saved rooms went for newer ones, or stay on this device only, if any.
    pub(in crate::views) fn rooms_cut(&mut self, said: Option<String>) {
        if let Some(t) = said {
            self.announcer.say(&t);
            self.notice = Some(t); // stays until closed, as an error: a room isn't where you expect it
        }
    }

    /// Rooms added elsewhere arrive with the lists.
    fn lists_changed(&mut self, cx: &mut Context<Self>) {
        self.reload_saved(cx);
        self.reread_mixer();
    }

    /// Your rooms, the name and admin keys again. A password changed on another computer replaces the old one in the
    /// form and in a join on its way too: joining with the old one must not pass for a newly typed password.
    fn reload_saved(&mut self, cx: &mut Context<Self>) {
        let was = self.saved.clone();
        self.saved.reload();
        let changed = |address: &str, password: &str| {
            let (old, new) = (was.find(address)?, self.saved.find(address)?);
            (password == old.password && new.password != old.password).then(|| new.password.clone())
        };
        let typed = self.address.read(cx).text().to_string();
        let in_form = changed(&typed, self.password.read(cx).text());
        let joining = (self.joining.as_ref()).and_then(|j| changed(&j.address, &j.password));
        if let (Some(j), Some(pw)) = (self.joining.as_mut(), joining) {
            j.password = pw;
        }
        if let Some(pw) = in_form {
            self.password.update(cx, |t, cx| t.set_text(&pw, cx));
        }
    }

    /// The mixer reads its saved scenes, presets and account racks again: a sync may have changed them.
    fn reread_mixer(&self) {
        drop(
            self.mixer
                .commands
                .send(pf_core::MixerCommand::Scene(pf_core::SceneCommand::Look)),
        );
    }

    /// The account changed Your rooms or the name: read them again (the rejoin today's reload does isn't needed: the room
    /// you're in stays).
    fn reload_synced(&mut self, cx: &mut Context<Self>) {
        self.reload_saved(cx);
        self.reread_mixer();
        // the account brought your status, chat font, picture, theme, accent and Saved: read them again
        let mut me = crate::me::MeFile::load(&self.settings);
        if !super::super::people::is_status_emoji(&me.me.status.emoji) {
            me.me.status.emoji.clear();
        }
        self.people_ui.me = me;
        self.send_status(true);
        self.prefs = crate::prefs::load(&self.settings);
        crate::palette::apply(self.prefs.theme(), self.prefs.accent_rgb(), self.os_dark);
        cx.refresh_windows();
        self.saved_msgs = Self::load_saved(&self.settings);
        let name = self.saved.name.clone();
        if !name.is_empty() {
            self.name.update(cx, |t, cx| t.set_text(&name, cx));
        }
        cx.notify();
    }

    /// A `pingfloyd://` link (the Discord sign-in page's "Open Ping Floyd"): when a sign-in waits for its code, the link
    /// carries it. Any other link, or one with no sign-in waiting, does nothing: the proof alone is useless.
    pub fn open_link(&mut self, url: &str, cx: &mut Context<Self>) {
        match crate::app_link::proof_of(url) {
            Some(code) if self.acct.vm.discord_waiting => {
                self.acct.error = None;
                self.acct.send(AccountCommand::DiscordCode(code));
            }
            Some(_) => tracing::info!("a sign-in link with no sign-in waiting: ignored"),
            None => tracing::warn!("an app link that isn't a sign-in: ignored"),
        }
        cx.notify();
    }

    /// Sign in with Discord (`link`: again, to confirm a private server's access).
    pub(super) fn discord_start(&mut self, link: bool, cx: &mut Context<Self>) {
        self.acct.error = None;
        self.acct.not_listed = None;
        self.acct.rejoin = !self.address.read(cx).text().trim().is_empty();
        self.acct.send(AccountCommand::DiscordStart { link, web: false });
        cx.notify();
    }

    pub(super) fn send_code(&mut self, cx: &mut Context<Self>) {
        if let Some(code) = code_of(self.acct.code.read(cx).text()) {
            self.acct.error = None;
            self.acct.send(AccountCommand::DiscordCode(code));
        } else {
            self.acct.error = Some("Type the 6-digit code your browser shows.".into());
        }
        cx.notify();
    }

    pub(super) fn discord_cancel(&mut self, cx: &mut Context<Self>) {
        self.acct.rejoin = false;
        self.acct.error = None;
        self.acct.send(AccountCommand::DiscordCancel);
        cx.notify();
    }

    /// User settings › Account: who is signed in (Sign out), or the way in with Discord and its code field while it waits.
    pub(in crate::views) fn account_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        let p = pal();
        let vm = &self.acct.vm;
        let mut col = div().flex().flex_col().gap_2();
        if vm.discord_waiting {
            let (t1, t2) = (this.clone(), this.clone());
            col = col
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .child("Finish signing in in your browser…"),
                )
                .child(
                    div()
                        .text_color(rgb(p.muted))
                        .child("Once you approve it in Discord, type the code your browser shows here."),
                )
                .child(field("Code from your browser", &self.acct.code))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(button("acct-code-go", "Sign in").on_click(move |_, _, cx| {
                            t1.update(cx, Shell::send_code).ok();
                        }))
                        .child(quiet("acct-code-cancel", "Cancel").on_click(move |_, _, cx| {
                            t2.update(cx, Shell::discord_cancel).ok();
                        })),
                );
        } else if let Some(s) = &vm.signed_in {
            let t = this.clone();
            col = col
                .child(
                    div()
                        .id("acct-signed-in")
                        .flex()
                        .gap_1()
                        .child("Signed in as")
                        .child(div().font_weight(FontWeight::BOLD).child(s.user.clone()))
                        .when(s.discord, |d| {
                            d.child(div().text_color(rgb(p.muted)).child("(Discord)"))
                        }),
                )
                .child(quiet("acct-sign-out", "Sign out").on_click(move |_, _, cx| {
                    t.update(cx, |s, cx| {
                        s.acct.send(AccountCommand::SignOut { everywhere: false });
                        cx.notify();
                    })
                    .ok();
                }));
        } else if vm.discord_on {
            let t = this.clone();
            col = col
                .child(div().text_color(rgb(p.muted)).child(
                    "You're a guest. Signing in with Discord keeps your rooms, status and settings on every device you use.",
                ))
                .child(button("acct-discord", "Sign in with Discord").on_click(move |_, _, cx| {
                    t.update(cx, Shell::sign_in_here).ok();
                }));
        } else {
            col = col.child(div().text_color(rgb(p.muted)).child("You're a guest on this device."));
        }
        if !vm.discord_waiting {
            col = col.child(self.account_more(this));
        }
        if let Some(e) = self.acct.error.clone() {
            col = col.child(error_line(e));
        }
        col.into_any_element()
    }

    /// Sign in with Discord from inside a room (the hint, Settings › Account): the code comes back in Settings › Account.
    pub(in crate::views) fn sign_in_here(&mut self, cx: &mut Context<Self>) {
        self.acct.error = None;
        self.acct.not_listed = None;
        self.acct.rejoin = false;
        self.acct.send(AccountCommand::DiscordStart {
            link: false,
            web: false,
        });
        cx.notify();
    }
}

/// The browser's 6-digit code from what was typed (spaces or dashes pasted with it are fine).
fn code_of(typed: &str) -> Option<String> {
    let code: String = typed.chars().filter(char::is_ascii_digit).collect();
    (code.len() == 6).then_some(code)
}

#[cfg(test)]
mod tests {
    use super::code_of;

    #[test]
    fn code_is_six_digits() {
        assert_eq!(code_of(" 123 456 ").as_deref(), Some("123456"));
        assert_eq!(code_of("123-456").as_deref(), Some("123456"));
        assert_eq!(code_of("12345"), None);
        assert_eq!(code_of("1234567"), None);
        assert_eq!(code_of(""), None);
    }
}

#[cfg(test)]
mod shell_tests {
    use gpui::TestAppContext;
    use pf_core::{AccountEvent, AccountVm, Command, SignedInVm};

    use super::super::super::harness::{harness_dir, shell};

    #[gpui::test]
    fn remove_them_says_how_many_messages_are_lost(cx: &mut TestAppContext) {
        let h = shell("remove-dms", false, cx);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                let mut ask = |dms, dms_lost| {
                    let e = AccountEvent::AskRemoveSecrets {
                        some_stay: false,
                        dms,
                        dms_lost,
                    };
                    s.account_event(e, cx);
                    s.confirm.take().unwrap().text.clone()
                };
                assert_eq!(
                    ask(true, 12),
                    "Also remove your rooms, admin keys, direct messages and jam key from this device? 12 direct messages aren't known to be on your account and will be gone for good. Changing or resetting your password on another device can delete your account's copy too."
                );
                assert!(ask(true, 0).contains("from this device? Changing or"));
                assert!(!ask(false, 0).contains("direct"));
            })
            .unwrap();
    }

    #[gpui::test]
    fn escape_never_loses_the_recovery_code(cx: &mut TestAppContext) {
        let h = shell("recovery", false, cx);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                let code = "made-up-code".to_owned();
                s.account_event(AccountEvent::Recovery { code }, cx);
                let escape = |s: &mut super::super::Shell, cx: &mut gpui::Context<super::super::Shell>| {
                    let c = s.confirm.take().unwrap();
                    if let Some(d) = c.declined {
                        d(s, cx);
                    }
                };
                escape(s, cx);
                let asked = s.confirm.as_ref().expect("asks once more");
                assert!(!asked.text.contains("made-up-code"));
                escape(s, cx);
                assert!(s.confirm.as_ref().unwrap().text.contains("made-up-code"), "back to it");
                escape(s, cx);
                (s.confirm.take().unwrap().then)(s, cx);
                assert!(s.confirm.is_none(), "closed on purpose");
            })
            .unwrap();
    }

    #[gpui::test]
    fn signing_in_with_a_room_typed_lands_there_under_the_accounts_name(cx: &mut TestAppContext) {
        let mut h = shell("signin", false, cx);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                s.name.update(cx, |t, cx| t.set_text("", cx));
                s.address.update(cx, |t, cx| t.set_text("garage", cx));
                s.discord_start(false, cx);
                s.acct.vm.signed_in = Some(SignedInVm {
                    user: "Cara".into(),
                    discord: true,
                    ..SignedInVm::default()
                });
                s.account_event(AccountEvent::Toast("Signed in.".into()), cx);
            })
            .unwrap();
        let sent = std::iter::from_fn(|| h.commands.try_recv().ok());
        let joins: Vec<_> = sent
            .filter_map(|c| match c {
                Command::Join(r) => Some(r.name.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(joins, ["Cara"]);
    }

    /// Two computers, one account: the room's password was changed on the other one while this one was off.
    #[gpui::test]
    fn launch_joins_with_the_password_the_sync_brought_and_keeps_it(cx: &mut TestAppContext) {
        let old = r#"[{"address":"jam","password":"old","t":1}]"#;
        let dir = harness_dir("launch-pw");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("rooms.json"), old).unwrap();
        std::fs::write(dir.join("name.txt"), "Ann").unwrap();
        let mut h = shell("launch-pw", false, cx);
        // the account's sync wrote it, then says it's ready; its event comes later
        std::fs::write(dir.join("rooms.json"), r#"[{"address":"jam","password":"new","t":5}]"#).unwrap();
        let ready = AccountVm {
            ready: true,
            ..AccountVm::default()
        };
        h.window.update(cx, |s, _, cx| s.set_account(ready, cx)).unwrap();
        let join = std::iter::from_fn(|| h.commands.try_recv().ok())
            .find_map(|c| if let Command::Join(j) = c { Some(j) } else { None })
            .unwrap();
        assert_eq!(join.password, "new");
        h.window
            .update(cx, |s, _, cx| {
                let joined = || pf_core::RoomVm {
                    phase: pf_core::Phase::Joined,
                    ..pf_core::RoomVm::default()
                };
                s.set_room(joined(), cx);
                let r = s.saved.rooms[0].clone();
                assert_eq!((r.password.as_str(), r.p), ("new", Some(5)));
                // changed again there, while a join with this one is on its way: the form and the join follow
                s.join("Ann", "jam", "new", false, cx);
                std::fs::write(
                    dir.join("rooms.json"),
                    r#"[{"address":"jam","password":"newer","t":9}]"#,
                )
                .unwrap();
                s.lists_changed(cx);
                assert_eq!(s.password.read(cx).text(), "newer");
                s.set_room(joined(), cx);
                let r = s.saved.rooms[0].clone();
                assert_eq!((r.password.as_str(), r.p), ("newer", Some(9)));
            })
            .unwrap();
    }
}
