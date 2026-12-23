//! The soundboard dialog, today's `#sound-dialog` (soundboard.ts): the room's board and `MyInstants` as two tabs; your
//! own volume, Stop and Edit in the footer. The sounds themselves are `player`'s.
use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement as _, Styled, WeakEntity, Window, div, prelude::*, pulsating_between,
    rems, rgb, rgba,
};
use pf_core::Command;
use pf_core::people::color_of;
use pf_proto::{BoardReq, Sound};

use super::Shell;
use super::ears::{db_gain, db_text, gain_db};
use super::player::Tab;
use crate::palette::pal;
use crate::widgets::a11y::{focus_ring, reduced_motion};
use crate::widgets::button::{danger, pick, quiet};
use crate::widgets::motion::{Enter, Motion as _, T_2, mix};
use crate::widgets::tooltip::tip;
use crate::widgets::{Slider, TextInput, icon, resets, slider, tokens as t};

/// The dialog's width, CSS px (today's `#sound-dialog`: `min(520px, 94vw)`).
const WIDE: f32 = 520.;
/// Its room for tiles: less its padding and the grid's.
const GRID_PAD: f32 = 2. * 24. + 2. * 8.;
/// Today's `input.fader-row`: -60 dB (silence) to 0 dB.
const VOLUME: Slider = Slider {
    min: -60.,
    max: 0.,
    step: 0.5,
};

/// Today's `auto-fill minmax(116px, 1fr)` with 8 px gaps: how many tiles fit `width`, and how wide each is then.
fn columns(width: f32) -> (usize, f32) {
    let n = (((width + 8.) / 124.) as usize).max(1);
    (n, (width - 8. * (n - 1) as f32) / n as f32)
}

impl Shell {
    /// The dock's Soundboard: the dialog, on Add sounds while the board is empty.
    pub(super) fn open_board(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.player.edit = false;
        self.player.error = None;
        let query = self.player.query.get_or_insert_with(|| {
            let (typed, sent) = (cx.weak_entity(), cx.weak_entity());
            cx.new(|cx| {
                TextInput::new("Search MyInstants", "Search MyInstants", cx)
                    .search()
                    .on_change(move |q, _, cx| {
                        let (to, q) = (typed.clone(), q.to_owned());
                        to.update(cx, |s, cx| s.board_typed(q, cx)).ok();
                    })
                    .on_submit(move |q, _, cx| {
                        let q = q.to_owned();
                        sent.update(cx, |s, _| s.board_search(&q)).ok();
                    })
            })
        });
        let searched = !query.read(cx).text().is_empty();
        query.update(cx, |t, cx| t.set_text("", cx));
        // MyInstants' top list
        if searched || self.room.sounds.is_none() {
            self.board_search("");
        }
        let tab = if self.room.board.is_empty() {
            Tab::Add
        } else {
            Tab::Board
        };
        self.open_modal("Soundboard", board_body, window, cx);
        self.board_tab(tab, window, cx);
    }

    fn board_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.player.tab = tab;
        self.player.error = None;
        if tab == Tab::Add
            && let Some(q) = &self.player.query
        {
            window.focus(&gpui::Focusable::focus_handle(q.read(cx), cx), cx);
        }
        cx.notify();
    }

    fn board_search(&mut self, q: &str) {
        self.player.typed += 1;
        let q = q.trim().to_lowercase();
        let q = if q.chars().count() >= 2 { q } else { String::new() };
        self.send_command(Command::Sounds { q });
    }

    /// Today's `searchBox`: searches 600 ms after the last keystroke.
    fn board_typed(&mut self, q: String, cx: &mut Context<Self>) {
        self.player.typed += 1;
        let this = self.player.typed;
        cx.spawn(async move |shell, cx| {
            cx.background_executor().timer(Duration::from_millis(600)).await;
            shell
                .update(cx, |s, _| {
                    if s.player.typed == this {
                        s.board_search(&q);
                    }
                })
                .ok();
        })
        .detach();
    }
}

fn tab_button(id: &'static str, label: &'static str, tab: Tab, on: bool, cx: &mut Context<Shell>) -> impl IntoElement {
    let p = pal();
    let b = focus_ring(div().id(id).rounded(t::R_SM))
        .role(Role::Tab)
        .aria_label(label)
        .aria_selected(on)
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .flex_1()
        .flex()
        .justify_center()
        .py(t::S_2)
        .px(t::S_3)
        .rounded(t::R_SM)
        .text_size(t::FS_UI)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(if on { p.text } else { p.muted }))
        .child(label)
        .on_click(cx.listener(move |s, _, w, cx| s.board_tab(tab, w, cx)));
    let b = b.hover_ease(move |s| s.text_color(rgb(p.text)));
    if on { b.bg(rgb(p.row)).shadow(t::elev_1()) } else { b }
}

