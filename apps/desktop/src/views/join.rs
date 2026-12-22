//! The join screen (web.md, "Your rooms"; accounts.md): your picture and name, Sign in with Discord (the browser's code
//! typed back), Your rooms, room and password, Join, the launch join's quiet "Joining <room>…", and the update button.
use std::sync::{Arc, OnceLock};

use gpui::{
    AppContext as _, Context, Entity, FocusHandle, Focusable as _, FontWeight, Image, ImageFormat, InteractiveElement,
    IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, WeakEntity, div,
    prelude::FluentBuilder as _, rgb,
};
use pf_core::{AccountCommand, AccountCore, AccountEvent, AccountVm, Phase};
use tokio::sync::mpsc;

use super::rail::{rail_icons, room_face};
use super::{Focus, Shell, button, pal, problem_text, quiet, retry_text};
use crate::account_store::SyncStorage;
use crate::mixer::look;
use crate::rooms::{SavedRoom, room_id};
use crate::settings_nav::Section;
use crate::update::update_box;
use crate::widgets::TextInput;
use crate::widgets::button::ghost;

/// The only page Sign in with Discord may open in the browser (today's `open-discord` check in main.js).
const DISCORD_AUTHORIZE: &str = "https://discord.com/oauth2/authorize?";

/// The app's icon, decoded once.
fn app_icon() -> Arc<Image> {
    static ICON: OnceLock<Arc<Image>> = OnceLock::new();
    ICON.get_or_init(|| {
        let png = include_bytes!("../../../../build/icon.png");
        Arc::new(Image::from_bytes(ImageFormat::PNG, png.to_vec()))
    })
    .clone()
}

/// The account as the join screen uses it.
pub(super) struct JoinAccount {
    pub(super) tx: mpsc::UnboundedSender<AccountCommand>,
    pub(super) vm: AccountVm,
    /// The code field while Discord waits in the browser.
    code: Entity<TextInput>,
    /// The account's own error line.
    pub(super) error: Option<String>,
    /// A private server refused this Discord name: "Ask an admin to add <name>".
    not_listed: Option<String>,
    /// A Discord sign-in started here with a room typed: join it once signed in (#692).
    pub(super) rejoin: bool,
    /// Launch's room, joined once the account's launch sync is done (it may bring a new identity).
    launch: Option<SavedRoom>,
    /// Where the account keeps what it syncs (rooms, name): a forgotten room is noted there.
    pub(super) store: SyncStorage,
}

