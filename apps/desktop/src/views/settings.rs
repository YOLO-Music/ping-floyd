//! User settings and Room settings: one window filling the app, a grouped section list with a search, one section at a time
//! (today's settings-nav.ts). A setting is a row; on/off is a switch, a few choices are segments.
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, div, px, rgb,
};
use pf_core::Command;
use pf_core::jam::vm::TrackSize;
use pf_proto::{AdminReq, DriveReq, EmojiReq, Invites, MagicChange, MagicOp};

use super::{Shell, pal, quiet};
use crate::palette::{self, ACCENTS, Palette, Theme};
use crate::prefs::{Prefs, ZOOMS};
use crate::settings_nav::{self, Group, Section};
use crate::update::update_box;
use crate::widgets::button::pick;
use crate::widgets::meter::usage;
use crate::widgets::picker::Picker;
use crate::widgets::segmented::segment as choice;
pub(super) use crate::widgets::switch::{info, switch, titled};
use crate::widgets::{TextInput, list_picking};

// the room's custom magic words: (key the room keeps, label)
const MAGIC_STYLES: [(&str, &str); 8] = [
    ("rain", "Rain"),
    ("float", "Float"),
    ("burst", "Burst"),
    ("sweep", "Sweep"),
    ("shake", "Shake"),
    ("flash", "Flash"),
    ("stamp", "Stamp"),
    ("walk", "Walk"),
];
const MAGIC_SOUNDS: [(&str, &str); 5] = [
    ("", "None"),
    ("whoosh", "Whoosh"),
    ("pop", "Pop"),
    ("chime", "Chime"),
    ("drumroll", "Drum roll"),
];

/// The settings window's state.
pub struct SettingsUi {
    section: Section,
    room_name: Entity<TextInput>,
    emoji_name: Entity<TextInput>,
    /// The chosen picture (a PNG data URL) and its file's name.
    emoji_pic: Option<(String, String)>,
    pub(super) sticker: super::stickers::Form,
    magic_word: Entity<TextInput>,
    magic_emoji: Entity<TextInput>,
    magic_style: usize,
    magic_sound: usize,
    /// The custom word being edited (its old name: Save sends `was`).
    magic_was: Option<String>,
    search: Entity<TextInput>,
    hit: Option<usize>,
    hex: Entity<TextInput>,
    focused: bool,
    /// The Output setting's button and list, the mixer's own.
    output: Entity<Picker>,
}

impl SettingsUi {
    /// Focus goes to the search field when the page opens, so Tab and Escape start inside it.
    pub(super) fn take_focus(&mut self, window: &mut Window, cx: &mut App) -> bool {
        let first = !self.focused;
        if first {
            self.focused = true;
            window.focus(&gpui::Focusable::focus_handle(&self.search, cx), cx);
        }
        first
    }

    pub fn new(section: Section, cx: &mut Context<Shell>) -> Self {
        Self {
            section,
            room_name: cx.new(|cx| TextInput::new("Room name", "up to 40 characters", cx)),
            emoji_name: cx.new(|cx| TextInput::new("Emoji name", "name (letters, numbers, _)", cx)),
            emoji_pic: None,
            sticker: super::stickers::Form::new(cx),
            magic_word: cx.new(|cx| TextInput::new("Magic word", "e.g. purple monkey", cx)),
            magic_emoji: cx.new(|cx| TextInput::new("Emoji", "one to three, with spaces", cx)),
            magic_style: 0,
            magic_sound: 0,
            magic_was: None,
            search: cx.new(|cx| TextInput::new("Search settings", "Search settings", cx)),
            hit: None,
            hex: cx.new(|cx| TextInput::new("Custom accent colour", "#rrggbb", cx)),
            focused: false,
            output: {
                let (to, from) = (cx.weak_entity(), cx.weak_entity());
                crate::mixer::output_picker(
                    std::rc::Rc::new(move |c, cx: &mut gpui::App| {
                        to.update(cx, |s, _| s.mixer.commands.send(c).ok()).ok();
                    }),
                    move |cx| from.upgrade().map(|s| s.read(cx).mixer.vm.borrow().clone()),
                    cx,
                )
            },
        }
    }
}

pub(super) type Handler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A click that runs `f` on the shell.
pub(super) fn click(
    this: &WeakEntity<Shell>,
    f: impl Fn(&mut Shell, &mut Context<Shell>) + Clone + 'static,
) -> Handler {
    let this = this.clone();
    Box::new(move |_, _, cx| {
        let f = f.clone();
        this.update(cx, |s, cx| f(s, cx)).ok();
    })
}

