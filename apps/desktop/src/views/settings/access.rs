//! Room settings > Access (#546): the password, the open switch, who can invite and who has access.
use pf_core::people::access_name;

use super::room::set_hint;
use super::*;
use crate::widgets::button::{button, danger};

impl Shell {
    pub(super) fn password_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        let server = self.keeps_access();
        let field = |input: Entity<TextInput>| div().flex_1().min_w(t::u(140.)).child(input);
        card("Password")
            .child(
                (div().flex().flex_wrap().items_center().gap(t::u(6.)))
                    .child(field(self.admin_in.pw.clone()))
                    .child(field(self.admin_in.pw2.clone()))
                    .child(
                        button("save-password", "Change password")
                            .ml_auto()
                            .on_click(click(this, Self::change_password)),
                    ),
            )
            .child(set_hint("People here stay; new joins need the new one."))
            .children(server.then(|| {
                danger("remove-password", "Remove password")
                    .self_start()
                    .on_click(click(this, Self::remove_password))
            }))
            .into_any_element()
    }

    pub(super) fn who_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        let server = self.keeps_access();
        let open = card("Who can join").child(switch_as(
            Look::Plain,
            "open-room",
            "Anyone can join without a password",
            // today's words: a room on the server, or one you host
            if server {
                "Anyone who knows the room's name can join and read its chat. Kick and ban still work. Admins use their admin key, not the password."
            } else {
                "Anyone who can reach this computer (your network, Tailscale) can join and read its chat, until you stop hosting."
            },
            self.room.open,
            click(this, |s, cx| {
                if s.room.open {
                    s.admin(AdminReq::Open { open: false });
                } else {
                    s.ask(
                        "Let anyone join without the password? Anyone who finds the room can come in. The room's password stays, for when you turn this off.",
                        "Let anyone join",
                        |s, _| s.admin(AdminReq::Open { open: true }),
                        cx,
                    );
                }
            }),
        ));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(super::spot("Anyone can join without a password", open))
            .children(server.then(|| super::spot("Who can invite", self.who_can_invite(this))))
            .children(server.then(|| super::spot("People with access", self.with_access(this))))
            .into_any_element()
    }

    /// A room server's room remembers who has access; a host or an older server has only its password.
    fn keeps_access(&self) -> bool {
        self.room.file_max.is_some()
    }

    fn change_password(&mut self, cx: &mut Context<Self>) {
        let (a, b) = (
            self.admin_in.pw.read(cx).text().to_string(),
            self.admin_in.pw2.read(cx).text().to_string(),
        );
        if a.is_empty() {
            self.notice = Some("Type the new password.".into());
        } else if a != b {
            self.notice = Some("The two passwords don't match.".into());
        } else {
            self.notice = None;
            self.new_password = Some(a.clone());
            self.admin(AdminReq::Password { password: a });
            self.admin_in.pw.update(cx, |t, cx| t.set_text("", cx));
            self.admin_in.pw2.update(cx, |t, cx| t.set_text("", cx));
        }
        cx.notify();
    }

    fn remove_password(&mut self, cx: &mut Context<Self>) {
        self.ask(
            "Remove the room password? People without access will need an invite.",
            "Remove password",
            |s, _| {
                s.new_password = None;
                s.admin(AdminReq::Password {
                    password: String::new(),
                });
            },
            cx,
        );
    }

    fn remove_access(&mut self, who: String, cx: &mut Context<Self>) {
        let name = access_name(&self.people, &who);
        self.ask(
            format!("Remove {name}'s access? They'll need the password or a new invite to come back."),
            "Remove access",
            move |s, _| s.access_change(AdminReq::Revoke { who }),
            cx,
        );
    }

    fn remove_everyone(&mut self, cx: &mut Context<Self>) {
        self.ask(
            "Remove everyone's access? They'll need the password or a new invite, and open invite links stop working.",
            "Remove access",
            |s, _| s.access_change(AdminReq::RevokeAll),
            cx,
        );
    }

    fn who_can_invite(&self, this: &WeakEntity<Self>) -> gpui::Div {
        let row = [
            ("invites-members", "Members", Invites::Members),
            ("invites-admins", "Only admins", Invites::Admins),
        ];
        let row = row.map(|(id, label, invites)| {
            let on = self.room.invites.as_ref() == Some(&invites);
            choice(
                id,
                label,
                on,
                click(this, move |s, _| {
                    s.access_change(AdminReq::Invites {
                        invites: invites.clone(),
                    });
                }),
            )
        });
        card("Who can invite").child(crate::widgets::segmented::seg_track().children(row))
    }

    fn with_access(&self, this: &WeakEntity<Self>) -> gpui::Div {
        let mut c = card("People with access").child("They get in without the password.");
        if self.room.invites.is_some() && self.room.grants.is_empty() {
            return c.child("Nobody yet.");
        }
        for (i, g) in self.room.grants.iter().enumerate() {
            let (who, name) = (g.who.clone(), access_name(&self.people, &g.who));
            c = c.child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    .child(
                        quiet(("revoke", i), "Remove")
                            .aria_label(format!("Remove access for {name}"))
                            .on_click(click(this, move |s, cx| s.remove_access(who.clone(), cx))),
                    ),
            );
        }
        c.child(
            div()
                .flex()
                .child(danger("revoke-all", "Remove everyone's access").on_click(click(this, Self::remove_everyone))),
        )
    }

    /// The room answers a change with a notice only: ask for the list again.
    fn access_change(&mut self, change: AdminReq) {
        self.admin(change);
        self.admin(AdminReq::Access);
    }

    /// Access opened: who has it now.
    pub(super) fn access_opened(&mut self) {
        if self.am_admin() && self.keeps_access() {
            self.admin(AdminReq::Access);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use gpui::TestAppContext;

    use super::super::super::call_model::tests::roster;
    use super::super::super::harness::{Harness, shell};
    use super::*;

    type Press = Box<dyn Fn(&mut Shell, &mut Context<Shell>)>;

    fn sent(h: &mut Harness) -> Vec<AdminReq> {
        std::iter::from_fn(|| h.commands.try_recv().ok())
            .filter_map(|c| match c {
                Command::Admin(a) => Some(a),
                _ => None,
            })
            .collect()
    }

    #[gpui::test]
    fn taking_access_away_asks_first_then_reads_the_list_again(cx: &mut TestAppContext) {
        let mut h = shell("access", false, cx);
        cx.run_until_parked();
        let win = h.window;
        let who = "g:12ab34cd12ab34cd".to_owned();
        let password = String::new();
        let revoke = who.clone();
        let cases: [(Press, Vec<AdminReq>); 3] = [
            (Box::new(Shell::remove_password), vec![AdminReq::Password { password }]),
            (
                Box::new(move |s, cx| s.remove_access(revoke.clone(), cx)),
                vec![AdminReq::Revoke { who }, AdminReq::Access],
            ),
            (
                Box::new(Shell::remove_everyone),
                vec![AdminReq::RevokeAll, AdminReq::Access],
            ),
        ];
        for (press, want) in cases {
            win.update(cx, |s, _, cx| press(s, cx)).unwrap();
            assert!(sent(&mut h).is_empty(), "asks first");
            win.update(cx, |s, _, cx| (s.confirm.take().unwrap().then)(s, cx))
                .unwrap();
            assert_eq!(sent(&mut h), want);
        }
    }

    #[gpui::test]
    fn the_list_is_asked_for_only_by_an_admin_where_the_room_keeps_one(cx: &mut TestAppContext) {
        let mut h = shell("access-list", false, cx);
        cx.run_until_parked();
        let win = h.window;
        let mut opened = |admin: bool, file_max: Option<u32>| {
            win.update(cx, |s, _, cx| {
                let mut people = roster();
                people.members[0].admin = admin;
                s.people = people.into();
                s.room.me = Some(s.people.members[0].id.clone());
                s.room.file_max = file_max;
                s.enter_section(Section::Who, cx);
            })
            .unwrap();
            sent(&mut h)
        };
        assert_eq!(opened(true, Some(1)), [AdminReq::Access]);
        assert_eq!(opened(false, Some(1)), [] as [AdminReq; 0]);
        assert_eq!(opened(true, None), [] as [AdminReq; 0], "a host has only its password");
    }
}
