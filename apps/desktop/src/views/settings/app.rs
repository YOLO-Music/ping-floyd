//! Settings for this app: appearance, and how it behaves on this computer.
use super::*;

impl Shell {
    #[allow(clippy::too_many_lines)] // one card each: theme, accent, zoom, jam height
    pub(super) fn appearance(
        &self,
        this: &WeakEntity<Self>,
        hex: &Entity<TextInput>,
        cx: &gpui::App,
    ) -> gpui::AnyElement {
        let p = pal();
        let mut gallery = div().flex().flex_wrap().gap_2();
        for (i, t) in Theme::ALL.into_iter().enumerate() {
            let on = self.prefs.theme() == t;
            let mini = Palette::of(t.resolve(true));
            gallery = gallery.child(
                div()
                    .id(("theme", i))
                    .role(Role::RadioButton)
                    .aria_label(t.label())
                    .aria_selected(on)
                    .focusable()
                    .tab_stop(true)
                    .w(gpui::rems(120. / 16.))
                    .p_1()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .bg(rgb(if on { p.accent } else { p.row }))
                    .text_color(rgb(if on { p.on_accent } else { p.text }))
                    .on_click(click(this, move |s, cx| {
                        s.set_prefs(|p| p.theme = t.key().into(), cx);
                    }))
                    // a mini preview: the theme's background, a panel and its button
                    .child(
                        div()
                            .h(gpui::rems(48. / 16.))
                            .flex()
                            .bg(rgb(mini.bg))
                            .child(div().w(gpui::rems(30. / 16.)).h_full().bg(rgb(mini.panel)))
                            .child(
                                div()
                                    .m_2()
                                    .w(gpui::rems(40. / 16.))
                                    .h(gpui::rems(10. / 16.))
                                    .bg(rgb(mini.accent)),
                            ),
                    )
                    .child(t.label()),
            );
        }
        let mut swatches = div().flex().flex_wrap().gap_2();
        for (i, (name, rgbv)) in ACCENTS.into_iter().enumerate() {
            let on = self.prefs.accent_rgb() == Some(rgbv);
            swatches = swatches.child(
                div()
                    .id(("accent", i))
                    .role(Role::RadioButton)
                    .aria_label(name)
                    .aria_selected(on)
                    .focusable()
                    .tab_stop(true)
                    .size(gpui::rems(28. / 16.))
                    .rounded_full()
                    .border_2()
                    .border_color(rgb(if on { p.text } else { p.panel }))
                    .bg(rgb(rgbv))
                    .on_click(click(this, move |s, cx| {
                        s.set_prefs(|p| p.accent = Some(format!("#{rgbv:06x}")), cx);
                    })),
            );
        }
        let mut zooms = div().flex().flex_wrap().gap_1();
        for (i, z) in ZOOMS.into_iter().enumerate() {
            zooms = zooms.child(choice(
                ("zoom", i),
                format!("{z}%"),
                self.prefs.zoom_pct() == z,
                click(this, move |s, cx| s.set_prefs(|p| p.zoom = z, cx)),
            ));
        }
        let mut heights = div().flex().flex_wrap().gap_1();
        let height = self.jam.read(cx).default_size();
        for (i, z) in [TrackSize::S, TrackSize::M, TrackSize::L, TrackSize::Xl]
            .into_iter()
            .enumerate()
        {
            heights = heights.child(choice(
                ("jam-height", i),
                format!("{z:?}").to_uppercase(),
                height == z,
                click(this, move |s, cx| {
                    s.jam.update(cx, |j, _| j.set_default_size(z));
                    cx.notify();
                }),
            ));
        }
        let custom = quiet("accent-custom", "Use this colour").on_click(click(this, |s, cx| {
            let typed = s.settings_ui.as_ref().map(|u| u.hex.read(cx).text().trim().to_string());
            if typed.as_deref().and_then(palette::parse_hex).is_some() {
                s.notice = None;
                s.set_prefs(|p| p.accent = typed.map(|t| t.to_lowercase()), cx);
            } else {
                s.notice = Some("Type a colour like #1d8cf8.".into());
                cx.notify();
            }
        }));
        let default = quiet("accent-default", "Theme default").on_click(click(this, |s, cx| {
            s.set_prefs(|p| p.accent = None, cx);
        }));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(card("Theme").child(gallery))
            .child(
                card("Accent colour")
                    .child(swatches)
                    .child(hex.clone())
                    .child(div().flex().gap_2().child(custom).child(default)),
            )
            .child(card("Zoom").child(zooms).child("Ctrl or ⌘ with =, - or 0 also zooms."))
            .child(
                card("Jam room track height")
                    .child(heights)
                    .child("For songs you haven't sized on this device."),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_lines)] // one card a group: the window, voice and audio, updates
    pub(super) fn app_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        let pr = &self.prefs;
        let mut c = card("The window")
            .child(switch(
                "close-quits",
                "Close button quits the app",
                "Off: the window's X hides Ping Floyd to the tray and your call keeps going.",
                pr.close_quits,
                click(this, |s, cx| s.set_prefs(|p| p.close_quits = !p.close_quits, cx)),
            ))
            .child(switch(
                "start-with-computer",
                "Start with the computer",
                "Launches hidden in the tray when you sign in.",
                pr.start_with_computer,
                click(this, Self::toggle_start_with_computer),
            ))
            .child(switch(
                "jam-own-window",
                "Open songs in their own window",
                "Off: the jam room opens inside this window.",
                pr.jam_own_window,
                click(this, |s, cx| s.set_prefs(|p| p.jam_own_window = !p.jam_own_window, cx)),
            ));
        if cfg!(target_os = "macos") {
            c = c
                .child(switch(
                    "menu-bar",
                    "Show in menu bar",
                    "The menu bar icon with the unread count.",
                    pr.show_menu_bar,
                    click(this, Self::toggle_menu_bar),
                ))
                .child(switch(
                    "dock-icon",
                    "Show Dock icon",
                    "Off: Ping Floyd lives in the menu bar.",
                    pr.show_dock_icon,
                    click(this, Self::toggle_dock_icon),
                ));
            if !pr.show_dock_icon {
                // macOS may still show the app among the Dock's suggested and recent apps (#628)
                c = c.child(
                    quiet("dock-settings", "Desktop & Dock settings").on_click(click(this, |_, cx| {
                        crate::platform::open_url(crate::platform::DOCK_SETTINGS_URL, cx);
                    })),
                );
            }
        }
        let call = &self.room.call;
        let off = call.instruments_off;
        let mut quality = div().flex().flex_wrap().gap_1();
        for (i, (label, q)) in [
            ("Max", pf_core::AudioQuality::Max),
            ("High", pf_core::AudioQuality::High),
            ("Data saver", pf_core::AudioQuality::DataSaver),
        ]
        .into_iter()
        .enumerate()
        {
            quality = quality.child(choice(
                ("quality", i),
                label,
                call.quality == q,
                click(this, move |s, cx| {
                    s.send_command(Command::SetAudioQuality(q));
                    s.set_prefs(|p| p.audio_quality = q, cx);
                }),
            ));
        }
        let max_all = call.max_all;
        let mut buffer = div().flex().flex_wrap().gap_1();
        for (i, (label, b)) in [
            ("Lowest latency", pf_core::VoiceBuffer::Lowest),
            ("Smoothest", pf_core::VoiceBuffer::Smoothest),
        ]
        .into_iter()
        .enumerate()
        {
            buffer = buffer.child(choice(
                ("voice-buffer", i),
                label,
                call.buffer == b,
                click(this, move |s, cx| {
                    s.send_command(Command::SetVoiceBuffer(b));
                    s.set_prefs(|p| p.voice_buffer = b, cx);
                }),
            ));
        }
        let mut voice = card("Voice and audio")
            .child(titled(
                "quality-help",
                "Audio quality",
                "What you send friends. Max by default; High or Data saver for a weak or mobile upload.",
            ))
            .child(quality);
        if let Some(hint) = self.loss_hint() {
            voice = voice.child(hint);
        }
        voice = voice
            .child(titled(
                "output-help",
                "Output",
                "Where you hear friends, and your own Hear and Solo.",
            ))
            .child(self.output_setting())
            // in a row, so it's as wide as its words
            .child(div().flex().child(quiet("open-mixer", "Open the mixer").on_click(click(this, Self::show_mixer))))
            .child(switch(
                "max-all",
                "Max everything",
                "Speech at the music rate too (510 kbps on Max).",
                max_all,
                click(this, move |s, cx| {
                    s.send_command(Command::SetMaxEverything(!max_all));
                    s.set_prefs(|p| p.max_all = !max_all, cx);
                }),
            ))
            .child(titled(
                "buffer-help",
                "Voice buffer",
                "How long friends' audio waits to smooth out a bumpy line. Lowest latency holds nothing extra: best with an interface and wired headphones. Smoothest holds at least 60 ms, so a busy line crackles less but you hear friends later.",
            ))
            .child(buffer)
            .child(switch(
                "instruments-off",
                "Mute friends' instruments",
                "You stop hearing the instrument tracks; their voices stay.",
                off,
                click(this, move |s, _| s.send_command(Command::SetInstrumentsOff(!off))),
            ))
            .child(switch(
                "overlay",
                "In-game overlay",
                "Over your game while in voice: who is talking, Mute and Deafen.",
                pr.overlay,
                click(this, |s, cx| s.set_prefs(|p| p.overlay = !p.overlay, cx)),
            ));
        if pr.overlay {
            let here = crate::ingame::Corner::from_key(&pr.overlay_corner);
            let mut corners = div().flex().flex_wrap().gap_1();
            for (i, c) in crate::ingame::Corner::ALL.into_iter().enumerate() {
                corners = corners.child(choice(
                    ("overlay-corner", i),
                    c.label(),
                    here == c,
                    click(this, move |s, cx| {
                        s.set_prefs(|p| p.overlay_corner = c.key().into(), cx);
                    }),
                ));
            }
            voice = voice.child("Overlay corner").child(corners);
        }
        let t = this.clone();
        let updates = card("Updates").child(self.version_text()).child(
            update_box(&self.update, move |_, cx| {
                t.update(cx, Self::press_update).ok();
            })
            .items_start(),
        );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(c)
            .child(voice)
            .child(updates)
            .into_any_element()
    }

    /// The mixer's own output button and list; [`Self::render_settings`] fills it.
    pub(super) fn output_setting(&self) -> impl IntoElement + use<> {
        let picker = self.settings_ui.as_ref().map(|u| u.output.clone());
        div().w(gpui::rems(240. / 16.)).children(picker)
    }

    /// Opens the mixer, or raises it when it's open (the Mixer button by your name closes it instead).
    pub(super) fn show_mixer(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.mixer_window
            && h.update(cx, |_, window, _| window.activate_window()).is_ok()
        {
            return;
        }
        self.mixer_window = None;
        self.toggle_mixer(cx);
    }
}