fn board_body(s: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    s.modal_wide = Some(WIDE);
    s.modal_sub = Some("Everyone in your voice channel hears what you tap.".into());
    // today's: a click outside leaves it up
    s.modal_typed = true;
    let p = pal();
    let tab = s.player.tab;
    let tabs = div()
        .flex()
        .gap(t::u(2.))
        .p(t::S_1)
        .mb(t::S_1)
        .rounded(t::R_MD)
        .bg(rgb(p.deep))
        .child(tab_button("board-tab", "Board", Tab::Board, tab == Tab::Board, cx))
        .child(tab_button("add-tab", "Add sounds", Tab::Add, tab == Tab::Add, cx));
    // `height: min(360px, 52dvh)`: the dialog keeps its size between the tabs
    let height = (t::u(360.).to_pixels(window.rem_size())).min(window.viewport_size().height * 0.52);
    let (id, view) = match tab {
        Tab::Board => ("board-view", board_view(s, window, cx)),
        Tab::Add => ("add-view", add_view(s, cx)),
    };
    let error = (s.player.error.clone()).or_else(|| {
        let v = s.room.sounds.as_ref()?;
        (tab == Tab::Add).then(|| v.error.clone()).flatten()
    });
    div()
        .flex()
        .flex_col()
        .child(tabs)
        .child(
            div()
                .id(id)
                .flex()
                .flex_col()
                .h(height)
                .child(view)
                .enter(Enter::FADE, T_2),
        )
        .children(error.map(|e| div().mt(t::S_2).text_size(t::FS_MD).text_color(rgb(p.error)).child(e)))
        .into_any_element()
}

fn board_view(s: &Shell, window: &mut Window, cx: &mut Context<Shell>) -> gpui::Div {
    let p = pal();
    let this = cx.weak_entity();
    let in_voice = super::in_voice(&s.people);
    let editing = s.player.edit && !s.room.board.is_empty();
    // the dialog is min(520px, 94vw): the tiles fill it as today's grid does
    let css = f32::from(window.viewport_size().width) * 16. / f32::from(window.rem_size());
    let (_, wide) = columns(WIDE.min(css * 0.94) - GRID_PAD);
    let grid = div()
        .id("sound-grid")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_wrap()
        .content_start()
        .gap(t::S_2)
        .p(t::S_2);
    let grid = if s.room.board.is_empty() {
        grid.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(t::u(10.))
                .py(t::u(40.))
                .text_color(rgb(p.muted))
                .child("No sounds yet.")
                .child(
                    pick("sound-find", "Find sounds", true)
                        .on_click(cx.listener(|s, _, w, cx| s.board_tab(Tab::Add, w, cx))),
                ),
        )
    } else {
        grid.children((s.room.board.iter().enumerate()).map(|(i, snd)| tile(s, i, snd, wide, in_voice, &this)))
    };
    // Next's own line: today's says nothing when you're in no voice channel
    let hint = (!in_voice).then(|| {
        div()
            .px(t::S_2)
            .text_size(t::FS_SM)
            .text_color(rgb(p.muted))
            .child("Join a voice channel to play sounds for everyone there.")
    });
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .children(hint)
        .child(crate::widgets::scroll("sound-grid-bar", grid))
        .child(footer(s, editing, window, cx))
}

/// Your own volume, Stop while something plays, and Edit (today's `.sb-foot`).
fn footer(s: &Shell, editing: bool, window: &mut Window, cx: &mut Context<Shell>) -> gpui::Div {
    let p = pal();
    let this = cx.weak_entity();
    let db = gain_db(s.prefs.sound_volume);
    let to = this;
    let set = move |db: f64, cx: &mut gpui::App| {
        to.update(cx, |s, cx| {
            s.set_prefs(|p| p.sound_volume = db_gain(db as f32), cx);
            // sounds already playing too (soundboard.ts)
            if let Some(out) = &s.voice_ui.cue_out {
                out.set_board_gain(s.prefs.sound_volume);
            }
        })
        .ok();
    };
    let back = set.clone();
    let fader = slider(
        "sound-volume",
        "Soundboard volume",
        f64::from(db),
        VOLUME,
        move |db, _, cx| set(db, cx),
        window,
        cx,
    )
    .w(t::u(120.));
    let volume = div()
        .id("sound-volume-row")
        .flex_1()
        .flex()
        .items_center()
        .gap(t::S_2)
        .child(icon("volume-2", 20., rgb(p.muted)))
        .child(resets(fader, move |_, cx| back(0., cx)))
        .child(
            div()
                .w(t::u(48.))
                .text_size(t::FS_XS)
                .text_color(rgb(p.muted))
                .font_features(crate::views::rich::tabular())
                .child(db_text(db)),
        )
        .tooltip(tip("Soundboard volume (only for you)"));
    let playing = !s.player.board.is_empty() || s.player.preview.is_some();
    div()
        .flex()
        .items_center()
        .gap(t::S_2)
        .mt(t::S_2)
        .pt(t::S_3)
        .border_t_1()
        .border_color(rgba(p.line))
        .child(volume)
        .children(playing.then(|| danger("board-stop", "Stop").on_click(cx.listener(|s, _, _, cx| s.stop_board(cx)))))
        .children((!s.room.board.is_empty()).then(|| {
            let label = if editing { "Done" } else { "Edit" };
            let b = if editing {
                pick("board-edit", label, true)
            } else {
                quiet("board-edit", label)
            };
            b.aria_toggled(editing.into()).on_click(cx.listener(|s, _, _, cx| {
                s.player.edit = !s.player.edit;
                cx.notify();
            }))
        }))
}

