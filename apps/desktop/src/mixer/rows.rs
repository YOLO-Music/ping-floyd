//! A strip's rows above the pan: which fit, and each of them.

use super::FluentBuilder;
use super::look;
use super::settings::device_line;
use super::slots::actions;
use super::strip::{SLOT_H, compact, zoom};
use super::{AMBER, GREEN, MixerWindow, Open, RED, chip, lamp, sends, take_locked};
use crate::palette::pal;
use crate::widgets::a11y::focus_ring;
use crate::widgets::notice::notice;
use gpui::{
    Context, InteractiveElement, ParentElement, Role, StatefulInteractiveElement, Styled, WeakEntity, Window, div, px,
    rgb,
};
use pf_core::{MixerCommand as C, NoiseMode, SlotAt, StripVm};
use std::time::Instant;

/// What a strip shows besides its rows and fader, at 100%: title bar, toolbar, head, peak and foot.
pub(super) const AROUND: f32 = 256.0;

/// The same for a compact strip.
pub(super) const AROUND_C: f32 = 214.0;

/// Why a lone plain input's fader is off.
pub(super) const LONE: &str = "One input goes to the call as it is. Add an input to mix";

/// What a muted Low latency strip says (today's).
pub(super) const MUTED: &str = "Muted: friends can't hear your guitar";

/// With Send off too, Unmute alone wouldn't be heard.
pub(super) const MUTED_AND_OFF: &str = "Muted, and Send is off: friends can't hear your guitar";

/// The device button: the device and its input, two lines.
pub(super) const PICK_H: f32 = 40.0;

/// How many of a strip's rows fit a window `height` (at 100% zoom), most important first (mic, noise and gate,
/// effects, pan, channels, Low latency, track, the status line), and the height of everything but the fader then.
/// The same rule at every height, and for every strip, so their faders line up.
pub(super) fn fit_rows(height: f32, compact: bool, slots: usize) -> (usize, f32) {
    // the fader's height a row has to leave
    let (mut taken, fader) = if compact { (AROUND_C, 100.) } else { (AROUND, 130.) };
    #[allow(clippy::cast_precision_loss)] // a few
    let effects = 8. + SLOT_H * slots as f32;
    // four values go two by two
    let well = if compact { 40. } else { 76. };
    let shown = [PICK_H, well, effects, 38., 30., 22., 22.]
        .iter()
        .take_while(|&&row| {
            let fits = taken + row + fader <= height;
            if fits {
                taken += row;
            }
            fits
        })
        .count();
    (shown, taken)
}

/// Which of a strip's parts are drawn here: on the strip, or (the others) in its settings.
#[derive(Clone, Copy)]
#[allow(clippy::struct_excessive_bools)] // independent parts, each shown here or not
pub(super) struct Rows {
    pub(super) mic: bool,
    pub(super) noise: bool,
    pub(super) effects: bool,
    pub(super) pan: bool,
    pub(super) latency: bool,
    pub(super) track: bool,
    /// One line of what the strip has to say; the whole of it is in the settings.
    pub(super) say: bool,
    /// Here are the settings: everything said, in full.
    pub(super) settings: bool,
    /// The well holds every value (else Gate and Noise); in the settings: Auto isn't on the strip.
    pub(super) all_values: bool,
    /// Empty slots the rack shows past its own (a tall window).
    pub(super) spare: usize,
}

impl Rows {
    pub(super) fn others(self) -> Self {
        Self {
            spare: self.spare,
            mic: !self.mic,
            noise: !self.noise,
            effects: !self.effects,
            pan: !self.pan,
            latency: !self.latency,
            track: !self.track,
            say: false,
            settings: true,
            all_values: !(self.noise && self.all_values),
        }
    }
}

