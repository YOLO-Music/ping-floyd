//! Draggable values: the LCD's tempo and meter (#1194) and the region inspector's gain and fades. Drag up or down (or
//! the arrow keys) to change one, click it to type a value. A drag is one edit, sent when the button goes up; the value
//! follows the pointer meanwhile.

use std::collections::BTreeSet;

use gpui::{
    AppContext as _, Context, CursorStyle, Entity, Focusable as _, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div,
};

use super::model::{self, Song, fade_ops, gain_ops};
use super::{JamView, lcd_text, u, un};
use crate::mixer::look::tint;
use crate::widgets::TextInput;

/// A value that can be dragged: the song's tempo or meter, or the selected regions' gain (dB) or fades (beats).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Bpm,
    Beats,
    Gain,
    FadeIn,
    FadeOut,
}

impl Field {
    fn range(self) -> (f64, f64) {
        match self {
            Self::Bpm => (30.0, 300.0),
            Self::Beats => (1.0, 12.0),
            Self::Gain => (-60.0, 20.0 * pf_core::jam::rules::GAIN_MAX.log10()),
            Self::FadeIn | Self::FadeOut => (0.0, 64.0), // the region's length clamps it further
        }
    }

    /// One drag or arrow-key step.
    fn step(self) -> f64 {
        match self {
            Self::Bpm | Self::Beats => 1.0,
            Self::Gain => 0.5,
            Self::FadeIn | Self::FadeOut => 0.25,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Bpm => "bpm",
            Self::Beats => "beats",
            Self::Gain => "gain",
            Self::FadeIn => "fade in",
            Self::FadeOut => "fade out",
        }
    }

    /// Its value now; a region's is the first selected one's.
    fn of(self, s: &Song, sel: &BTreeSet<String>) -> f64 {
        let first = || model::picked(s, sel).first().map(|p| p.1);
        match self {
            Self::Bpm => s.bpm.round(),
            Self::Beats => s.beats.round(),
            Self::Gain => first().map_or(0.0, |c| (c.db() * 10.0).round() / 10.0),
            Self::FadeIn => first().map_or(0.0, |c| (c.fade_in / s.beat() * 100.0).round() / 100.0),
            Self::FadeOut => first().map_or(0.0, |c| (c.fade_out / s.beat() * 100.0).round() / 100.0),
        }
    }

    /// How a region's value reads.
    pub(super) fn text(self, v: f64) -> String {
        match self {
            Self::Bpm | Self::Beats => format!("{v}"),
            Self::Gain if v <= -59.9 => "−∞".to_owned(),
            Self::Gain => format!("{v:+.1} dB").replace('-', "−"),
            Self::FadeIn | Self::FadeOut => format!("{v} bt"),
        }
    }
}

/// A scrub in progress.
pub(super) struct Scrub {
    field: Field,
    y0: f32,
    v0: f64,
    now: f64,
    moved: bool,
}

/// The LCD's editing state in the view.
pub(super) struct Lcd {
    input: Entity<TextInput>,
    pub(super) scrub: Option<Scrub>,
    typing: Option<Field>,
    /// The regions selected when the box opened: a region's value is typed for them only.
    pub(super) typing_for: BTreeSet<String>,
    /// The song it opened on: nothing typed goes to another.
    typing_song: Option<String>,
}

impl Lcd {
    pub fn new(cx: &mut Context<JamView>) -> Self {
        let me = cx.weak_entity();
        let input = cx.new(|cx| {
            TextInput::new("Value", "", cx).on_submit(move |t, window, cx| {
                let t = t.to_owned();
                me.update(cx, |s, cx| {
                    window.focus(&s.focus, cx); // the shortcuts work again
                    s.lcd_submit(&t, cx);
                })
                .ok();
            })
        });
        Self {
            input,
            scrub: None,
            typing: None,
            typing_for: BTreeSet::new(),
            typing_song: None,
        }
    }
}

/// `v` scrubbed by `dy` pixels (up is more: one step for every 4 px), kept in the field's range.
fn scrubbed(field: Field, v0: f64, dy: f32) -> f64 {
    let (lo, hi) = field.range();
    (v0 + f64::from(dy / 4.0).round() * field.step()).clamp(lo, hi)
}

