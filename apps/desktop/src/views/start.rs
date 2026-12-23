//! Building the shell: its state, and a watcher task per view model.
use super::*;

impl Shell {
    /// Builds the shell, starts watching the view models, and opens the last named room when there is one.
    #[allow(clippy::too_many_lines)] // wiring: one watcher task per view model
    pub fn new(mut w: Wiring, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        let submit = |this: gpui::WeakEntity<Self>, f: fn(&mut Self, &mut Context<Self>)| {
            move |_: &str, _: &mut Window, cx: &mut App| {
                // deferred: the field is mid-update while its key action runs
                let this = this.clone();
                cx.defer(move |cx| {
                    this.update(cx, f).ok();
                });
            }
        };
        let (t1, t2, t3, t6) = (this.clone(), this.clone(), this.clone(), this.clone());
        let name = cx.new(|cx| {
            TextInput::new("Your name", "what friends see", cx)
                .tall()
                .on_submit(submit(t1, Self::join_another))
        });
        let address = cx.new(|cx| {
            TextInput::new("Room", super::join::ROOM_HINT, cx)
                .tall()
                .on_submit(submit(t2, Self::join_another))
                .on_change(move |text, _, cx| {
                    // an invite link pasted in the box fills in the room and its password
                    let (text, this) = (text.to_string(), t6.clone());
                    cx.defer(move |cx| {
                        this.update(cx, |s, cx| {
                            if text.contains("#join=") {
                                s.fill_invite(&text, cx);
                            } else {
                                s.fill_saved_password(&text, cx);
                            }
                        })
                        .ok();
                    });
                })
        });
        let password = cx.new(|cx| {
            TextInput::new("Room password", super::access::NEW_ROOM, cx)
                .tall()
                .secret()
                .on_submit(submit(t3, Self::join_another))
        });
        let (message, edit) = composer::boxes(&this, cx);
        let compose = composer::Compose::new(&w.settings, w.commands.clone(), this, cx);
        let saved = Saved::load(&w.settings);
        // the jam room's files, and the layout kept for it (ADR-031: per user)
        let _ = w.commands.send(Command::Jam(JamCmd::Init {
            dir: Some(w.settings.join("jam")),
            layout: jam::load_layout(&w.settings),
        }));
        let (jam_tx, jam_vms, jam_dir) = (w.commands.clone(), w.jam, w.settings.join("jam"));
        let jam_chat = w.chat.clone();
        let jam_vm = jam_vms.clone();
        let prefs = prefs::load(&w.settings);
        crate::palette::apply(prefs.theme(), prefs.accent_rgb(), false);
        // the call's settings are this device's (today's localStorage): the store starts from them
        for c in [
            Command::SetAudioQuality(prefs.audio_quality),
            Command::SetMaxEverything(prefs.max_all),
            Command::SetVoiceBuffer(prefs.voice_buffer),
        ] {
            let _ = w.commands.send(c);
        }
        let demo = std::mem::take(&mut w.demo);
        let admin_in = AdminInputs {
            text: cx.new(|cx| TextInput::new("New text channel name", "new-channel", cx)),
            voice: cx.new(|cx| TextInput::new("New voice channel name", "new-voice-channel", cx)),
            pw: cx.new(|cx| TextInput::new("New password", "New password", cx).secret()),
            pw2: cx.new(|cx| TextInput::new("Confirm new password", "Type it again", cx).secret()),
        };
        // User settings shows the mixer's Output setting; a call hears of a microphone that won't open
        let mut outputs = w.mixer.vm.clone();
        cx.spawn(async move |s, cx| {
            let of = |v: &pf_core::MixerVm| {
                let device = v.strips.iter().find_map(|s| s.device.as_ref());
                let mic = (
                    v.engine_problem.clone(),
                    device.map(|d| (d.problem.clone(), d.text.clone())),
                );
                (v.output_devices.clone(), v.output_problem.clone(), v.taking, mic)
            };
            let mut seen = of(&outputs.borrow());
            while outputs.changed().await.is_ok() {
                let now = of(&outputs.borrow_and_update());
                if now != seen {
                    seen = now;
                    if s.update(cx, |s, cx| {
                        s.tell_mic_problem(cx);
                        cx.notify();
                    })
                    .is_err()
                    {
                        break;
                    }
                }
            }
        })
        .detach();
        // the song plays on the app's one engine, and an open song holds its device open
        let jam_engine = w.mixer.engine.client().map(|c| c.jam());
        let player = jam::play::Player::new(jam_engine, Some(w.mixer.commands.clone()), Some(w.mixer.vm.clone()));
        let jam = cx.new(|cx| jam::JamView::new(jam_tx, jam_vms, Some(jam_dir), player, jam_chat, cx));
        let banner_store = w.account_store.notify_store();
        let banner_commands = w.commands.clone();
        let space = cx.new(|_| space::SpaceBanner::new(banner_store, banner_commands));
        jam.update(cx, |j, _| j.space = Some(space.clone()));
        cx.subscribe(&jam, |s, jam, _: &jam::popout::PopOut, cx| s.pop_out_jam(jam, cx))
            .detach();
        // a key played in the piano roll, on the path the app's own sounds take
        cx.subscribe(&jam, |s, _, e: &jam::roll::Audition, _| {
            if let Some(out) = &s.voice_ui.cue_out {
                out.play(pf_engine::Kind::Cue, &[e.0.as_slice()]);
            }
        })
        .detach();
        cx.subscribe(&jam, |s, jam, _: &jam::popout::Opened, cx| {
            if !s.front_jam_window(cx) && s.prefs.jam_own_window {
                s.pop_out_jam(jam, cx);
            }
        })
        .detach();
        cx.subscribe(&jam, |s, _, e: &jam::side::SongBell, cx| s.song_bell(e.0, cx))
            .detach();
        cx.subscribe(&jam, |s, _, e: &jam::mix::Rescan, _| {
            let m = s.mixer.clone();
            let again = e.0;
            if m.engine.can_scan() {
                // off the UI thread: it waits on a child process per bundle
                std::thread::spawn(move || {
                    let _ = m.commands.send(pf_core::MixerCommand::Plugins(m.engine.scan(again)));
                });
            }
        })
        .detach();
        cx.subscribe(&jam, |s, jam, _: &jam::questions::Asked, cx| {
            let yes = jam.read(cx).yes();
            let then = move |_: &mut Self, cx: &mut Context<Self>| jam.update(cx, jam::JamView::answer_yes);
            s.ask(String::new(), yes, then, cx);
            // the words are the jam's, read as they're drawn (`render_confirm`); the jam shows only in one window
            if let Some(c) = s.confirm.as_mut() {
                c.jam = true;
                c.in_song = s.jam_window.is_some();
            }
        })
        .detach();
        cx.subscribe(&jam, |s, _, e: &jam::rec::StopAsk, cx| {
            s.ask_stop_take(e.0.clone(), cx);
            // the song's ← asked: in its own window when it's out
            if let Some(c) = s.confirm.as_mut() {
                c.in_song = s.jam_window.is_some();
            }
        })
        .detach();
        name.update(cx, |t, cx| t.set_text(&saved.name, cx));

        let mut room = w.room;
        let mut chat = w.chat;
        let mut people = w.people;
        let mut events = w.events;
        let (update_tx, mut update_rx) = mpsc::unbounded_channel();
        w.updater.subscribe(Box::new(move |s| {
            let _ = update_tx.send(s); // the shell is gone only at quit
        }));
        cx.spawn(async move |this, cx| {
            while let Some(s) = update_rx.recv().await {
                if this.update(cx, |sh, cx| sh.set_update(s, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while room.changed().await.is_ok() {
                let v = room.borrow_and_update().clone();
                if this.update(cx, |s, cx| s.set_room(v, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while chat.changed().await.is_ok() {
                // read in place: the chat is the biggest view model, and the shell keeps only what it draws
                if this
                    .update(cx, |s, cx| s.set_chat(&chat.borrow_and_update(), cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while people.changed().await.is_ok() {
                let v = people.borrow_and_update().clone();
                if this.update(cx, |s, cx| s.set_people(v, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        Shell::start_voice_room(cx, w.apart.clone());
        let mut cue_out = None;
        if let Some(crate::call::CallView {
            mut speaking,
            mut levels,
            mut links,
            cues,
        }) = w.call
        {
            cue_out = Some(cues);
            cx.spawn(async move |this, cx| {
                while speaking.changed().await.is_ok() {
                    let v = speaking.borrow_and_update().clone();
                    if this.update(cx, |s, cx| s.set_speaking(v, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
            cx.spawn(async move |this, cx| {
                while levels.changed().await.is_ok() {
                    let v = levels.borrow_and_update().clone();
                    if this.update(cx, |s, cx| s.set_levels(v, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
            cx.spawn(async move |this, cx| {
                while links.changed().await.is_ok() {
                    let v = links.borrow_and_update().clone();
                    if this.update(cx, |s, cx| s.set_links(v, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.spawn(async move |this, cx| {
            while let Some((room, e)) = events.recv().await {
                if this.update(cx, |s, cx| s.room_event(room.as_ref(), e, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        let share = share::ShareView::start(w.share, w.previews, cx);
        let launch = saved.launch().cloned();
        let notify_store = w.account_store.notify_store();
        let dm_store = w.account_store.dm_store();
        let returning = !saved.rooms.is_empty() || !saved.name.is_empty();
        let mut shell = Self {
            commands: w.commands,
            server: w.server,
            saved,
            room: RoomVm::default(),
            chat: Rc::default(),
            people: Rc::default(),
            share,
            voice_ui: call_view::VoiceUi::default(),
            voice_room: voice_room::VoiceRoom::new(w.apart),
            player: player::Player::default(),
            joining: None,
            invite: None,
            inviting: inviting::InviteUi::default(),
            current: None,
            rail_over: None,
            phone: super::phone::Phone::default(),
            current_url: None,
            entered: false,
            returning,
            signin_hint_seen: false,
            whats_new: None,
            notice: None,
            fading: None,
            modal_typed: false,
            magic_editor: None,
            chat_note: None,
            modal_light: false,
            modal_sub: None,
            modal_title: None,
            modal_wide: None,
            rang: None,
            update: UpdateState::default(),
            updater: w.updater,
            form_error: None,
            channel: 0,
            selected_key: None,
            by_pointer: true,
            acct: join::JoinAccount::start(w.account, w.account_store, launch.clone(), cx),
            rows: Rc::default(),
            list: chat::new_list(),
            new_since: None,
            unread_held: None,
            below: 0,
            chat_fx: chat::ChatFx::default(),
            offset_ms: time::offset_ms(),
            hovered: None,
            reply: None,
            editing: None,
            edit,
            messages_focus: cx.focus_handle(),
            react_use: Self::load_react_use(&w.settings),
            saved_msgs: Self::load_saved(&w.settings),
            menu: None,
            menu_by_key: false,
            modal: None,
            left_menu: crate::widgets::motion::Presence::default(),
            left_settings: crate::widgets::motion::Presence::default(),
            left_keys: crate::widgets::motion::Presence::default(),
            left_modal: crate::widgets::motion::Presence::default(),
            left_confirm: crate::widgets::motion::Presence::default(),
            name,
            address,
            password,
            message,
            focus: Some(Focus::Join),
            jam,
            jam_vm,
            pane: Pane::Chat,
            started: w.started,
            bench_log: w.bench_log,
            keys: {
                let keys = crate::keys::Keys::load(&w.settings);
                jam::keymap::load(&w.settings, &keys, cx);
                keys
            },
            hot: shortcuts::Hot::default(),
            ingame: ingame::IngameUi::default(),
            settings: w.settings.clone(),
            switcher: None,
            renaming: None,
            shortcuts: None,
            dialog: crate::widgets::a11y::FocusRule::new(cx),
            announcer: crate::widgets::a11y::Announcer::default(),
            exit_after_first_frame: w.exit_after_first_frame,
            mixer: w.mixer,
            mixer_window: None,
            mixer_opening: false,
            jam_window: None,
            song_ui: songs::SongUi::new(&w.settings, cx),
            prefs,
            settings_ui: None,
            confirm: None,
            space,
            settings_back: None,
            asked: None,
            host_ui: host::HostUi::new(w.host, cx),
            switching: None,
            info: crate::rooms::cant_read(&w.settings).or_else(crate::import::summary),
            new_password: None,
            title: String::new(),
            admin_in,
            os_dark: false,
            compose,
            riffs: riff::Riffs::default(),
            people_ui: people::PeopleUi::new(&w.settings, cx),
            notify_ui: notify::NotifyUi::new(notify_store, cx),
            inbox: inbox::InboxUi::new(dm_store),
            events_ui: events::EventsUi::default(),
            tray_ui: None,
            files_ui: files::FilesUi::default(),
            lite: lite::LiteUi::new(w.lite),
            acct_ui: account::AccountUi::new(cx),
        };
        shell.voice_ui.cue_out = cue_out;
        shell.whats_new = shell.updater.whats_new(&shell.settings);
        shell.start_files(w.files, cx);
        shell.start_people(cx);
        Shell::start_demo(demo, cx);
        // the launch join fills the form now (a failure shows over it) and starts once the account is ready (join.rs)
        if let Some(r) = launch {
            shell.address.update(cx, |t, cx| t.set_text(&r.address, cx));
            shell.password.update(cx, |t, cx| t.set_text(&r.password, cx));
        }
        shell
    }
}
