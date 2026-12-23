//! Today's phone layout, for a window under 700 px at its zoom (`style.css`'s `max-width: 700px`): one column, the tabs
//! Chat, Voice, Jams and People under it, and the rail with the sidebar in a drawer behind ☰.
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled,
    Window, div, px, rgb,
};

use super::{Pane, Shell, pal};
use crate::widgets::a11y::focus_ring;
use crate::widgets::button::icon_btn;
use crate::widgets::motion::T_2;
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
    at: Option<Place>,
}

impl Phone {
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
            Tab::Voice => div().px_2().child(self.render_voice_list(cx)).into_any_element(),
            Tab::Jams => div().px_2().child(self.render_jams(window, cx)).into_any_element(),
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
        let tabs = div()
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
                    .child(icon(glyph, 22., rgb(ink)))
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
        let me = matches!(tab, Tab::People | Tab::Chat)
            .then(|| (tab == Tab::People || self.me_in_voice().is_some()).then(|| self.render_me_panel(cx)))
            .flatten();
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            // the channel's own header carries ☰ (today's one top bar)
            .children((tab != Tab::Chat || self.inbox.shown || self.pane == Pane::Jam).then_some(top))
            .child(div().flex_1().min_h(px(0.)).child(body))
            .children(me)
            .child(tabs)
            .children(drawer)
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