impl JoinAccount {
    /// Watches the account's view model and events, and makes the code field.
    pub(super) fn start(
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
    pub(super) fn launching(&self) -> bool {
        self.launch.is_some()
    }

    /// Cancel: no launch join after all.
    pub(super) fn cancel_launch(&mut self) {
        self.launch = None;
    }

    pub(super) fn code_focus(&self, cx: &gpui::App) -> FocusHandle {
        self.code.focus_handle(cx)
    }

    /// A room forgotten here while signed in is forgotten on the account's other devices too.
    pub(super) fn forgot(&self, address: &str) {
        if self.vm.signed_in.is_some() {
            self.store.forgot(&room_id(address), super::people::now_ms());
        }
    }

    /// `user`'s id in rooms, while they are who is signed in here.
    pub(super) fn who(&self, user: &str) -> Option<String> {
        pf_core::account_who(&self.store, user)
    }

    pub(super) fn send(&self, c: AccountCommand) {
        // the account task ends only with the app
        let _ = self.tx.send(c);
    }
}

/// Opens Discord's page in the browser: only Discord's authorize page (anything else is refused), and never from a
/// test copy, which logs it instead (accounts.md: test copies never open the browser).
fn open_discord(url: &str, test_copy: bool, cx: &mut gpui::App) {
    if test_copy {
        tracing::info!("test copy: Discord sign-in page not opened: {url}");
    } else if url.starts_with(DISCORD_AUTHORIZE) {
        cx.open_url(url);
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
    pub(super) fn set_account(&mut self, v: AccountVm, cx: &mut Context<Self>) {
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
            AccountEvent::OpenDiscord { url, .. } => open_discord(&url, self.mixer.mute_audio, cx),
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
                self.account_mode(super::account::Mode::SignIn, cx); // not left on Create account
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
    pub(super) fn rooms_cut(&mut self, said: Option<String>) {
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
        if !super::people::is_status_emoji(&me.me.status.emoji) {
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
    fn discord_start(&mut self, link: bool, cx: &mut Context<Self>) {
        self.acct.error = None;
        self.acct.not_listed = None;
        self.acct.rejoin = !self.address.read(cx).text().trim().is_empty();
        self.acct.send(AccountCommand::DiscordStart { link, web: false });
        cx.notify();
    }

    fn send_code(&mut self, cx: &mut Context<Self>) {
        if let Some(code) = code_of(self.acct.code.read(cx).text()) {
            self.acct.error = None;
            self.acct.send(AccountCommand::DiscordCode(code));
        } else {
            self.acct.error = Some("Type the 6-digit code your browser shows.".into());
        }
        cx.notify();
    }

    fn discord_cancel(&mut self, cx: &mut Context<Self>) {
        self.acct.rejoin = false;
        self.acct.error = None;
        self.acct.send(AccountCommand::DiscordCancel);
        cx.notify();
    }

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

    /// The installed version (vpk stamps it, not Cargo); the crate's in a build that isn't installed.
    pub(super) fn version_text(&self) -> String {
        let version = self.updater.version();
        format!("Version {}", version.as_deref().unwrap_or(env!("CARGO_PKG_VERSION")))
    }

    /// The app's version, small, under the card (today shows it on the join card).
    fn version_line(&self) -> impl IntoElement + use<> {
        div()
            .id("join-version")
            .text_center()
            .text_size(gpui::rems(12. / 16.))
            .text_color(rgb(pal().muted))
            .child(self.version_text())
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn render_join(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        self.password_hint(cx);
        let p = pal();
        let typed = self.address.read(cx).text().trim().to_string();
        let waiting =
            self.acct.launching() || matches!(self.room.phase, Phase::Connecting | Phase::Reconnecting { .. });
        let mut card = div()
            .id("join-card")
            .w(gpui::rems(420. / 16.))
            .flex()
            .flex_col()
            .gap_3()
            .p_6()
            .rounded(gpui::rems(1.))
            .border_1()
            .border_color(rgb(look::line()))
            .bg(rgb(p.panel))
            .shadow(vec![look::shadow(
                12.,
                40.,
                if look::light() { 0.12 } else { 0.4 },
                false,
            )]);
        let update = {
            let t = this.clone();
            update_box(&self.update, move |_, cx| {
                t.update(cx, Self::press_update).ok();
            })
            .items_center()
            .text_center()
        };
        let backdrop = gpui::linear_gradient(
            180.,
            gpui::linear_color_stop(rgb(look::mix(p.bg, p.accent, 0.22)), 0.),
            gpui::linear_color_stop(rgb(p.bg), 0.7),
        );
        // centred, and scrolled when it's taller than the window (a small window, zoom, a long Your rooms)
        let page = |card: gpui::Stateful<gpui::Div>| {
            crate::widgets::scroll(
                "join-bar",
                div()
                    .id("join-page")
                    .size_full()
                    .overflow_y_scroll()
                    .bg(backdrop)
                    .child(
                        div()
                            .w_full()
                            .min_h_full()
                            .py_6()
                            .flex()
                            .justify_center()
                            .items_center()
                            .child(card),
                    ),
            )
        };

        // the picture of the room being joined, or typed, if this device has seen it; else the app's own
        let room = if waiting {
            self.joining_room()
        } else {
            Some(typed.clone())
        };
        let face = room.and_then(|r| self.saved.pic(&r)).and_then(super::people::pic_image);
        card = card.child(
            div()
                .flex()
                .justify_center()
                .items_center()
                .gap_4()
                .pb_2()
                .child(
                    gpui::img(face.unwrap_or_else(app_icon))
                        .size(gpui::rems(56. / 16.))
                        .flex_none()
                        .rounded(gpui::rems(14. / 16.)),
                )
                .child(
                    div()
                        .child(
                            div()
                                .text_size(gpui::rems(24. / 16.))
                                .font_weight(FontWeight::BOLD)
                                .child(crate::APP_NAME),
                        )
                        .child(div().text_color(rgb(p.muted)).child("Is there anybody out there?")),
                ),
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
                .child(update)
                .child(self.version_line());
            return page(card);
        }

        // Discord waits in the browser: its code comes back here (accounts.md, the desktop flow)
        if self.acct.vm.discord_waiting && self.settings_ui.is_none() {
            // (with Settings open its Account page shows this same field: one focus handle, two a11y nodes, a debug panic)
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
                .child(field("Code from your browser", &self.acct.code))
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
                .child(update)
                .child(self.version_line());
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
            let t = this.clone();
            card = card
                .child(
                    // the one main action, until the room fields bring Join
                    if self.join_folded() {
                        button("discord-lead", "Sign in with Discord")
                    } else {
                        quiet("discord-lead", "Sign in with Discord")
                    }
                    .flex()
                    .justify_center()
                    .py_2()
                    .font_weight(FontWeight::BOLD)
                    .on_click(move |_, _, cx| {
                        t.update(cx, |s, cx| s.discord_start(false, cx)).ok();
                    }),
                )
                .child(
                    div()
                        .text_center()
                        .text_color(rgb(p.muted))
                        .child("This server is for invited members."),
                );
        }
        if let Some(name) = &self.acct.not_listed {
            card = card.child(
                div()
                    .id("not-listed")
                    .role(Role::Alert)
                    .p_3()
                    .rounded(gpui::rems(0.25))
                    .bg(rgb(p.row))
                    .flex()
                    .flex_wrap()
                    .aria_label(format!("You're not on this server's list. Ask an admin to add {name}."))
                    .child("You're not on this server's list. Ask an admin to add\u{a0}")
                    .child(div().font_weight(FontWeight::BOLD).child(name.clone()))
                    .child("."),
            );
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
                    .child(button("relink-go", "Sign in with Discord").on_click(move |_, _, cx| {
                        t.update(cx, |s, cx| s.discord_start(true, cx)).ok();
                    })),
            );
        }

        // a private server folds the room fields away until asked for (remembered)
        let another = guest && vm.discord_on && vm.private;
        if another {
            let t = this.clone();
            let open = self.prefs.join_another_way;
            card = card.child(
                div().flex().justify_center().child(
                    link("another-way", "Join a room another way")
                        .aria_expanded(open)
                        .on_click(move |_, _, cx| {
                            t.update(cx, |s, cx| {
                                s.set_prefs(|p| p.join_another_way = !p.join_another_way, cx);
                            })
                            .ok();
                        }),
                ),
            );
        }
        // outside the fold: a failed sign-in must say why on the folded card too
        if let Some(e) = self.acct.error.clone() {
            card = card.child(error_line(e));
        }
        let folded = self.join_folded();

        // your picture beside your name
        let name_now = self.name.read(cx).text().to_string();
        let pic = self.people_ui.me.me.pic.clone();
        if !folded {
            card = card.child(
                div()
                    .flex()
                    .items_end()
                    .gap_3()
                    .child(super::people::avatar(&name_now, pic.as_deref(), None, 40.))
                    .child(div().flex_1().child(field("Your name", &self.name))),
            );
            // the account line: signed in (name, Sign out); the ways in are under Join
            if let Some(s) = &vm.signed_in {
                let (t, t0) = (this.clone(), this.clone());
                card = card.child(
                    div()
                        .id("signed-in")
                        .flex()
                        .justify_center()
                        .items_center()
                        .gap_1()
                        .text_color(rgb(p.link))
                        .child("Signed in as")
                        .child(div().font_weight(FontWeight::BOLD).child(s.user.clone()))
                        .when(s.discord, |d| {
                            d.child(div().text_color(rgb(p.muted)).child("(Discord)"))
                        })
                        .child(link("manage", "Manage").on_click(move |_, _, cx| {
                            t0.update(cx, |s, cx| s.open_settings(Section::Account, cx)).ok();
                        }))
                        .child(div().text_color(rgb(p.muted)).child("·"))
                        .child(link("sign-out", "Sign out").on_click(move |_, _, cx| {
                            t.update(cx, |s, cx| {
                                s.acct.send(AccountCommand::SignOut { everywhere: false });
                                cx.notify();
                            })
                            .ok();
                        })),
                );
            }
            if !self.saved.rooms.is_empty() {
                card = card.child(
                    (div().flex().flex_col().gap_1())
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
                    .py_2()
                    .font_weight(FontWeight::BOLD)
                    .on_click(move |_, _, cx| {
                        t.update(cx, Shell::join_another).ok();
                    }),
            );
            if guest {
                let t = this.clone();
                let discord = vm.discord_on && !vm.private;
                let (id, text) = if discord {
                    ("discord", "Sign in with Discord")
                } else {
                    ("sign-in-pw", "Sign in with a password")
                };
                let way = quiet(id, text)
                    .flex()
                    .justify_center()
                    .py_2()
                    .on_click(move |_, _, cx| {
                        t.update(cx, |s, cx| {
                            if discord {
                                s.discord_start(false, cx);
                            } else {
                                s.open_settings(Section::Account, cx);
                            }
                        })
                        .ok();
                    });
                card = card.child(way).when(discord, |d| {
                    d.child(
                        div()
                            .text_center()
                            .text_size(gpui::rems(12. / 16.))
                            .text_color(rgb(p.muted))
                            .child("Optional: you can join without an account."),
                    )
                });
            }
        }
        let mut row = (div().flex().flex_wrap().justify_center().gap_1())
            .pt_3()
            .border_t_1()
            .border_color(rgb(look::line()));
        if self.adding {
            let t = this.clone();
            row = row.child(ghost("back", "Back to the room").on_click(move |_, _, cx| {
                t.update(cx, |s, cx| {
                    s.adding = false;
                    cx.notify();
                })
                .ok();
            }));
        }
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
            t.update(cx, |s, cx| s.open_settings(Section::Appearance, cx)).ok();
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
        let foot = (div().flex().flex_wrap().justify_center().items_center().gap_3())
            .child(update)
            .child(self.version_line());
        page(card.child(foot))
    }

    /// Your rooms: a row each with the rail's letter icon; a click (or Enter) joins with the name as typed, × forgets.
    fn your_rooms(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let p = pal();
        let titles: Vec<String> = self.saved.rooms.iter().map(|r| self.saved.title(&r.address)).collect();
        let mut list = div()
            .id("recent")
            .role(Role::List)
            .aria_label("Your rooms")
            .flex()
            .flex_col()
            .max_h(gpui::rems(17.)) // about five: the form below stays in sight
            .overflow_y_scroll()
            .p_1()
            .rounded(gpui::rems(0.5))
            .border_1()
            .border_color(rgb(look::line()))
            .bg(rgb(p.bg));
        for (i, (r, icon)) in self.saved.rooms.iter().zip(rail_icons(&titles)).enumerate() {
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
                    .flex()
                    .items_center()
                    .gap_3()
                    .p_2()
                    .rounded(gpui::rems(6. / 16.))
                    .hover(|s| s.bg(rgb(p.hover)))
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
                            .text_size(gpui::rems(12. / 16.))
                            .font_weight(FontWeight::BOLD)
                            .child(room_face(self.saved.pic(&r.address), icon, gpui::rems(18. / 16.))),
                    )
                    .child(div().font_weight(FontWeight::MEDIUM).child(title.clone()))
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
                    .gap_1()
                    .child(join)
                    .child(forget),
            );
        }
        crate::widgets::scroll("recent-scroll", list)
    }
}

impl Shell {
    /// User settings › Account: who is signed in (Sign out), or the way in with Discord and its code field while it waits.
    pub(super) fn account_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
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
    pub(super) fn sign_in_here(&mut self, cx: &mut Context<Self>) {
        self.acct.error = None;
        self.acct.not_listed = None;
        self.acct.rejoin = false;
        self.acct.send(AccountCommand::DiscordStart {
            link: false,
            web: false,
        });
        cx.notify();
    }

    /// The one-time sign-in hint (parity row 417): a small corner card for a returning guest after joining, never modal
    /// and never on a fresh profile. Sign in opens Settings › Account; Not now hides it for good.
    pub(super) fn render_signin_hint(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let vm = &self.acct.vm;
        let show = self.entered
            && self.returning
            && vm.ready
            && vm.signed_in.is_none()
            && vm.discord_on
            && !vm.discord_waiting
            && !self.prefs.signin_hint_off
            && !self.signin_hint_seen
            && self.settings_ui.is_none();
        if !show {
            return None;
        }
        let p = pal();
        let (t1, t2) = (cx.weak_entity(), cx.weak_entity());
        Some(
            div()
                .id("signin-hint")
                .role(Role::Group)
                .aria_label("Sign in")
                .absolute()
                .bottom_4()
                .right_4()
                .w(gpui::rems(280. / 16.))
                .p_3()
                .flex()
                .flex_col()
                .gap_2()
                .rounded(gpui::rems(8. / 16.))
                .bg(rgb(p.panel))
                .border_1()
                .border_color(rgb(p.row))
                .child(div().font_weight(FontWeight::BOLD).child("Sign in to keep your rooms"))
                .child(
                    div()
                        .text_color(rgb(p.muted))
                        .child("With Discord, your rooms, status and settings follow you to every device."),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(button("hint-sign-in", "Sign in").on_click(move |_, _, cx| {
                            t1.update(cx, |s, cx| {
                                s.signin_hint_seen = true;
                                s.open_settings(Section::Account, cx);
                                s.sign_in_here(cx);
                            })
                            .ok();
                        }))
                        .child(quiet("hint-not-now", "Not now").on_click(move |_, _, cx| {
                            t2.update(cx, |s, cx| {
                                s.signin_hint_seen = true;
                                s.set_prefs(|p| p.signin_hint_off = true, cx);
                            })
                            .ok();
                        })),
                )
                .into_any_element(),
        )
    }
}

fn label(text: &'static str) -> impl IntoElement {
    div()
        .text_size(gpui::rems(12. / 16.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(pal().muted))
        .child(text)
}

pub(super) fn field(name: &'static str, input: &Entity<TextInput>) -> impl IntoElement {
    div().flex().flex_col().gap_1().child(label(name)).child(input.clone())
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

/// A quiet text link that is a button for the keyboard and screen readers.
pub(super) fn link(id: &'static str, text: &'static str) -> gpui::Stateful<gpui::Div> {
    crate::widgets::a11y::focus_ring(
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(text)
            .focusable()
            .tab_stop(true)
            .text_color(rgb(pal().link))
            .font_weight(FontWeight::BOLD)
            .child(text),
    )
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

    use super::super::harness::{harness_dir, shell};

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
