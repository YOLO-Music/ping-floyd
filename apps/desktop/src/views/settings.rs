//! User settings and Room settings: one window filling the app, a grouped section list with a search, one section at a time
//! (today's settings-nav.ts). A setting is a row; on/off is a switch, a few choices are segments.
mod access;
mod app;
mod land;
mod magic;
mod pick;
mod room;
use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, div, prelude::FluentBuilder as _, px, rgb,
    rgba,
};
pub(in crate::views) use land::spot;
use land::{Land, spot_all};
use pf_core::Command;
use pf_core::jam::vm::TrackSize;
use pf_proto::{AdminReq, DriveReq, EmojiReq, Invites, MagicChange, MagicOp};
pub(in crate::views) use pick::Pick;
pub(in crate::views) use room::{add_row, picture_button, set_hint};

use super::{Shell, pal, quiet};
use crate::palette::{self, ACCENTS, Palette, Theme};
use crate::prefs::{Prefs, ZOOMS};
use crate::settings_nav::{self, Section};
use crate::update::update_box;
use crate::widgets::button::{link, nav_item};
use crate::widgets::meter::usage;
use crate::widgets::motion::{Enter, Motion as _, T_3};
use crate::widgets::picker::Picker;
use crate::widgets::segmented::segment as choice;
pub(super) use crate::widgets::switch::{Look, info, switch, switch_as};
use crate::widgets::tokens as t;
use crate::widgets::{TextInput, list_picking_with};

pub(super) use magic::MagicEditor;

/// The settings window's state.
#[derive(Clone)]
#[allow(clippy::struct_excessive_bools)] // view flags, each its own
pub struct SettingsUi {
    section: Section,
    room_name: Entity<TextInput>,
    emoji_name: Entity<TextInput>,
    /// The chosen picture (a PNG data URL) and its file's name.
    emoji_pic: Option<(String, String)>,
    pub(super) sticker: super::stickers::Form,
    search: Entity<TextInput>,
    hit: Option<usize>,
    hex: Entity<TextInput>,
    /// The rainbow swatch was pressed: the hex field is out.
    custom: bool,
    focused: bool,
    /// The Output setting's button and list, the mixer's own.
    output: Entity<Picker>,
    /// The other settings' pickers, by [`Pick`].
    pub(in crate::views) picks: [Entity<Picker>; Pick::ALL.len()],
    /// The page itself, focused as it opens.
    page: gpui::FocusHandle,
    /// How far the page has scrolled, for the header's hairline.
    page_scroll: gpui::ScrollHandle,
    /// Below 900 px of design width (today's one column): the section's page, not the list.
    paged: bool,
    narrow: bool,
    /// The list and page changed places: focus goes where today sends it.
    refocus: bool,
    /// The page's Back, and the shown section's item in the list.
    back: gpui::FocusHandle,
    item: gpui::FocusHandle,
    /// Search hits taken, so each lands anew.
    lands: usize,
    nav_scroll: gpui::ScrollHandle,
}

impl SettingsUi {
    /// Focus goes to the page when it opens (today doesn't focus the search box), so Tab and Escape start inside it;
    /// in the one-column window to the list's item, or the page's Back. True only as it opens.
    pub(super) fn take_focus(&mut self, window: &mut Window, cx: &mut App) -> bool {
        self.narrow = f32::from(window.viewport_size().width) < 900. * f32::from(window.rem_size()) / 16.;
        let first = !self.focused;
        self.focused = true;
        if std::mem::take(&mut self.refocus) && self.narrow || first {
            let to = match (self.narrow, self.paged) {
                (false, _) => &self.page,
                (true, true) => &self.back,
                (true, false) => &self.item,
            };
            window.focus(to, cx);
        }
        first
    }

    /// Starts at the list, not the section's page (one column only).
    pub(super) fn list(&mut self) {
        self.paged = false;
    }

