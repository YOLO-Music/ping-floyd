//! A strip's settings popover.

use super::look;
use super::rows::{Rows, asks_remove};
use super::slots::{SharedId, walk};
use super::strip::compact;
use super::{AMBER, MixerWindow, Open, RED, chip, face, hex, icon_chip, sends, take_locked};
use crate::palette::pal;
use crate::views::{FocusNext, FocusPrev};
use crate::widgets::Slider;
use crate::widgets::a11y::focus_ring;
use crate::widgets::chip::radio_chip;
use crate::widgets::icon;
use crate::widgets::motion::{Enter, Motion as _, T_2};
use crate::widgets::notice::notice;
use crate::widgets::rename::Rename;
use crate::widgets::resets;
use crate::widgets::slider_capped;
use crate::widgets::switch::switch;
use crate::widgets::tokens::{R_MD, elev_3};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, Bounds, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Role, StatefulInteractiveElement,
    Styled, WeakEntity, Window, anchored, deferred, div, point, px, rgb, rgba,
};
use pf_core::{AudioDeviceVm, COLORS, MixerCommand as C, NoiseMode, StripVm};
use std::time::Instant;

/// The settings panel's width: Off, Standard and Strong side by side with room.
pub(super) const SETTINGS_W: f32 = 280.0;

/// The device line on the strip whose input it is: where it runs, why the buffer moved, and what went wrong (with
/// Retry).
pub(super) fn device_line(
    d: &AudioDeviceVm,
    id: pf_core::StripId,
    n: usize,
    this: &WeakEntity<MixerWindow>,
) -> impl IntoElement {
    let settings = this.clone();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .when(!d.text.is_empty(), |c| {
            c.child(
                // wraps: the whole of it can be read on the narrowest strip
                notice(("device", n), pal().muted, d.text.clone()),
            )
        })
        .when_some(d.buffer_note.clone(), |c, t| {
            c.child(notice(("buffer-note", n), AMBER, t))
        })
        .when_some(d.problem.clone(), |c, p| {
            c.child(
                notice(("device-problem", n), RED, p)
                    .role(Role::Button)
                    .focusable()
                    .tab_stop(true)
                    .map(focus_ring)
                    .line_clamp(2)
                    .on_click(move |_, _, cx| {
                        settings
                            .update(cx, |m, cx| {
                                if m.open != Some(Open::Settings(id)) {
                                    m.open_settings(id, cx);
                                }
                            })
                            .ok();
                    }),
            )
            .child(
                chip(
                    ("device-retry", n),
                    format!("Input {n}: open the device again"),
                    "Retry".into(),
                )
                .on_click(sends(this, C::Retry)),
            )
        })
}

/// A Low latency strip's device settings, in its settings under the well (its Buffer and Late slots open them):
/// how late you hear yourself, the buffer chips, What is Low latency?, Measure and the round trip.
pub(super) fn device_tools(
    d: &AudioDeviceVm,
    n: usize,
    taking: bool,
    this: &WeakEntity<MixerWindow>,
    help: bool,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .when_some(d.latency.clone(), |c, l| c.child(notice(("latency", n), pal().muted, l)))
        .child(
            div()
                .id(("buffers", n))
                .flex()
                .items_center()
                .gap_1()
                .role(Role::RadioGroup)
                .aria_label(format!("Input {n} buffer size in frames"))
                .children(pf_core::BUFFERS.iter().map(|&b| {
                    let on = d.buffer == b;
                    let chip = div()
                        .id(("buffer", n * 1000 + b as usize))
                        .role(Role::RadioButton)
                        .aria_label(format!("Input {n} buffer {b} frames"))
                        .aria_toggled(if on { accesskit::Toggled::True } else { accesskit::Toggled::False })
                        .focusable()
                        .tab_stop(true)
                        .map(|e| face(e, on).px_1())
                        .child(b.to_string());
                    take_locked(chip, taking, sends(this, C::Buffer(b)))
                }))
                .child(
                    chip(("low-help", n), "What is Low latency?".into(), "?".into()).on_click({
                        let t = this.clone();
                        move |_, _, cx| {
                            t.update(cx, |m, cx| {
                                m.help_low = !m.help_low;
                                cx.notify();
                            })
                            .ok();
                        }
                    }),
                ),
        )
        .when(help, |c| {
            c.child(notice(
                ("low-help-text", n),
                pal().muted,
                "Low latency sends an instrument straight from your interface so you hear it with almost no delay. A smaller buffer (64) is faster but needs a quicker computer; 128 is a safe start.".into(),
            ))
        })
        // Windows audio only: exclusive that clicks, or the choice back (today's native-strip.ts)
        .when_some(d.shared_choice, |c, shared| {
            c.child(
                chip(
                    ("shared-mode", n),
                    format!("Input {n} {}", if shared { "try exclusive mode" } else { "use shared mode" }),
                    if shared { "Try exclusive mode" } else { "Use shared mode" }.into(),
                )
                .on_click(sends(this, C::Shared(!shared))),
            )
        })
        .when(d.can_measure, |c| {
            c.child(take_locked(
                chip(
                    ("measure", n),
                    format!(
                        "Input {n} measure the round trip: a loud click on Out 1, for a cable back into this input"
                    ),
                    "Measure".into(),
                ),
                taking,
                sends(this, C::Measure),
            ))
        })
        .when_some(d.round_trip.clone(), |c, r| c.child(notice(("round-trip", n), pal().text, r)))
}

