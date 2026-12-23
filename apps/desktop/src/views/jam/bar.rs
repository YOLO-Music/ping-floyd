//! The control bar over the timeline: transport, LCD and the room's tools.
use super::keymap::Do;
use super::model::{Song, clock};
use super::{CYCLE, FOLD_W, GREEN, HEAD_W, JamView, LCD_BG, LCD_TEXT, MONO, inspector, keymap, lcd, model, u, un};
use crate::mixer::look::{light, line, shadow, tint, well_color};
use crate::palette::pal;
use crate::widgets::a11y::focus_ring;
use crate::widgets::button::{quiet, small, tool_btn};
use crate::widgets::lamp::lamp;
use gpui::{
    ClickEvent, Context, InteractiveElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled,
    Toggled, div, prelude::*, rgb,
};
use pf_core::jam::state::JamCmd;
use pf_core::jam::vm::TrackSize;

/// A small labelled button a screen reader can find and press; `tip` is its name (with its key).
pub(super) fn btn(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    tip: &str,
) -> crate::widgets::motion::Eased {
    small(quiet(id, label)).aria_label(SharedString::from(tip.to_owned()))
}

/// The shared lamp as a small button of its own width: a head's ⋯, the arm and voice chips.
pub(in crate::views) fn chip(
    id: impl Into<gpui::ElementId>,
    tip: String,
    on: bool,
    color: u32,
    h: f32,
) -> crate::widgets::motion::Eased {
    lamp(id, tip, "", on, color)
        .role(Role::Button)
        .flex_none()
        .h(u(h))
        .px(u(7.))
        .gap(u(4.))
}

/// The way into a rack from the song (a track's, a group's, an armed input's): lit when it holds something, it
/// opens the rack's menu.
pub(in crate::views) fn fx_chip(
    id: impl Into<gpui::ElementId>,
    tip: String,
    text: &'static str,
    on: bool,
) -> crate::widgets::motion::Eased {
    chip(id, tip, on, pal().accent, 18.)
        .text_size(u(10.))
        .text_color(rgb(if on { pal().accent } else { pal().muted }))
        .child(text)
}

/// "1 track", "2 tracks".
pub(super) fn tracks_label(n: usize) -> String {
    format!("{n} track{}", if n == 1 { "" } else { "s" })
}

/// A dark well the bar's controls sit in.
pub(super) fn bar_well() -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(u(2.))
        .p(u(3.))
        .rounded(u(9.))
        .bg(rgb(well_color()))
        .border_1()
        .border_color(rgb(line()))
        .shadow(vec![shadow(1., 3., if light() { 0.15 } else { 0.35 }, true)])
}

