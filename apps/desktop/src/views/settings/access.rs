//! Room settings > Access (#546): the password, the open switch, who can invite and who has access.
use super::*;

impl Shell {
    pub(super) fn access_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        let server = self.keeps_access();
        let pw = card("Room password")
            .child(self.admin_in.pw.clone())
            .child(self.admin_in.pw2.clone())
            .child("People here stay; people with access still get in.")
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(quiet("save-password", "Change password").on_click(click(this, Self::change_password)))
                    .children(server.then(|| {
                        danger("remove-password", "Remove password").on_click(click(this, |s, cx| {
                            s.ask(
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
                        }))
                    })),
            );
        let open = card("Open room").child(switch(
            "open-room",
            "Anyone can join without a password",
            "Off again brings the password back.",
            self.room.open,
            click(this, |s, cx| {
                if s.room.open {
                    s.admin(AdminReq::Open { open: false });
                } else {
                    s.ask(
                        "Let anyone join without a password?",
                        "Open the room",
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
            .child(pw)
            .child(open)
            .children(server.then(|| self.who_can_invite(this)))
            .children(server.then(|| self.with_access(this)))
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

    fn who_can_invite(&self, this: &WeakEntity<Self>) -> gpui::Div {
        let row = [
            ("invites-members", "Members", Invites::Members),
            ("invites-admins", "Only admins", Invites::Admins),
        ];
        let row = row.map(|(id, label, invites)| {
            let on = self.room.invites == Some(invites);
            choice(
                id,
                label,
                on,
                click(this, move |s, _| s.access_change(AdminReq::Invites { invites })),
            )
        });
        card("Who can invite").child(div().flex().gap_1().children(row))
    }

    fn with_access(&self, this: &WeakEntity<Self>) -> gpui::Div {
        let mut c = card("People with access").child("They get in without the password.");
        if self.room.invites.is_some() && self.room.grants.is_empty() {
            return c.child("Nobody yet.");
        }
        for (i, g) in self.room.grants.iter().enumerate() {
            let (who, name) = (g.who.clone(), pf_core::people::access_name(&self.people, &g.who));
            let ask = format!("Remove {name}'s access? They'll need the password or a new invite to come back.");
            c = c.child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    .child(
                        quiet(("revoke", i), "Remove")
                            .aria_label(format!("Remove access for {name}"))
                            .on_click(click(this, move |s, cx| {
                                let who = who.clone();
                                s.ask(
                                    ask.clone(),
                                    "Remove access",
                                    move |s, _| s.access_change(AdminReq::Revoke { who }),
                                    cx,
                                );
                            })),
                    ),
            );
        }
        c.child(
            div().flex().child(
                danger("revoke-all", "Remove everyone's access").on_click(click(this, |s, cx| {
                    s.ask(
                        "Remove everyone's access? They'll need the password or a new invite. Invite links not used yet stop working.",
                        "Remove access",
                        |s, _| s.access_change(AdminReq::RevokeAll),
                        cx,
                    );
                })),
            ),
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
    use pf_core::RoomVm;
    use pf_proto::Grant;

    use super::super::super::harness::{Harness, shell};
    use super::*;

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
        let mut h = shell("access", true, cx);
        cx.run_until_parked();
        let win = h.window;
        let mut room = RoomVm::default();
        win.update(cx, |s, _, cx| {
            room = s.room.clone();
            room.file_max = Some(1);
            room.invites = Some(Invites::Members);
            room.grants = vec![Grant {
                who: "g:12ab34cd12ab34cd".into(),
                by: "password".into(),
                at: pf_proto::Ms(1),
            }];
            s.set_room(room.clone(), cx);
            s.open_settings(cx);
            s.enter_section(Section::Access, cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(sent(&mut h), [AdminReq::Access], "the list is asked for as the section opens");
        for (label, first) in [
            ("remove-password", AdminReq::Password { password: String::new() }),
            (
                "revoke",
                AdminReq::Revoke {
                    who: "g:12ab34cd12ab34cd".into(),
                },
            ),
            ("revoke-all", AdminReq::RevokeAll),
        ] {
            win.update(cx, |s, _, cx| {
                let this = cx.weak_entity();
                let _ = this;
                s.press_access(label, cx);
            })
            .unwrap();
            assert!(sent(&mut h).is_empty(), "{label} asks first");
            win.update(cx, |s, _, cx| s.answer_yes(cx)).unwrap();
            let got = sent(&mut h);
            assert_eq!(got[0], first);
            assert_eq!(got.len(), if label == "remove-password" { 1 } else { 2 });
        }
    }
}