impl JamView {
    /// Closes the type-in box, if one is open, and hands the keys back.
    pub(super) fn lcd_cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let open = self.lcd.typing.take().is_some();
        if open {
            window.focus(&self.focus, cx);
            cx.notify();
        }
        open
    }

    /// Another selection drops a gain or fade being typed: it was for the region that was picked.
    pub(super) fn lcd_follow_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let region = matches!(self.lcd.typing, Some(Field::Gain | Field::FadeIn | Field::FadeOut));
        let elsewhere = self.lcd.typing.is_some() && self.lcd.typing_song != self.song_id;
        if elsewhere || region && self.lcd.typing_for != self.sel {
            self.lcd_cancel(window, cx);
        }
    }

    /// The value the LCD shows for `f`: the scrub's while it runs.
    pub(super) fn lcd_value(&self, f: Field, s: &Song) -> f64 {
        match &self.lcd.scrub {
            Some(sc) if sc.field == f => sc.now,
            _ => f.of(s, &self.sel),
        }
    }

    /// `inner` (the field's display) as something to scrub and click; while typing, the box instead.
    pub(super) fn lcd_field(&self, f: Field, inner: gpui::Div, cx: &Context<Self>) -> gpui::AnyElement {
        if self.lcd.typing == Some(f) {
            return div()
                .id(SharedString::from(format!("jam-lcd-{}-typing", f.key())))
                .w(u(64.))
                .px_1()
                .on_key_down(cx.listener(|s, e: &KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" {
                        s.lcd_cancel(window, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(self.lcd.input.clone())
                .into_any_element();
        }
        if self.read_only() {
            return inner.into_any_element();
        }
        div()
            .id(SharedString::from(format!("jam-lcd-{}", f.key())))
            .debug_selector(move || format!("jam-lcd-{}", f.key()))
            .role(Role::Button)
            .aria_label(SharedString::from(format!(
                "{}: drag up or down to change, click to type",
                f.key()
            )))
            .focusable()
            .tab_stop(true)
            .focus_visible(|d| d.shadow(vec![crate::mixer::look::ring()]))
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                let by = match e.keystroke.key.as_str() {
                    "up" => f.step(),
                    "down" => -f.step(),
                    _ => return,
                };
                if let Some(song) = s.song.clone() {
                    let (lo, hi) = f.range();
                    s.lcd_send(f, (f.of(&song, &s.sel) + by).clamp(lo, hi), cx);
                }
                cx.stop_propagation();
            }))
            // Enter and Space; the mouse types on the way up, unless it scrubbed
            .on_click(cx.listener(move |s, e: &gpui::ClickEvent, w, cx| {
                if e.is_keyboard() {
                    let v0 = s.song.as_ref().map_or(0.0, |song| f.of(song, &s.sel));
                    s.lcd_type(f, v0, w, cx);
                }
            }))
            .cursor(CursorStyle::ResizeUpDown)
            .rounded(u(4.))
            .hover(|d| d.bg(tint(lcd_text(), 0.08)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    let v0 = s.song.as_ref().map_or(0.0, |song| f.of(song, &s.sel));
                    s.lcd.scrub = Some(Scrub {
                        field: f,
                        y0: un(e.position.y),
                        v0,
                        now: v0,
                        moved: false,
                    });
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(inner)
            .into_any_element()
    }

    /// The pointer moved with a scrub going: true when it was the LCD's.
    pub(super) fn lcd_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        if e.pressed_button.is_none() {
            // the button went up where no mouse-up reaches us (over the title bar): finish the scrub here
            if let Some(sc) = self.lcd.scrub.take() {
                if sc.moved {
                    self.lcd_send(sc.field, sc.now, cx);
                }
                cx.notify();
                return true;
            }
        }
        let Some(sc) = &mut self.lcd.scrub else { return false };
        let dy = sc.y0 - un(e.position.y);
        if dy.abs() >= 3.0 {
            sc.moved = true;
        }
        if sc.moved {
            sc.now = scrubbed(sc.field, sc.v0, dy);
        }
        cx.notify();
        true
    }

    /// The button went up after a scrub: send the new value, or (no movement) open the box. True when it was the LCD's.
    pub(super) fn lcd_up(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(sc) = self.lcd.scrub.take() else { return false };
        if sc.moved {
            self.lcd_send(sc.field, sc.now, cx);
        } else {
            self.lcd_type(sc.field, sc.v0, window, cx);
        }
        cx.notify();
        true
    }

    /// The field's type-in box, holding `v0`.
    fn lcd_type(&mut self, f: Field, v0: f64, window: &mut Window, cx: &mut Context<Self>) {
        self.lcd.typing = Some(f);
        self.lcd.typing_for.clone_from(&self.sel);
        self.lcd.typing_song.clone_from(&self.song_id);
        self.lcd.input.update(cx, |t, cx| t.set_text(&format!("{v0}"), cx));
        let h = gpui::Focusable::focus_handle(self.lcd.input.read(cx), cx);
        window.focus(&h, cx);
        cx.notify();
    }

    fn lcd_send(&mut self, f: Field, to: f64, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        if to == f.of(&s, &self.sel) || self.read_only() {
            return;
        }
        match f {
            Field::Bpm | Field::Beats => self.edit_song(f.key(), serde_json::json!(to), cx),
            Field::Gain => self.with_song(|s, sel, _| gain_ops(s, sel, Some(to - f.of(s, sel))), cx),
            Field::FadeIn | Field::FadeOut => self.with_song(
                |s, sel, _| fade_ops(s, sel, f == Field::FadeOut, (to - f.of(s, sel)) * s.beat()),
                cx,
            ),
        }
    }

    /// Enter in the LCD's box.
    pub(super) fn lcd_submit(&mut self, text: &str, cx: &mut Context<Self>) {
        let stale = self.lcd.typing_for != self.sel;
        if let Some(f) = self.lcd.typing.take()
            && (matches!(f, Field::Bpm | Field::Beats) || !stale)
        {
            let (lo, hi) = f.range();
            let typed = text
                .trim()
                .trim_end_matches(|c: char| c.is_alphabetic())
                .trim()
                .replace('−', "-");
            match typed.parse::<f64>() {
                Ok(v) if v.is_finite() => {
                    let v = if matches!(f, Field::Bpm | Field::Beats) {
                        v.round()
                    } else {
                        v
                    };
                    self.lcd_send(f, v.clamp(lo, hi), cx);
                }
                _ => self.status = Some(format!("Type a number from {lo} to {hi}.")),
            }
        }
        cx.notify();
    }
}