/// A live level on its own bar over a slider, on a −100 to 0 dB scale: neither covers the other.
pub(super) fn level_bar(db: f64) -> gpui::Div {
    #[allow(clippy::cast_possible_truncation)] // a width
    let w = ((db + 100.0) / 100.0).clamp(0.0, 1.0) as f32;
    let color = if db < -6.0 { look::LED_GREEN } else { look::LED_AMBER };
    div()
        .h(gpui::rems(6. / 16.))
        .flex_none()
        .rounded_full()
        .overflow_hidden()
        .bg(rgb(look::well_color()))
        .child(div().h_full().w(gpui::relative(w)).bg(rgb(color)))
}

impl MixerWindow {
    #[allow(clippy::too_many_arguments)] // one overlay
    pub(super) fn settings_panel(
        &self,
        s: &StripVm,
        i: usize,
        rows: Rows,
        strip: Bounds<Pixels>,
        closing: bool,
        this: &WeakEntity<MixerWindow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = s.id;
        let (t, button) = (this.clone(), self.opener_at.clone());
        let panel = self
            .settings(s, i, rows, this, window, cx)
            .on_mouse_down_out(move |e, _, cx| {
                if button.get().contains(&e.position) {
                    cx.stop_propagation(); // else the name's own button opens it again
                }
                t.update(cx, |m, cx| {
                    // not while it's already on its way out
                    if m.open == Some(Open::Settings(id)) {
                        m.toggle(Open::Settings(id), cx);
                    }
                })
                .ok();
            })
            .w(gpui::rems(SETTINGS_W / 16.))
            .max_h(window.viewport_size().height - px(16.))
            .overflow_y_scroll()
            .accessibility_id(crate::widgets::SCROLLS)
            .occlude()
            .p_2()
            .rounded(R_MD)
            .border_1()
            .border_color(rgba(pal().line_2))
            .shadow(elev_3())
            .bg(rgb(pal().deep))
            .enter(Enter::POPOVER, T_2)
            .leaving(closing);
        // right of the strip, or left where there's no room
        deferred(
            anchored()
                .attach(strip, Anchor::TopRight)
                .offset(point(px(4.), px(0.)))
                .snap_to_window_with_margin(px(8.))
                .child(panel),
        )
    }

    pub(super) fn open_settings(&mut self, id: pf_core::StripId, cx: &mut Context<Self>) {
        self.toggle(Open::Settings(id), cx);
    }

    /// The name field in the strip's settings ([`Rename`]).
    pub(super) fn rename_strip(&mut self, id: pf_core::StripId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.vm.strips.iter().find(|s| s.id == id) else {
            return;
        };
        window.focus(&self.root, cx); // what opened it is gone until the field is
        let field = Rename::new("Strip name", &s.name, window, cx, |m, keep, _, cx| {
            if keep {
                m.keep_name(cx);
            }
            m.name = None;
            cx.notify();
        });
        self.name = Some((id, field));
        self.new_field = true;
        cx.notify();
    }

    /// Sends what's typed in the name field, and puts the field away.
    pub(super) fn keep_name(&mut self, cx: &gpui::App) {
        if let Some((strip, field)) = self.name.take()
            && let Some(name) = field.value(cx)
        {
            self.send(C::Name { strip, name });
        }
    }