pub(super) fn card(title: &str) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .bg(rgb(pal().panel))
        .rounded(gpui::rems(8. / 16.))
        .child(
            div()
                .text_size(gpui::rems(11. / 16.))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(rgb(pal().muted))
                .child(title.to_uppercase()),
        )
}

impl Shell {
    /// Today's packet-loss hint: a friend keeps losing over 5% of our audio, so it suggests the next lower Audio
    /// quality (it never switches by itself). Shown in settings and on the mixer's To call strip.
    pub(crate) fn loss_hint(&self) -> Option<String> {
        let losing = self.voice_ui.feed.links.values().any(|l| l.losing);
        pf_core::loss_hint(self.room.call.quality, losing)
    }

    pub(super) fn set_prefs(&mut self, f: impl FnOnce(&mut Prefs), cx: &mut Context<Self>) {
        f(&mut self.prefs);
        palette::apply(self.prefs.theme(), self.prefs.accent_rgb(), self.os_dark);
        cx.refresh_windows(); // the mixer's and the song's own windows follow the theme live
        if let Err(e) = crate::prefs::save(&self.settings, &self.prefs) {
            self.not_saved("your settings", &e);
        }
        cx.notify();
    }

    /// Ctrl or ⌘ with =, - (a step) or 0 (100%).
    pub(super) fn zoom(&mut self, to: Option<bool>, cx: &mut Context<Self>) {
        let z = to.map_or(100, |up| self.prefs.zoom_step(up));
        self.set_prefs(|p| p.zoom = z, cx);
    }