impl JamView {
    #[allow(clippy::too_many_lines)] // the control bar: one row of controls
    pub(super) fn render_bar(&self, s: &Song, pos: f64, cx: &mut Context<Self>) -> (gpui::Div, gpui::Div) {
        let (bar, beat, sub) = s.bar_beat(pos);
        let playing = self.transport.playing();
        // the tempo and meter are the song's, for everyone (the room waits them out during a take)
        let edit = |id: &'static str, label: &'static str, tip: &'static str, field: &'static str, by: f64| {
            focus_ring(div().id(id))
                .role(Role::Button)
                .aria_label(SharedString::from(tip))
                .focusable()
                .tab_stop(true)
                .px(u(3.))
                .text_size(u(14.))
                .text_color(tint(LCD_TEXT, 0.55))
                .hover(|d| d.text_color(rgb(LCD_TEXT)))
                .when(self.read_only() || self.song_off().is_some(), |d| d.opacity(0.4))
                .child(label)
                .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                    s.step_song(field, if e.modifiers().shift { by * 10.0 } else { by }, cx);
                }))
        };
        let field = |value: String, label: &'static str| {
            div()
                .flex()
                .flex_col()
                .items_center()
                .px(u(8.))
                .child(
                    div()
                        .font_family(MONO)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_size(u(20.))
                        .line_height(u(22.))
                        .text_color(rgb(LCD_TEXT))
                        .child(value),
                )
                .child(
                    div()
                        .text_size(u(9.))
                        .line_height(u(10.))
                        .text_color(tint(LCD_TEXT, 0.5))
                        .child(label),
                )
        };
        let hair = || div().w(u(1.)).h(u(28.)).bg(tint(LCD_TEXT, 0.14));
        let lcd = div()
            .id("jam-lcd")
            .role(Role::Status)
            .aria_label(SharedString::from(format!("Bar {bar}, beat {beat}")))
            .flex()
            .flex_none()
            .items_center()
            .h(u(42.))
            .px(u(4.))
            .rounded(u(9.))
            // a dark teal well in every theme (jam-design.md)
            .bg(gpui::linear_gradient(
                180.,
                gpui::linear_color_stop(rgb(crate::mixer::look::mix(LCD_BG, 0, 0.3)), 0.),
                gpui::linear_color_stop(rgb(LCD_BG), 1.),
            ))
            .border_1()
            .border_color(tint(0x00_0000, 0.5))
            .shadow(vec![shadow(1., 4., 0.6, true)])
            .child(field(
                format!("{bar}.{beat}.{sub}"),
                if self.counting_in() { "COUNT-IN" } else { "BAR · BEAT" },
            ))
            .when(un(self.bounds.get().size.width) + HEAD_W >= 760., |d| {
                d.child(hair())
                    .child(field(clock(pos)[..clock(pos).len() - 2].to_owned(), "TIME"))
            })
            .child(hair())
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(edit("jam-bpm-down", "−", "Tempo down (Shift: 10)", "bpm", -1.0))
                    .child(self.lcd_field(
                        lcd::Field::Bpm,
                        field(format!("{}", self.lcd_value(lcd::Field::Bpm, s)), "BPM").px_0(),
                        cx,
                    ))
                    .child(edit("jam-bpm-up", "+", "Tempo up (Shift: 10)", "bpm", 1.0)),
            )
            .child(hair())
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(edit("jam-beats-down", "−", "Fewer beats in a bar", "beats", -1.0))
                    .child(self.lcd_field(
                        lcd::Field::Beats,
                        field(format!("{}/4", self.lcd_value(lcd::Field::Beats, s)), "METER").px_0(),
                        cx,
                    ))
                    .child(edit("jam-beats-up", "+", "More beats in a bar", "beats", 1.0)),
            )
            // the first to go in a narrower window
            .when_some(self.song_key().filter(|_| self.bar_width() >= 1000.), |d, key| {
                d.child(hair())
                    .child(field(key.to_owned(), "KEY").debug_selector(|| "jam-lcd-key".into()))
            });
        let mut rec = self.render_rec(cx).into_iter();
        let (rec_btn, click, count_in, punch) = (rec.next(), rec.next(), rec.next(), rec.next());
        let arms: Vec<_> = rec.collect();
        let transport = bar_well()
            .child(
                tool_btn("jam-start", "skip-back", "Go to the start (Home)", false, pal().accent).on_click(
                    cx.listener(|s, _, _, cx| {
                        s.seek(0.0);
                        cx.notify();
                    }),
                ),
            )
            .child(
                tool_btn(
                    "jam-play",
                    if playing { "square" } else { "play" },
                    &keymap::tip(cx, "Play or stop", Do::Play),
                    playing,
                    GREEN,
                )
                .aria_toggled(if playing { Toggled::True } else { Toggled::False })
                .on_click(cx.listener(|s, _, _, cx| s.play_stop(cx))),
            )
            .children(rec_btn)
            .child(
                tool_btn(
                    "jam-cycle",
                    "repeat",
                    &keymap::tip(cx, "Cycle", Do::Cycle),
                    self.cycle_on,
                    CYCLE,
                )
                .aria_toggled(if self.cycle_on { Toggled::True } else { Toggled::False })
                .on_click(cx.listener(|s, _, _, cx| {
                    s.toggle_cycle();
                    cx.notify();
                })),
            );
        // the pane's width as last painted (timeline and heads). Every group has one place at a width; only the
        // window's width moves one: nothing that shows or goes pushes another around.
        let w = self.bar_width();
        let (wide, compact) = self.room();
        let narrow_row = w < 760.;
        // a zoomed small window: the click, the views and jam voice go to ⋯ too
        let folded = w < FOLD_W;
        let seg = |id: &'static str, icon_name: &'static str, tip: &str, on: bool| {
            tool_btn(id, icon_name, tip, on, pal().accent).aria_toggled(if on { Toggled::True } else { Toggled::False })
        };
        let gear = tool_btn(
            "jam-bars",
            "settings",
            "Song settings: name, tempo and meter for everyone; click, count-in, loop, punch and timing for you",
            self.bars.is_some(),
            pal().accent,
        )
        .debug_selector(|| "jam-bars".into())
        .on_click(cx.listener(|s, _, w, cx| s.toggle_bars(w, cx)));
        let click_menu = div()
            .absolute()
            .top(u(36.))
            .left_0()
            .children(self.render_song_settings(s, cx));
        let mut click_well = bar_well();
        if !folded {
            click_well = click_well.children(click).children(count_in);
        }
        let more = if narrow_row {
            // no room for the gear: the click menu is in ⋯ and opens under it
            div()
                .relative()
                .flex_none()
                .child(Self::more_button(cx))
                .child(click_menu)
        } else {
            click_well = click_well.child(div().relative().child(gear).child(click_menu));
            div()
                .flex_none()
                .children((!wide || !self.popped).then(|| Self::more_button(cx)))
        };
        let zoom_well = bar_well()
            .child(
                tool_btn(
                    "jam-zoom-out",
                    "zoom-out",
                    &keymap::tip(cx, "Zoom out", Do::ZoomOut),
                    false,
                    pal().accent,
                )
                .on_click(cx.listener(|s, _, _, cx| s.zoom(1.0 / 1.5, cx))),
            )
            .child(
                tool_btn(
                    "jam-zoom-in",
                    "zoom-in",
                    &keymap::tip(cx, "Zoom in", Do::ZoomIn),
                    false,
                    pal().accent,
                )
                .on_click(cx.listener(|s, _, _, cx| s.zoom(1.5, cx))),
            )
            .child(
                tool_btn(
                    "jam-fit",
                    "maximize-2",
                    &keymap::tip(cx, "Zoom to fit", Do::Fit),
                    false,
                    pal().accent,
                )
                .on_click(cx.listener(|s, _, _, cx| s.fit(cx))),
            );
        let mut files = bar_well();
        if !self.read_only() {
            files = files.child(
                tool_btn(
                    "jam-add-track",
                    "plus",
                    "Add a track: audio, a built-in sound or a plug-in",
                    false,
                    pal().accent,
                )
                .on_click(cx.listener(JamView::add_track_menu)),
            );
            files = files.child(
                tool_btn(
                    "jam-import",
                    "download",
                    "Import audio files as tracks",
                    false,
                    pal().accent,
                )
                .on_click(cx.listener(|s, _, _, cx| s.import_picked(cx))),
            );
        }
        if self.dir.is_some() {
            files = files.child(
                tool_btn(
                    "jam-export",
                    "upload",
                    "Export the song",
                    self.export.is_some(),
                    pal().accent,
                )
                .aria_toggled(if self.export.is_some() {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .on_click(cx.listener(|s, _, _, cx| s.toggle_export(cx))),
            );
        }
        let lamps = bar_well()
            .child(
                seg("jam-follow", "locate-fixed", "Follow the playhead", self.follow)
                    .debug_selector(|| "jam-follow".into())
                    .on_click(cx.listener(|s, _, _, cx| s.toggle_follow(cx))),
            )
            .child(
                seg(
                    "jam-snap",
                    "magnet",
                    "Snap to beats (⌘/Ctrl or Shift: free; Alt drags a copy)",
                    self.snap,
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    s.snap = !s.snap;
                    cx.notify();
                })),
            )
            .children(punch)
            .child(
                tool_btn(
                    "jam-keys",
                    "keyboard",
                    &keymap::tip(cx, "Keys", Do::KeyMap),
                    self.keys_ui.is_some(),
                    pal().accent,
                )
                .on_click(cx.listener(|s, _, w, cx| s.toggle_keys(w, cx))),
            );
        let heights = bar_well().children(
            [
                ("S", TrackSize::S),
                ("M", TrackSize::M),
                ("L", TrackSize::L),
                ("XL", TrackSize::Xl),
            ]
            .map(|(label, z)| {
                crate::widgets::lamp::lamp(
                    ("jam-height", z as usize),
                    format!(
                        "Every track {label}: {} px (Alt + wheel; {})",
                        model::row_h(z),
                        keymap::tip(cx, "Fit every track", Do::FitTracks)
                    ),
                    label,
                    self.size() == z,
                    pal().accent,
                )
                .flex_none()
                .w(u(24.))
                .h(u(26.))
                .on_click(cx.listener(move |s, _, _, _| s.set_size_to(z)))
            }),
        );
        let back = tool_btn("jam-close", "arrow-left", "Back to the songs", false, pal().accent)
            .on_click(cx.listener(|s, _, _, cx| s.close_asked(cx)));
        let name = (w >= 1300.).then(|| {
            div()
                .min_w(u(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(u(14.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(self.song_name(s, cx))
        });
        // the control bar holds what's used while playing: the song on the left, the transport and display in the
        // middle, the views on the right. It scrolls at a huge zoom rather than wrap.
        let side = || div().flex().flex_1().items_center().gap(u(8.));
        let row = div()
            .id("jam-controls")
            .role(Role::Group)
            .accessibility_id(crate::widgets::SCROLLS)
            .flex()
            .flex_none()
            .items_center()
            .gap(u(if narrow_row { 2. } else { 8. }))
            .px(u(if narrow_row { 2. } else { 8. }))
            .h(u(54.))
            .overflow_x_scroll()
            .child(
                side()
                    .child(back)
                    .child(
                        tool_btn(
                            "jam-inspector-toggle",
                            "panel-left",
                            &keymap::tip(cx, "Inspector", Do::Inspector),
                            self.inspector,
                            pal().accent,
                        )
                        .on_click(cx.listener(|s, _, _, cx| s.toggle_inspector(cx))),
                    )
                    .children(name),
            )
            .child(transport)
            .child(lcd)
            .children((!folded).then_some(click_well))
            .child(
                side()
                    .justify_end()
                    .children((!folded).then(|| self.render_mix_switch(cx)))
                    .child(more),
            );
        let (can_undo, can_redo) = (self.vm.open.as_ref()).map_or((false, false), |o| (o.can_undo, o.can_redo));
        let history = bar_well()
            .child(
                tool_btn(
                    "jam-undo",
                    "undo-2",
                    &keymap::tip(cx, "Undo", Do::Undo),
                    false,
                    pal().accent,
                )
                .when(!can_undo, |d| d.opacity(0.4))
                .on_click(cx.listener(|s, _, _, _| s.send(JamCmd::Undo))),
            )
            .child(
                tool_btn(
                    "jam-redo",
                    "redo-2",
                    &keymap::tip(cx, "Redo", Do::Redo),
                    false,
                    pal().accent,
                )
                .when(!can_redo, |d| d.opacity(0.4))
                .on_click(cx.listener(|s, _, _, _| s.send(JamCmd::Redo))),
            );
        // the strip over the timeline: the song's tools over the track heads, the view's over the tracks
        let (plays_for, together) = self.render_together(cx);
        let armed = div()
            .id("jam-arms")
            .role(Role::Group)
            .accessibility_id(crate::widgets::SCROLLS)
            .flex()
            .flex_1()
            .min_w(u(60.))
            .overflow_x_scroll()
            .items_center()
            .gap(u(4.))
            .children(arms);
        let strip = div()
            .flex()
            .flex_none()
            .items_center()
            .h(u(38.))
            .border_t_1()
            .border_color(rgb(line()))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(u(6.))
                    .px(u(4.))
                    .w(u(HEAD_W))
                    .overflow_hidden()
                    .child(files)
                    .children(plays_for.filter(|_| !self.inspector).map(|p| p.w(u(120.)).flex_none())),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(u(0.))
                    .items_center()
                    .gap(u(6.))
                    .px(u(4.))
                    .overflow_hidden()
                    .when(!self.read_only(), |d| d.child(history))
                    .child(armed)
                    .children(together)
                    .when(!compact, |d| {
                        d.children(self.avatar_stack(s, cx)).child(lamps).child(zoom_well)
                    })
                    .when(wide, |d| d.child(heights))
                    .child(self.chat_button(cx))
                    // hidden notes: the chip and its count stay at every width, so they aren't forgotten
                    .when(wide || self.vm.layout.hide_notes, |d| d.child(self.notes_button(cx))),
            );
        // Mix tints the song (today's `.jam.mixing`): an accent line under the bar
        let strip = strip
            .flex_none()
            .bg(rgb(pal().panel))
            .border_b_3() // one width either way, so the lanes don't jump on a toggle
            .border_color(rgb(if self.mix.on { pal().accent } else { line() }));
        (div().flex_none().bg(rgb(pal().panel)).child(row), strip)
    }

    /// The pane's room as last painted: (wide: everything has a place on screen, compact: the strip keeps the least).
    /// One row that never wraps: what has no place goes to ⋯ (#1194).
    pub(super) fn room(&self) -> (bool, bool) {
        let w = self.room_width();
        (w >= 1100., w < 920.)
    }

    pub(super) fn room_width(&self) -> f32 {
        un(self.bounds.get().size.width) + HEAD_W
    }

    /// The control bar spans the inspector too.
    pub(super) fn bar_width(&self) -> f32 {
        let inspector = if self.inspector { inspector::WIDTH } else { 0.0 };
        un(self.bounds.get().size.width) + HEAD_W + inspector
    }
}
