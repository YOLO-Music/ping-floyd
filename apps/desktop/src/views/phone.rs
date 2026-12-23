//! Today's phone layout, for a window under 700 px at its zoom (`style.css`'s `max-width: 700px`): one column, the tabs
//! Chat, Voice, Jams and People under it, and the rail with the sidebar in a drawer behind ☰.
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled,
    Window, div, px, rgb,
};

use super::call_model::CallAction;
use super::{Pane, Shell, pal};
use crate::widgets::a11y::focus_ring;
use crate::widgets::button::icon_btn;
use crate::widgets::motion::{T_2, T_3};
use crate::widgets::{Enter, Motion as _, icon, tokens as t};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Tab {
    #[default]
    Chat,
    Voice,
    Jams,
    People,
}

/// What a move shows: the channel, the pane, the inbox, whether we're in voice.
type Place = (usize, Pane, bool, bool);

#[derive(Default)]
pub(super) struct Phone {
    /// Set by each draw of the window.
    pub narrow: bool,
    pub tab: Tab,
    drawer: bool,
    /// The header's ⋯ is open, with the focus that takes its Escape.
    pub sheet: Option<gpui::FocusHandle>,
    at: Option<Place>,
}

impl Phone {
    /// Our own channel picked again (or a LIVE pill): the Voice tab.
    pub(super) fn show_call(&mut self) {
        (self.tab, self.drawer) = (Tab::Voice, false);
    }

    pub(super) fn drawer_open(&self) -> bool {
        self.drawer
    }

    /// Going somewhere (from the drawer, the Jams tab, anywhere) closes the drawer and shows it; joining voice shows Voice.
    fn follow(&mut self, now: Place) {
        let Some(was) = self.at.replace(now) else { return };
        if now.3 && !was.3 {
            (self.tab, self.drawer) = (Tab::Voice, false);
        } else if (now.0, now.1, now.2) != (was.0, was.1, was.2) {
            (self.tab, self.drawer) = (Tab::Chat, false);
        }
    }
}

