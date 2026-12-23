//! The call view's part of the shell: voice actions, its menus and prompts, and what it draws where.
use super::{
    App, AppContext, BlipRules, CallAction, ClipboardItem, Command, Context, Cue, Duration, EarsPop, Entity, Focusable,
    InteractiveElement, IntoElement, JamCmd, MemberId, MenuItem, OnAction, ParentElement, PeopleVm, Pixels, Point,
    RING_EVERY_MS, RING_MS, Rc, RingPop, RingVm, Ringing, Role, Shell, StatefulInteractiveElement, Styled, TextInput,
    Window, call_area, call_screen, can_add_voice, channel_menu, div, dock_cue, ears_vm, my_channel, my_mic, now_ms,
    pal, rgb, ring_vm, roster_cues, tip, voice_link, voice_list,
};

impl Shell {
    /// A friend rings us: the dialog, and a trill every 3 s while it has its tone, until it stops or 20 s pass.
    pub(in crate::views) fn rang(&mut self, from: MemberId, channel: String, cx: &mut Context<Self>) {
        let since_ms = now_ms();
        self.voice_ui.ringing = Some(Ringing {
            from: from.clone(),
            channel,
            since_ms,
        });
        if let Some(v) = (self.voice_ui.ringing.as_ref())
            .and_then(|r| ring_vm(r, &self.people, self.view_feed(), since_ms))
            .filter(|v| v.tone)
        {
            self.ring_attention(&v.title, from, cx);
        }
        cx.spawn(async move |this, cx| {
            let mut at = 0;
            while at < RING_MS {
                let ringing = this.update(cx, |s, cx| {
                    let vm = (s.voice_ui.ringing.as_ref())
                        .filter(|r| r.since_ms == since_ms) // a newer ring runs its own
                        .and_then(|r| ring_vm(r, &s.people, s.view_feed(), now_ms()));
                    if vm.as_ref().is_some_and(|v| v.tone) {
                        s.voice_ui.cue(Some(Cue::Ring));
                    }
                    cx.notify();
                    vm.is_some()
                });
                if !matches!(ringing, Ok(true)) {
                    return;
                }
                let step = RING_EVERY_MS.min(RING_MS - at);
                cx.background_executor().timer(Duration::from_millis(step)).await;
                at += step;
            }
            // the time is up: the redraw drops the dialog
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    pub(in crate::views) fn voice_action(
        &mut self,
        a: &CallAction,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let CallAction::TapVoice(c) = a {
            if self.phone.narrow {
                self.phone.show_call();
                if self.me_in_voice().is_none() {
                    // a mis-tap in the drawer must not open the mic
                    self.phone.pick(c.clone(), window, cx);
                    return cx.notify();
                }
            }
            return self.voice_action(&CallAction::JoinVoice(c.clone()), at, window, cx);
        }
        let mine = my_channel(&self.people).map(str::to_string);
        if let Some(mic) = my_mic(&self.people, &self.voice_ui.feed) {
            let rules = self.blip_rules(mine.is_some(), cx);
            self.voice_ui.cue(dock_cue(a, mic, rules));
        }
        if matches!(a, CallAction::RingJoin(_)) {
            self.voice_ui.ringing = None;
        }
        match a {
            // our own channel again: only show the call
            CallAction::JoinVoice(c) if mine.as_ref() == Some(c) => self.phone.show_call(),
            // shortcut: opened by keyboard it sits at the pointer, not by the focused tile; anchor it to the element then
            CallAction::OpenEars(id) => {
                self.voice_ui.ears_open = Some((id.clone(), at));
                self.ears_pop(cx).update(cx, |p, cx| p.opening(window, cx));
            }
            CallAction::CloseEars => {
                self.voice_ui.ears_open = None;
                self.ears_pop(cx).update(cx, |p, cx| p.closing(cx));
            }
            CallAction::OpenProfile(id) => {
                self.voice_ui.ears_open = None;
                self.ears_pop(cx).update(cx, |p, cx| p.closing(cx));
                // a frame later: the popover has given the focus back to its tile, so the card takes it from there and
                // returns it there when it closes
                let id = id.clone();
                cx.on_next_frame(window, move |s, w, cx| s.open_person(&id, w, cx));
            }
            // shortcut: opened by keyboard it sits at the pointer too; anchor it to the row then
            CallAction::ChannelMenu(name) => self.voice_menu(name, at, window, cx),
            CallAction::PersonMenu(id) => {
                self.person_menu(id, true, at, window, cx);
                if let (Some(l), Some(m)) = (
                    self.voice_ui.feed.links.get(self.voice_people().call_id(id)),
                    &self.menu,
                ) {
                    let (chips, info) = (l.chips(), l.tip());
                    let t: crate::widgets::Tooltip = Rc::new(tip(info.clone()));
                    m.menu.update(cx, |m, _| m.chips(chips, info, t));
                }
            }
            CallAction::DeleteVoice(name) => self.ask_delete_voice(name.clone(), cx),
            CallAction::RenameVoice(name) => self.start_channel_rename(true, name.clone(), window, cx),
            CallAction::CopyLink(name) => cx.write_to_clipboard(ClipboardItem::new_string(voice_link(name))),
            CallAction::AskVoiceName => self.ask_voice_name(window, cx),
            CallAction::RingDecline => self.voice_ui.ringing = None,
            CallAction::Share(on) => self.share_cmd(if *on {
                pf_core::ShareCommand::OpenPicker
            } else {
                pf_core::ShareCommand::StopShare
            }),
            CallAction::Mixer => self.toggle_mixer(cx),
            CallAction::OutputMenu(at) => self.output_menu(*at, window, cx),
            CallAction::More(at) => self.more_menu(*at, window, cx),
            // the shared metronome lives in the jam room's core; the dock only starts and stops it
            // starting asks for the tempo and beats first (today's together popover); stopping needs no question
            CallAction::Click(true) => self.ask_click(window, cx),
            CallAction::Click(false) => self.send_command(Command::Jam(JamCmd::StopClick)),
            CallAction::Soundboard => self.open_board(window, cx),
            CallAction::Camera(on) => self.share_cmd(if *on {
                pf_core::ShareCommand::OpenCamera
            } else {
                pf_core::ShareCommand::StopCamera
            }),
            _ => {
                if let Some(c) = a.command() {
                    self.send_command(c);
                }
            }
        }
        if matches!(a, CallAction::JoinVoice(_) | CallAction::RingJoin(_)) {
            self.voice_ui.show_chat = false;
            // macOS turned the mic off for us: friends would hear silence, so say where to allow it (#1031)
            if crate::platform::permission(crate::platform::Permission::Mic) == crate::platform::Access::Denied {
                self.notice = Some(crate::platform::how_to_allow(crate::platform::Permission::Mic));
            }
        }
        cx.notify();
    }

    /// A `pf:voice:<name>` link in chat: joins that voice channel (ours: shows the call); a notice when there's none.
    pub(in crate::views) fn voice_link_clicked(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.room.voice_channels.iter().any(|c| c == name) {
            let title = pf_core::people::voice_title(name);
            self.notice = Some(format!("There's no voice channel {title} in this room."));
            return cx.notify();
        }
        let at = window.mouse_position();
        self.voice_action(&CallAction::TapVoice(name.to_owned()), at, window, cx);
    }

    pub(in crate::views) fn on_action(cx: &mut Context<Self>) -> OnAction {
        let this = cx.weak_entity();
        Rc::new(move |a, w, cx| {
            let at = w.mouse_position();
            this.update(cx, |s, cx| s.voice_action(&a, at, w, cx)).ok();
        })
    }

    /// The open popover's meters, from the feed's levels.
    pub(in crate::views) fn meter_ears(&mut self, cx: &mut Context<Self>) {
        let (Some((id, _)), Some(pop)) = (&self.voice_ui.ears_open, &self.voice_ui.pop) else {
            return;
        };
        let levels = crate::views::ears::levels_of(&self.voice_ui.feed, self.voice_people().call_id(id));
        pop.update(cx, |p, cx| {
            if let Some(vm) = p.vm.as_mut().filter(|vm| vm.levels != levels) {
                vm.levels = levels;
                cx.notify();
            }
        });
    }

    pub(super) fn ears_pop(&mut self, cx: &mut Context<Self>) -> Entity<EarsPop> {
        self.voice_ui
            .pop
            .get_or_insert_with(|| cx.new(|_| EarsPop::default()))
            .clone()
    }

    pub(super) fn ring_pop(&mut self, vm: Option<RingVm>, on: OnAction, cx: &mut Context<Self>) -> Entity<RingPop> {
        let pop = (self.voice_ui.ring_pop)
            .get_or_insert_with(|| cx.new(|_| RingPop::default()))
            .clone();
        pop.update(cx, |p, cx| {
            p.vm = vm;
            p.on = Some(on);
            cx.notify();
        });
        pop
    }

    /// The Output setting as a menu, by Deafen.
    pub(in crate::views) fn output_menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let vm = self.mixer.vm.borrow().clone();
        // during a take nothing here can be picked: what you hear on, and why, as lines
        // the picker's order and names, as a plain menu
        let items = (pf_core::device_groups(&vm.output_devices, false).into_iter())
            .flat_map(|g| g.rows)
            .filter(|_| !vm.taking)
            .map(|d| {
                let commands = self.mixer.commands.clone();
                let pick = Some(d.id).filter(|id| !id.is_empty());
                let pick = pf_core::MixerCommand::OutputDevice(pick);
                MenuItem::new(d.full, move |_, _| {
                    let _ = commands.send(pick.clone());
                })
                .hint(d.note)
                .checked(d.picked)
            })
            .collect();
        let mut notes: Vec<gpui::SharedString> = Vec::new();
        if vm.taking {
            let on = vm.output_devices.iter().find(|d| d.picked);
            notes.extend(on.map(|d| format!("You hear on {}", d.name).into()));
            notes.push("Stop the take to change the output".into());
        }
        if vm.output_devices.is_empty() {
            notes.push(vm.devices_text.unwrap_or_else(|| "No output device".into()).into());
        }
        notes.extend(vm.output_problem.map(Into::into));
        self.open_menu("Output device", at, items, window, cx);
        if let Some(m) = &mut self.menu {
            m.menu.update(cx, |m, _| m.notes = notes);
        }
    }

    pub(super) fn voice_menu(&mut self, name: &str, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let list = crate::views::call_model::voice_list(&self.room.voice_channels, &self.people, self.view_feed());
        let Some(c) = list.iter().find(|c| c.name == name) else {
            return;
        };
        let on = Self::on_action(cx);
        let mut items = Vec::new();
        let mut admin = false;
        for r in channel_menu(c, self.am_admin(), list.len()) {
            let icon = match r.action {
                CallAction::LeaveVoice => "phone-off",
                CallAction::CopyLink(_) => "link",
                CallAction::RenameVoice(_) => "pencil",
                CallAction::DeleteVoice(_) => "trash-2",
                _ => "volume-2",
            };
            // the admin's rows come after a line
            if !admin && matches!(r.action, CallAction::RenameVoice(_) | CallAction::DeleteVoice(_)) {
                admin = true;
                items.push(MenuItem::separator());
            }
            let (on, action) = (on.clone(), r.action);
            let item = MenuItem::new(r.label, move |w, cx| on(action.clone(), w, cx)).icon(icon);
            items.push(if r.danger { item.danger() } else { item });
        }
        self.open_menu(format!("{name} voice channel"), at, items, window, cx);
    }

    /// Admins: Delete asks first (as today), since it takes everyone in it out of voice.
    pub(super) fn ask_delete_voice(&mut self, name: String, cx: &mut Context<Self>) {
        let text = format!("Delete the voice channel {name}?");
        let then = move |s: &mut Self, _: &mut Context<Self>| {
            if let Some(c) = CallAction::DeleteVoice(name).command() {
                s.send_command(c);
            }
        };
        self.ask(text, "Delete", then, cx);
    }

    /// Today's `#call-more`: what the bar has no room for. (Next has no Clip that.)
    pub(in crate::views) fn more_menu(
        &mut self,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        let click = MenuItem::new("Click for everyone", move |w, cx| {
            this.update(cx, |s, cx| s.ask_click(w, cx)).ok();
        });
        let items = vec![click.icon("timer").desc("A shared metronome for the call.")];
        self.open_menu("More call controls", at, items, window, cx);
    }

    /// The Click button's prompt: tempo (20-300) and beats a bar (1-12), then everyone hears the click.
    pub(super) fn ask_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (t1, t2) = (
            cx.new(|cx| TextInput::new("Tempo in beats per minute", "120", cx)),
            cx.new(|cx| TextInput::new("Beats in a bar", "4", cx)),
        );
        t1.update(cx, |t, cx| t.set_text("120", cx));
        t2.update(cx, |t, cx| t.set_text("4", cx));
        self.voice_ui.click_fields = Some((t1.clone(), t2));
        self.voice_ui.click_error = None;
        self.open_modal(
            "Click for everyone",
            move |s, _, cx| {
                let Some((t, b)) = s.voice_ui.click_fields.clone() else {
                    return div().into_any_element();
                };
                let go = cx.listener(|s, _, w, cx| s.start_click(w, cx));
                let mut col = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child("Tempo (beats a minute)")
                    .child(t)
                    .child("Beats in a bar")
                    .child(b);
                if let Some(e) = s.voice_ui.click_error {
                    col = col.child(
                        div()
                            .id("click-error")
                            .role(Role::Status)
                            .text_color(rgb(pal().error))
                            .aria_label(e)
                            .child(e),
                    );
                }
                col.child(
                    div()
                        .flex()
                        .justify_end()
                        .child(crate::widgets::button::button("click-start", "Start").on_click(go)),
                )
                .into_any_element()
            },
            window,
            cx,
        );
        window.focus(&t1.focus_handle(cx), cx);
    }

    pub(super) fn start_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((t, b)) = self.voice_ui.click_fields.clone() else {
            return;
        };
        match parse_click(t.read(cx).text(), b.read(cx).text()) {
            Ok((bpm, beats)) => {
                self.voice_ui.click_fields = None;
                self.send_command(Command::Jam(JamCmd::Click {
                    bpm: Some(bpm),
                    beats: Some(beats),
                }));
                self.close_modal(window, cx);
            }
            Err(why) => {
                self.voice_ui.click_error = Some(why);
                self.announcer.say(why);
                cx.notify();
            }
        }
    }