/// `range` (samples) with one end set to bar number `v` of the ⚙ fields, snapped to `step` and at least a step long.
/// `inclusive`: the end field names the last bar inside (Loop bars), not where it stops (Punch bars).
fn bar_end(range: (f64, f64), end: bool, v: f64, inclusive: bool, step: f64, bar: f64) -> (f64, f64) {
    let bars = v.clamp(1.0, 1000.0) - 1.0 + if end && inclusive { 1.0 } else { 0.0 };
    let at = (bars * bar / step).round() * step;
    if end {
        (range.0, at.max(range.0 + step))
    } else {
        (at, range.1.max(at + step))
    }
}

/// The ⚙ row while open: Loop from and through, Punch in and out, and the numbers last written into them.
pub(super) struct Bars {
    /// What had the keyboard when it opened: it gets it back.
    back: Option<gpui::FocusHandle>,
    pub(super) inputs: [Entity<TextInput>; 4],
    pub(super) name: Entity<TextInput>,
    /// The song's name as the box last heard it, and what was last sent from the box.
    pub(super) name_seen: std::cell::RefCell<(String, String)>,
    shown: std::cell::Cell<[f64; 4]>,
    /// Leaving a field applies it, as Enter does.
    _left: [Subscription; 4],
    _name_left: Subscription,
}

impl JamView {
    fn bar_ranges(&self, s: &Song) -> [(f64, f64); 2] {
        let bar = s.bar();
        let cycle = self.cycle.unwrap_or((0.0, 4.0 * bar));
        let punch = self.rec.range.unwrap_or(self.cycle.unwrap_or((0.0, 2.0 * bar)));
        [cycle, punch]
    }

    pub(super) fn toggle_bars(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.bars.is_some() {
            self.close_settings(window, cx);
            return;
        }
        let back = window.focused(cx);
        let me = cx.weak_entity();
        let inputs = [
            "Loop from bar",
            "Loop through bar",
            "Punch in at bar",
            "Punch out at bar",
        ];
        let inputs = inputs.map(|label| {
            let me = me.clone();
            cx.new(|cx| {
                TextInput::new(label, "", cx).on_submit(move |_, _, cx| {
                    let me = me.clone();
                    // after the key press: the field being submitted can't be read yet
                    cx.defer(move |cx| {
                        me.update(cx, Self::bars_apply).ok();
                    });
                })
            })
        });
        let left = inputs.each_ref().map(|i| {
            let f = i.read(cx).focus_handle(cx);
            cx.on_blur(&f, window, |s, _, cx| s.bars_apply(cx))
        });
        let me = cx.weak_entity();
        let name = cx.new(|cx| {
            TextInput::new("Song name", "", cx).on_submit(move |_, _, cx| {
                let me = me.clone();
                // after the key press, as the bar fields
                cx.defer(move |cx| {
                    me.update(cx, Self::name_apply).ok();
                });
            })
        });
        let f = name.read(cx).focus_handle(cx);
        let name_left = cx.on_blur(&f, window, |s, _, cx| s.name_apply(cx));
        self.bars = Some(Bars {
            back,
            name,
            name_seen: std::cell::RefCell::default(),
            inputs,
            shown: std::cell::Cell::new([0.0; 4]),
            _left: left,
            _name_left: name_left,
        });
    }

