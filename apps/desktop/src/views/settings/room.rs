//! Settings for the room: channels, people, looks, emoji, storage, magic words and delete.
use super::*;
use crate::widgets::button::{button, danger, del_btn, ghost};
use crate::widgets::segmented::seg_track;
use gpui::rgba;
use serde_json::json;

impl Shell {
    #[allow(clippy::too_many_lines)] // one flat element tree
    pub(super) fn channels_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        let mut text = div().flex().flex_col();
        for (i, ch) in self.chat.channels.iter().enumerate() {
            let name = ch.name.clone();
            text = text.child(set_row(format!("# {name}")).child(
                del_btn(("del-text", i), format!("Delete {name}")).on_click(click(this, move |s, cx| {
                    let n = name.clone();
                    s.ask(
                        format!("Delete #{n}? Its messages are deleted too."),
                        "Delete",
                        move |s, _| s.admin(AdminReq::DeleteChannel { name: n }),
                        cx,
                    );
                })),
            ));
        }
        let text = card("Text channels").child(text).child(
            div()
                .flex()
                .items_center()
                .gap(t::u(6.))
                .child(div().flex_1().child(self.admin_in.text.clone()))
                .child(
                    button("add-text", "Add")
                        .aria_label("Add text channel")
                        .on_click(click(this, |s, cx| {
                            let name = s.admin_in.text.read(cx).text().trim().to_string();
                            if !name.is_empty() {
                                s.admin(AdminReq::NewChannel { name });
                                s.admin_in.text.update(cx, |t, cx| t.set_text("", cx));
                            }
                        })),
                ),
        );
        let text = text.child(set_hint("Letters, numbers, - or _, up to 24."));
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
            .child(super::spot("Text channels", text))
            .child(super::spot("Babytalk", baby))
            .into_any_element()
    }

    pub(super) fn voice_channels_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        let mut voice = div().flex().flex_col();
        for (i, name) in self.room.voice_channels.iter().enumerate() {
            let (name, title) = (name.clone(), pf_core::people::voice_title(name));
            let shown = div()
                .flex()
                .items_center()
                .gap(t::u(4.))
                .child(crate::widgets::icon("volume-2", 16., rgb(pal().muted)))
                .child(title.clone());
            voice = voice.child(
                set_row(shown).child(del_btn(("del-voice", i), format!("Delete {title}")).on_click(click(
                    this,
                    move |s, cx| {
                        let n = name.clone();
                        s.ask(
                            format!("Delete the voice channel {n}?"),
                            "Delete",
                            move |s, _| s.admin(AdminReq::DeleteVoice { name: n }),
                            cx,
                        );
                    },
                ))),
            );
        }
        let voice = card("Voice channels").child(voice).child(
            div()
                .flex()
                .items_center()
                .gap(t::u(6.))
                .child(div().flex_1().child(self.admin_in.voice.clone()))
                .child(
                    button("add-voice", "Add")
                        .aria_label("Add voice channel")
                        .on_click(click(this, |s, cx| {
                            let name = s.admin_in.voice.read(cx).text().trim().to_string();
                            if !name.is_empty() {
                                s.admin(AdminReq::NewVoice { name });
                                s.admin_in.voice.update(cx, |t, cx| t.set_text("", cx));
                            }
                        })),
                ),
        );
        voice
            .child(set_hint("Letters, numbers, - or _, up to 24."))
            .into_any_element()
    }

    pub(super) fn people_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        // today's `.set-list`: the rows touch
        let mut list = div().flex().flex_col();
        for (i, m) in self.people.members.iter().enumerate() {
            let (id, name, is_admin, me) = (m.id.clone(), m.name.clone(), m.admin, m.is_me);
            let who = div()
                .flex()
                .items_center()
                .gap(t::u(6.))
                .child(format!("{name}{}", if me { " (you)" } else { "" }))
                .children(is_admin.then(|| crate::widgets::icon("crown", 14., rgb(pal().muted))));
            let a_id = id.clone();
            let op = if is_admin && me {
                ghost(("admin", i), "Remove admin")
            } else {
                quiet(("admin", i), if is_admin { "Remove admin" } else { "Make admin" })
            };
            let mut row = set_row(who).child(compact(
                op.aria_label(format!(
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
            ));
            // admins can't be kicked or banned (take their admin first)
            if !is_admin {
                let (k_id, k_name, b_id, b_name) = (id.clone(), name.clone(), id, name.clone());
                row = row
                    .child(compact(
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
                    ))
                    .child(compact(
                        danger(("ban", i), "Ban")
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
                    ));
            }
            list = list.child(row);
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(card("Members").child(list))
            .into_any_element()
    }

    pub(super) fn bans_section(this: &WeakEntity<Self>) -> gpui::AnyElement {
        card("Bans")
            .child(
                quiet("unban", "Let everyone banned join again")
                    .aria_label("Unban everyone")
                    .self_start()
                    .on_click(click(this, |s, _| s.admin(AdminReq::Unban))),
            )
            .into_any_element()
    }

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
            .child(
                quiet("save-room-name", "Save name")
                    .self_start()
                    .on_click(click(this, |s, cx| {
                        let Some(u) = &s.settings_ui else { return };
                        let name = u.room_name.read(cx).text().trim().to_string();
                        s.notice = None;
                        s.admin(AdminReq::RoomName { name });
                    })),
            );
        let now = self.room.pic.as_deref().and_then(crate::views::people::pic_image);
        let has = now.is_some();
        let mut picture = card("Room picture")
            .children(now.map(|i| gpui::img(i).size(gpui::rems(64. / 16.)).rounded(gpui::rems(1.))))
            .child(muted(
                "Shown in the rail and by the room's name. A PNG, JPEG or GIF, cut to a square and made small.".into(),
            ))
            .child(
                quiet("room-pic-pick", "Choose picture…")
                    .self_start()
                    .on_click(click(this, |_, cx| Self::pick_room_pic(cx))),
            );
        if has {
            picture = picture.child(quiet("room-pic-remove", "Remove picture").self_start().on_click(click(
                this,
                |s, cx| {
                    s.ask(
                        "Remove the room's picture?",
                        "Remove",
                        |s, _| s.admin(AdminReq::RoomPic { pic: None }),
                        cx,
                    );
                },
            )));
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(super::spot("Room name", name))
            .child(super::spot("Room picture", picture))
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
        let rich = self.compose.rich.clone();
        let list = self.chat.emoji.clone();
        let mut rows = div().flex().flex_col();
        for (i, e) in list.iter().enumerate() {
            let name = e.name.clone();
            let pic = crate::views::rich::emoji_picture(&rich, &format!(":{name}:"), &list, 24., cx);
            rows = rows.child(
                set_row(
                    div()
                        .flex()
                        .items_center()
                        .gap(t::S_2)
                        .child(div().size(px(24.)).children(pic))
                        .child(format!(":{name}:")),
                )
                .child(del_btn(("del-emoji", i), format!("Delete :{name}:")).on_click(click(
                    this,
                    move |s, cx| {
                        let n = name.clone();
                        s.ask(
                            format!("Delete :{n}:? Messages using it show its name instead."),
                            "Delete",
                            move |s, _| s.send_command(Command::Emoji(EmojiReq::Remove { name: n, pic: None })),
                            cx,
                        );
                    },
                ))),
            );
        }
        let (name_in, chosen) = self
            .settings_ui
            .as_ref()
            .map(|u| (u.emoji_name.clone(), u.emoji_pic.as_ref().map(|(_, f)| f.clone())))
            .unzip();
        let pick = picture_button("emoji-pick", "New emoji picture", chosen.flatten())
            .on_click(click(this, |_, cx| Self::pick_room_emoji(cx)));
        let add = button("emoji-add", "Add")
            .aria_label("Add emoji")
            .on_click(click(this, |s, cx| {
                let Some(u) = &s.settings_ui else { return };
                let name = u.emoji_name.read(cx).text().trim().trim_matches(':').to_lowercase();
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
            }));
        card("Room emoji")
            .child(rows)
            .child(add_row(div().children(name_in), pick, add))
            .child(set_hint(
                "Anyone here can use them as :name: in messages and reactions. Up to 50; each is made small (64 px).",
            ))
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
                "Linked{}: new takes and kept files go to its \"Ping Floyd: <room>\" folder.",
                d.email.as_ref().map_or_else(String::new, |e| format!(" to {e}"))
            )
        } else if d.linking {
            "Waiting for you to finish in your browser…".into()
        } else if linkable {
            "Not linked: takes and kept files use the room server's storage (200 MB).".into()
        } else if self.room.file_max.is_some() {
            "This server isn't set up for Google Drive.".into()
        } else {
            "This room's host has no Google Drive: only a room on the room server can link one.".into()
        };
        let mut c = card("Jam storage").child(div().text_size(t::FS_SM).text_color(rgb(p.muted)).child(state));
        if let Some(e) = &d.error {
            c = c.child(div().text_color(rgb(p.error)).child(e.clone()));
        }
        let uses = [("space-server", &d.space.server), ("space-drive", &d.space.drive)];
        for (id, u) in uses {
            c = c.children(u.as_ref().map(|u| usage(id, u.text.clone(), u.full)));
        }
        if d.linked || linkable {
            c = c.child(if d.linked {
                quiet("drive-unlink", "Unlink Google Drive").self_start().on_click(click(this, |s, cx| {
                    s.ask(
                        "Unlink Google Drive? Recordings already there stay in that Drive, but won't play here until it is linked again.",
                        "Unlink",
                        |s, _| s.send_command(Command::Drive(DriveReq::Unlink)),
                        cx,
                    );
                }))
            } else {
                quiet("drive-link", "Link Google Drive").self_start().on_click(click(this, |s, _| {
                    s.send_command(Command::Drive(DriveReq::Link));
                }))
            });
        }
        c.child(set_hint(
            "Your own Google Drive keeps the room's recordings (it sees only files Ping Floyd made). Sign in happens in your browser.",
        ))
        .into_any_element()
    }

    /// An admin's Preview: the animation and its sound here only, by the same rules as a real one.
    fn preview_magic(&mut self, marker: &serde_json::Value, cx: &mut Context<Self>) {
        if let Some(sound) = self.notify_ui.fx.preview(&marker.to_string()) {
            self.fx_sounds(&[sound], cx);
        }
        cx.notify();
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
        let tools = div()
            .flex()
            .items_center()
            .gap_2()
            .child(heading("Magic words"))
            .child(div().flex_1())
            .child(info(
                "magic-help",
                "A word in chat sets off an animation for everyone. Those with message sounds on hear its sound too. Only admins see this list: finding them is the fun.",
            ))
            .child(
                seg_track()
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
        let mut mine = div().flex().flex_col().child(heading("This room's"));
        for (i, c) in m.custom.iter().enumerate() {
            let (word, on) = (c.word.clone(), c.on);
            let (w1, w2) = (word.clone(), word.clone());
            let marker = json!({ "style": c.style, "emoji": c.emoji, "sound": c.sound });
            mine = mine.child(
                magic_row()
                    .child(
                        tile(("magic-play-mine", i), &c.emoji.join(""), &word, marker, this)
                            .debug_selector(move || format!("magic-play-mine-{i}")),
                    )
                    .child(div().flex_1().min_w(px(0.)).child(switch(
                        ("magic-mine", i),
                        &format!("{word} {}", c.emoji.join("")),
                        &format!("{} · {}", c.style, if c.sound.is_empty() { "silent" } else { &c.sound }),
                        on,
                        click(this, move |s, _| {
                            s.admin(AdminReq::Magic(MagicChange {
                                word: Some(w1.clone()),
                                on: Some(!on),
                                ..magic(MagicOp::Toggle)
                            }));
                        }),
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
        let Some(ui) = &self.settings_ui else {
            return div().into_any_element();
        };
        let (style, sound) = (ui.magic_style, ui.magic_sound);
        let mut styles = seg_track();
        for (i, (_, label)) in MAGIC_STYLES.iter().enumerate() {
            styles = styles.child(div().debug_selector(move || format!("magic-style-{i}")).child(choice(
                ("magic-style", i),
                *label,
                i == style,
                click(this, move |s, cx| {
                    let Some(u) = &mut s.settings_ui else { return };
                    u.magic_style = i;
                    let mut emoji = typed_emoji(u, cx);
                    if emoji.is_empty() {
                        emoji.push("✨".into());
                    }
                    // the style alone, silent
                    s.preview_magic(&json!({ "style": MAGIC_STYLES[i].0, "emoji": emoji }), cx);
                }),
            )));
        }
        let mut sounds = seg_track();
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
        let add = (div().flex().flex_col().gap_2())
            .child(heading(if editing { "Edit magic word" } else { "Add a magic word" }))
            .child(ui.magic_word.clone())
            .child(
                div()
                    .text_color(rgb(p.muted))
                    .child("Style (picking one plays it, for you only)"),
            )
            .child(styles)
            .child(ui.magic_emoji.clone())
            .child(sounds)
            // today's `.dialog-buttons`: Preview on the left, Cancel and Add on the right
            .child(
                (div().flex().items_center().gap_2())
                    .child(
                        quiet("magic-preview", "Preview")
                            .self_start()
                            .aria_label("Preview this magic word")
                            .debug_selector(|| "magic-preview".into())
                            .on_click(click(this, |s, cx| {
                                let Some(u) = &s.settings_ui else { return };
                                let emoji = typed_emoji(u, cx);
                                if emoji.is_empty() {
                                    s.notice = Some("Pick an emoji first.".into());
                                    return cx.notify();
                                }
                                let (style, sound) = (MAGIC_STYLES[u.magic_style].0, MAGIC_SOUNDS[u.magic_sound].0);
                                s.preview_magic(&json!({ "style": style, "emoji": emoji, "sound": sound }), cx);
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        quiet("magic-cancel", "Cancel")
                            .self_start()
                            .on_click(click(this, |s, cx| {
                                if let Some(u) = &mut s.settings_ui {
                                    (u.magic_adding, u.magic_was) = (false, None);
                                    u.magic_word.update(cx, |t, cx| t.set_text("", cx));
                                    u.magic_emoji.update(cx, |t, cx| t.set_text("", cx));
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        quiet("magic-add", if editing { "Save" } else { "Add" })
                            .aria_label(if editing { "Save magic word" } else { "Add magic word" })
                            .self_start()
                            .on_click(click(this, |s, cx| {
                                let Some(u) = &s.settings_ui else { return };
                                let word = u
                                    .magic_word
                                    .read(cx)
                                    .text()
                                    .split_whitespace()
                                    .collect::<Vec<_>>()
                                    .join(" ")
                                    .to_lowercase();
                                let emoji = typed_emoji(u, cx);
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
                                    (u.magic_adding, u.magic_was) = (false, None);
                                    u.magic_word.update(cx, |t, cx| t.set_text("", cx));
                                    u.magic_emoji.update(cx, |t, cx| t.set_text("", cx));
                                }
                            })),
                    ),
            );
        let mut built = div().flex().flex_col().child(heading("Built in"));
        for (i, (id, words)) in MAGIC_DEFS.iter().enumerate() {
            let on = !m.off.iter().any(|o| o == id);
            let shown: Vec<&str> = words
                .iter()
                .copied()
                .filter(|w| w.chars().any(char::is_alphabetic))
                .collect();
            let label = shown.join(", ");
            let marker = json!({ "id": id });
            let play = tile(("magic-play", i), magic_icon(id), &label, marker, this)
                .debug_selector(move || format!("magic-play-{i}"));
            let id = (*id).to_owned();
            built = built.child(magic_row().child(play).child(div().flex_1().min_w(px(0.)).child(switch(
                ("magic-built", i),
                &label,
                magic_says(&id),
                on,
                click(this, move |s, _| {
                    s.admin(AdminReq::Magic(MagicChange {
                        id: Some(id.clone()),
                        on: Some(!on),
                        ..magic(MagicOp::Toggle)
                    }));
                }),
            ))));
        }
        let add = if ui.magic_adding || editing {
            add.into_any_element()
        } else {
            quiet("magic-new", "+ Add magic word")
                .self_start()
                .mt(t::S_2)
                .aria_label("Add magic word")
                .on_click(click(this, |s, cx| {
                    if let Some(u) = &mut s.settings_ui {
                        u.magic_adding = true;
                    }
                    cx.notify();
                }))
                .into_any_element()
        };
        card_bare()
            .child(tools)
            .child(mine)
            .child(add)
            .child(built)
            .into_any_element()
    }

    pub(super) fn danger_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        let room = self.current.clone().unwrap_or_default();
        card("Danger zone")
            // today's `.set-danger`
            .border_1()
            .border_color(rgb(pal().red))
            .child(ruled([
                super::spot(
                    "Leave this room",
                    row(
                        "Leave this room",
                        "Its invite brings you back",
                        danger("set-leave", "Leave room").on_click(click(this, |s, cx| {
                            s.close_settings(cx);
                            s.leave_room(cx);
                        })),
                    ),
                )
                .into_any_element(),
                super::spot(
                    "Delete room",
                    row(
                        "Delete this room",
                        "Its chat, songs and settings, for everyone",
                        danger("delete-room", "Delete room").on_click(click(this, move |s, cx| {
                            s.ask(
                                format!("Delete {room} for everyone? Its chat, songs and settings are gone for good."),
                                "Delete",
                                |s, _| s.admin(AdminReq::DeleteRoom),
                                cx,
                            );
                        })),
                    ),
                )
                .into_any_element(),
            ]))
            .into_any_element()
    }
}

/// Today's `.set-add`: the name, its picture, Add.
pub(in crate::views) fn add_row(name: impl IntoElement, pick: impl IntoElement, add: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(t::u(6.))
        .mt(t::S_2)
        .child(div().flex_1().min_w(px(0.)).child(name))
        .child(pick)
        .child(add)
}

/// Today's `.set-emoji-pick`: an upload arrow and "Picture", or the chosen file's name.
pub(in crate::views) fn picture_button(
    id: &'static str,
    label: &'static str,
    chosen: Option<String>,
) -> crate::widgets::motion::Eased {
    quiet(id, "")
        .aria_label(label)
        .flex()
        .items_center()
        .gap(t::S_1)
        .max_w(gpui::relative(0.4))
        .child(crate::widgets::icon("upload", 16., rgb(pal().on_accent)))
        .child(div().truncate().child(chosen.unwrap_or_else(|| "Picture".into())))
}

/// Today's `.hint` under a section's list.
pub(in crate::views) fn set_hint(text: &'static str) -> gpui::Div {
    div().text_size(t::FS_SM).text_color(rgb(pal().muted)).child(text)
}

/// Today's `.mw-row`: a hairline over each.
fn magic_row() -> gpui::Div {
    div()
        .flex()
        .gap(t::S_3)
        .items_center()
        .py(t::u(2.))
        .border_t_1()
        .border_color(rgba(pal().line))
}

/// A word's tile: a click plays it for you only.
fn tile(
    id: (&'static str, usize),
    icon: &str,
    says: &str,
    marker: serde_json::Value,
    this: &WeakEntity<Shell>,
) -> crate::widgets::motion::Eased {
    let p = pal();
    // today's `.mw-tile`: the word's emoji with a little play badge
    crate::widgets::a11y::focus_ring(div().id(id))
        .role(gpui::Role::Button)
        .aria_label(format!("Preview {says}"))
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .relative()
        .flex_none()
        .size(t::u(40.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(t::R_MD)
        .bg(rgb(p.deep))
        .text_size(t::FS_2XL)
        .hover_ease(move |s| s.bg(rgb(p.row)))
        .child(icon.to_owned())
        .child(
            div()
                .absolute()
                .right(t::u(-3.))
                .bottom(t::u(-3.))
                .size(t::u(18.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(rgb(p.accent))
                .shadow(t::elev_1())
                .child(crate::widgets::icon("play", 10., rgb(p.on_accent))),
        )
        .on_click(click(this, move |s, cx| s.preview_magic(&marker, cx)))
}

/// The emoji typed into the add form, apart at the spaces.
fn typed_emoji(u: &SettingsUi, cx: &gpui::App) -> Vec<String> {
    let text = u.magic_emoji.read(cx).text();
    text.split_whitespace().map(str::to_owned).collect()
}

/// What a built-in word does, under its name (magic.ts `says`).
fn magic_says(id: &str) -> &'static str {
    match id {
        "rain" => "Falling drops and a grey sky",
        "storm" => "Rain, lightning, a shake and a rumble",
        "snow" => "Flakes drift down and settle",
        "pizza" => "Slices rain down",
        "sun" => "Warm rays",
        "rainbow" => "An arc sweeps across",
        "fire" => "Flames rise from the bottom",
        "love" => "Hearts float up",
        "party" => "Confetti",
        "birthday" => "Balloons rise and a cake pops up",
        "money" => "Bills fall",
        "ghost" => "Ghosts drift across",
        "space" => "A starfield twinkles",
        "bubbles" => "Bubbles rise and pop",
        "earthquake" => "Everything shakes",
        "disco" => "Coloured lights sweep",
        "rocket" => "A rocket flies up",
        "boom" => "A burst and a flash",
        "taco" => "Tacos rain down",
        "donut" => "Donuts rain down",
        "cookie" => "Cookies rain down",
        "icecream" => "Ice creams rain down",
        "coffee" => "A cup steams",
        "cheers" => "Two mugs clink",
        "cat" => "A cat walks across",
        "dog" => "A dog walks across",
        "bees" => "A swarm zigzags across",
        "gg" => "GG stamps in",
        _ => "",
    }
}

/// A built-in word's tile (magic.ts `MAGIC`'s `icon`).
fn magic_icon(id: &str) -> &'static str {
    match id {
        "rain" => "🌧️",
        "storm" => "⛈️",
        "snow" => "❄️",
        "pizza" => "🍕",
        "sun" => "☀️",
        "rainbow" => "🌈",
        "fire" => "🔥",
        "love" => "❤️",
        "party" => "🎉",
        "birthday" => "🎂",
        "money" => "💸",
        "ghost" => "👻",
        "space" => "🌌",
        "bubbles" => "🫧",
        "earthquake" => "🫨",
        "disco" => "🪩",
        "rocket" => "🚀",
        "boom" => "💥",
        "taco" => "🌮",
        "donut" => "🍩",
        "cookie" => "🍪",
        "icecream" => "🍦",
        "coffee" => "☕",
        "cheers" => "🍻",
        "cat" => "🐈",
        "dog" => "🐕",
        "bees" => "🐝",
        "gg" => "🏆",
        _ => "✨",
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_built_in_word_has_its_own_tile() {
        for (id, _) in pf_relay::rules::text::MAGIC_DEFS {
            assert_ne!(super::magic_icon(id), "✨", "{id}");
        }
    }
}