/// A processing-well slot: an LED and a value (mixer.js `.set-slot`).
pub(super) fn set_slot(
    id: impl Into<gpui::ElementId>,
    label: String,
    name: &'static str,
    lit: bool,
    value: &str,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .focusable()
        .tab_stop(true)
        .map(focus_ring)
        .flex_basis(gpui::relative(0.4)) // two to a row, whatever the strip's width; a lone one takes it all
        .flex_grow(1.)
        .min_w(px(0.))
        .overflow_hidden()
        .whitespace_nowrap()
        .flex()
        .flex_col()
        .px(gpui::rems(3. / 16.))
        .py(gpui::rems(2. / 16.))
        .bg(rgb(pal().bg))
        .text_size(gpui::rems(10. / 16.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(gpui::rems(2. / 16.))
                .child(
                    div()
                        .flex_none()
                        .size(gpui::rems(5. / 16.))
                        .rounded_full()
                        .bg(rgb(if lit { look::ink(GREEN) } else { pal().row })),
                )
                .child(name),
        )
        // the unit is the label's: "−50", not "−50 dB", so three fit a strip
        .child(
            div()
                .text_color(rgb(pal().muted))
                .child(value.trim_end_matches(" dB").to_owned()),
        )
}

/// A strip's × (and its "Remove input"): asks first when the strip has plug-ins.
pub(super) fn asks_remove(
    this: &WeakEntity<MixerWindow>,
    id: pf_core::StripId,
) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static {
    let this = this.clone();
    move |_, w, cx| {
        this.update(cx, |m, cx| {
            let count = m.plug_ins(id);
            let number = m.vm.strips.iter().find(|s| s.id == id).map_or(0, |s| s.number);
            if count == 0 {
                m.send(C::Remove(id));
            } else {
                let them = if count == 1 {
                    "its plug-in and its settings".to_owned()
                } else {
                    format!("its {count} plug-ins and their settings")
                };
                let text = format!("Remove input {number}? It goes with {them}.");
                m.ask(text, "Remove input", move |m, _| m.send(C::Remove(id)), w, cx);
            }
        })
        .ok();
    }
}

impl MixerWindow {
    /// How many rows the strips show in this window, and the height at 100% of all but their faders.
    pub(super) fn fit(&self, window: &Window) -> (usize, f32) {
        let slots = self.vm.strips.iter().map(|s| s.slots_shown).max().unwrap_or(1);
        let height = f32::from(window.viewport_size().height) / zoom(window);
        fit_rows(height, compact(window), slots)
    }

    /// A strip's rows between its head and pan. `show`: which of them; on the strip those that fit, in its settings
    /// the others.
    #[allow(clippy::too_many_lines)] // one column's element tree, top to bottom
    pub(super) fn rows(
        &self,
        s: &StripVm,
        i: usize,
        show: Rows,
        this: &WeakEntity<MixerWindow>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let (id, n) = (s.id, s.number);
        let mut mid = div().flex().flex_col().gap_1();
        if show.mic {
            mid = mid.child(self.source(s, cx));
        }
        if show.settings && s.daw {
            mid = mid.child(self.daw_help(s, i));
        }
        if show.latency && s.can_low_latency {
            let lamp = lamp(
                ("ll", id.0),
                format!("Input {n} low latency"),
                "Low latency",
                s.low_latency,
                pal().accent,
            )
            .flex_none();
            let click = sends(
                this,
                C::LowLatency {
                    strip: id,
                    on: !s.low_latency,
                },
            );
            mid = mid.child(take_locked(lamp, self.vm.taking, click));
        }
        // its track, and Direct for a lone plain mic (today's chip where the readout was)
        if show.track {
            mid = mid.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(gpui::rems(10. / 16.))
                    .text_color(rgb(pal().muted))
                    .child(s.track_text.clone())
                    .when(s.direct, |r| {
                        r.child(
                            div()
                                .id(("direct", id.0))
                                .role(Role::Status)
                                .aria_label(format!("Input {n}: sent direct, no mixing. Add an input to mix"))
                                .px_1()
                                .rounded(px(4.))
                                .bg(rgb(look::mix(pal().panel, pal().accent, 0.25)))
                                .text_color(rgb(pal().text))
                                .child("Direct"),
                        )
                    })
                    // DRY (today's #639): lit while its jam takes also keep a dry copy; one click toggles it
                    .children(s.record_dry.map(|on| {
                        div()
                            .id(("dry", id.0))
                            .role(Role::Switch)
                            .aria_label(format!(
                                "Input {n} dry copy: jam takes also record the input before the rack, to re-amp later"
                            ))
                            .aria_toggled(if on {
                                accesskit::Toggled::True
                            } else {
                                accesskit::Toggled::False
                            })
                            .focusable()
                            .tab_stop(true)
                            .map(focus_ring)
                            .px_1()
                            .rounded(px(4.))
                            .font_weight(gpui::FontWeight::BOLD)
                            .bg(if on {
                                look::tint(GREEN, 0.35)
                            } else {
                                rgb(pal().row).into()
                            })
                            .text_color(rgb(if on { pal().text } else { pal().muted }))
                            .child("DRY")
                            .on_click(sends(this, C::RecordDry { strip: id, on: !on }))
                    })),
            );
        }

        // the processing well: Trim and (mic strips) Gate, each an LED and a value that opens the settings (a compact
        // strip has room for Gate and Noise); Trim goes red saying Clipping while the interface clips before it (its
        // popover says what to turn down). The settings have their own slider, switch and chips, so only Auto there.
        let strip = !show.settings && show.noise;
        let all = strip && show.all_values;
        let auto = if show.settings { show.all_values } else { all };
        if strip || auto {
            let clip = self.clipping(id, Instant::now());
            let hot = !clip && self.hot(id, Instant::now());
            // an input with no gate has Trim, Buffer and Late: a third each
            let thirds = |d: gpui::Stateful<gpui::Div>| {
                if s.gate.is_none() {
                    d.flex_basis(gpui::relative(0.3))
                } else {
                    d
                }
            };
            let trim = if clip { "Clipping" } else { s.trim_text.as_str() };
            let mut well = div()
                .debug_selector(move || format!("well-{}", id.0))
                .flex()
                .flex_wrap() // four go two by two
                .gap(px(1.));
            // (an input with no gate keeps Trim on a compact strip: it's all its well has)
            if all || (strip && s.gate.is_none()) {
                well = well.child(
                    set_slot(
                        ("trim", id.0),
                        format!("Input {n} trim: {trim}{}", if hot { ", running hot" } else { "" }),
                        "Trim",
                        s.trim_db.abs() > 0.0,
                        trim,
                    )
                    .map(thirds)
                    .when(clip, |d| d.bg(look::tint(RED, 0.35)))
                    .when(hot, |d| d.bg(look::tint(AMBER, 0.35)))
                    .on_click(cx.listener(move |m, _, _, cx| m.open_settings(id, cx))),
                );
            }
            if let Some(g) = s.gate.as_ref().filter(|_| strip) {
                well = well.child(
                    set_slot(
                        ("gate", id.0),
                        format!("Input {n} gate: {}", if g.on { "on" } else { "off" }),
                        "Gate",
                        g.on,
                        &g.text,
                    )
                    .on_click(cx.listener(move |m, _, _, cx| m.open_settings(id, cx))),
                );
            }
            if let Some(g) = s.gate.as_ref().filter(|_| auto) {
                // Auto level: a toggle right here, showing the gain it applies now
                let on = g.auto_level;
                let db = if on {
                    self.auto_db.get(i).copied().unwrap_or(0.0).round()
                } else {
                    0.0
                };
                let sign = if db > 0.0 {
                    "+"
                } else if db < 0.0 {
                    "−"
                } else {
                    ""
                };
                let value = if on {
                    format!("{sign}{:.0} dB", db.abs())
                } else {
                    "Off".to_owned()
                };
                well = well.child(
                    set_slot(
                        ("auto", id.0),
                        format!("Input {n} auto level: {value}"),
                        "Auto",
                        on,
                        &value,
                    )
                    .role(Role::Switch)
                    .aria_toggled(if on {
                        accesskit::Toggled::True
                    } else {
                        accesskit::Toggled::False
                    })
                    .on_click(sends(this, C::AutoLevel { strip: id, on: !on })),
                );
            }
            if let Some(g) = s.gate.as_ref().filter(|_| strip) {
                let (value, short) = match g.noise {
                    NoiseMode::Off => ("off", "Off"),
                    NoiseMode::Standard => ("Standard", "Std"),
                    NoiseMode::Strong => ("Strong", "Strong"),
                };
                well = well.child(
                    set_slot(
                        ("noise-slot", id.0),
                        format!("Input {n} noise: {value}"),
                        "Noise",
                        g.noise != NoiseMode::Off,
                        short,
                    )
                    .on_click(cx.listener(move |m, _, _, cx| m.open_settings(id, cx))),
                );
            }
            // a Low latency strip's buffer and how late you hear yourself, as slots (today's); their chips in settings
            if let Some(d) = s.device.as_ref().filter(|_| s.low_latency && all) {
                well = well
                    .child(
                        set_slot(
                            ("buffer-slot", id.0),
                            format!("Input {n} buffer: {} frames", d.buffer),
                            "Buffer",
                            d.buffer_note.is_some(),
                            &d.buffer.to_string(),
                        )
                        .map(thirds)
                        .on_click(cx.listener(move |m, _, _, cx| m.open_settings(id, cx))),
                    )
                    .child(
                        set_slot(
                            ("late", id.0),
                            d.latency
                                .clone()
                                .unwrap_or_else(|| format!("Input {n}: how late you hear yourself")),
                            "Late",
                            d.late.is_some(),
                            d.late.as_deref().unwrap_or("–"),
                        )
                        .map(thirds)
                        .on_click(cx.listener(move |m, _, _, cx| m.open_settings(id, cx))),
                    );
            }
            mid = mid.child(well);
        }

        if show.effects {
            // the rack: filled slots and one empty below, Logic-style
            let mut rack = look::well()
                .p(px(2.))
                .id(("rack", id.0))
                .debug_selector(move || format!("rack-{}", id.0))
                .role(Role::List)
                .aria_label(format!("Input {n} inserts"))
                .flex()
                .flex_col()
                .gap(gpui::rems(2. / 16.));
            for slot in s.slots.iter().take(s.slots_shown + show.spare) {
                let at = SlotAt {
                    strip: id,
                    slot: slot.index,
                };
                rack = rack.child(self.slot_row(s, slot, at, this, cx));
                match self.open {
                    Some(Open::Actions(o)) if o == at => {
                        rack = rack.child(actions(slot, at, n, this, &self.focus.first));
                    }
                    Some(Open::Picker(o)) if o == at => rack = rack.child(self.picker(at, n, this)),
                    _ => {}
                }
            }
            // the lower half sits on the strip's foot, so every fader lines up whatever each rack holds
            mid = mid.child(rack);
        }
        if show.say {
            mid = mid.children(self.say_line(s, i, cx));
        }
        if !show.settings {
            return mid;
        }
        // why a slot is red: a crash or a failed load changes the sound
        for slot in s.slots.iter().take(s.slots_shown) {
            if let Some(p) = &slot.problem {
                mid = mid.child(notice(("slot-problem", n * 100 + slot.index), RED, p.clone()));
            }
        }
        if let Some(t) = &s.status {
            mid = mid.child(
                div()
                    .id(("rack-status", id.0))
                    .role(Role::Status)
                    .aria_label(format!("Input {n}: {t}"))
                    .text_size(gpui::rems(10. / 16.))
                    .text_color(rgb(pal().muted))
                    .child(t.clone()),
            );
        }
        if s.lone {
            mid = mid.child(notice(("lone", n), pal().muted, LONE.into()));
        }
        if let Some(note) = &s.note {
            mid = mid.child(
                div()
                    .id(("note", id.0))
                    .role(Role::Status)
                    .text_size(gpui::rems(11. / 16.))
                    .text_color(rgb(look::ink(AMBER)))
                    .child(note.clone()),
            );
        }
        if let Some(d) = &s.device {
            mid = mid.child(device_line(d, id, n, this));
        }
        if s.low_latency && s.mute {
            let muted = if s.send { MUTED } else { MUTED_AND_OFF };
            mid = mid
                .child(
                    div()
                        .id(("muted", id.0))
                        .role(Role::Status)
                        .aria_label(format!("Input {n}: {muted}"))
                        .text_size(gpui::rems(11. / 16.))
                        .text_color(rgb(look::ink(AMBER)))
                        .child(muted),
                )
                .child(
                    chip(("unmute", id.0), format!("Unmute input {n}"), "Unmute".into())
                        .on_click(sends(this, C::Mute { strip: id, on: false })),
                );
        }
        mid
    }

    /// The one line a strip has room for: what matters most of what it has to say. A press opens the settings,
    /// where all of it is.
    pub(super) fn say_line(&self, s: &StripVm, i: usize, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let (id, n) = (s.id, s.number);
        let device = s.device.as_ref();
        let heard = self.meters.get(i).is_some_and(|m| m.max_db > -50.0);
        let slot = s.slots.iter().take(s.slots_shown).find_map(|x| x.problem.clone());
        let muted = (s.low_latency && s.mute).then(|| if s.send { MUTED } else { MUTED_AND_OFF }.to_owned());
        let warn = (s.note.clone())
            .or_else(|| device.and_then(|d| d.problem.clone()))
            .or(muted)
            .or(slot)
            .or_else(|| s.hear_warning.clone())
            .or_else(|| device.and_then(|d| d.buffer_note.clone()))
            .or_else(|| (s.daw && !heard).then(|| "Press play in your DAW…".to_owned()));
        let color = if warn.is_some() { look::ink(AMBER) } else { pal().muted };
        let text = warn
            .or_else(|| s.status.clone())
            .or_else(|| s.daw.then(|| "DAW signal\u{a0}✓".to_owned()))
            // what runs is on the button: the rest of the device's line is said here
            .or_else(|| {
                device
                    .map(|d| d.text.clone())
                    .filter(|t| !t.is_empty() && !t.starts_with("Running on"))
            })?;
        Some(
            div()
                .id(("say", id.0))
                .role(Role::Button)
                .aria_label(format!("Input {n}: {text}"))
                .focusable()
                .tab_stop(true)
                .map(focus_ring)
                .flex_none()
                .truncate()
                .text_size(gpui::rems(11. / 16.))
                .text_color(rgb(color))
                .child(text.clone())
                .tooltip(crate::widgets::tooltip::tip(text))
                .on_click(cx.listener(move |m, _, _, cx| {
                    if m.open != Some(Open::Settings(id)) {
                        m.open_settings(id, cx);
                    }
                })),
        )
    }
}
