//! Settings for this app: appearance, and how it behaves on this computer.
use super::*;
use crate::widgets::a11y::focus_ring;
use crate::widgets::segmented::seg_track;
use gpui::StyledImage as _;
use std::fmt::Write as _;

impl Shell {
    #[allow(clippy::too_many_lines)] // one card: theme, accent, zoom
    pub(super) fn appearance(&self, this: &WeakEntity<Self>, hex: &Entity<TextInput>) -> gpui::AnyElement {
        let p = pal();
        // today's gallery order (me.ts)
        let themes = [
            Theme::Dark,
            Theme::Slate,
            Theme::Blurple,
            Theme::Midnight,
            Theme::Aubergine,
            Theme::Light,
            Theme::Contrast,
            Theme::System,
        ];
        // today's `repeat(auto-fill, minmax(124px, 1fr))`: the cards grow, and the margin (not a row gap) spaces the rows
        let mut gallery = div().flex().flex_wrap().gap_x(t::S_3).mb(-t::S_3); // the cards' margin is the gap
        let themes_len = themes.len();
        for (i, theme) in themes.into_iter().enumerate() {
            let on = self.prefs.theme() == theme;
            let (side, chat) = (Palette::of(theme).side(), Palette::of(theme));
            let mut ring = t::elev_1();
            if on {
                ring = vec![spread(2., p.accent)];
            }
            let mini = if theme == Theme::System {
                system_mini().into_any_element()
            } else {
                theme_mini(&side, &chat).into_any_element()
            };
            let card = focus_ring(div().id(("theme", i)))
                .role(Role::RadioButton)
                .aria_label(theme.label())
                .aria_selected(on)
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .flex_1()
                .min_w(t::u(124.))
                .mb(t::S_3)
                .p(t::u(6.))
                .flex()
                .flex_col()
                .gap(t::u(6.))
                .rounded(t::R_MD)
                .bg(rgb(p.panel))
                .shadow(ring)
                .text_size(t::FS_SM)
                .text_color(rgb(if on { p.text } else { p.text_2 }))
                .hover_ease(move |s| {
                    let s = s.text_color(rgb(p.text));
                    if on {
                        s
                    } else {
                        let line = gpui::BoxShadow {
                            color: rgba(p.line_2).into(),
                            ..spread(1., 0)
                        };
                        s.shadow(std::iter::once(line).chain(t::elev_1()).collect())
                    }
                })
                .on_click(click(this, move |s, cx| {
                    s.set_prefs(|p| p.theme = theme.key().into(), cx);
                }))
                .child(mini)
                .child(theme.label());
            gallery = gallery.child(if on {
                card.font_weight(gpui::FontWeight::SEMIBOLD)
            } else {
                card
            });
        }
        // empty places, so a part-filled last row keeps the columns' width
        gallery = gallery.children((1..themes_len).map(|_| div().flex_1().min_w(t::u(124.)).px(t::u(6.))));
        // the theme's own accent first, then the presets
        let own = Palette::of(self.prefs.theme().resolve(true)).accent;
        let picked = self.prefs.accent_rgb();
        let swatch = |id: gpui::ElementId, name: &'static str, on: bool, fill: u32| {
            let s = focus_ring(div().id(id).rounded_full())
                .role(Role::RadioButton)
                .aria_label(name)
                .aria_selected(on)
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .size(t::u(28.))
                .rounded_full()
                .bg(rgb(fill))
                // outside the dot: an inset ring is lost on a coloured (or the rainbow) fill
                .focus_visible(move |s| s.shadow(vec![spread(4., p.focus), spread(2., p.panel)]));
            // today's `--hi-line` ring, 2 px off it
            if on {
                s.shadow(vec![spread(4., p.hi_line), spread(2., p.panel)])
            } else {
                s
            }
        };
        let mut swatches = div().flex().flex_wrap().gap(t::S_2).child(
            swatch("accent-default".into(), "Theme default", picked.is_none(), own)
                .on_click(click(this, |s, cx| s.set_prefs(|p| p.accent = None, cx))),
        );
        for (i, (name, rgbv)) in ACCENTS.into_iter().enumerate() {
            swatches = swatches.child(
                swatch(("accent", i).into(), name, picked == Some(rgbv), rgbv).on_click(click(this, move |s, cx| {
                    s.set_prefs(|p| p.accent = Some(format!("#{rgbv:06x}")), cx);
                })),
            );
        }
        // today's `.accent-custom`: any colour, a rainbow until one is picked
        let own_pick = picked.filter(|c| ACCENTS.iter().all(|(_, a)| a != c));
        let fill = own_pick.unwrap_or(p.panel);
        let any =
            swatch("accent-any".into(), "Custom colour", own_pick.is_some(), fill).on_click(click(this, |s, cx| {
                if let Some(u) = &mut s.settings_ui {
                    u.custom = !u.custom;
                }
                cx.notify();
            }));
        swatches = swatches.child(if own_pick.is_some() {
            any
        } else {
            any.child(svg_img(rainbow()).size(t::u(28.)))
        });
        let custom_out = own_pick.is_some() || self.settings_ui.as_ref().is_some_and(|u| u.custom);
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
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                // today's rows meet: the card's 8 px gap is the heading's alone
                card("Appearance").child(div().flex().flex_col()
                    .child(super::spot("Theme", div().flex().flex_col().gap(t::u(6.)).py(t::S_2)
                        .child({
                        let words = named_info(
                            "Theme",
                            "Applies at once, on every device you sign in on",
                            "theme-info",
                            "Follow system switches between Dark and Light with your computer.",
                        );
                        crate::widgets::found::also(|| Theme::ALL.map(Theme::label).join(" "));
                        words
                    })
                        .child(gallery)
                    ))
                    .child(super::spot("Accent colour", div().flex().flex_col().gap(t::u(6.)).py(t::S_2)
                        .child(named_info(
                        "Accent colour",
                        "Buttons, links and focus rings",
                        "accent-info",
                        "A colour too light or too dark for the theme is adjusted, so text on it and links stay readable.",
                    ))
                        .child(swatches)
                    .children(custom_out.then(|| {
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                                .child(div().w(t::u(200.)).child(hex.clone()))
                                .child(custom)
                    }))
                    ))
                    .child(super::spot("Zoom", row("Zoom", "Also Ctrl/⌘ + = − 0", div().children(self.pick_of(Pick::Zoom))))),
                ),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_lines)] // one card a group: the window, updates
    pub(super) fn app_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        let pr = &self.prefs;
        let mut c = vec![
            super::spot(
                "Close button quits the app",
                switch_as(
                    Look::Set,
                    "close-quits",
                    "Close button quits the app",
                    "Off: the window's X hides Ping Floyd to the tray and your call keeps going.",
                    pr.close_quits,
                    click(this, |s, cx| s.set_prefs(|p| p.close_quits = !p.close_quits, cx)),
                ),
            )
            .into_any_element(),
            super::spot(
                "Start with the computer",
                switch_as(
                    Look::Set,
                    "start-with-computer",
                    "Start with the computer",
                    "Launches hidden in the tray when you sign in.",
                    pr.start_with_computer,
                    click(this, Self::toggle_start_with_computer),
                ),
            )
            .into_any_element(),
            switch_as(
                Look::Set,
                "jam-own-window",
                "Open songs in their own window",
                "Off: the jam room opens inside this window.",
                pr.jam_own_window,
                click(this, |s, cx| s.set_prefs(|p| p.jam_own_window = !p.jam_own_window, cx)),
            )
            .into_any_element(),
        ];
        if cfg!(target_os = "macos") {
            c.push(
                super::spot(
                    "Show in menu bar",
                    switch_as(
                        Look::Set,
                        "menu-bar",
                        "Show in menu bar",
                        "Ping Floyd's icon at the top of the screen, with Open, Mute and Quit",
                        pr.show_menu_bar,
                        click(this, Self::toggle_menu_bar),
                    ),
                )
                .into_any_element(),
            );
            c.push(
                super::spot(
                    "Show Dock icon",
                    switch_as(
                        Look::Set,
                        "dock-icon",
                        "Show Dock icon",
                        "Off: only in the menu bar (needs Show in menu bar on)",
                        pr.show_dock_icon,
                        click(this, Self::toggle_dock_icon),
                    ),
                )
                .into_any_element(),
            );
            if !pr.show_dock_icon {
                // macOS may still show the app among the Dock's suggested and recent apps (#628)
                c.push(
                    quiet("dock-settings", "Desktop & Dock settings")
                        .on_click(click(this, |_, cx| {
                            crate::platform::open_url(crate::platform::DOCK_SETTINGS_URL, cx);
                        }))
                        .into_any_element(),
                );
            }
        }
        let t = this.clone();
        let updates = update_box(&self.update, move |_, cx| {
            t.update(cx, Self::press_update).ok();
        });
        let to = this.clone();
        let whats_new = quiet("us-whats-new", "What's new").on_click(move |_, w, cx| {
            to.update(cx, |s, cx| {
                s.leave_settings(w, cx);
                s.open_whats_new(w, cx);
            })
            .ok();
        });
        // today's first row: the version, Check for updates, What's new
        let version = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .py(t::S_2)
            .child(
                // today's "Ping Floyd" and its small `.version`
                div()
                    .flex_1()
                    .flex()
                    .items_baseline()
                    .gap(t::S_1)
                    .child("Ping Floyd")
                    .child(div().text_size(t::FS_XS).text_color(rgb(pal().muted)).child(format!(
                        "v{}",
                        self.updater.version().as_deref().unwrap_or(env!("CARGO_PKG_VERSION"))
                    ))),
            )
            .child(updates)
            .child(whats_new);
        c.insert(0, super::spot("Version", version).into_any_element());
        card("App").child(ruled(c)).into_any_element()
    }

    /// Voice and audio: the mixer, what you send, where you hear it, and the overlay.
    #[allow(clippy::too_many_lines)] // one card, row by row
    pub(super) fn voice_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        let pr = &self.prefs;
        let call = &self.room.call;
        let off = call.instruments_off;
        let max_all = call.max_all;
        let mut buffer = seg_track();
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
        let mut rows = vec![
            row(
                "Mixer",
                "Your inputs, what friends hear from you, where you hear them, and friends' instruments",
                quiet("open-mixer", "Open the mixer").on_click(click_in(this, |s, w, cx| {
                    s.leave_settings(w, cx);
                    s.show_mixer(cx);
                })),
            )
            .into_any_element(),
            div()
                .child(super::spot("Audio quality", beside_us_picker(
                    plain(
                        "Audio quality",
                        "What you send friends. Max by default; High or Data saver for a weak or mobile upload",
                    ),
                    div().flex().flex_col().children(self.pick_of(Pick::Quality)),
                )))
                .children(self.loss_hint())
                .into_any_element(),
            beside_us_picker(
                plain("Output", "Where you hear friends, and your own Hear and Solo"),
                self.output_setting(),
            )
            .into_any_element(),
            switch_as(
                Look::Stop,
                "max-all",
                "Max everything",
                "Speech at the music rate too (510 kbps on Max). Off by default: speech already sounds like the original",
                max_all,
                click(this, move |s, cx| {
                    s.send_command(Command::SetMaxEverything(!max_all));
                    s.set_prefs(|p| p.max_all = !max_all, cx);
                }),
            )
            .into_any_element(),
            beside(
                named_info(
                    "Voice buffer",
                    "How long friends' audio waits to smooth out a bumpy line",
                    "buffer-help",
                    "Lowest latency holds nothing extra: best with an interface and wired headphones. Smoothest holds at least 60 ms, so a busy line crackles less but you hear friends later.",
                ),
                buffer,
            )
            .into_any_element(),
            switch_as(
                Look::Set,
                "instruments-off",
                "Mute friends' instruments",
                "You stop hearing the instrument tracks; their voices stay.",
                off,
                click(this, move |s, _| s.send_command(Command::SetInstrumentsOff(!off))),
            )
            .into_any_element(),
            super::spot("In-game overlay", switch(
                "overlay",
                "In-game overlay",
                "Who's talking, on top of your game while you're in voice",
                pr.overlay,
                click(this, |s, cx| s.set_prefs(|p| p.overlay = !p.overlay, cx)),
            ))
            .into_any_element(),
        ];
        if pr.overlay {
            let here = crate::ingame::Corner::from_key(&pr.overlay_corner);
            let mut corners = seg_track();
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
            rows.push(beside(named("Overlay corner", ""), corners).into_any_element());
        }
        card("Voice and audio").child(ruled(rows)).into_any_element()
    }

    pub(super) fn jam_section(&self, this: &WeakEntity<Self>, cx: &gpui::App) -> gpui::AnyElement {
        let mut heights = seg_track();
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
        card("Jam room")
            .child(beside(
                named("Default track height", "For songs you haven't sized on this device"),
                heights,
            ))
            .into_any_element()
    }

    /// Today's Profile: the dialogs and the name box are elsewhere; a button closes the page and opens one.
    pub(super) fn profile_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        let c = card("Profile");
        if !self.entered {
            return c.child("Join a room to change these.").into_any_element();
        }
        c.child(ruled([
            super::spot(
                "Edit profile",
                row(
                    "Profile",
                    "Your picture, name color and font, about me, chat font",
                    quiet("us-profile", "Edit profile").on_click(click_in(this, |s, w, cx| {
                        s.leave_settings(w, cx);
                        s.open_profile(w, cx);
                    })),
                ),
            )
            .into_any_element(),
            super::spot(
                "Name",
                row(
                    "Name",
                    "What friends see in this room",
                    quiet("us-rename", "Change")
                        .debug_selector(|| "us-rename".into())
                        .aria_label("Change your name")
                        .on_click(click_in(this, |s, w, cx| {
                            s.leave_settings(w, cx);
                            s.start_rename(w, cx);
                        })),
                ),
            )
            .into_any_element(),
            super::spot(
                "Status",
                // today's #us-status takes half the row
                div()
                    .flex()
                    .items_center()
                    .gap_x(t::S_3)
                    .py(t::S_2)
                    .child(
                        plain(
                            "Status",
                            "Online, Idle, Do Not Disturb or Invisible, and a custom status",
                        )
                        .min_w(px(0.)),
                    )
                    .child(
                        quiet("us-status", "Set status")
                            .flex_1()
                            .flex_basis(px(0.))
                            .py(t::u(6.))
                            .px(t::S_2)
                            .justify_center()
                            .on_click(click_in(this, |s, w, cx| {
                                s.leave_settings(w, cx);
                                s.status_menu_at_me(w, cx);
                            })),
                    ),
            )
            .into_any_element(),
            super::spot(
                "Show the DAW you're in",
                switch_as(
                    Look::Stop,
                    "us-activity",
                    "Show the DAW you're in",
                    "\"In Reaper\" under your name, checked once a minute",
                    self.people_ui.me.me.status.show_daw,
                    click(this, Self::toggle_daw),
                ),
            )
            .into_any_element(),
        ]))
        .into_any_element()
    }

    /// Today's Account section: where you stand, and the dialog behind a button.
    pub(super) fn account_row(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
        let (help, go) = match &self.acct.vm.signed_in {
            Some(s) => (format!("Signed in as {}: your settings sync", s.user), "Manage"),
            None => ("Optional: keeps your settings on every device".into(), "Sign in"),
        };
        let account = card("Account").child(row(
            "Settings on every device",
            &help,
            quiet("us-sync", go).on_click(click_in(this, Self::account_dialog)),
        ));
        // not while the account dialog is over it: the name box is drawn once
        let access = (self.modal.is_none())
            .then(|| self.server_access(this))
            .flatten()
            .map(|list| card("Server access").child(list));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(account)
            .children(access)
            .into_any_element()
    }

    pub(super) fn keys_section(this: &WeakEntity<Self>) -> gpui::AnyElement {
        card("Keybinds")
            .child(row(
                "Keyboard shortcuts",
                "Hotkeys, push-to-talk and a MIDI pedal; also Ctrl/⌘ + /",
                quiet("keys-open", "Open")
                    .debug_selector(|| "keys-open".into())
                    .aria_label("Open keyboard shortcuts")
                    .on_click(click_in(this, |s, w, cx| {
                        s.leave_settings(w, cx);
                        s.open_shortcuts(w, cx);
                    })),
            ))
            .into_any_element()
    }

    /// The mixer's own output button and list; [`Self::render_settings`] fills it.
    pub(super) fn output_setting(&self) -> impl IntoElement + use<> {
        let picker = self.settings_ui.as_ref().map(|u| u.output.clone());
        div().flex().flex_col().children(picker)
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

/// A spread ring of `color`, `by` CSS px out.
fn spread(by: f32, color: u32) -> gpui::BoxShadow {
    gpui::BoxShadow {
        color: rgb(color).into(),
        offset: gpui::point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(by),
        inset: false,
    }
}

/// Today's `.theme-mini`: a small app drawn in that theme's tokens.
fn theme_mini(side: &Palette, chat: &Palette) -> gpui::Div {
    let bar = |w: f32, c: u32| div().h(t::u(4.)).w(gpui::relative(w)).rounded_full().bg(rgb(c));
    div()
        .h(t::u(60.))
        .flex()
        .rounded(t::R_SM)
        .shadow(vec![gpui::BoxShadow {
            color: rgba(0x8080_8040).into(),
            ..spread(1., 0)
        }])
        .child(
            div()
                .w(gpui::relative(0.34))
                .h_full()
                .px(t::u(6.))
                .py(t::S_2)
                .flex()
                .flex_col()
                .gap(t::u(5.))
                .rounded_l(t::R_SM)
                .bg(rgb(side.panel))
                .child(bar(0.7, side.text))
                .child(bar(1., side.muted))
                .child(bar(1., side.muted)),
        )
        .child(
            div()
                .flex_1()
                .h_full()
                .p(t::S_2)
                .flex()
                .flex_col()
                .justify_between()
                .rounded_r(t::R_SM)
                .bg(rgb(chat.bg))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(t::u(6.))
                        .child(div().size(t::u(14.)).flex_none().rounded_full().bg(rgb(chat.accent)))
                        // today's bubble: a line round it, and the text colour showing round its left end (an inset shadow)
                        .child(
                            div()
                                .flex_1()
                                .h(t::u(10.))
                                .rounded(t::R_XS)
                                .bg(rgb(chat.text))
                                .pl(t::u(4.))
                                .child(
                                    div()
                                        .size_full()
                                        .rounded(t::R_XS)
                                        .bg(rgb(chat.input))
                                        .border_1()
                                        .border_color(rgba(chat.line)),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .child(div().w(t::u(26.)).h(t::u(10.)).rounded(t::R_XS).bg(rgb(chat.accent))),
                ),
        )
}

/// An SVG drawn as a picture: what GPUI's boxes can't (a slant, a sweep of colour).
fn svg_img(svg: String) -> gpui::Img {
    gpui::img(std::sync::Arc::new(gpui::Image::from_bytes(
        gpui::ImageFormat::SVG,
        svg.into_bytes(),
    )))
}

/// Today's custom swatch: a conic sweep of six colours, drawn as wedges.
#[allow(clippy::many_single_char_names)] // colour channels and two points
fn rainbow() -> String {
    const STOPS: [u32; 7] = [
        0xf4_3f5e, 0xf5_9e0b, 0x22_c55e, 0x14_b8a6, 0x1d_8cf8, 0xa8_55f7, 0xf4_3f5e,
    ];
    const WEDGES: u8 = 72;
    let mut svg =
        String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="84" height="84" viewBox="-14 -14 28 28">"#);
    svg.push_str(r#"<clipPath id="c"><circle r="14"/></clipPath><g clip-path="url(#c)">"#);
    let point = |i: f32| {
        let a = (i / f32::from(WEDGES) * 360.).to_radians();
        format!("{:.3},{:.3}", 20. * a.sin(), -20. * a.cos())
    };
    for i in 0..WEDGES {
        let per = WEDGES / 6;
        let (at, along) = (usize::from(i / per), f32::from(i % per) / f32::from(per));
        let from: gpui::Hsla = rgb(STOPS[at]).into();
        let c = gpui::Rgba::from(crate::widgets::motion::mix(from, rgb(STOPS[at + 1]).into(), along));
        let hex = [c.r, c.g, c.b].map(|v| (v * 255.) as u8);
        // the next wedge's start, a hair over, so no seam shows
        let (a, b) = (point(f32::from(i)), point(f32::from(i) + 1.1));
        let [r, g, bl] = hex;
        _ = write!(svg, r##"<path d="M0,0L{a}L{b}Z" fill="#{r:02x}{g:02x}{bl:02x}"/>"##);
    }
    svg.push_str("</g></svg>");
    svg
}

/// Follow system's card: Dark's mini with Light's over its lower right, cut on the slant.
fn system_mini() -> gpui::Div {
    let mini = |p: &Palette, side: &Palette| {
        let rect = |x: f32, y: f32, w: f32, h: f32, r: f32, c: u32| {
            format!(r##"<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{r}" fill="#{c:06x}"/>"##)
        };
        [
            rect(0., 0., 120., 60., 0., p.bg),
            rect(0., 0., 40.8, 60., 0., side.panel),
            rect(6., 8., 20., 4., 2., side.text),
            rect(6., 17., 28.8, 4., 2., side.muted),
            rect(6., 26., 28.8, 4., 2., side.muted),
            rect(48.8, 8., 14., 14., 7., p.accent),
            rect(68.8, 10., 43.2, 10., 4., p.text),
            rect(72.8, 10., 39.2, 10., 4., p.input),
            rect(86., 42., 26., 10., 4., p.accent),
        ]
        .concat()
    };
    let (dark, light) = (Palette::of(Theme::Dark), Palette::of(Theme::Light));
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="360" height="180" viewBox="0 0 120 60"><clipPath id="o"><rect width="120" height="60" rx="6"/></clipPath><clipPath id="s"><path d="M120,0V60H0Z"/></clipPath><g clip-path="url(#o)">{}<g clip-path="url(#s)">{}</g></g></svg>"#,
        mini(&dark, &dark),
        mini(&light, &light),
    );
    // the height on the picture itself: left to its box it kept the SVG's 2:1 and grew past a wide card
    div()
        .h(t::u(60.))
        .child(svg_img(svg).w_full().h_full().object_fit(gpui::ObjectFit::Fill))
}