    pub(super) fn close_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_ui = None;
        self.notice = None;
        self.info = None;
        cx.notify();
    }

    fn admin(&self, r: AdminReq) {
        self.send_command(Command::Admin(r));
    }

    #[allow(clippy::too_many_lines)] // one flat element tree
    pub(super) fn render_settings(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if let Some(picker) = self.settings_ui.as_ref().map(|u| u.output.clone()) {
            let content = crate::mixer::output_content(&self.mixer.vm.borrow());
            picker.update(cx, |p, _| p.set(content));
        }
        let this = cx.weak_entity();
        let p = pal();
        let admin = self.am_admin() && self.entered;
        let Some(ui) = &self.settings_ui else {
            return div().into_any_element();
        };
        let (section, query) = (ui.section, ui.search.read(cx).text().to_string());
        let hits = settings_nav::search(&query, admin);
        let hit_labels: Vec<SharedString> = hits
            .iter()
            .map(|e| format!("{}: {}", e.section.label(), e.control).into())
            .collect();
        let hit_sel = ui.hit;
        let search = ui.search.clone();
        let hex = ui.hex.clone();

        let mut nav = div()
            .id("settings-nav")
            .w(gpui::rems(260. / 16.))
            .flex_none()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .bg(rgb(p.panel))
            .child(search);
        if !query.trim().is_empty() {
            if hits.is_empty() {
                nav = nav.child(div().id("no-hits").role(Role::Status).child("Nothing found."));
            } else {
                let sections: Vec<Section> = hits.iter().map(|e| e.section).collect();
                let (t1, t2) = (this.clone(), this.clone());
                nav = nav.child(list_picking(
                    "settings-hits",
                    "Search results",
                    &hit_labels,
                    hit_sel,
                    move |i, _, cx| {
                        t1.update(cx, |s, cx| {
                            if let Some(u) = &mut s.settings_ui {
                                u.hit = Some(i);
                            }
                            cx.notify();
                        })
                        .ok();
                    },
                    Some(move |i: usize, _: &mut Window, cx: &mut App| {
                        let to = sections[i];
                        t2.update(cx, |s, cx| {
                            s.enter_section(to, cx);
                            if let Some(u) = &mut s.settings_ui {
                                u.hit = None;
                                u.search.update(cx, |t, cx| t.set_text("", cx));
                            }
                            cx.notify();
                        })
                        .ok();
                    }),
                ));
            }
        }
        for (group, sections) in settings_nav::sections(admin) {
            let title = if group == settings_nav::Group::Room {
                (self.current.as_deref()).map_or_else(|| group.label().into(), |a| self.saved.title(a))
            } else {
                group.label().into()
            };
            nav = nav.child(div().mt_2().text_size(gpui::rems(12. / 16.)).child(title));
            for s in sections {
                let on = s == section;
                nav = nav.child(
                    pick(("section", s as usize), s.label(), on)
                        .text_left()
                        .when(!on, |d| d.bg(rgb(p.panel)))
                        .aria_selected(on)
                        .on_click(click(&this, move |sh, cx| {
                            sh.enter_section(s, cx);
                            cx.notify();
                        })),
                );
            }
        }
        nav = nav
            .child(div().flex_1())
            .child(
                quiet("whats-new-open", "What's new")
                    .text_left()
                    .on_click(click(&this, |s, cx| {
                        crate::platform::open_url("https://github.com/YOLO-Music/ping-floyd/releases/latest", cx);
                        if s.whats_new.take().is_some() {
                            s.updater.mark_seen(&s.settings);
                        }
                        cx.notify();
                    })),
            )
            .child(div().id("version").child(self.version_text()));

        let body = match section {
            Section::Account => card("Account").child(self.account_section(&this)).into_any_element(),
            Section::Appearance => self.appearance(&this, &hex, cx),
            Section::Room => self.look_section(&this),
            Section::Emoji => self.emoji_section(&this, cx),
            Section::Magic => self.magic_section(&this),
            Section::Storage => self.storage_section(&this),
            Section::Notifications => card("Notifications").child(self.notify_section(cx)).into_any_element(),
            Section::App => self.app_section(&this),
            Section::Channels => self.channels_section(&this),
            Section::People => self.people_section(&this),
            Section::Access => self.access_section(&this),
            Section::Danger => self.danger_section(&this),
        };
        let mut col = div()
            .w_full()
            .max_w(gpui::rems(640. / 16.))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .debug_selector(|| "settings-title".into())
                    .text_size(gpui::rems(20. / 16.))
                    .child(section.label()),
            )
            .children((section.group() == Group::Room).then(|| self.space.clone()))
            .child(body);
        if let Some(n) = &self.info {
            col = col.child(div().id("settings-info").role(Role::Status).child(n.clone()));
        }
        if let Some(n) = &self.notice {
            col = col.child(crate::widgets::notice::line("settings-status", n.clone()));
        }
        let main = div()
            .id("settings-main")
            .flex_1()
            .min_w(px(0.))
            .overflow_y_scroll()
            .flex()
            .justify_center()
            .items_start() // stretched, the page was as tall as the window and its end was out of reach
            .p_4()
            .child(col);
        let close = crate::widgets::button::icon_btn("close-settings", "x", "Close settings", None)
            .absolute()
            .top_3()
            .right_4()
            .on_click(click(&this, Self::close_settings));
        div()
            .id("settings")
            // a dialog to assistive tools: what is under it takes no input (#1374)
            .role(Role::Dialog)
            .aria_label("Settings")
            .absolute()
            .occlude()
            // under the title bar: the Mac's traffic lights sit on it, not on the search field
            .top(px(crate::widgets::title_bar::HEIGHT))
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .bg(rgb(p.bg))
            .on_key_down({
                let t = this.clone();
                move |e, _, cx| {
                    if e.keystroke.key == "escape" {
                        t.update(cx, |s, cx| {
                            // Escape clears the search, then closes
                            let typed = s
                                .settings_ui
                                .as_ref()
                                .is_some_and(|u| !u.search.read(cx).text().is_empty());
                            if typed {
                                if let Some(u) = &s.settings_ui {
                                    u.search.update(cx, |t, cx| t.set_text("", cx));
                                }
                                cx.notify();
                            } else {
                                s.close_settings(cx);
                            }
                        })
                        .ok();
                    }
                }
            })
            .child(crate::widgets::scroll("settings-nav-bar", nav))
            .child(crate::widgets::scroll("settings-bar", main))
            .child(close)
            .into_any_element()
    }

    #[allow(clippy::too_many_lines)] // one card each: theme, accent, zoom, jam height
    fn appearance(&self, this: &WeakEntity<Self>, hex: &Entity<TextInput>, cx: &gpui::App) -> gpui::AnyElement {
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
    fn app_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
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
    fn output_setting(&self) -> impl IntoElement + use<> {
        let picker = self.settings_ui.as_ref().map(|u| u.output.clone());
        div().w(gpui::rems(240. / 16.)).children(picker)
    }

    /// Opens the mixer, or raises it when it's open (the Mixer button by your name closes it instead).
    fn show_mixer(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.mixer_window
            && h.update(cx, |_, window, _| window.activate_window()).is_ok()
        {
            return;
        }
        self.mixer_window = None;
        self.toggle_mixer(cx);
    }

    fn channels_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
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

    fn people_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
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
                                    format!("Kick {k_name}? They can rejoin with the password."),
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
                                    format!(
                                        "Ban {b_name}? Nobody on their internet connection can join until you let everyone banned back in."
                                    ),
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

    fn access_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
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

    /// Shows a section; Magic words are the room's to give admins, so asking for them happens here.
    pub(super) fn enter_section(&mut self, to: Section, cx: &mut Context<Self>) {
        if let Some(u) = &mut self.settings_ui {
            u.section = to;
        }
        if to == Section::Room
            && let Some(u) = &self.settings_ui
        {
            let name = self.room.name.clone().unwrap_or_default();
            u.room_name.update(cx, |t, cx| t.set_text(&name, cx));
        }
        if to == Section::Account {
            self.account_opened();
        }
        // the meters as they are now (a Link being waited on is left alone)
        if to == Section::Storage && !self.room.drive.linking {
            self.send_command(Command::Drive(DriveReq::Status));
        }
        if to == Section::Magic && self.room.magic.is_none() && self.am_admin() {
            self.admin(AdminReq::Magic(MagicChange {
                op: MagicOp::Get,
                id: None,
                word: None,
                on: None,
                was: None,
                style: None,
                emoji: None,
                sound: None,
            }));
        }
        cx.notify();
    }

    /// Room settings › Name and picture: the display name (#621) and the room's picture (#622). The address stays.
    fn look_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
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
        let now = self.room.pic.as_deref().and_then(super::people::pic_image);
        let has = now.is_some();
        let mut picture = card("Room picture")
            .children(now.map(|i| gpui::img(i).size(gpui::rems(64. / 16.)).rounded(gpui::rems(1.))))
            .child(muted(
                "Shown in the rail and by the room's name. A PNG, JPEG or GIF, cut to a square and made small.".into(),
            ))
            .child(quiet("room-pic-pick", "Choose picture…").on_click(click(this, |_, cx| Self::pick_room_pic(cx))));
        if has {
            picture = picture.child(quiet("room-pic-remove", "Remove picture").on_click(click(this, |s, _| {
                s.admin(AdminReq::RoomPic { pic: None });
            })));
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(name)
            .child(picture)
            .into_any_element()
    }

    fn pick_room_pic(cx: &mut Context<Self>) {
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
    fn emoji_section(&self, this: &WeakEntity<Self>, cx: &mut Context<Self>) -> gpui::AnyElement {
        let p = pal();
        let rich = self.compose.rich.clone();
        let list = self.chat.emoji.clone();
        let mut have = card(&format!("This room's emoji ({} of 50)", list.len()));
        if list.is_empty() {
            have = have.child(div().text_color(rgb(p.muted)).child("No room emoji yet."));
        }
        for (i, e) in list.iter().enumerate() {
            let name = e.name.clone();
            let pic = super::rich::emoji_picture(&rich, &format!(":{name}:"), &list, 24., cx);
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
            .child(quiet("emoji-add", "Add emoji").on_click(click(this, |s, cx| {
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

    fn pick_room_emoji(cx: &mut Context<Self>) {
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
    fn storage_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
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
    fn magic_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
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

    fn danger_section(&self, this: &WeakEntity<Self>) -> gpui::AnyElement {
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

#[cfg(test)]
mod scroll_tests {
    use gpui::{ScrollDelta, ScrollEvent, TestAppContext, point, px};

    use super::super::harness::shell;
    use crate::settings_nav::Section;

    #[gpui::test]
    fn a_settings_page_taller_than_the_window_scrolls(cx: &mut TestAppContext) {
        let h = shell("settings-scroll", false, cx);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                s.entered = true;
                s.open_settings(Section::App, cx);
            })
            .unwrap();
        let mut window = gpui::VisualTestContext::from_window(h.window.into(), cx);
        window.simulate_resize(gpui::size(px(1000.), px(400.)));
        window.run_until_parked();
        let before = window.debug_bounds("settings-title").unwrap();
        window.simulate_event(ScrollEvent {
            position: point(px(600.), px(200.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-150.))),
            ..Default::default()
        });
        window.run_until_parked();
        let after = window.debug_bounds("settings-title").unwrap();
        assert!(after.origin.y < before.origin.y, "{before:?} {after:?}");
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod escape_tests {
    use super::*;

    #[gpui::test]
    fn escape_closes_the_settings_page(cx: &mut gpui::TestAppContext) {
        let h = crate::views::harness::shell("settings-escape", false, cx);
        h.window
            .update(cx, |s, _, cx| s.open_settings(Section::Appearance, cx))
            .unwrap();
        cx.run_until_parked();
        cx.dispatch_keystroke(h.window.into(), gpui::Keystroke::parse("escape").unwrap());
        cx.run_until_parked();
        assert!(h.window.update(cx, |s, _, _| s.settings_ui.is_none()).unwrap());
    }
}