/// One sound: its colour (today's `colorOf` of its name) washed over the card; in Edit a red × on its corner.
fn tile(s: &Shell, i: usize, snd: &Sound, wide: f32, in_voice: bool, this: &WeakEntity<Shell>) -> gpui::Div {
    let p = pal();
    let editing = s.player.edit;
    let lit = s.player.board.iter().any(|(_, u)| *u == snd.url);
    let (to, url) = (this.clone(), snd.url.clone());
    let (surface, c) = (
        gpui::Hsla::from(rgb(p.panel)),
        gpui::Hsla::from(rgb(color_of(&snd.name))),
    );
    let wash = move |k| mix(surface, c, k);
    let mut face = focus_ring(
        div()
            .id(("sound", i))
            .rounded(t::R_MD)
            .role(Role::Button)
            .aria_label(SharedString::from(format!("Play {}", snd.name)))
            .focusable()
            .tab_stop(true)
            .w(t::u(wide))
            .h(t::u(64.))
            .px(t::u(10.))
            .py(t::u(6.))
            .rounded(t::R_MD)
            .border_1()
            .border_color(c.opacity(0.45))
            .bg(wash(if lit { 0.55 } else { 0.22 }))
            .text_size(t::FS_UI)
            .line_height(gpui::relative(t::LH_TIGHT))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .flex()
            .items_center()
            .justify_center()
            // dimmed in Edit (today), and where it can't play
            .opacity(if editing {
                0.75
            } else if in_voice {
                1.
            } else {
                0.5
            }),
    )
    .child(
        div()
            .max_w_full()
            .min_w_0()
            .overflow_hidden()
            .text_center()
            .line_clamp(2)
            .child(snd.name.clone()),
    )
    .hover_ease(move |s| s.bg(wash(if lit { 0.55 } else { 0.34 })))
    .press_scale(0.96);
    if lit {
        face = face.border_2().border_color(c);
    } else if !editing {
        face = face.lift(-1.);
    }
    if !editing {
        face = face
            .cursor_pointer()
            .tooltip(tip(format!("Play {} for your voice channel", snd.name)))
            .on_click(move |_, _, cx| {
                let url = url.clone();
                to.update(cx, |s, _| s.send_command(Command::PlaySound { url })).ok();
            });
    }
    // today's `sb-pulse`: the ring around a playing tile breathes (still with reduced motion, as there)
    let ring = (lit && !reduced_motion()).then(|| {
        let breathe = Animation::new(Duration::from_secs(1))
            .repeat()
            .with_easing(pulsating_between(0., 1.));
        let halo = div()
            .absolute()
            .inset(t::u(-4.))
            .rounded(t::R_LG)
            .border_4()
            .border_color(c.opacity(0.4));
        halo.with_animation(("sound-pulse", i), breathe, Styled::opacity)
    });
    let remove = editing.then(|| remove_button(i, snd, this));
    div().relative().child(face).children(ring).children(remove)
}