    /// Admins: a name for a new voice channel (the room checks it and says why when it refuses).
    pub(super) fn ask_voice_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let add = Rc::new(move |name: &str, w: &mut Window, cx: &mut App| {
            let name = name.to_string();
            this.update(cx, |s, cx| {
                if !name.trim().is_empty() {
                    s.voice_action(&CallAction::AddVoice(name), Point::default(), w, cx);
                    s.close_modal(w, cx);
                }
            })
            .ok();
        });
        let submit = add.clone();
        let field = cx.new(|cx| {
            TextInput::new("Voice channel name", "letters, numbers, - or _", cx)
                .on_submit(move |n, w, cx| submit(n, w, cx))
        });
        self.voice_ui.voice_name = Some(field.clone());
        self.open_modal(
            "Add a voice channel",
            move |s, _, cx| {
                let Some(field) = s.voice_ui.voice_name.clone() else {
                    return div().into_any_element();
                };
                s.modal_typed = !field.read(cx).text().is_empty();
                let f2 = field.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(field)
                    .child(div().flex().justify_end().gap_2().child(
                        crate::widgets::button::button("add-voice", "Add").on_click({
                            let add = add.clone();
                            move |_, w, cx| {
                                let name = f2.read(cx).text().to_string();
                                add(&name, w, cx);
                            }
                        }),
                    ))
                    .into_any_element()
            },
            window,
            cx,
        );
        // after the modal opens, or it takes the focus back to the field when it closes
        window.focus(&field.focus_handle(cx), cx);
    }

    /// What decides whether our own Mute, Deafen or leave blips now: the Sounds switch, and never into a jam take.
    pub(in crate::views) fn blip_rules(&self, in_voice: bool, cx: &gpui::App) -> BlipRules {
        BlipRules {
            off: !self.notify_ui.core.switch(pf_core::notify::Switch::MuteSound),
            in_voice,
            taking: self.jam.read(cx).taking(),
            deafened: false, // `dock_cue` takes it from after the click
        }
    }

    /// A new roster's knock or door, before it replaces ours (`set_people`), so none waits for a frame.
    pub(in crate::views) fn voice_roster(&mut self, was: &PeopleVm, next: &PeopleVm) {
        let deafened = my_mic(was, &self.voice_ui.feed).is_some_and(|m| m.1);
        let knocks = self.notify_ui.core.switch(pf_core::notify::Switch::JoinSound);
        self.voice_ui.cue(roster_cues(was, next, deafened).filter(|_| knocks));
        if let Some(out) = &self.voice_ui.cue_out
            && crate::views::in_voice(was)
            && !crate::views::in_voice(next)
        {
            out.stop_kind(pf_engine::Kind::Board); // Leave stops soundboard sounds
        }
    }

    /// The Store's call state into the feed: our Mute and Deafen as pressed, and Mute friends' instruments.
    pub(in crate::views) fn sync_feed(&mut self) {
        let asked = (!self.call_apart()).then(|| self.room.call.voice.clone());
        self.voice_ui.feed.asked = asked;
        let call = &self.room.call;
        if let Some(out) = &self.voice_ui.cue_out {
            if call.deafened && self.voice_ui.feed.mic.is_none_or(|m| !m.1) {
                out.stop_kind(pf_engine::Kind::Board); // Deafen stops soundboard sounds and holds the rest
            }
            out.deafen(call.deafened);
        }
        self.voice_ui.feed.mic = Some((call.muted, call.deafened));
        self.voice_ui.feed.instruments_off = call.instruments_off;
    }

    /// The sidebar's voice channels and who is in each, and in the chat view our dock (Mute, Deafen, Leave), as today
    /// keeps them by your name there.
    pub(in crate::views) fn render_voice_list(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let on = Self::on_action(cx);
        let list = crate::views::call_model::voice_list(&self.room.voice_channels, &self.people, self.view_feed());
        let can_add = can_add_voice(self.am_admin(), list.len());
        let renaming = (list.iter()).find_map(|c| Some((c.name.clone(), self.renaming(true, &c.name)?.element())));
        voice_list(&list, can_add, self.call_shown(), &on, renaming, &self.live_rows())
    }

    /// The quick popover and the ring dialog: of the window, whichever layout draws the list.
    pub(in crate::views) fn voice_pops(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let on = Self::on_action(cx);
        let feed = self.view_feed();
        let open = self.voice_ui.ears_open.clone();
        // a friend who left voice takes their popover with them
        let vm = open
            .as_ref()
            .and_then(|(id, _)| ears_vm(&self.people, feed, id, now_ms()));
        let pop = self.ears_pop(cx);
        if vm.is_none() && self.voice_ui.ears_open.take().is_some() {
            pop.update(cx, |p, cx| p.closing(cx));
        }
        pop.update(cx, |p, cx| {
            p.vm = vm;
            // kept while it fades out
            if let Some((_, at)) = open {
                p.at = at;
            }
            p.on = Some(on.clone());
            cx.notify();
        });
        let ring = (self.voice_ui.ringing.as_ref()).and_then(|r| ring_vm(r, &self.people, self.view_feed(), now_ms()));
        if ring.is_none() {
            self.voice_ui.ringing = None;
        }
        div().child(pop).child(self.ring_pop(ring, on, cx))
    }

    /// The middle column is the call, with its dock.
    pub(in crate::views) fn call_shown(&self) -> bool {
        let picked = if self.phone.narrow {
            self.phone.tab == crate::views::phone::Tab::Voice
        } else {
            !(self.voice_ui.show_chat || self.pane == crate::views::Pane::Jam && self.jam_window.is_none())
        };
        picked && call_screen(&self.people, &self.voice_ui.feed).is_some()
    }

    /// The call view, while we are in voice and haven't picked a text channel.
    pub(in crate::views) fn render_call(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::Div> {
        // the phone's tabs choose: the call is the Voice tab's
        let hidden = if self.phone.narrow {
            !self.call_shown()
        } else {
            self.voice_ui.show_chat
        };
        if hidden {
            return None;
        }
        let mut s = call_screen(&self.people, &self.voice_ui.feed)?;
        // a song's jam voice goes by the song's name
        s.channel = self.voice_name(&s.channel);
        let me = s.tiles.iter().find(|t| t.you).map(|t| t.id.clone());
        let extras = self.call_extras(me, window, cx);
        let mut left = self.voice_ui.left.borrow_mut();
        Some(call_area(
            &s,
            extras,
            &self.voice_ui.measured,
            &mut left,
            &Self::on_action(cx),
        ))
    }
}

/// The Click prompt's two fields as a tempo and a meter, or what is wrong with them.
pub(super) fn parse_click(bpm: &str, beats: &str) -> Result<(f64, u32), &'static str> {
    let bpm = bpm.trim().parse::<f64>().ok().filter(|b| (20.0..=300.0).contains(b));
    let beats = beats.trim().parse::<u32>().ok().filter(|b| (1..=12).contains(b));
    match (bpm, beats) {
        (Some(b), Some(m)) => Ok((b, m)),
        (None, _) => Err("Tempo is 20 to 300 beats a minute."),
        _ => Err("Beats in a bar is 1 to 12."),
    }
}

#[cfg(test)]
#[path = "other_device_tests.rs"]
mod other_device_tests;
