//! The control bar's LCD fields (#1194): drag the tempo or the meter up and down to scrub it, click it to type a value.
//! A scrub sends one `edit` op when the button goes up; the display follows the pointer meanwhile.

use gpui::{
    AppContext as _, Context, CursorStyle, Entity, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
};
use pf_core::jam::state::JamCmd;

use super::model::Song;
use super::{JamView, LCD_TEXT, u, un};
use crate::mixer::look::tint;
use crate::widgets::TextInput;

/// A field of the LCD that can be edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Bpm,
    Beats,
}

impl Field {
    fn range(self) -> (f64, f64) {
        match self {
            Self::Bpm => (30.0, 300.0),
            Self::Beats => (1.0, 12.0),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Bpm => "bpm",
            Self::Beats => "beats",
        }
    }

    fn of(self, s: &Song) -> f64 {
        match self {
            Self::Bpm => s.bpm,
            Self::Beats => s.beats,
        }
        .round()
    }
}

/// A scrub in progress.
struct Scrub {
    field: Field,
    y0: f32,
    v0: f64,
    now: f64,
    moved: bool,
}

/// The LCD's editing state in the view.
pub(super) struct Lcd {
    input: Entity<TextInput>,
    scrub: Option<Scrub>,
    typing: Option<Field>,
}

impl Lcd {
    pub fn new(cx: &mut Context<JamView>) -> Self {
        let me = cx.weak_entity();
        let input = cx.new(|cx| {
            TextInput::new("Value", "", cx).on_submit(move |t, _, cx| {
                let t = t.to_owned();
                me.update(cx, |s, cx| s.lcd_submit(&t, cx)).ok();
            })
        });
        Self {
            input,
            scrub: None,
            typing: None,
        }
    }
}

/// `v` scrubbed by `dy` pixels (up is more: one step for every 4 px), kept in the field's range.
fn scrubbed(field: Field, v0: f64, dy: f32) -> f64 {
    let (lo, hi) = field.range();
    (v0 + f64::from(dy / 4.0).round()).clamp(lo, hi)
}

impl JamView {
    /// The value the LCD shows for `f`: the scrub's while it runs.
    pub(super) fn lcd_value(&self, f: Field, s: &Song) -> f64 {
        match &self.lcd.scrub {
            Some(sc) if sc.field == f => sc.now,
            _ => f.of(s),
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
                        s.lcd.typing = None;
                        window.focus(&s.focus, cx);
                        cx.stop_propagation();
                        cx.notify();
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
            .role(Role::Button)
            .aria_label(SharedString::from(format!(
                "{}: drag up or down to change, click to type",
                f.key()
            )))
            .cursor(CursorStyle::ResizeUpDown)
            .rounded(u(4.))
            .hover(|d| d.bg(tint(LCD_TEXT, 0.08)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    let v0 = s.song.as_ref().map_or(0.0, |song| f.of(song));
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
                    self.lcd_send(sc.field, sc.now);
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
            self.lcd_send(sc.field, sc.now);
        } else {
            self.lcd.typing = Some(sc.field);
            self.lcd.input.update(cx, |t, cx| t.set_text(&format!("{}", sc.v0), cx));
            let h = gpui::Focusable::focus_handle(self.lcd.input.read(cx), cx);
            window.focus(&h, cx);
        }
        cx.notify();
        true
    }

    fn lcd_send(&mut self, f: Field, to: f64) {
        let Some(s) = self.song.clone() else { return };
        if to != f.of(&s) && !self.read_only() {
            self.send(JamCmd::Op(serde_json::json!({ "do": "edit", f.key(): to })));
        }
    }

    /// Enter in the LCD's box.
    pub(super) fn lcd_submit(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(f) = self.lcd.typing.take() {
            let (lo, hi) = f.range();
            match text.trim().parse::<f64>() {
                Ok(v) if v.is_finite() => self.lcd_send(f, v.round().clamp(lo, hi)),
                _ => self.status = Some(format!("Type a number from {lo} to {hi}.")),
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scrub_steps_every_four_pixels_inside_the_range() {
        assert_eq!(scrubbed(Field::Bpm, 120.0, 8.0), 122.0);
        assert_eq!(scrubbed(Field::Bpm, 120.0, -12.0), 117.0);
        assert_eq!(scrubbed(Field::Bpm, 295.0, 400.0), 300.0);
        assert_eq!(scrubbed(Field::Beats, 4.0, -400.0), 1.0);
    }
}