    pub fn new(section: Section, cx: &mut Context<Shell>) -> Self {
        Self {
            section,
            page: cx.focus_handle(),
            page_scroll: gpui::ScrollHandle::new(),
            paged: true,
            narrow: false,
            refocus: false,
            back: cx.focus_handle().tab_stop(true),
            item: cx.focus_handle().tab_stop(true),
            lands: 0,
            nav_scroll: gpui::ScrollHandle::new(),
            room_name: cx.new(|cx| TextInput::new("Room name", "up to 40 characters", cx)),
            emoji_name: cx.new(|cx| TextInput::new("New emoji name", "name", cx)),
            emoji_pic: None,
            sticker: super::stickers::Form::new(cx),
            search: cx.new(|cx| TextInput::new("Search settings", "Search", cx)),
            hit: None,
            hex: cx.new(|cx| TextInput::new("Custom accent colour", "#rrggbb", cx)),
            custom: false,
            focused: false,
            picks: Pick::ALL.map(|which| which.picker(cx)),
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

/// [`click`] for what needs the window too.
pub(super) fn click_in(
    this: &WeakEntity<Shell>,
    f: impl Fn(&mut Shell, &mut Window, &mut Context<Shell>) + Clone + 'static,
) -> Handler {
    let this = this.clone();
    Box::new(move |_, w, cx| {
        let f = f.clone();
        this.update(cx, |s, cx| f(s, w, cx)).ok();
    })
}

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

/// Today's caps label over a group (`h3`).
pub(super) fn heading(title: &str) -> gpui::Div {
    div()
        .text_size(t::FS_XS)
        .line_height(gpui::relative(t::LH_TIGHT))
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(rgb(pal().muted))
        .child(crate::widgets::lettering::spaced(title.to_uppercase(), t::LS_CAPS))
}

/// Today's `.set-section`: a card with its heading (4 px above and below it: today's `.set-2p` heading padding).
pub(super) fn card(title: &str) -> gpui::Div {
    card_bare().child(heading(title).py(t::S_1))
}

/// [`card`] in a dialog, where today's heading has no padding.
pub(super) fn dialog_card(title: &str) -> gpui::Div {
    card_bare().child(heading(title))
}

/// [`card`] whose heading shares its line with something else.
pub(super) fn card_bare() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .pt(t::S_3)
        .px(t::S_4)
        .pb(t::S_4)
        .bg(rgb(pal().panel))
        .rounded(t::R_MD)
        .shadow(t::elev_1())
}

/// Today's `.ui-row-label` over its line of help (`help` may be empty).
pub(super) fn named(label: &str, help: &str) -> gpui::Div {
    titled_row(label, help, None, gpui::FontWeight::SEMIBOLD)
}

/// [`named`] with today's info button after the name.
pub(super) fn named_info(label: &str, help: &str, id: &'static str, more: &'static str) -> gpui::Div {
    let info = crate::widgets::switch::info(id, more).into_any_element();
    titled_row(label, help, Some(info), gpui::FontWeight::SEMIBOLD)
}

/// Today's `.us-row` words: 15 px, not bold, over 12 px help in the second text colour.
pub(super) fn plain(label: &str, help: &str) -> gpui::Div {
    titled_row(label, help, None, gpui::FontWeight::NORMAL)
}

fn titled_row(label: &str, help: &str, info: Option<gpui::AnyElement>, weight: gpui::FontWeight) -> gpui::Div {
    crate::widgets::found::note(label, help);
    // `.us-row` inherits the body's size; `.ui-row` is smaller and tighter
    let us = weight == gpui::FontWeight::NORMAL;
    let (size, lh) = if us { (t::FS_BASE, 1.4) } else { (t::FS_MD, t::LH_TIGHT) };
    let quiet = if us { pal().text_2 } else { pal().muted };
    div()
        .child(
            div()
                .flex()
                .items_center()
                .gap(if us { t::S_2 } else { t::S_1 })
                .text_size(size)
                .font_weight(weight)
                .line_height(gpui::relative(lh))
                .child(label.to_string())
                .children(info),
        )
        .children((!help.is_empty()).then(|| {
            div()
                .when(!us, |d| d.mt(t::u(2.)))
                .text_size(t::FS_SM)
                .line_height(gpui::relative(lh))
                .text_color(rgb(quiet))
                .child(help.to_string())
        }))
}

/// Today's `.ui-row`: the name and help on the left, the control on the right, under it when both don't fit.
pub(super) fn row(label: &str, help: &str, control: impl IntoElement) -> gpui::Div {
    // today's `.us-row`: its name is not bold
    beside(plain(label, help), control)
}

/// A row's words on the left, its control on the right (under them when both don't fit).
pub(super) fn beside(words: gpui::Div, control: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(t::S_3)
        .gap_y(t::u(6.))
        .py(t::S_2)
        .child(words.flex_grow(1.).flex_basis(t::u(100.)))
        .child(div().flex().ml_auto().max_w_full().child(control))
}

/// [`beside`] for a picker that takes the room (today's `.ui-row-ctl:has(> .ui-picker)`): Audio quality, Output.
pub(super) fn beside_picker(words: gpui::Div, picker: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(t::S_3)
        .gap_y(t::u(6.))
        .py(t::S_2)
        .child(words.flex_grow(1.).flex_basis(t::u(100.)).min_w(px(0.)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_grow(1.)
                .flex_basis(t::u(160.))
                .min_w(px(0.))
                .child(picker),
        )
}

/// [`beside`] for User settings' own pickers (`#user-settings .us-row button.ui-picker`): 55% of the row at most.
pub(super) fn beside_us_picker(words: gpui::Div, picker: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_x(t::S_3)
        .py(t::S_2)
        .child(words.flex_1().min_w(px(0.)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(gpui::relative(0.55))
                .child(picker),
        )
}

/// Today's `.us-row + .us-row`: rows stacked with a hairline between them.
pub(super) fn ruled(rows: impl IntoIterator<Item = gpui::AnyElement>) -> gpui::Div {
    let line = rgba(pal().line);
    div()
        .flex()
        .flex_col()
        .children(rows.into_iter().enumerate().map(move |(i, row)| {
            let d = div().child(row);
            if i == 0 { d } else { d.border_t_1().border_color(line) }
        }))
}

/// Today's `.set-list li`: the name, then its buttons, on a row that lights under the pointer.
pub(super) fn set_row(name: impl IntoElement) -> gpui::Div {
    let band = rgba(pal().line);
    div()
        .flex()
        .items_center()
        .gap(t::u(6.))
        .min_h(t::u(36.))
        .mx(t::u(-8.))
        .px(t::S_2)
        .rounded(t::R_XS)
        .hover(move |s| s.bg(band))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .items_center()
                .gap(t::S_2)
                .child(name),
        )
}

/// Today's `.set-list button`: a smaller one.
pub(super) fn compact<E: Styled>(e: E) -> E {
    e.py(t::S_1).px(t::u(10.)).text_size(t::FS_MD)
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

    /// The page just closed, still fading out.
    pub(super) fn render_left_settings(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let Some(ui) = self.left_settings.get(cx).map(|(u, _)| u.clone()) else {
            self.left_settings.clear();
            return None;
        };
        self.settings_ui = Some(ui);
        let page = self.render_settings(true, cx);
        self.settings_ui = None;
        Some(page)
    }

    pub(super) fn close_settings(&mut self, cx: &mut Context<Self>) {
        if let Some(ui) = self.settings_ui.take() {
            self.left_settings.dismiss(ui, cx);
        }
        self.drop_news();
        self.info = None;
        if cx.has_global::<Land>() {
            cx.remove_global::<Land>();
        }
        cx.notify();
    }

    /// Closes settings for something that opens over the room: focus goes back first, so what opens next keeps the
    /// keyboard and returns it there.
    pub(super) fn leave_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_settings(cx);
        if let Some(back) = self.settings_back.take() {
            window.focus(&back, cx);
        }
    }

    pub(super) fn admin(&self, r: AdminReq) {
        self.send_command(Command::Admin(r));
    }

    fn section_body(
        &mut self,
        section: Section,
        this: &WeakEntity<Self>,
        hex: &Entity<TextInput>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let body = match section {
            Section::Profile => self.profile_section(this),
            Section::Account => self.account_row(this),
            Section::Notifications => card("Notifications")
                .child(self.notify_section(false, cx))
                .into_any_element(),
            Section::Sounds => card("Sounds").child(self.notify_section(true, cx)).into_any_element(),
            Section::Keybinds => Shell::keys_section(this),
            Section::Voice => self.voice_section(this),
            Section::Jam => self.jam_section(this, cx),
            Section::Appearance => self.appearance(this, hex),
            Section::App => self.app_section(this),
            Section::Room => self.look_section(this),
            Section::Channels => self.channels_section(this),
            Section::VoiceChannels => self.voice_channels_section(this),
            Section::Emoji => self.emoji_section(this, cx),
            Section::Stickers => div().children(self.sticker_settings(this, cx)).into_any_element(),
            Section::Magic => self.magic_section(this),
            Section::Storage => self.storage_section(this),
            Section::People => self.people_section(this),
            Section::Who => self.who_section(this),
            Section::Password => self.password_section(this),
            Section::Bans => Shell::bans_section(this),
            Section::Danger => self.danger_section(this),
        };
        if section.whole_card() {
            spot_all(vec![section.label()], body).into_any_element()
        } else {
            body
        }
    }

    /// What `q` finds: every section is built and its rows read (nothing of it is drawn).
    fn search_hits(&mut self, q: &str, admin: bool, cx: &mut Context<Self>) -> Vec<settings_nav::Hit> {
        let Some(hex) = self.settings_ui.as_ref().map(|u| u.hex.clone()) else {
            return vec![];
        };
        if q.trim().is_empty() {
            return vec![];
        }
        let this = cx.weak_entity();
        let all: Vec<_> = settings_nav::sections(admin)
            .into_iter()
            .flat_map(|(_, sections)| sections)
            .map(|s| {
                let rows = crate::widgets::found::collect(|| drop(self.section_body(s, &this, &hex, cx)));
                (s, rows)
            })
            .collect();
        settings_nav::search(q, &all)
    }

    #[allow(clippy::too_many_lines)] // one flat element tree
    pub(super) fn render_settings(&mut self, closing: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        if let Some(picker) = self.settings_ui.as_ref().map(|u| u.output.clone()) {
            let mut content = crate::mixer::output_content(&self.mixer.vm.borrow());
            content.face.icon = Some("volume-2");
            picker.update(cx, |p, _| p.set(content));
        }
        self.set_picks(cx);
        let this = cx.weak_entity();
        let p = pal();
        let admin = self.am_admin() && self.entered;
        let query = (self.settings_ui.as_ref()).map_or_else(String::new, |u| u.search.read(cx).text().to_string());
        let hits = self.search_hits(&query, admin, cx);
        let Some(ui) = &self.settings_ui else {
            return div().into_any_element();
        };
        let section = ui.section;
        let hit_labels: Vec<SharedString> = hits.iter().map(|h| h.label.clone().into()).collect();
        let hit_sel = ui.hit;
        let search = ui.search.clone();
        let ui_page = ui.page.clone();
        let (narrow, paged) = (ui.narrow, ui.paged);
        // the list alone, or a section's page alone, in one column
        let list_only = narrow && !paged;
        let (back, item_focus) = (ui.back.clone(), ui.item.clone());
        let page_scroll = ui.page_scroll.clone();
        let nav_scroll = ui.nav_scroll.clone();
        // today's list makes way for a scrollbar that stays; (last frame's overflow: the opening redraws anyway)
        let nav_gutter = if nav_scroll.max_offset().y > px(0.) {
            crate::widgets::gutter(cx)
        } else {
            0.
        };
        let hex = ui.hex.clone();

        let mut nav = div()
            .id("settings-nav")
            .map(|d| if narrow { d.w_full() } else { d.w(t::u(220.)) })
            .flex_none()
            .flex()
            .flex_col()
            .child(div().mb(t::S_3).child(search));
        if !query.trim().is_empty() {
            // today's `.set-found`: said aloud, shown only when there is nothing
            let found = if hits.is_empty() {
                "No setting matches".to_owned()
            } else {
                format!("{} found", hits.len())
            };
            let shown = hits.is_empty().then(|| found.clone());
            nav = nav.child(
                div()
                    .id("set-found")
                    .role(Role::Status)
                    .aria_label(found)
                    .mx(t::S_2)
                    .text_color(rgb(p.text_2))
                    .children(shown),
            );
            if !hits.is_empty() {
                let to_of: Vec<_> = hits.iter().map(|h| (h.section, h.spot)).collect();
                // the section under a row's name (today's section hits have none)
                let under: Vec<_> = hits.iter().map(|h| h.row.then(|| h.section.label())).collect();
                let (t1, t2) = (this.clone(), this.clone());
                nav = nav.child(list_picking_with(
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
                        let (to, spot) = to_of[i];
                        t2.update(cx, |s, cx| {
                            s.enter_section(to, cx);
                            if let Some(spot) = spot {
                                s.land_on(spot, cx);
                            }
                            if let Some(u) = &mut s.settings_ui {
                                u.hit = None;
                                u.search.update(cx, |t, cx| t.set_text("", cx));
                            }
                            cx.notify();
                        })
                        .ok();
                    }),
                    // each hit's section under it
                    move |i, row| {
                        // today's `.set-items button`: 32 px, its words as the section list's
                        let row = (row.h_auto().min_h(t::u(32.)).px(t::S_2).rounded(t::R_SM))
                            .font_weight(t::MEDIUM)
                            .text_color(rgb(p.text_2));
                        let Some(of) = under[i] else { return row };
                        // two lines, the section under the row's name
                        row.flex_col()
                            .items_start()
                            .justify_center()
                            .py(t::S_1)
                            .line_height(gpui::relative(t::LH_TIGHT))
                            .child(
                                div()
                                    .text_size(t::FS_XS)
                                    .font_weight(gpui::FontWeight::NORMAL)
                                    .text_color(rgb(p.muted))
                                    .child(of),
                            )
                    },
                ));
            }
        }
        let listed = query.trim().is_empty().then(|| settings_nav::sections(admin));
        for (i, (group, sections)) in listed.into_iter().flatten().enumerate() {
            let title = if group == settings_nav::Group::Room {
                (self.current.as_deref()).map_or_else(|| group.label().into(), |a| self.saved.title(a))
            } else {
                group.label().into()
            };
            // the first one's 8 px are today's empty `.set-found`'s margin
            nav = nav.child(
                heading(&title)
                    .mt(if i > 0 { t::S_4 } else { t::S_2 })
                    .mx(t::S_2)
                    .mb(t::S_1),
            );
            for s in sections {
                let mut item = nav_item(("section", s as usize), s.label(), s == section && !list_only);
                // only the narrow list sends focus here; on a wide window a clicked item keeps the handle it was
                // clicked with, or the focus is lost and Tab goes dead
                if s == section && list_only {
                    item = item.track_focus(&item_focus);
                }
                // today's Danger zone: apart, in red
                let item = if s == Section::Danger {
                    // red until it's the shown one (today's `[aria-current]` wins)
                    item.mt(t::S_3)
                        .when(s != section || list_only, |d| d.text_color(rgb(p.error)))
                } else {
                    item
                };
                nav = nav.child(
                    item.debug_selector(move || format!("settings-item-{}", s as usize))
                        .on_click(click(&this, move |sh, cx| {
                            sh.enter_section(s, cx);
                            cx.notify();
                        })),
                );
            }
        }
        // today's .set-nav-foot
        nav = nav.child(
            div()
                .mt(t::S_4)
                .mx(t::S_2)
                .flex()
                .flex_wrap()
                .gap(t::u(3.))
                .text_size(t::FS_XS)
                .text_color(rgb(p.muted))
                .child(div().id("version").child(format!(
                    "Ping Floyd v{} ·",
                    self.updater.version().as_deref().unwrap_or(env!("CARGO_PKG_VERSION"))
                )))
                .child(
                    link("whats-new-open", "What's new")
                        .font_weight(gpui::FontWeight::NORMAL)
                        .on_click({
                            let this = this.clone();
                            move |_, w, cx| {
                                this.update(cx, |s, cx| {
                                    s.leave_settings(w, cx);
                                    s.open_whats_new(w, cx);
                                })
                                .ok();
                            }
                        }),
                )
                .children(crate::platform::notices_file().map(|file| {
                    link("licenses-open", "Licenses").on_click(move |_, _, cx| crate::platform::open_file(&file, cx))
                })),
        );

        let body = self.section_body(section, &this, &hex, cx);
        let close = crate::widgets::button::icon_btn("close-settings", "x", "Close settings", None)
            .mr(-t::S_2) // today's `.dialog-head` reaches 8 px past the cards
            .on_click(click(&this, Self::close_settings));
        let head = if section.admin_only() {
            "Room settings"
        } else {
            "User settings"
        };
        // today's sticky `.settings-head`: it stays, with a hairline once the page has scrolled under it
        let scrolled = page_scroll.offset().y < px(0.);
        // the one-column page's way back to the list
        let back = (narrow && paged).then(|| {
            crate::widgets::button::icon_btn("settings-back", "chevron-left", "Back to all settings", None)
                .debug_selector(|| "settings-back".into())
                .track_focus(&back)
                .ml(-t::S_2)
                .mr(t::S_2)
                .on_click(click(&this, |s, cx| {
                    if let Some(u) = &mut s.settings_ui {
                        u.paged = false;
                        u.refocus = true;
                    }
                    cx.notify();
                }))
        });
        let side_pad = if narrow { t::S_4 } else { t::S_6 };
        let head = div()
            .w_full()
            .flex()
            .flex_none()
            .px(side_pad)
            .pt(t::u(if narrow { 10. } else { 14. })) // today's 20 px less the header row's -6
            .pb(if section.admin_only() { t::u(36.) } else { t::S_4 }) // Room settings: today's empty status line
            .child(
                div()
                    .w_full()
                    // today's 740 px is the two panes'; one column takes the width
                    .when(!narrow, |d| d.max_w(t::u(740.)))
                    .flex()
                    .items_center()
                    .children(back)
                    .child(
                        div()
                            .flex_1()
                            .debug_selector(|| "settings-title".into())
                            .text_size(t::FS_XL)
                            .line_height(gpui::relative(t::LH_TIGHT))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(crate::widgets::lettering::spaced(head, -0.01)),
                    )
                    .child(close),
            );
        let head = head
            .border_b_1()
            .border_color(rgba(if scrolled { p.line_2 } else { 0 }));
        let mut col = div()
            .debug_selector(|| "settings-page".into())
            .w_full()
            .when(!narrow, |d| d.max_w(t::u(740.)))
            .flex()
            .flex_col()
            .gap(t::S_3)
            .pt(t::S_3) // today's first card's margin
            .children(section.admin_only().then(|| self.space.clone()))
            .child(body);
        if let Some(n) = &self.info {
            col = col.child(
                div()
                    .id("settings-info")
                    .role(Role::Status)
                    .aria_label(n.clone())
                    .child(n.clone()),
            );
        }
        // today's two panes: the list against the page, one to 2.4 (one column when the window is narrow)
        let side = div()
            .id("settings-side")
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .map(|d| {
                if narrow {
                    // today's list starts 12 px under the header
                    d.flex_1().min_h(px(0.)).px(t::S_4).pt(t::u(14.)).pb(t::S_4)
                } else {
                    // today's grid column: minmax(244px, 1fr) of 1 : 2.4, its padding inside it
                    d.flex_none()
                        .flex_basis(gpui::relative(1. / 3.4))
                        .min_w(t::u(244.))
                        .items_end()
                        .pt(t::S_6)
                        .pl(t::S_2)
                        .pr(t::S_2)
                        .pb(t::S_5)
                        .bg(rgb(p.panel))
                }
            })
            .child(nav.mr(px(nav_gutter)));
        let pane = div()
            .id("settings-main")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .items_start() // stretched, the page was as tall as the window and its end was out of reach
            .px(side_pad)
            .pb(if narrow { t::S_4 } else { t::S_5 })
            .child(col);
        let side = crate::widgets::scroll("settings-nav-bar", side).on(&nav_scroll);
        let main = div().min_w(px(0.)).min_h(px(0.)).flex().flex_col().child(head);
        let scrolled_page = crate::widgets::scroll("settings-bar", pane).on(&page_scroll);
        // two panes, or one column: the header over the list, or over the page
        let (side, main) = match (narrow, paged) {
            (false, _) => (Some(side), main.flex_1().child(scrolled_page)),
            (true, true) => (None, main.flex_1().child(scrolled_page)),
            (true, false) => (None, main.flex_1().child(side)),
        };
        div()
            .id("settings")
            // a dialog to assistive tools: what is under it takes no input (#1374)
            .role(Role::Dialog)
            .aria_label("Settings")
            .track_focus(&ui_page)
            .absolute()
            .occlude()
            // under the title bar: the Mac's traffic lights sit on it, not on the search field
            .top(px(crate::widgets::title_bar::HEIGHT))
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .bg(rgb(p.bg))
            .when(narrow, gpui::Styled::flex_col)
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
                        cx.stop_propagation();
                    }
                }
            })
            .child(crate::widgets::tooltip::Covers)
            .children(side)
            .child(main)
            .enter(Enter::Dim, T_3) // today's page only fades
            .leaving(closing)
            .into_any_element()
    }

    /// A search hit taken: once its section draws, the control's row is shown, lit and focused.
    fn land_on(&mut self, control: &'static str, cx: &mut Context<Self>) {
        let Some(u) = &mut self.settings_ui else { return };
        u.lands += 1;
        cx.set_global(Land {
            control,
            serial: u.lands,
            done: std::rc::Rc::default(),
            scroll: u.page_scroll.clone(),
        });
    }

    /// Shows a section; Magic words are the room's to give admins, so asking for them happens here.
    pub(super) fn enter_section(&mut self, to: Section, cx: &mut Context<Self>) {
        if cx.has_global::<Land>() {
            cx.remove_global::<Land>();
        }
        if let Some(u) = &mut self.settings_ui {
            u.section = to;
            u.paged = true;
            u.refocus = true;
            u.page_scroll.set_offset(gpui::point(px(0.), px(0.)));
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
        if matches!(to, Section::Who | Section::Password) {
            self.access_opened();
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
        let title = window.debug_bounds("settings-title").unwrap();
        let before = window.debug_bounds("settings-page").unwrap();
        window.simulate_event(ScrollEvent {
            position: point(px(600.), px(200.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-150.))),
            ..Default::default()
        });
        window.run_until_parked();
        let after = window.debug_bounds("settings-page").unwrap();
        assert!(after.origin.y < before.origin.y, "{before:?} {after:?}");
        assert_eq!(
            window.debug_bounds("settings-title").unwrap(),
            title,
            "the header stays put"
        );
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

    #[gpui::test]
    fn a_deleted_room_takes_its_settings_page_with_it(cx: &mut gpui::TestAppContext) {
        let h = crate::views::harness::shell("settings-deleted-room", false, cx);
        h.room.send_modify(|r| r.phase = pf_core::Phase::Joined);
        h.window
            .update(cx, |s, _, cx| {
                s.entered = true;
                s.open_settings(Section::Danger, cx);
                s.notice = Some("Ada removed the room password.".into());
            })
            .unwrap();
        cx.run_until_parked();
        h.room.send_modify(|r| {
            r.phase = pf_core::Phase::Removed(pf_core::Problem {
                message: "Ada deleted the room.".into(),
                code: Some(pf_proto::ErrorCode::Deleted),
            });
        });
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, _| {
                assert!(s.settings_ui.is_none() && s.notice.is_none());
            })
            .unwrap();
    }

    #[gpui::test]
    fn room_settings_tiles_play_for_you(cx: &mut gpui::TestAppContext) {
        let draw = |v: &mut gpui::VisualTestContext| {
            v.update(|w, _| w.refresh());
            v.run_until_parked();
        };
        let h = crate::views::harness::shell("magic-tiles", false, cx);
        h.room.send_modify(|r| {
            r.phase = pf_core::Phase::Joined;
            r.magic = Some(pf_proto::MagicWords {
                off: Vec::new(),
                custom: vec![pf_proto::MagicWord {
                    word: "purple monkey".into(),
                    style: "rain".into(),
                    emoji: vec!["🐒".into()],
                    sound: "pop".into(),
                    on: true,
                }],
            });
        });
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                s.entered = true;
                s.open_settings(Section::Magic, cx);
            })
            .unwrap();
        let mut v = gpui::VisualTestContext::from_window(h.window.into(), cx);
        v.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(2400.)));
        draw(&mut v);
        for tile in ["magic-play-mine-0", "magic-play-0"] {
            let count =
                |v: &mut gpui::VisualTestContext| h.window.update(v, |s, _, _| s.notify_ui.fx.layers()).unwrap();
            let before = count(&mut v);
            let at = v.debug_bounds(tile).expect(tile).center();
            v.simulate_click(at, gpui::Modifiers::none());
            v.run_until_parked();
            assert!(count(&mut v) > before, "{tile}");
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod column_tests {
    use gpui::{Modifiers, TestAppContext, px, size};

    use super::super::harness::shell;
    use crate::settings_nav::Section;

    /// Today's "sound" finds six; the rows say their own words, so a new one is found without a list to add it to.
    #[gpui::test]
    fn search_reads_every_sections_rows(cx: &mut TestAppContext) {
        let h = shell("settings-search", false, cx);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                s.open_settings(Section::Appearance, cx);
                let hits = s.search_hits("sound", false, cx);
                let labels: Vec<&str> = hits.iter().map(|h| h.label.as_str()).collect();
                assert_eq!(
                    labels,
                    [
                        "Do Not Disturb",
                        "Sounds",
                        "Message sound choice",
                        "Soundboard sounds from friends",
                        "Audio quality",
                        "Max everything"
                    ]
                );
                let zoom = s.search_hits("zoom", false, cx);
                assert_eq!(zoom[0].spot, Some("Zoom"));
            })
            .unwrap();
    }

    #[gpui::test]
    fn tab_still_works_after_a_section_is_clicked(cx: &mut TestAppContext) {
        cx.update(crate::views::bind_keys);
        let h = shell("settings-tab", false, cx);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| s.open_settings(Section::Profile, cx))
            .unwrap();
        let mut v = gpui::VisualTestContext::from_window(h.window.into(), cx);
        v.run_until_parked();
        let item = format!("settings-item-{}", Section::Appearance as usize).leak();
        let item = v.debug_bounds(item).unwrap().center();
        v.simulate_click(item, Modifiers::none());
        v.run_until_parked();
        let at = h.window.update(&mut v, |_, window, cx| window.focused(cx)).unwrap();
        v.simulate_keystrokes("tab");
        h.window
            .update(&mut v, |_, window, cx| {
                assert!(window.focused(cx) != at, "Tab moves on");
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_search_hit_scrolls_to_its_row_and_focuses_it(cx: &mut TestAppContext) {
        let h = shell("settings-land", false, cx);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| s.open_settings(Section::Appearance, cx))
            .unwrap();
        let mut v = gpui::VisualTestContext::from_window(h.window.into(), cx);
        v.simulate_resize(size(px(1000.), px(360.)));
        v.run_until_parked();
        h.window
            .update(&mut v, |s, _, cx| {
                s.enter_section(Section::Appearance, cx);
                s.land_on("Zoom", cx);
                cx.notify();
            })
            .unwrap();
        v.run_until_parked();
        h.window
            .update(&mut v, |s, window, cx| {
                let u = s.settings_ui.as_ref().unwrap();
                assert!(u.page_scroll.offset().y < px(0.), "the row is brought into view");
                let at = window.focused(cx).unwrap();
                assert!(
                    at != u.page && u.page.contains(&at, window),
                    "its control has the focus"
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_narrow_window_shows_the_list_then_a_page_with_back(cx: &mut TestAppContext) {
        let h = shell("settings-column", false, cx);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| s.open_settings_menu(Section::Profile, cx))
            .unwrap();
        let mut v = gpui::VisualTestContext::from_window(h.window.into(), cx);
        v.simulate_resize(size(px(600.), px(700.)));
        v.run_until_parked();
        assert!(v.debug_bounds("settings-page").is_none() && v.debug_bounds("settings-back").is_none());
        h.window
            .update(&mut v, |s, _, cx| {
                s.enter_section(Section::App, cx);
                cx.notify();
            })
            .unwrap();
        v.run_until_parked();
        assert!(v.debug_bounds("settings-page").is_some());
        let back = v.debug_bounds("settings-back").unwrap().center();
        v.simulate_click(back, Modifiers::none());
        v.run_until_parked();
        assert!(v.debug_bounds("settings-page").is_none());
    }

    #[gpui::test]
    fn what_a_setting_opens_keeps_the_keyboard(cx: &mut TestAppContext) {
        let h = shell("settings-leave", false, cx);
        h.room.send_modify(|r| r.phase = pf_core::Phase::Joined);
        cx.update(crate::views::bind_shortcut_keys);
        cx.run_until_parked();
        let mut v = gpui::VisualTestContext::from_window(h.window.into(), cx);
        let press = |section, button: &'static str, v: &mut gpui::VisualTestContext| {
            h.window.update(v, |s, _, cx| s.open_settings(section, cx)).unwrap();
            v.run_until_parked();
            let at = v.debug_bounds(button).unwrap().center();
            v.simulate_click(at, Modifiers::none());
            v.run_until_parked();
        };
        press(Section::Profile, "us-rename", &mut v);
        h.window
            .update(&mut v, |s, window, cx| {
                assert!(
                    gpui::Focusable::focus_handle(&s.people_ui.rename, cx).is_focused(window),
                    "the name box"
                );
                s.end_rename(false, cx);
            })
            .unwrap();
        press(Section::Keybinds, "keys-open", &mut v);
        v.simulate_keystrokes("escape");
        v.run_until_parked();
        h.window
            .update(&mut v, |s, _, _| assert!(!s.dialog_open(), "Escape reaches the dialog"))
            .unwrap();
    }
}