    /// The strip's settings, like a popover under its well: name, colour chips, trim, and a mic's gate over its
    /// live input level.
    #[allow(clippy::too_many_lines, clippy::many_single_char_names)] // one popover's element tree
    pub(super) fn settings(
        &self,
        s: &StripVm,
        i: usize,
        hidden: Rows,
        this: &WeakEntity<MixerWindow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let (id, n) = (s.id, s.number);
        let mut p = div()
            .id(("settings", id.0))
            .debug_selector(move || format!("settings-{}", id.0))
            .role(Role::Dialog)
            .aria_label(format!("Input {n} settings"))
            .track_focus(&self.focus.first)
            // Tab stays inside
            .on_action(cx.listener(|m, _: &FocusNext, w, cx| walk(&m.focus.first, false, w, cx)))
            .on_action(cx.listener(|m, _: &FocusPrev, w, cx| walk(&m.focus.first, true, w, cx)))
            .flex()
            .flex_col()
            .gap_1();
        p = p.child(match self.name.as_ref().filter(|(s, _)| *s == id) {
            Some((_, field)) => field.element(),
            None => chip(("rename-strip", id.0), format!("Rename input {n}"), s.name.clone())
                .on_click(cx.listener(move |m, _, w, cx| m.rename_strip(id, w, cx)))
                .into_any_element(),
        });
        let t = this.clone();
        let count = self.vm.strips.len();
        p = p.child(
            div()
                .flex()
                .flex_wrap() // a strip is narrow: Move right goes under Move left, each as wide as its line
                .gap_1()
                .child(
                    icon_chip(
                        ("move-left", id.0),
                        format!("Move input {n} left"),
                        "chevron-left",
                        "Move left",
                    )
                    .flex_auto()
                    .justify_center()
                    .aria_disabled(i == 0 || self.vm.taking)
                    .when(self.vm.taking, |d| d.opacity(0.4))
                    .on_click({
                        let t = t.clone();
                        move |_, _, cx| {
                            if i > 0 {
                                t.update(cx, |m, cx| m.move_strip(id, i - 1, cx)).ok();
                            }
                        }
                    }),
                )
                .child(
                    chip(
                        ("move-right", id.0),
                        format!("Move input {n} right"),
                        "Move right".into(),
                    )
                    .gap_1()
                    .flex_auto()
                    .justify_center()
                    .child(icon("chevron-right", 12., rgb(pal().text)))
                    .aria_disabled(i + 1 >= count || self.vm.taking)
                    .when(self.vm.taking, |d| d.opacity(0.4))
                    .on_click(move |_, _, cx| {
                        if i + 1 < count {
                            t.update(cx, |m, cx| m.move_strip(id, i + 1, cx)).ok();
                        }
                    }),
                ),
        );
        // all eight share one row, however narrow the strip
        let mut colors = div().flex().gap(gpui::rems(2. / 16.));
        for (name, c) in COLORS {
            let picked = s.color_name.as_deref() == Some(*name);
            colors = colors.child(
                div()
                    .id(SharedId::color(id.0, name))
                    .role(Role::RadioButton)
                    .aria_label(format!("Colour {name}"))
                    .aria_toggled(if picked {
                        accesskit::Toggled::True
                    } else {
                        accesskit::Toggled::False
                    })
                    .focusable()
                    .tab_stop(true)
                    .map(focus_ring)
                    .flex_1()
                    .h(gpui::rems(14. / 16.))
                    .bg(rgb(hex(c)))
                    .when(picked, |d| d.border_2().border_color(rgb(pal().text)))
                    .on_click(sends(
                        this,
                        C::Color {
                            strip: id,
                            color: (!picked).then(|| (*name).to_owned()),
                        },
                    )),
            );
        }
        p = p.child(colors);
        let t = this.clone();
        if self.clipping(id, Instant::now()) {
            p = p.child(
                div()
                    .id(("clip-say", id.0))
                    .role(Role::Alert)
                    .aria_label(super::CLIP_SAY)
                    .text_size(gpui::rems(11. / 16.))
                    .text_color(rgb(look::ink(RED)))
                    .child(super::CLIP_SAY),
            );
        }
        let input = self.inputs.get(i).copied().unwrap_or(super::meter::SILENT_DB);
        p = p
            .child(
                div()
                    .text_size(gpui::rems(11. / 16.))
                    .child(format!("Trim {}", s.trim_text)),
            )
            // the live input as the trim leaves it, so its level can be set by eye
            .child(level_bar(input + f64::from(s.trim_db)))
            .child(resets(
                slider_capped(
                    ("trim-slider", id.0),
                    &format!("Input {n} trim"),
                    f64::from(s.trim_db),
                    Slider {
                        min: -24.0,
                        max: 24.0,
                        step: 0.5,
                    },
                    move |v, _, cx| {
                        t.update(cx, |m, _| {
                            m.send(C::Trim {
                                strip: id,
                                db: v as f32,
                            });
                        })
                        .ok();
                    },
                    window,
                    cx,
                    pal().accent,
                )
                .w_full()
                .flex_none(),
                {
                    let t = this.clone();
                    move |_, cx| {
                        t.update(cx, |m, _| m.send(C::Trim { strip: id, db: 0.0 })).ok();
                    }
                },
            ));
        if let Some(g) = &s.gate {
            let t = this.clone();
            p = p
                .child(div().text_size(gpui::rems(11. / 16.)).child("Noise suppression"))
                .child(
                    div()
                        .id(("noise-group", id.0))
                        .role(Role::RadioGroup)
                        .aria_label(format!("Input {n} noise suppression"))
                        .flex()
                        .gap(gpui::rems(2. / 16.))
                        .children(
                            [
                                (NoiseMode::Off, "Off"),
                                (NoiseMode::Standard, "Standard"),
                                (NoiseMode::Strong, "Strong"),
                            ]
                            .map(|(mode, text)| {
                                radio_chip(
                                    ("noise", id.0 * 3 + mode as u32),
                                    format!("Input {n} noise suppression {text}"),
                                    text,
                                    g.noise == mode,
                                )
                                .on_click(sends(this, C::Noise { strip: id, mode }))
                            }),
                        ),
                )
                .child(
                    div()
                        .text_size(gpui::rems(10. / 16.))
                        .text_color(rgb(pal().muted))
                        .child(match g.noise {
                            NoiseMode::Off => "Your mic as it is, for music",
                            NoiseMode::Standard => "Takes out steady noise like fans",
                            NoiseMode::Strong => "Also keys and barking; 10 ms later",
                        }),
                )
                .child(switch(
                    ("gate-on", id.0),
                    "Noise gate",
                    "",
                    g.on,
                    sends(this, C::Gate { strip: id, on: !g.on }),
                ))
                .child(
                    div()
                        .text_size(gpui::rems(11. / 16.))
                        .child(format!("Threshold {}", g.threshold_text)),
                )
                // the live input on the threshold's own scale, like Discord's input sensitivity
                .child(level_bar(input))
                .child(resets(
                    slider_capped(
                        ("threshold", id.0),
                        &format!("Input {n} gate threshold"),
                        f64::from(g.threshold_db),
                        Slider {
                            min: -100.0,
                            max: 0.0,
                            step: 1.0,
                        },
                        move |v, _, cx| {
                            t.update(cx, |m, _| {
                                m.send(C::Threshold {
                                    strip: id,
                                    db: v as f32,
                                });
                            })
                            .ok();
                        },
                        window,
                        cx,
                        pal().accent,
                    )
                    .w_full()
                    .flex_none(),
                    {
                        let t = this.clone();
                        move |_, cx| {
                            t.update(cx, |m, _| m.send(C::Threshold { strip: id, db: -50.0 })).ok();
                        }
                    },
                ));
        }
        if let Some(d) = s.device.as_ref().filter(|_| s.low_latency) {
            p = p.child(device_tools(d, n, self.vm.taking, this, self.help_low));
        }
        p = p.child(self.rows(s, i, hidden, this, cx));
        if hidden.pan {
            p = p.child(Self::pan(s, this, window, cx));
        }
        {
            let t = this.clone();
            let fx = s.slots.iter().any(|x| x.uid.is_some()); // they go with it
            p = p.child(self.strip_presets(s, this)).child(
                chip(
                    ("reset", id.0),
                    format!(
                        "Reset input {n}{}",
                        if fx {
                            ": removes its effects and their settings"
                        } else {
                            ""
                        }
                    ),
                    if self.resetting != Some(id) {
                        "Reset strip…"
                    } else if fx {
                        "Remove effects and reset"
                    } else {
                        "Reset for good"
                    }
                    .into(),
                )
                .debug_selector(move || format!("reset-{}", id.0))
                .on_click(move |_, _, cx| {
                    t.update(cx, |m, cx| {
                        if m.resetting == Some(id) {
                            m.resetting = None;
                            m.send(C::ResetStrip(id));
                        } else {
                            m.resetting = Some(id);
                        }
                        cx.notify();
                    })
                    .ok();
                }),
            );
            // why a press does nothing, where it's pressed
            p = p.when(self.vm.taking, |p| {
                p.child(
                    div()
                        .text_size(gpui::rems(11. / 16.))
                        .text_color(rgb(pal().muted))
                        .debug_selector(|| "take-first".into())
                        .child("Stop the take first"),
                )
            });
        }
        // a compact strip has no room for its ×
        if compact(window) && s.removable && !self.vm.taking {
            p = p.child(
                chip(("remove-in", id.0), format!("Remove input {n}"), "Remove input".into())
                    .on_click(asks_remove(this, id)),
            );
        }
        p
    }
}