/// Edit's red × on a tile's corner: removes at once, as today.
fn remove_button(i: usize, snd: &Sound, this: &WeakEntity<Shell>) -> impl IntoElement + use<> {
    let p = pal();
    let (to, name, url) = (this.clone(), snd.name.clone(), snd.url.clone());
    let label = format!("Remove {name} from the board");
    focus_ring(div().id(("sound-x", i)).rounded_full())
        .role(Role::Button)
        .aria_label(label.clone())
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .absolute()
        .top(t::u(-6.))
        .right(t::u(-6.))
        .size(t::u(24.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(p.red))
        .shadow(t::elev_1())
        .child(icon("x", 14., rgb(p.on_accent)))
        .tooltip(tip(label))
        .on_click(move |_, _, cx| {
            let (name, url) = (name.clone(), url.clone());
            to.update(cx, |s, _| {
                s.send_command(Command::Board(BoardReq::Remove { name, url: Some(url) }));
            })
            .ok();
        })
        .enter(Enter::Pop, T_2)
}

fn add_view(s: &Shell, cx: &mut Context<Shell>) -> gpui::Div {
    let p = pal();
    let note = |text: &'static str| {
        div()
            .flex()
            .justify_center()
            .py(t::S_5)
            .text_size(t::FS_SM)
            .text_color(rgb(p.muted))
            .child(text)
    };
    let mut list = div()
        .id("sound-results")
        .role(Role::List)
        .aria_label("Sounds found")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .mt(t::S_2)
        .mb(t::S_1);
    if let Some(v) = &s.room.sounds {
        if v.loading {
            list = list.child(note("Searching…"));
        } else if v.error.is_none() && v.results.is_empty() {
            list = list.child(note("No sounds found."));
        }
        for (i, snd) in v.results.iter().enumerate().filter(|_| !v.loading && v.error.is_none()) {
            list = list.child(result(s, i, snd, cx));
        }
        // room for a scrollbar that stays, or it lies over "+ Add"
        // shortcut: by count (six rows fit), not by measuring; a short window shows the bar over the buttons again
        if v.results.len() > 6 {
            list = list.pr(gpui::px(crate::widgets::gutter(cx)));
        }
    }
    div()
        .flex_1()
        .min_h_0()
        .pt(t::S_2) // today's search sits 12 px under the tabs
        .flex()
        .flex_col()
        .children(s.player.query.clone())
        .child(crate::widgets::scroll("sound-results-bar", list))
        .child(
            div()
                .text_center()
                .text_size(t::FS_SM)
                .text_color(rgb(p.muted))
                .child("Sounds from MyInstants · ▶ previews play only for you"),
        )
}

/// One found sound: a round preview, its name, and Add (or that it's added).
fn result(s: &Shell, i: usize, snd: &Sound, cx: &mut Context<Shell>) -> gpui::Stateful<gpui::Div> {
    let p = pal();
    let previewing = s.player.preview.as_ref().is_some_and(|(u, _)| *u == snd.url);
    let added = s.room.board.iter().any(|b| b.url == snd.url);
    let url = snd.url.clone();
    let preview = focus_ring(div().id(("preview", i)).rounded_full())
        .role(Role::Button)
        .aria_label(SharedString::from(format!("Preview {} (only you hear it)", snd.name)))
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .flex_none()
        .size(t::u(32.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(if previewing { p.accent } else { p.secondary }))
        // today's glyphs
        .text_size(t::FS_SM)
        .text_color(rgb(if previewing { p.on_accent } else { p.text }))
        .child(if previewing { "■" } else { "▶" })
        .on_click(cx.listener(move |s, _, _, cx| s.board_preview(url.clone(), cx)));
    let label = format!("Add {} to the board", snd.name);
    let add = if added {
        div()
            .id(("add", i))
            .role(Role::Button)
            .aria_label(SharedString::from(label))
            .aria_disabled(true)
            .px(t::S_3)
            .text_color(rgb(p.positive))
            .child("✓ Added")
            .into_any_element()
    } else {
        let (name, url) = (snd.name.clone(), snd.url.clone());
        pick(("add", i), "+ Add", true)
            .aria_label(label)
            .py(t::u(5.))
            .px(t::S_3)
            .on_click(cx.listener(move |s, _, _, _| {
                let (name, url) = (name.clone(), url.clone());
                s.send_command(Command::Board(BoardReq::Add { name, url }));
            }))
            .into_any_element()
    };
    div()
        .id(("result", i))
        .role(Role::ListItem)
        .flex()
        .items_center()
        .gap(t::u(10.))
        .py(t::u(6.))
        .px(t::S_2)
        .rounded(t::R_MD)
        .child(preview)
        .child(div().flex_1().min_w_0().truncate().child(snd.name.clone()))
        .child(
            div()
                .text_size(rems(13. / 16.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(add),
        )
        .hover(move |s| s.bg(rgba(p.wash_1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_fill_the_row_as_todays_grid() {
        // 520 px: three of 146, as `minmax(116px, 1fr)` makes of 456
        let (n, wide) = columns(WIDE - GRID_PAD);
        assert_eq!(n, 3);
        assert!((wide - (456. - 16.) / 3.).abs() < 0.01);
        assert_eq!(columns(50.).0, 1);
    }
}