impl Shell {
    /// `main`: what the middle column would show (the chat, a DM or the jam room; on Voice, the call).
    #[allow(clippy::too_many_lines)]
    pub(super) fn render_phone(&mut self, main: AnyElement, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let tab = self.phone.tab;
        let p = pal();
        let body = match tab {
            Tab::Chat => main,
            Tab::Voice if self.call_shown() => main,
            Tab::Voice => self.voice_cards(cx),
            Tab::Jams => self.jams_tab(window, cx),
            Tab::People => div()
                .p_2()
                .size_full()
                .child(self.render_members(cx))
                .into_any_element(),
        };
        let top = div()
            .flex()
            .flex_none()
            .items_center()
            .px_1()
            .gap_2()
            .min_h(gpui::rems(44. / 16.))
            .bg(rgb(p.bg))
            .shadow(t::hair())
            .child(Self::menu_button(cx))
            .child(
                div().flex_1().font_weight(gpui::FontWeight::SEMIBOLD).child(match tab {
                    Tab::Chat => String::new(),
                    Tab::Voice => self
                        .me_in_voice()
                        .map_or_else(|| "Voice".into(), |c| self.voice_name(&c)),
                    Tab::Jams => "Jams".into(),
                    Tab::People => "People".into(),
                }),
            );
        let tabs = [
            (Tab::Chat, "message-circle", "Chat"),
            (Tab::Voice, "volume-2", "Voice"),
            (Tab::Jams, "music", "Jams"),
            (Tab::People, "users", "People"),
        ];
        let talking = self.me_in_voice().is_some();
        let tabs =
            div()
                .flex()
                .flex_none()
                .bg(rgb(p.deep))
                .children(tabs.map(|(to, glyph, label)| {
                    let on = to == tab;
                    let ink = if on { p.text } else { p.muted };
                    focus_ring(div().id(label))
                        .role(Role::Tab)
                        .aria_label(label)
                        .aria_selected(on)
                        .focusable()
                        .tab_stop(true)
                        .cursor_pointer()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(t::u(2.))
                        .pb(t::u(6.))
                        // today's 3 px accent bar over the chosen tab
                        .child(
                            div()
                                .w_full()
                                .h(t::u(3.))
                                .when_some(on.then_some(p.accent), |d, c| d.bg(rgb(c))),
                        )
                        // today's green dot on Voice while in a call
                        .child(div().relative().child(icon(glyph, 22., rgb(ink))).when(
                            talking && to == Tab::Voice,
                            |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .right(t::u(-4.))
                                        .top(t::u(-2.))
                                        .size(t::u(8.))
                                        .rounded_full()
                                        .bg(rgb(p.green)),
                                )
                            },
                        ))
                        .child(
                            div()
                                .text_size(t::FS_XS)
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(ink))
                                .child(label),
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.phone.tab = to;
                            cx.notify();
                        }))
                }));
        let drawer = self.phone.drawer.then(|| {
            let close = cx.listener(|s, _, _, cx| {
                s.phone.drawer = false;
                cx.notify();
            });
            div()
                .absolute()
                .inset_0()
                .flex()
                .child(
                    div()
                        .id("drawer")
                        .flex()
                        .h_full()
                        .occlude()
                        .child(self.render_rail(cx))
                        .child(self.render_sidebar(window, cx))
                        .enter(Enter::FADE, T_2),
                )
                .child(
                    div()
                        .id("drawer-scrim")
                        .flex_1()
                        .occlude()
                        .bg(gpui::rgba(0x0000_0099))
                        .on_click(close),
                )
        });
        // today's People tab has your own row on top; in voice every tab keeps the controls at the bottom
        let me_top = (tab == Tab::People).then(|| self.render_me_panel(cx));
        let bar = (tab != Tab::Voice).then(|| self.voice_bar(cx)).flatten();
        let sheet = self.phone.sheet.clone().map(|focus| self.tools_sheet(&focus, cx));
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            // the channel's own header carries ☰ (today's one top bar)
            .children((tab != Tab::Chat || self.inbox.shown || self.pane == Pane::Jam).then_some(top))
            .children(me_top)
            // clipped: a row scrolled under the tabs would take their clicks
            .child(div().flex_1().min_h(px(0.)).overflow_hidden().child(body))
            .children(bar)
            .child(tabs)
            .children(drawer)
            .children(sheet)
    }

    /// Today's Voice tab out of a call: who's talking, and a card per voice channel with Join.
    fn voice_cards(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = pal();
        let on = Self::on_action(cx);
        let list = crate::views::call_model::voice_list(&self.room.voice_channels, &self.people, self.view_feed());
        let title = if list.iter().any(|c| !c.people.is_empty()) {
            "Friends are talking"
        } else {
            "No one's talking yet"
        };
        let cards = list.iter().enumerate().map(|(i, c)| {
            let (name, on) = (c.name.clone(), on.clone());
            let shown = pf_core::people::voice_title(&c.name);
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(t::u(10.))
                .min_h(t::u(56.))
                .pl(t::u(14.))
                .pr(t::S_2)
                .rounded(t::R_MD)
                .bg(rgb(p.panel))
                .text_color(rgb(p.text))
                .child(icon("volume-2", 18., rgb(p.muted)))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(shown.clone()),
                )
                .child(
                    div()
                        .flex()
                        .children(c.people.iter().take(3).enumerate().map(|(n, who)| {
                            let face = crate::views::call_view::avatar(who, 24., p.panel, false);
                            face.when(n > 0, |f| f.ml(t::u(-6.)))
                        })),
                )
                .child(
                    focus_ring(div().id(("voice-join", i)))
                        .role(Role::Button)
                        .aria_label(format!("Join {shown}"))
                        .focusable()
                        .tab_stop(true)
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .min_h(t::u(40.))
                        .px(t::S_4)
                        .rounded(t::R_SM)
                        .bg(rgb(p.green_fill))
                        .text_color(rgb(p.on_accent))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child("Join")
                        .on_click(move |_, w, cx| on(CallAction::JoinVoice(name.clone()), w, cx)),
                )
        });
        div()
            .id("voice-hint")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .justify_center()
            .items_center()
            .gap(t::S_1)
            .py(t::S_5)
            .px(t::S_4)
            .text_color(rgb(p.muted))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(t::u(64.))
                    .mb_2()
                    .rounded_full()
                    .bg(rgb(p.input))
                    .child(icon("volume-2", 32., rgb(p.muted))),
            )
            .child(
                div()
                    .text_color(rgb(p.text))
                    .text_size(t::FS_LG)
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(title),
            )
            .child("Join a voice channel to talk.")
            .child(div().w_full().flex().flex_col().gap(t::S_2).mt_4().children(cards))
            .into_any_element()
    }

    /// Today's voice bar: where you are, and the call's controls.
    fn voice_bar(&mut self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let channel = self.me_in_voice()?;
        let screen = crate::views::call_model::call_screen(&self.people, &self.voice_ui.feed)?;
        let dock = crate::views::call_view::call_dock(&screen, true, &Self::on_action(cx));
        Some(
            div()
                .flex()
                .flex_none()
                .flex_col()
                .items_center()
                .gap_2()
                .p_2()
                .bg(rgb(pal().panel_2))
                .child(div().w_full().child(self.render_voice_where(&channel, cx)))
                .child(dock),
        )
    }

    /// The header's ⋯: the tools a computer shows in a row, as today's sheet from the bottom.
    fn tools_sheet(&mut self, focus: &gpui::FocusHandle, cx: &mut Context<Self>) -> AnyElement {
        type Open = fn(&mut Shell, &gpui::ClickEvent, &mut Window, &mut Context<Shell>);
        let p = pal();
        let level = self.level_name();
        let tools: [(&'static str, &'static str, Open); 4] = [
            ("pin", "Pinned messages", |s, _, w, cx| s.pins_dialog(w, cx)),
            ("at-sign", "Mentions", |s, _, w, cx| s.inbox_dialog(w, cx)),
            ("bookmark", "Saved messages", |s, _, w, cx| s.saved_dialog(w, cx)),
            ("bell", "Notifications", Self::bell_menu),
        ];
        let rows = tools.into_iter().map(|(glyph, label, open)| {
            focus_ring(div().id(label))
                .role(Role::MenuItem)
                .aria_label(label)
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(t::S_3)
                .h(t::u(44.))
                .px(t::S_3)
                .rounded(t::R_SM)
                .hover(move |s| s.bg(gpui::rgba(p.wash_1)))
                .child(icon(glyph, 18., rgb(p.muted)))
                .child(div().flex_1().child(label))
                .children((glyph == "bell").then(|| div().text_size(t::FS_SM).text_color(rgb(p.muted)).child(level)))
                .on_click(cx.listener(move |s, e, w, cx| {
                    s.phone.sheet = None;
                    open(s, e, w, cx);
                    cx.notify();
                }))
        });
        let close = |s: &mut Self, cx: &mut Context<Self>| {
            s.phone.sheet = None;
            cx.notify();
        };
        crate::widgets::modal::fading_scrim("head-sheet", false)
            .track_focus(focus)
            .flex_col()
            .justify_end()
            .items_stretch()
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |s, _, _, cx| close(s, cx)))
            .on_key_down(cx.listener(move |s, e: &gpui::KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    close(s, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .id("head-sheet-card")
                    .role(Role::Menu)
                    .aria_label("Pins, mentions, saved and notifications")
                    .occlude()
                    .flex()
                    .flex_col()
                    .p_2()
                    .rounded_t(t::R_LG)
                    .bg(rgb(p.bg))
                    .shadow(t::elev_3())
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(rows)
                    .enter(Enter::Slide(24.), T_3),
            )
            .into_any_element()
    }

    /// Today's Jams tab: Scheduled jams as a row, then the songs.
    fn jams_tab(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = pal();
        let events = focus_ring(div().id("jams-events"))
            .role(Role::Button)
            .aria_label("Scheduled jams")
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .flex()
            .flex_none()
            .items_center()
            .gap(t::S_3)
            .min_h(t::u(56.))
            .px(t::S_3)
            .rounded(t::R_MD)
            .bg(rgb(p.panel))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(t::u(32.))
                    .rounded(t::R_SM)
                    .bg(gpui::rgba((p.accent << 8) | 0x29))
                    .child(icon("calendar", 18., rgb(p.accent))),
            )
            .child(div().flex_1().child("Scheduled jams"))
            .child(icon("chevron-right", 18., rgb(p.muted)))
            .on_click(cx.listener(|s, _, w, cx| s.events_dialog(w, cx)));
        div()
            .id("jams-tab")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(t::S_2)
            .p(t::S_3)
            .child(events)
            .child(self.render_jams(window, cx))
            .into_any_element()
    }

    /// Today's ☰: the drawer with the rail and the sidebar.
    pub(super) fn menu_button(cx: &mut Context<Self>) -> impl IntoElement + use<> {
        icon_btn("menu", "menu", "Rooms and channels", None).on_click(cx.listener(|s, _, _, cx| {
            s.phone.drawer = true;
            cx.notify();
        }))
    }

    /// Before anything is drawn: which layout this window gets, and (phone) where a move since the last draw took us.
    pub(super) fn phone_frame(&mut self, window: &Window) {
        self.phone.narrow = window.viewport_size().width < window.rem_size() * (700. / 16.);
        let now = (self.channel, self.pane, self.inbox.shown, self.me_in_voice().is_some());
        self.phone.follow(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_closes_the_drawer_and_shows_where_it_went() {
        let mut p = Phone {
            drawer: true,
            tab: Tab::Jams,
            ..Phone::default()
        };
        p.follow((0, Pane::Chat, false, false));
        assert!(p.drawer, "nothing moved");
        p.follow((1, Pane::Chat, false, false));
        assert!(!p.drawer && p.tab == Tab::Chat);
        p.follow((1, Pane::Chat, false, true));
        assert_eq!(p.tab, Tab::Voice);
        p.follow((1, Pane::Chat, false, false));
        assert_eq!(p.tab, Tab::Voice, "leaving voice stays");
    }
}