    /// Closes Song settings, keeping what was typed, and gives the keyboard back. Whether it was open.
    pub(super) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.bars.is_none() {
            return false;
        }
        self.name_apply(cx);
        if let Some(b) = self.bars.take() {
            window.focus(b.back.as_ref().unwrap_or(&self.focus), cx);
        }
        cx.notify();
        true
    }

    /// Applies every field that was changed since it was written (Enter in one, or leaving it).
    pub(super) fn bars_apply(&mut self, cx: &mut Context<Self>) {
        let (Some(b), Some(s)) = (&self.bars, self.song.clone()) else {
            return;
        };
        let shown = b.shown.get();
        let typed: Vec<(usize, String)> = (b.inputs.iter().enumerate())
            .map(|(i, f)| (i, f.read(cx).text().trim().to_owned()))
            .filter(|(i, t)| *t != shown[*i].to_string())
            .collect();
        if typed.is_empty() {
            return;
        }
        cx.notify();
        b.shown.set([0.0; 4]); // written again, as it was taken
        if self.rec.busy() {
            self.status = Some("The bars wait until the take ends.".into());
            return;
        }
        let bar = s.bar();
        for (at, text) in typed {
            let Some(v) = text.parse::<f64>().ok().filter(|v| v.is_finite()) else {
                self.status = Some("Type a bar number.".into());
                continue;
            };
            let [cycle, punch] = self.bar_ranges(&s);
            if at < 2 {
                self.cycle = Some(bar_end(cycle, at == 1, v.round(), true, bar, bar));
            } else {
                self.rec.range = Some(bar_end(punch, at == 3, v, false, s.beat(), bar));
            }
        }
    }

    pub(super) fn render_bars(&self, s: &Song, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let b = self.bars.as_ref()?;
        let [c, p] = self.bar_ranges(s);
        let bar = s.bar();
        let no = |x: f64| ((x / bar + 1.0) * 100.0).round() / 100.0;
        let now = [no(c.0), no(c.1) - 1.0, no(p.0), no(p.1)];
        let was = b.shown.replace(now);
        for (i, input) in b.inputs.iter().enumerate() {
            if was[i].to_bits() != now[i].to_bits() {
                input.update(cx, |t, cx| t.set_text(&now[i].to_string(), cx));
            }
        }
        let field = |i: usize| div().w(u(44.)).child(b.inputs[i].clone());
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .text_size(u(11.))
                .child("Loop bars")
                .child(field(0))
                .child("to")
                .child(field(1))
                .child(div().w(u(8.)))
                .child("Punch bars")
                .child(field(2))
                .child("out at")
                .child(field(3)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_numbers_set_one_end_and_keep_a_range() {
        // 4 beats of 100
        let (beat, bar) = (100.0, 400.0);
        assert_eq!(bar_end((0.0, 1600.0), false, 2.0, true, bar, bar), (400.0, 1600.0));
        assert_eq!(
            bar_end((0.0, 1600.0), true, 2.0, true, bar, bar),
            (0.0, 800.0),
            "through bar 2"
        );
        assert_eq!(
            bar_end((0.0, 400.0), false, 3.0, true, bar, bar),
            (800.0, 1200.0),
            "pushes the end"
        );
        assert_eq!(bar_end((800.0, 1600.0), true, 1.0, true, bar, bar), (800.0, 1200.0));
        assert_eq!(
            bar_end((0.0, 800.0), true, 2.5, false, beat, bar),
            (0.0, 600.0),
            "punch out mid bar"
        );
        assert_eq!(bar_end((0.0, 800.0), false, -3.0, false, beat, bar), (0.0, 800.0));
    }

    #[test]
    fn a_scrub_steps_every_four_pixels_inside_the_range() {
        assert_eq!(scrubbed(Field::Bpm, 120.0, 8.0), 122.0);
        assert_eq!(scrubbed(Field::Bpm, 120.0, -12.0), 117.0);
        assert_eq!(scrubbed(Field::Bpm, 295.0, 400.0), 300.0);
        assert_eq!(scrubbed(Field::Beats, 4.0, -400.0), 1.0);
    }
}
