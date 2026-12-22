//! Settings for the room: channels, people, access, looks, emoji, storage, magic words and delete.
use super::*;

impl Shell {
    pub(super) fn channels_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        let mut text = card("Text channels");
        for (i, ch) in self.chat.channels.iter().enumerate() {
            let name = ch.name.clone();
            text = text.child(
                div()
                    .flex()
                    .justify_between()
                    .gap_2()
                    .items_center()
                    .child(format!("# {name}"))
                    .child(
                        quiet(("del-text", i), "Delete")
                            .aria_label(format!("Delete {name}"))
                            .on_click(click(this, move |s, cx| {
                                let n = name.clone();
                                s.ask(
                                    format!("Delete # {n}? Its messages go too."),
                                    "Delete",
                                    move |s, _| s.admin(AdminReq::DeleteChannel { name: n }),
                                    cx,
                                );
                            })),
                    ),
            );
        }
        text = text
            .child(self.admin_in.text.clone())
            .child(quiet("add-text", "Add text channel").on_click(click(this, |s, cx| {
                let name = s.admin_in.text.read(cx).text().trim().to_string();
                if !name.is_empty() {
                    s.admin(AdminReq::NewChannel { name });
                    s.admin_in.text.update(cx, |t, cx| t.set_text("", cx));
                }
            })));
        let mut voice = card("Voice channels");
        for (i, name) in self.room.voice_channels.iter().enumerate() {
            let name = name.clone();
            voice = voice.child(
                div()
                    .flex()
                    .justify_between()
                    .gap_2()
                    .items_center()
                    .child(name.clone())
                    .child(
                        quiet(("del-voice", i), "Delete")
                            .aria_label(format!("Delete {name}"))
                            .on_click(click(this, move |s, cx| {
                                let n = name.clone();
                                s.ask(
                                    format!("Delete {n}? Its people leave voice."),
                                    "Delete",
                                    move |s, _| s.admin(AdminReq::DeleteVoice { name: n }),
                                    cx,
                                );
                            })),
                    ),
            );
        }
        voice = voice
            .child(self.admin_in.voice.clone())
            .child(quiet("add-voice", "Add voice channel").on_click(click(this, |s, cx| {
                let name = s.admin_in.voice.read(cx).text().trim().to_string();
                if !name.is_empty() {
                    s.admin(AdminReq::NewVoice { name });
                    s.admin_in.voice.update(cx, |t, cx| t.set_text("", cx));
                }
            })));
        let baby = card("Babytalk").child(switch(
            "babytalk",
            "Babytalk",
            "Turns every new message into baby talk. 🍼",
            self.room.babytalk,
            click(this, |s, _| s.admin(AdminReq::Babytalk { on: !s.room.babytalk })),
        ));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(text)
            .child(voice)
            .child(baby)
            .into_any_element()
    }

    pub(super) fn people_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        let mut c = card("People in the room");
        for (i, m) in self.people.members.iter().enumerate() {
            let (id, name, is_admin, me) = (m.id.clone(), m.name.clone(), m.admin, m.is_me);
            let mut row = div()
                .flex()
                .gap_2()
                .items_center()
                .child(format!("{name}{}", if is_admin { " (admin)" } else { "" }));
            let a_id = id.clone();
            row = row.child(
                quiet(("admin", i), if is_admin { "Remove admin" } else { "Make admin" })
                    .aria_label(format!(
                        "{} {name}",
                        if is_admin { "Remove admin from" } else { "Make admin" }
                    ))
                    .on_click(click(this, move |s, cx| {
                        let id = a_id.clone();
                        if is_admin && me {
                            s.ask(
                                "Remove your own admin? You'll lose admin in this room.",
                                "Remove my admin",
                                move |s, _| s.admin(AdminReq::Unadmin { id }),
                                cx,
                            );
                        } else if is_admin {
                            s.admin(AdminReq::Unadmin { id });
                        } else {
                            s.admin(AdminReq::Admin { id });
                        }
                    })),
            );
            if !me {
                let (k_id, k_name, b_id, b_name) = (id.clone(), name.clone(), id, name.clone());
                row = row
                    .child(
                        quiet(("kick", i), "Kick")
                            .aria_label(format!("Kick {name}"))
                            .on_click(click(this, move |s, cx| {
                                let id = k_id.clone();
                                s.ask(
                                    crate::views::profile::remove_question(&k_name, false),
                                    "Kick",
                                    move |s, _| s.admin(AdminReq::Kick { id }),
                                    cx,
                                );
                            })),
                    )
                    .child(
                        quiet(("ban", i), "Ban")
                            .aria_label(format!("Ban {name}"))
                            .on_click(click(this, move |s, cx| {
                                let id = b_id.clone();
                                s.ask(
                                    crate::views::profile::remove_question(&b_name, true),
                                    "Ban",
                                    move |s, _| s.admin(AdminReq::Ban { id }),
                                    cx,
                                );
                            })),
                    );
            }
            c = c.child(row);
        }
        c = c.child(quiet("unban", "Unban everyone").on_click(click(this, |s, _| s.admin(AdminReq::Unban))));
        div().flex().flex_col().gap_3().child(c).into_any_element()
    }

    pub(super) fn access_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        let pw = card("Room password")
            .child(self.admin_in.pw.clone())
            .child(self.admin_in.pw2.clone())
            .child("People here stay; people with access still get in.")
            .child(quiet("save-password", "Change password").on_click(click(this, |s, cx| {
                let (a, b) = (
                    s.admin_in.pw.read(cx).text().to_string(),
                    s.admin_in.pw2.read(cx).text().to_string(),
                );
                if a.is_empty() {
                    s.notice = Some("Type the new password.".into());
                } else if a != b {
                    s.notice = Some("The two passwords don't match.".into());
                } else {
                    s.notice = None;
                    s.new_password = Some(a.clone());
                    s.admin(AdminReq::Password { password: a });
                    s.admin_in.pw.update(cx, |t, cx| t.set_text("", cx));
                    s.admin_in.pw2.update(cx, |t, cx| t.set_text("", cx));
                }
                cx.notify();
            })));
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
        let mut access = card("Remembered access")
            .child("Once you've joined with the password you get back in without it.")
            .child(quiet("load-access", "Show who has access").on_click(click(this, |s, _| s.admin(AdminReq::Access))));
        for (i, g) in self.room.grants.iter().enumerate() {
            let who = g.who.clone();
            access = access.child(
                div().flex().gap_2().items_center().child(who.clone()).child(
                    quiet(("revoke", i), "Remove access")
                        .aria_label(format!("Remove access for {who}"))
                        .on_click(click(this, move |s, _| s.admin(AdminReq::Revoke { who: who.clone() }))),
                ),
            );
        }
        let members = self.room.invites != Some(Invites::Admins);
        access = access
            .child(
                quiet("revoke-all", "Remove everyone's access").on_click(click(this, |s, cx| {
                    s.ask(
                        "Remove everyone's remembered access? They'll need the password again.",
                        "Remove access",
                        |s, _| s.admin(AdminReq::RevokeAll),
                        cx,
                    );
                })),
            )
            .child("Who can invite:")
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(choice(
                        "invites-members",
                        "Members",
                        members,
                        click(this, |s, _| {
                            s.admin(AdminReq::Invites {
                                invites: Invites::Members,
                            });
                        }),
                    ))
                    .child(choice(
                        "invites-admins",
                        "Admins",
                        !members,
                        click(this, |s, _| {
                            s.admin(AdminReq::Invites {
                                invites: Invites::Admins,
                            });
                        }),
                    )),
            );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(pw)
            .child(open)
            .child(access)
            .into_any_element()
    }

    /// Room settings › Name and picture: the display name (#621) and the room's picture (#622). The address stays.
    pub(super) fn look_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        let p = pal();
        let muted = move |s: String| div().text_size(gpui::rems(12. / 16.)).text_color(rgb(p.muted)).child(s);
        let address = self.current.clone().unwrap_or_default();
        let field = self.settings_ui.as_ref().map(|u| u.room_name.clone());
        let name = card("Room name")
            .children(field)
            .child(muted(format!(
                "Address: {address}. Invite links and passwords keep using it. Leave the name empty to show it."
            )))
            .child(quiet("save-room-name", "Save name").on_click(click(this, |s, cx| {
                let Some(u) = &s.settings_ui else { return };
                let name = u.room_name.read(cx).text().trim().to_string();
                s.notice = None;
                s.admin(AdminReq::RoomName { name });
            })));
        let now = self.room.pic.as_deref().and_then(crate::views::people::pic_image);
        let has = now.is_some();
        let mut picture = card("Room picture")
            .children(now.map(|i| gpui::img(i).size(gpui::rems(64. / 16.)).rounded(gpui::rems(1.))))
            .child(muted(
                "Shown in the rail and by the room's name. A PNG, JPEG or GIF, cut to a square and made small.".into(),
            ))
            .child(quiet("room-pic-pick", "Choose picture…").on_click(click(this, |_, cx| Self::pick_room_pic(cx))));
        if has {
            picture = picture.child(
                quiet("room-pic-remove", "Remove picture").on_click(click(this, |s, cx| {
                    s.ask(
                        "Remove the room's picture?",
                        "Remove",
                        |s, _| s.admin(AdminReq::RoomPic { pic: None }),
                        cx,
                    );
                })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(name)
            .child(picture)
            .into_any_element()
    }

    pub(super) fn pick_room_pic(cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let pic = cx
                .background_spawn(async move { std::fs::read(&path).ok().and_then(|b| crate::me::room_pic_from(&b)) })
                .await;
            this.update(cx, |s, cx| {
                s.notice = None;
                match pic {
                    Some(p) => s.admin(AdminReq::RoomPic { pic: Some(p) }),
                    None => s.notice = Some("That picture couldn't be used. Try a PNG, JPEG or GIF.".into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Room settings › Room emoji: the room's pictures (Delete asks first) and the form that adds one.
    pub(super) fn emoji_section(&self, this: &WeakEntity<Self>, cx: &mut Context<Self>) -> gpui::AnyElement {
        let p = pal();
        let rich = self.compose.rich.clone();
        let list = self.chat.emoji.clone();
        let mut have = card(&format!("This room's emoji ({} of 50)", list.len()));
        if list.is_empty() {
            have = have.child(div().text_color(rgb(p.muted)).child("No room emoji yet."));
        }
        for (i, e) in list.iter().enumerate() {
            let name = e.name.clone();
            let pic = crate::views::rich::emoji_picture(&rich, &format!(":{name}:"), &list, 24., cx);
            have = have.child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().size(px(24.)).children(pic))
                    .child(format!(":{name}:"))
                    .child(
                        quiet(("del-emoji", i), "Delete")
                            .aria_label(format!("Delete :{name}:"))
                            .on_click(click(this, move |s, cx| {
                                let n = name.clone();
                                s.ask(
                                    format!("Delete :{n}:? Messages that used it show the text again."),
                                    "Delete",
                                    move |s, _| s.send_command(Command::Emoji(EmojiReq::Remove { name: n, pic: None })),
                                    cx,
                                );
                            })),
                    ),
            );
        }
        let (name_in, chosen) = self
            .settings_ui
            .as_ref()
            .map(|u| (u.emoji_name.clone(), u.emoji_pic.as_ref().map(|(_, f)| f.clone())))
            .unzip();
        let chosen = chosen.flatten();
        let add = card("Add an emoji")
            .child(div().text_color(rgb(p.muted)).child(
                "A PNG, JPEG or GIF (a GIF shows its first picture), made small. The name uses 2 to 32 letters, numbers or _.",
            ))
            .children(name_in)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(quiet("emoji-pick", "Choose picture…").on_click(click(this, |_, cx| Self::pick_room_emoji(cx))))
                    .child(chosen.unwrap_or_else(|| "No picture chosen".into())),
            )
            .child(quiet("emoji-add", "Add emoji").self_start().on_click(click(this, |s, cx| {
                let Some(u) = &s.settings_ui else { return };
                let name = u
                    .emoji_name
                    .read(cx)
                    .text()
                    .trim()
                    .trim_matches(':')
                    .to_lowercase();
                let Some((pic, _)) = u.emoji_pic.clone() else {
                    s.notice = Some("Choose a picture for it first.".into());
                    return;
                };
                s.notice = None;
                s.send_command(Command::Emoji(EmojiReq::Add { name, pic }));
                if let Some(u) = &mut s.settings_ui {
                    u.emoji_pic = None;
                    u.emoji_name.update(cx, |t, cx| t.set_text("", cx));
                }
            })));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(have)
            .child(add)
            .children(self.sticker_settings(this, cx))
            .into_any_element()
    }

    pub(super) fn pick_room_emoji(cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let file = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let pic = cx
                .background_spawn(async move { std::fs::read(&path).ok().and_then(|b| crate::me::emoji_from(&b)) })
                .await;
            this.update(cx, |s, cx| {
                match (pic, &mut s.settings_ui) {
                    (Some(p), Some(u)) => {
                        u.emoji_pic = Some((p, file));
                        s.notice = None;
                    }
                    (None, _) => s.notice = Some("That picture couldn't be used. Try a PNG, JPEG or GIF.".into()),
                    _ => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Room settings › Jam storage: the room's Google Drive for takes and kept files. Link opens Google's sign-in in the
    /// system browser (the room's `drive.file` scope: only files this app makes); Unlink asks first.
    pub(super) fn storage_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        let p = pal();
        let d = &self.room.drive;
        let linkable = self.room.file_max.is_some() && !d.space.unset;
        let state = if d.linked {
            format!(
                "Linked{}",
                d.email.as_ref().map_or_else(String::new, |e| format!(" to {e}"))
            )
        } else if d.linking {
            "Waiting for you to finish in your browser…".into()
        } else if linkable {
            "Not linked: takes and kept files go to the room's own storage (50 MB a file).".into()
        } else if self.room.file_max.is_some() {
            "This server isn't set up for Google Drive.".into()
        } else {
            "This room's host has no Google Drive: only a room on the room server can link one.".into()
        };
        let mut c = card("Google Drive")
            .child(div().flex().gap_2().items_center().child("Takes and files go to a Google Drive you link.").child(info(
                "drive-help",
                "Jam takes, imports and kept chat files, up to 1 GB a file. Ping Floyd only sees the files it makes there.",
            )))
            .child(state);
        if let Some(e) = &d.error {
            c = c.child(div().text_color(rgb(p.error)).child(e.clone()));
        }
        let uses = [("space-server", &d.space.server), ("space-drive", &d.space.drive)];
        for (id, u) in uses {
            c = c.children(u.as_ref().map(|u| usage(id, u.text.clone(), u.full)));
        }
        if d.linked || linkable {
            c = c.child(if d.linked {
                quiet("drive-unlink", "Unlink Google Drive").on_click(click(this, |s, cx| {
                    s.ask(
                        "Unlink Google Drive? Recordings already there stay in that Drive, but won't play here until it is linked again.",
                        "Unlink",
                        |s, _| s.send_command(Command::Drive(DriveReq::Unlink)),
                        cx,
                    );
                }))
            } else {
                quiet("drive-link", "Link Google Drive").on_click(click(this, |s, _| {
                    s.send_command(Command::Drive(DriveReq::Link));
                }))
            });
        }
        c.into_any_element()
    }

    /// Room settings › Magic words: every word switched on or off, your own words (Delete) and the form that adds one.
    #[allow(clippy::too_many_lines)] // one flat element tree
    pub(super) fn magic_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        use pf_relay::rules::text::MAGIC_DEFS;
        let p = pal();
        let Some(m) = &self.room.magic else {
            return card("Magic words").child("Loading…").into_any_element();
        };
        let magic = |op: MagicOp| MagicChange {
            op,
            id: None,
            word: None,
            on: None,
            was: None,
            style: None,
            emoji: None,
            sound: None,
        };
        let all_on = m.off.is_empty() && m.custom.iter().all(|c| c.on);
        let all_off = m.off.len() == MAGIC_DEFS.len() && m.custom.iter().all(|c| !c.on);
        let tools = card("Magic words")
            .child(titled(
                "magic-help",
                "A word in chat sets off an animation for everyone.",
                "Those with message sounds on hear its sound too. Only admins see this list: finding them is the fun.",
            ))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(choice(
                        "magic-all-on",
                        "All on",
                        all_on,
                        click(this, move |s, _| {
                            s.admin(AdminReq::Magic(MagicChange {
                                on: Some(true),
                                ..magic(MagicOp::All)
                            }));
                        }),
                    ))
                    .child(choice(
                        "magic-all-off",
                        "All off",
                        all_off,
                        click(this, move |s, _| {
                            s.admin(AdminReq::Magic(MagicChange {
                                on: Some(false),
                                ..magic(MagicOp::All)
                            }));
                        }),
                    )),
            );
        let mut mine = card("This room's");
        for (i, c) in m.custom.iter().enumerate() {
            let (word, on) = (c.word.clone(), c.on);
            let (w1, w2) = (word.clone(), word.clone());
            mine = mine.child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(switch(
                        ("magic-mine", i),
                        &format!("{word} {}", c.emoji.join("")),
                        "",
                        on,
                        click(this, move |s, _| {
                            s.admin(AdminReq::Magic(MagicChange {
                                word: Some(w1.clone()),
                                on: Some(!on),
                                ..magic(MagicOp::Toggle)
                            }));
                        }),
                    ))
                    .child(div().text_color(rgb(p.muted)).child(format!(
                        "{} · {}",
                        c.style,
                        if c.sound.is_empty() { "silent" } else { &c.sound }
                    )))
                    .child(
                        quiet(("magic-edit", i), "Edit")
                            .aria_label(format!("Edit {word}"))
                            .on_click(click(this, {
                                let c = c.clone();
                                move |s, cx| {
                                    // the add form, filled with this word; Save then renames it (`was`)
                                    let Some(u) = &mut s.settings_ui else { return };
                                    u.magic_style = MAGIC_STYLES.iter().position(|(id, _)| *id == c.style).unwrap_or(0);
                                    u.magic_sound = MAGIC_SOUNDS.iter().position(|(id, _)| *id == c.sound).unwrap_or(0);
                                    u.magic_was = Some(c.word.clone());
                                    u.magic_word.update(cx, |t, cx| t.set_text(&c.word, cx));
                                    u.magic_emoji.update(cx, |t, cx| t.set_text(&c.emoji.join(" "), cx));
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        quiet(("magic-del", i), "Delete")
                            .aria_label(format!("Delete {word}"))
                            .on_click(click(this, move |s, cx| {
                                let w = w2.clone();
                                s.ask(
                                    format!("Delete the magic word \"{w}\"?"),
                                    "Delete",
                                    move |s, _| {
                                        s.admin(AdminReq::Magic(MagicChange {
                                            word: Some(w),
                                            ..magic(MagicOp::Remove)
                                        }));
                                    },
                                    cx,
                                );
                            })),
                    ),
            );
        }
        if m.custom.is_empty() {
            mine = mine.child(div().text_color(rgb(p.muted)).child("None yet."));
        }
        let Some(ui) = &self.settings_ui else {
            return div().into_any_element();
        };
        let (style, sound) = (ui.magic_style, ui.magic_sound);
        let mut styles = div().flex().flex_wrap().gap_1();
        for (i, (_, label)) in MAGIC_STYLES.iter().enumerate() {
            styles = styles.child(choice(
                ("magic-style", i),
                *label,
                i == style,
                click(this, move |s, _| {
                    if let Some(u) = &mut s.settings_ui {
                        u.magic_style = i;
                    }
                }),
            ));
        }
        let mut sounds = div().flex().flex_wrap().gap_1();
        for (i, (_, label)) in MAGIC_SOUNDS.iter().enumerate() {
            sounds = sounds.child(choice(
                ("magic-sound", i),
                *label,
                i == sound,
                click(this, move |s, _| {
                    if let Some(u) = &mut s.settings_ui {
                        u.magic_sound = i;
                    }
                }),
            ));
        }
        let editing = ui.magic_was.is_some();
        let add = card(if editing { "Edit magic word" } else { "Add a magic word" })
            .child(ui.magic_word.clone())
            .child(styles)
            .child(ui.magic_emoji.clone())
            .child(sounds)
            .children(editing.then(|| {
                quiet("magic-cancel", "Cancel").on_click(click(this, |s, cx| {
                    if let Some(u) = &mut s.settings_ui {
                        u.magic_was = None;
                        u.magic_word.update(cx, |t, cx| t.set_text("", cx));
                        u.magic_emoji.update(cx, |t, cx| t.set_text("", cx));
                    }
                    cx.notify();
                }))
            }))
            .child(
                quiet("magic-add", if editing { "Save magic word" } else { "Add magic word" }).on_click(click(
                    this,
                    |s, cx| {
                        let Some(u) = &s.settings_ui else { return };
                        let word = u
                            .magic_word
                            .read(cx)
                            .text()
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                            .to_lowercase();
                        let emoji: Vec<String> = u
                            .magic_emoji
                            .read(cx)
                            .text()
                            .split_whitespace()
                            .map(str::to_owned)
                            .collect();
                        if word.chars().count() < 2 {
                            s.notice = Some("A magic word is 2–40 letters, numbers and spaces.".into());
                            return;
                        }
                        if emoji.is_empty() || emoji.len() > 3 {
                            s.notice = Some("Pick one to three emoji, with spaces between them.".into());
                            return;
                        }
                        s.notice = None;
                        let (style, sound) = (MAGIC_STYLES[u.magic_style].0, MAGIC_SOUNDS[u.magic_sound].0);
                        s.admin(AdminReq::Magic(MagicChange {
                            op: MagicOp::Save,
                            id: None,
                            word: Some(word),
                            on: None,
                            was: u.magic_was.clone(),
                            style: Some(style.into()),
                            emoji: Some(emoji),
                            sound: Some(sound.into()),
                        }));
                        if let Some(u) = &mut s.settings_ui {
                            u.magic_was = None;
                            u.magic_word.update(cx, |t, cx| t.set_text("", cx));
                            u.magic_emoji.update(cx, |t, cx| t.set_text("", cx));
                        }
                    },
                )),
            );
        let mut built = card("Built in");
        for (i, (id, words)) in MAGIC_DEFS.iter().enumerate() {
            let on = !m.off.iter().any(|o| o == id);
            let shown: Vec<&str> = words
                .iter()
                .copied()
                .filter(|w| w.chars().any(char::is_alphabetic))
                .collect();
            let id = (*id).to_owned();
            built = built.child(switch(
                ("magic-built", i),
                &shown.join(", "),
                "",
                on,
                click(this, move |s, _| {
                    s.admin(AdminReq::Magic(MagicChange {
                        id: Some(id.clone()),
                        on: Some(!on),
                        ..magic(MagicOp::Toggle)
                    }));
                }),
            ));
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(tools)
            .child(mine)
            .child(add)
            .child(built)
            .into_any_element()
    }

    pub(super) fn danger_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        let room = self.current.clone().unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                card("Delete room")
                    .child("Deletes the room for everyone: its chat and its password.")
                    .child(
                        crate::widgets::button::danger("delete-room", "Delete room").on_click(click(
                            this,
                            move |s, cx| {
                                s.ask(
                                    format!("Delete {room} for everyone? Its chat and password are lost."),
                                    "Delete room",
                                    |s, _| s.admin(AdminReq::DeleteRoom),
                                    cx,
                                );
                            },
                        )),
                    ),
            )
            .into_any_element()
    }
}
