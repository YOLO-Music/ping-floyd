//! One channel strip, top to bottom: head (grip, name, ×), source, the Low latency lamp, the processing
//! well (Trim, Gate), the 15 insert slots (Logic-style), pan, the fader with its meter, the lamps, the note.
use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, AppContext as _, Bounds, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Role,
    StatefulInteractiveElement, Styled, WeakEntity, Window, anchored, deferred, div, point, px, rgb,
};
use pf_core::{AudioDeviceVm, COLORS, MixerCommand as C, NoiseMode, SlotAt, SlotVm, StripVm};

use super::look;
use super::{
    AMBER, DragSlot, DragStrip, GREEN, Ghost, MixerWindow, Open, RED, chip, face, hex, icon_chip, lamp, menu_row,
    sends, take_locked, twin_number, x_chip,
};
use crate::palette::pal;
use crate::views::{FocusNext, FocusPrev};
use crate::widgets::a11y::{disclosure, focus_ring};
use crate::widgets::fader::{fader, scale_at};
use crate::widgets::icon;
use crate::widgets::notice::notice;
use crate::widgets::slider_capped;
pub(super) use crate::widgets::strip::{fader_value, fader_zone, foot, frame, head_name, pan_row, peak_readout, plate};
use crate::widgets::switch::switch;
use crate::widgets::{Slider, TextInput};

/// A strip's width: every strip is this wide, so they line up.
pub(super) const WIDTH: f32 = 116.0;
/// How wide a strip grows when the lane has room.
pub(super) const WIDEST: f32 = 140.0;
/// A compact strip's width (the fader, its scale and the meter take 80 of it).
pub(super) const COMPACT_W: f32 = 92.0;
/// Below this window height strips go narrow and their foot short: the fader, meter, name, Mute and Hear, with
/// small lamps for Send and Solo.
const COMPACT_BELOW: f32 = 600.0;
/// What a strip shows besides its rows and fader, at 100%: title bar, toolbar, head, peak and foot.
const AROUND: f32 = 256.0;
/// The same for a compact strip.
const AROUND_C: f32 = 214.0;
/// The settings panel's width: Off, Standard and Strong side by side with room.
const SETTINGS_W: f32 = 280.0;

/// How many of a strip's rows fit a window `height` (at 100% zoom), most important first (mic, noise and gate,
/// effects, pan, channels, Low latency, track, the status line), and the height of everything but the fader then.
/// The same rule at every height, and for every strip, so their faders line up.
pub(super) fn fit_rows(height: f32, compact: bool, slots: usize, channels: usize) -> (usize, f32) {
    // the fader's height a row has to leave
    let (mut taken, fader) = if compact { (AROUND_C, 100.) } else { (AROUND, 130.) };
    #[allow(clippy::cast_precision_loss)] // a few
    let (effects, chips) = (8. + 28. * slots as f32, 26. * channels.div_ceil(2) as f32);
    // four values go two by two
    let well = if compact { 40. } else { 76. };
    let shown = [28., well, effects, 38., chips, 30., 22., 22.]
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
struct Rows {
    mic: bool,
    noise: bool,
    effects: bool,
    pan: bool,
    channels: bool,
    latency: bool,
    track: bool,
    /// One line of what the strip has to say; the whole of it is in the settings.
    say: bool,
    /// Here are the settings: everything said, in full.
    settings: bool,
    /// The well holds every value (else Gate and Noise); in the settings: Auto isn't on the strip.
    all_values: bool,
}

impl Rows {
    fn others(self) -> Self {
        Self {
            mic: !self.mic,
            noise: !self.noise,
            effects: !self.effects,
            pan: !self.pan,
            channels: !self.channels,
            latency: !self.latency,
            track: !self.track,
            say: false,
            settings: true,
            all_values: !(self.noise && self.all_values),
        }
    }
}

/// Keeps `at` where its parent is drawn, for what opens beside it. `redraw`: it's open, so follow a move.
fn mark(at: Rc<Cell<Bounds<Pixels>>>, redraw: bool) -> impl IntoElement {
    let keep = move |b, window: &mut Window, _: &mut gpui::App| {
        if at.replace(b) != b && redraw {
            window.request_animation_frame();
        }
    };
    // inset: without it an absolute child starts where it would have flowed, not over its parent (#1442)
    gpui::canvas(keep, |_, (), _, _| {}).absolute().inset_0().size_full()
}

/// Why a lone plain input's fader is off.
const LONE: &str = "One input goes to the call as it is. Add an input to mix";
/// What a muted Low latency strip says (today's).
const MUTED: &str = "Muted: friends can't hear your guitar";
/// With Send off too, Unmute alone wouldn't be heard.
const MUTED_AND_OFF: &str = "Muted, and Send is off: friends can't hear your guitar";

/// The app's zoom: text is in rems, so the strips' widths grow with it.
pub(super) fn zoom(window: &Window) -> f32 {
    f32::from(window.rem_size()) / 16.
}

/// Whether the window is short enough for compact strips (by size, no setting).
pub(super) fn compact(window: &Window) -> bool {
    f32::from(window.viewport_size().height) < COMPACT_BELOW
}

/// A small state lamp of a compact strip: it says what the hidden rows would.
fn tag(id: (&'static str, u32), label: String, text: &'static str, color: u32) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(label)
        .px_1()
        .h(px(look::TAG_H))
        .flex()
        .items_center()
        .rounded(px(4.))
        .text_size(px(10.))
        .font_weight(gpui::FontWeight::BOLD)
        .bg(look::tint(color, 0.35))
        .text_color(rgb(pal().text))
        .child(text)
}

impl MixerWindow {
    #[allow(clippy::too_many_lines, clippy::many_single_char_names)] // one strip's element tree, top to bottom
    pub(super) fn render_strip(
        &mut self,
        i: usize,
        this: &WeakEntity<MixerWindow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let s = self.vm.strips[i].clone();
        let n = s.number;
        let id = s.id;
        let count = self.vm.strips.len();
        // compact: the rows below the surface show only while the strip's settings are open
        let compact = compact(window);
        let full = !compact;
        let open = self.open == Some(Open::Settings(id));
        // a slot's menu or picker shows in the rack, and the mic list under its button, whatever fits
        let slot_open = matches!(self.open, Some(Open::Actions(at) | Open::Picker(at)) if at.strip == id);
        let fit = self.fit(window).0;
        let rows = Rows {
            mic: fit > 0 || self.open == Some(Open::Source(id)),
            noise: fit > 1,
            effects: fit > 2 || slot_open,
            pan: fit > 3,
            channels: fit > 4,
            latency: fit > 5,
            track: fit > 6,
            say: fit > 7,
            settings: false,
            all_values: full,
        };

        let t = this.clone();
        let grip = div()
            .id(("grip", id.0))
            .debug_selector(move || format!("grip-{}", id.0))
            .role(Role::Button)
            .aria_label(format!("Move input {n}"))
            .aria_keyshortcuts("ArrowLeft ArrowRight")
            .focusable()
            .tab_stop(true)
            .map(focus_ring)
            .text_color(rgb(pal().muted))
            .child(icon("grip-vertical", 14., rgb(pal().muted)))
            .map(|d| {
                if self.vm.taking {
                    d.opacity(0.4).aria_disabled(true)
                } else {
                    d.on_drag(DragStrip(id, s.name.clone().into(), i, hex(&s.color)), |d, _, _, cx| {
                        cx.new(|_| Ghost(d.1.clone(), d.3))
                    })
                }
            })
            .on_key_down(move |e, _, cx| {
                let to = match e.keystroke.key.as_str() {
                    "left" if i > 0 => i - 1,
                    "right" if i + 1 < count => i + 1,
                    _ => return,
                };
                t.update(cx, |m, cx| m.move_strip(id, to, cx)).ok();
                cx.stop_propagation();
            });
        let mut head = div().flex().items_center().gap(gpui::rems(3. / 16.));
        // the grip stays on a compact strip: drag reorder needs no open settings
        if s.removable {
            head = head.child(grip);
        }
        head = head.child(
            div()
                .flex_none()
                .size(px(18.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(hex(&s.color)))
                .text_color(rgb(pf_core::people::ink_on(hex(&s.color))))
                .text_size(px(10.))
                .font_weight(gpui::FontWeight::BOLD)
                .child(n.to_string()),
        );
        let t = this.clone();
        let name = div()
            .id(("name", id.0))
            .debug_selector(move || format!("name-{}", id.0))
            .role(Role::Button)
            .aria_label(format!("Input {n} settings: {}", s.name))
            .focusable()
            .tab_stop(true)
            .map(focus_ring)
            .map(head_name)
            .child(s.name.clone())
            .when(open, |d| d.relative().child(mark(self.opener_at.clone(), false)))
            // the name drags the strip too (#697); a click still opens its settings
            .when(s.removable && !self.vm.taking, |d| {
                d.on_drag(DragStrip(id, s.name.clone().into(), i, hex(&s.color)), |d, _, _, cx| {
                    cx.new(|_| Ghost(d.1.clone(), d.3))
                })
            });
        head = head.child(disclosure(name, open, move |_, cx| {
            t.update(cx, |m, cx| m.open_settings(id, cx)).ok();
        }));
        if s.removable && full && !self.vm.taking {
            head = head.child(
                x_chip(("remove", id.0), format!("Remove input {n}"))
                    // shows when the strip is pointed at, or it has the keyboard's focus
                    .opacity(0.)
                    .group_hover(gpui::SharedString::from(format!("strip-{}", id.0)), |s| s.opacity(1.))
                    .focus_visible(|s| s.opacity(1.).shadow(vec![look::ring()]))
                    .on_click(sends(this, C::Remove(id))),
            );
        }

        let mut col = frame(("strip", id.0), hex(&s.color))
            .role(Role::Group)
            .aria_label(format!("Input {n}: {}", s.name))
            // spare room in the lane goes to the strips, so a device's name shows whole
            .flex_basis(px(if full || slot_open { WIDTH } else { COMPACT_W } * zoom(window)))
            .max_w(px(if full || slot_open { WIDEST } else { COMPACT_W } * zoom(window)))
            .flex_grow(1.)
            .group(gpui::SharedString::from(format!("strip-{}", id.0)))
            // the others make room: a gap opens on the side the dragged strip will land
            .drag_over::<DragStrip>(move |st, d, _, _| {
                if d.0 == id {
                    st.opacity(0.4) // the lifted strip's place
                } else if d.2 < i {
                    st.mr(px(32.))
                } else {
                    st.pl(px(32.)) // padding, not margin: the strip keeps the pointer under it
                }
            })
            .on_drop(cx.listener(move |m, d: &DragStrip, _, cx| m.move_strip(d.0, i, cx)))
            .child(head);
        // the rows take what's left: the pan, fader and foot under them sit at the same height on every strip
        let upper = div().flex_1().flex().flex_col().child(self.rows(&s, i, rows, this, cx));
        col = col.child(upper.when(!self.grows(), |d| d.min_h(px(0.)).overflow_hidden()));

        // pan, then the fader with its meter on the same scale
        if rows.pan {
            col = col.child(Self::pan(&s, this, window, cx));
        }
        let height = self.fader_height(window);
        let meter = &self.meters[i];
        let now = Instant::now();
        let t = this.clone();
        let bar = look::meter(
            ("meter", id.0),
            format!("Input {n} level"),
            meter.now_db,
            meter.held_db,
            meter.clipping(now),
            f64::from(s.fader_max_db),
            look::METER_W,
            height,
        );
        col = col
            .child(
                peak_readout(("peak", id.0), &format!("Input {n}"), meter).on_click(cx.listener(move |m, _, _, cx| {
                    if let Some(meter) = m.meters.get_mut(i) {
                        meter.max_db = super::meter::SILENT_DB;
                    }
                    cx.notify();
                })),
            )
            .child(
                fader_zone(0., height)
                    .debug_selector(move || format!("fader-{}", id.0))
                    .child(
                        // no fader of its own while it's the only plain input: pf-core keeps it at 0 dB
                        fader(
                            ("fader", id.0),
                            &format!("Input {n} level"),
                            f64::from(s.fader_db),
                            f64::from(s.fader_max_db),
                            &s.fader_text,
                            None,
                            hex(&s.color),
                            move |db, _, cx| {
                                t.update(cx, |m, _| {
                                    m.send(C::Fader {
                                        strip: id,
                                        db: db as f32,
                                    });
                                })
                                .ok();
                            },
                            window,
                            cx,
                        )
                        .when(s.lone, |d| {
                            d.opacity(0.4)
                                .aria_disabled(true)
                                .tooltip(crate::widgets::tooltip::tip(LONE))
                        }),
                    )
                    // the scale sits between them, so it reads for both
                    .child(scale_at(f64::from(s.fader_max_db), height))
                    .child(bar),
            );
        let c = hex(&s.color);
        let send = lamp(
            ("send", id.0),
            format!("Input {n} send to call"),
            "Send",
            s.send,
            look::LED_GREEN,
        )
        .on_click(sends(this, C::Send { strip: id, on: !s.send }));
        // a lone plain input's Mute is the call's
        let call = &self.friends.call;
        // out of voice its own Mute can be left on (muted before it became the only one): shown, and a press clears it
        let own = s.mute && call.voice.is_none();
        let muted = if s.lone {
            call.muted || call.deafened || s.mute
        } else {
            s.mute
        };
        let mute = lamp(
            ("mute", id.0),
            format!("Input {n} mute"),
            "Mute",
            muted,
            look::LED_AMBER,
        );
        let mute = if s.lone {
            mute.on_click(cx.listener(move |m, _, _, _| {
                if own {
                    m.send(C::Mute { strip: id, on: false });
                }
                if !own || m.friends.call.muted {
                    m.toggle_call_mute();
                }
            }))
        } else {
            mute.on_click(sends(this, C::Mute { strip: id, on: !s.mute }))
        };
        let ear = lamp(
            ("hear", id.0),
            format!("Input {n} hear"),
            "Hear",
            s.listen,
            look::LED_LISTEN,
        )
        .on_click(sends(
            this,
            C::Listen {
                strip: id,
                on: !s.listen,
            },
        ));
        let solo = lamp(("solo", id.0), format!("Input {n} solo"), "Solo", s.solo, pal().accent)
            .on_click(sends(this, C::Solo { strip: id, on: !s.solo }));
        let row = |a: gpui::Stateful<gpui::Div>, b: gpui::Stateful<gpui::Div>| div().flex().gap_1().child(a).child(b);
        let mut foot = foot(full)
            .debug_selector(move || format!("foot-{}", id.0))
            .child(div().flex().child(fader_value(s.fader_text.clone())));
        foot = if full {
            // the lamps: Send and Mute (friends), Hear and Solo (you), then the name plate in the strip's colour
            foot.child(row(send, mute))
                .child(row(ear, solo))
                .child(plate(s.name.clone(), c))
        } else {
            // Mute and Hear stay; what the folded rows would say stays as small lamps
            let tags = div()
                .h(px(look::TAG_H))
                .flex()
                .gap(px(2.))
                .overflow_hidden()
                .when(s.low_latency, |d| {
                    d.child(tag(
                        ("t-ll", id.0),
                        format!("Input {n} is Low latency"),
                        "LL",
                        pal().accent,
                    ))
                })
                .when(s.direct, |d| {
                    d.child(tag(
                        ("t-direct", id.0),
                        format!("Input {n} is sent direct"),
                        "Direct",
                        pal().accent,
                    ))
                })
                .when(!s.send, |d| {
                    d.child(tag(
                        ("t-off", id.0),
                        format!("Input {n} is not sent to the call"),
                        "Off air",
                        AMBER,
                    ))
                })
                .when(s.low_latency && s.mute, |d| {
                    let muted = if s.send { MUTED } else { MUTED_AND_OFF };
                    d.child(tag(("t-muted", id.0), format!("Input {n}: {muted}"), "Muted", AMBER))
                })
                // Hear is right there on a compact strip, so its warning is too
                .when_some(s.hear_warning.clone(), |d, warning| {
                    let short = if warning.starts_with("Feeds") {
                        "Feedback"
                    } else {
                        "Twice?"
                    };
                    d.child(tag(("t-hear", id.0), format!("Input {n}: {warning}"), short, AMBER))
                })
                .when(s.solo, |d| {
                    d.child(tag(
                        ("t-solo", id.0),
                        format!("Input {n} is solo"),
                        "Solo",
                        pal().accent,
                    ))
                })
                .when(s.note.is_some() || s.status.is_some(), |d| {
                    let why = s.note.clone().or_else(|| s.status.clone()).unwrap_or_default();
                    d.child(tag(("t-warn", id.0), format!("Input {n}: {why}"), "!", AMBER))
                });
            foot.child(row(mute, ear)).child(tags)
        };
        col = col.child(foot);
        // its settings open beside it, over the console: the strip doesn't move, and its level stays in sight
        let at = window
            .use_keyed_state(("strip-at", id.0), cx, |_, _| Rc::new(Cell::new(Bounds::default())))
            .read(cx)
            .clone();
        col = col.relative().child(mark(at.clone(), open));
        if open {
            col = col.child(self.settings_panel(&s, i, rows.others(), at.get(), this, window, cx));
        }
        col.into_any_element()
    }

    /// How many rows the strips show in this window, and the height at 100% of all but their faders.
    pub(super) fn fit(&self, window: &Window) -> (usize, f32) {
        let slots = self.vm.strips.iter().map(|s| s.slots_shown).max().unwrap_or(1);
        let channels = self.vm.strips.iter().map(|s| s.channels.len()).max().unwrap_or(0);
        let height = f32::from(window.viewport_size().height) / zoom(window);
        fit_rows(height, compact(window), slots, channels)
    }

    #[allow(clippy::too_many_arguments)] // one overlay
    fn settings_panel(
        &self,
        s: &StripVm,
        i: usize,
        rows: Rows,
        strip: Bounds<Pixels>,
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
                t.update(cx, |m, cx| m.toggle(Open::Settings(id), cx)).ok();
            })
            .w(gpui::rems(SETTINGS_W / 16.))
            .max_h(window.viewport_size().height - px(16.))
            .overflow_y_scroll()
            .accessibility_id(crate::widgets::SCROLLS)
            .occlude()
            .p_2()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(look::line()))
            .shadow(vec![look::shadow(4., 16., 0.35, false)])
            .bg(rgb(pal().bg));
        // right of the strip, or left where there's no room
        deferred(
            anchored()
                .attach(strip, Anchor::TopRight)
                .offset(point(px(4.), px(0.)))
                .snap_to_window_with_margin(px(8.))
                .child(panel),
        )
    }

    /// A strip's rows between its head and pan. `show`: which of them; on the strip those that fit, in its settings
    /// the others.
    #[allow(clippy::too_many_lines)] // one column's element tree, top to bottom
    fn rows(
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
            mid = mid.child(self.source(s, this));
        }
        if show.mic && self.open == Some(Open::Source(id)) {
            // over the strip, not in it: the lamps stay where they are, and in the window
            let t = this.clone();
            let button = self.opener_at.clone();
            let list = self
                .source_list(s, this)
                // Tab stays inside, as it's drawn after everything else
                .on_action(cx.listener(|m, _: &FocusNext, w, cx| walk(&m.focus.first, false, w, cx)))
                .on_action(cx.listener(|m, _: &FocusPrev, w, cx| walk(&m.focus.first, true, w, cx)))
                .on_mouse_down_out(move |e, _, cx| {
                    if button.get().contains(&e.position) {
                        cx.stop_propagation(); // else the name's own button opens it again
                    }
                    t.update(cx, |m, cx| m.toggle(Open::Source(id), cx)).ok();
                });
            // from an empty line under the button (taking back its gap), so the button stays in sight
            let list = deferred(anchored().snap_to_window_with_margin(px(8.)).child(list));
            mid = mid.child(div().h_0().mt(gpui::rems(-4. / 16.)).child(list));
        }
        if show.channels && !s.channels.is_empty() {
            mid = mid.child(channel_chips(s, self.vm.taking, this));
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
            for slot in s.slots.iter().take(s.slots_shown) {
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
    fn say_line(&self, s: &StripVm, i: usize, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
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
            .or_else(|| s.daw.then(|| "Your DAW comes through\u{a0}✓".to_owned()))
            .or_else(|| device.map(|d| d.text.clone()).filter(|t| !t.is_empty()))?;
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

    fn pan(s: &StripVm, this: &WeakEntity<MixerWindow>, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let (id, n) = (s.id, s.number);
        let t = this.clone();
        pan_row()
            .debug_selector(move || format!("pan-{}", id.0))
            .child(super::knob::knob(
                ("pan", id.0),
                &format!("Input {n} pan"),
                f64::from(s.pan),
                move |v, _, cx| {
                    t.update(cx, |m, _| {
                        m.send(C::Pan {
                            strip: id,
                            pan: v as f32,
                        });
                    })
                    .ok();
                },
                true,
                window,
                cx,
            ))
            .child(
                div()
                    .w(px(46.))
                    .text_size(gpui::rems(11. / 16.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(pal().muted))
                    .child(s.pan_text.clone()),
            )
    }

    fn open_settings(&mut self, id: pf_core::StripId, cx: &mut Context<Self>) {
        self.toggle(Open::Settings(id), cx);
        if self.open != Some(Open::Settings(id)) {
            return;
        }
        let Some(s) = self.vm.strips.iter().find(|s| s.id == id) else {
            return;
        };
        let this = cx.weak_entity();
        let field = cx.new(|cx| {
            TextInput::new("Strip name", "Voice, Instrument…", cx).on_submit(move |text: &str, _, cx| {
                let name = text.to_owned();
                this.update(cx, |m, _| m.send(C::Name { strip: id, name })).ok();
            })
        });
        let name = s.name.clone();
        field.update(cx, |f, cx| f.set_text(&name, cx));
        self.name = Some((id, field));
    }

    /// The strip's settings, like a popover under its well: name, colour chips, trim, and a mic's gate over its
    /// live input level.
    #[allow(clippy::too_many_lines, clippy::many_single_char_names)] // one popover's element tree
    fn settings(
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
        if let Some((_, field)) = self.name.as_ref().filter(|(s, _)| *s == id) {
            p = p.child(field.clone());
        }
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
            .child(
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
            );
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
                                noise_choice(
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
                .child(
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
                );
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
                    .on_click(sends(this, C::Remove(id))),
            );
        }
        p
    }

    /// The strip's device: its name opens the list of inputs (an app strip has none, so just its name). What's
    /// wrong with it, or why it can't be changed now, is said on it.
    fn source(&self, s: &StripVm, this: &WeakEntity<MixerWindow>) -> AnyElement {
        let (id, n) = (s.id, s.number);
        let well = look::well()
            .px_2()
            .min_h(px(24.))
            .flex()
            .flex_col()
            .justify_center()
            .text_size(gpui::rems(11. / 16.))
            .overflow_hidden();
        let name = div()
            .id(("source-name", id.0))
            .flex_1()
            .min_w(px(0.))
            .truncate()
            .child(s.source.clone());
        // an app's sound has no device (nor a dry copy)
        if s.record_dry.is_none() {
            return well.text_color(rgb(pal().muted)).child(name).into_any_element();
        }
        let taking = self.vm.taking;
        let state = if s.pick_mic {
            Some("Pick your mic")
        } else {
            s.unplugged.then_some("Unplugged")
        };
        let number = s.source_id.as_deref().and_then(|d| twin_number(&self.vm.devices, d));
        let full_name = match number {
            Some(k) => format!("{} #{k}", s.source),
            None => s.source.clone(),
        };
        let label = format!(
            "Input {n} device: {full_name}{}",
            match (state, taking) {
                (_, true) => ", stop the take to change it".to_owned(),
                (Some(state), false) => format!(", {}", state.to_lowercase()),
                (None, false) => String::new(),
            }
        );
        let button = well
            .id(("source", id.0))
            .debug_selector(move || format!("source-{}", id.0))
            .role(Role::Button)
            .aria_label(label)
            .focusable()
            .tab_stop(true)
            .map(focus_ring)
            .when(s.pick_mic, |d| {
                d.bg(look::tint(AMBER, 0.35))
                    .border_1()
                    .border_color(rgb(look::ink(AMBER)))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(gpui::rems(2. / 16.))
                    .when(taking, |d| d.opacity(0.5))
                    // on the name only: over the arrow it would cover it
                    .child(name.tooltip(crate::widgets::tooltip::tip(full_name)))
                    .children(number.map(|k| div().flex_none().child(format!("#{k}"))))
                    .child(icon("chevron-down", 10., rgb(pal().muted))),
            )
            .children(state.map(|t| {
                div()
                    .debug_selector(move || format!("source-state-{}: {t}", id.0))
                    .text_size(gpui::rems(10. / 16.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(rgb(if s.pick_mic { pal().text } else { look::ink(AMBER) }))
                    .child(t)
            }));
        if taking {
            return div()
                .flex()
                .flex_col()
                .child(button.aria_disabled(true))
                .child(
                    div()
                        .debug_selector(move || format!("source-locked-{}", id.0))
                        .text_size(gpui::rems(10. / 16.))
                        .text_color(rgb(pal().muted))
                        .child("Stop the take to change"),
                )
                .into_any_element();
        }
        let t = this.clone();
        let open = self.open == Some(Open::Source(id));
        let at = self.opener_at.clone();
        let button = button.when(open, |d| d.relative().child(mark(at, false)));
        disclosure(button, open, move |_, cx| {
            t.update(cx, |m, cx| m.toggle(Open::Source(id), cx)).ok();
        })
        .into_any_element()
    }

    /// Every input the engine lists, the strip's own picked; one that's unplugged stays, picked and saying so.
    fn source_list(&self, s: &StripVm, this: &WeakEntity<MixerWindow>) -> gpui::Stateful<gpui::Div> {
        let (id, n) = (s.id, s.number);
        let mut p = div()
            .id(("sources", id.0))
            .role(Role::Dialog)
            .aria_label(format!("Input {n}: pick its device"))
            .track_focus(&self.focus.first)
            .flex()
            .flex_col()
            .gap(gpui::rems(2. / 16.))
            .p_1()
            .w(gpui::rems(240. / 16.))
            .max_h(px(320.))
            .overflow_y_scroll()
            .accessibility_id(crate::widgets::SCROLLS)
            .occlude()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(look::line()))
            .shadow(vec![look::shadow(4., 16., 0.35, false)])
            .bg(rgb(pal().bg));
        // keyed by device, so a relist never moves the focus to another one
        let row = |key: &str, label: String, name: String, note: String, picked: bool| {
            let key = (gpui::ElementId::from(("source-row", id.0)), key.to_owned());
            super::device_row(key, label, name, note, picked)
        };
        if s.unplugged {
            p = p.child(row(
                "",
                format!("{}, unplugged", s.source),
                s.source.clone(),
                "Unplugged".into(),
                true,
            ));
        }
        for d in &self.vm.devices {
            // a cable has no `source_id`: it's known by its name
            let picked = s.source_id.as_deref() == Some(d.id.as_str()) || (s.cable && s.source == d.name);
            let name = match twin_number(&self.vm.devices, &d.id) {
                Some(x) => format!("{} #{x}", d.name),
                None => d.name.clone(),
            };
            // which strips are on it already: the way to tell two alike apart
            let used = (self.vm.strips.iter())
                .filter(|o| o.id != id && o.source_id.as_deref() == Some(d.id.as_str()))
                .map(|o| format!(" · Input {}", o.number))
                .collect::<Vec<_>>()
                .concat();
            let t = this.clone();
            let device = d.id.clone();
            p = p.child(
                row(
                    &d.id,
                    format!("Input {n}: use {name}"),
                    name,
                    format!("{}{used}", d.detail),
                    picked,
                )
                .on_click(move |_, _, cx| {
                    t.update(cx, |m, cx| {
                        // picking the one it's on would only put it back on In 1 + 2
                        if !picked {
                            m.send(C::StripDevice {
                                strip: id,
                                id: device.clone(),
                            });
                        }
                        m.open = None;
                        cx.notify();
                    })
                    .ok();
                }),
            );
        }
        p.when_some(
            self.vm.devices_text.clone().filter(|_| self.vm.devices.is_empty()),
            |p, t| p.child(div().text_color(rgb(pal().muted)).child(t)),
        )
    }

    /// A DAW strip's hookup: the signal check (its meter), the steps for the DAW found running, and a warning
    /// while Hear is on (the DAW already plays on this device), or why Hear is off.
    fn daw_help(&self, s: &StripVm, i: usize) -> impl IntoElement + use<> {
        let heard = self.meters.get(i).is_some_and(|m| m.max_db > -50.0);
        let device = if s.cable {
            s.source.clone()
        } else {
            (self.vm.devices.iter().find(|d| d.picked))
                .map_or_else(|| "the device the mixer runs on".to_owned(), |d| d.name.clone())
        };
        // no cable and no Loopback: the free cable for this system, as today's help links it
        let (cable, url) = if cfg!(target_os = "macos") {
            ("Get BlackHole", "https://existential.audio/blackhole/")
        } else {
            ("Get VB-CABLE", "https://vb-audio.com/Cable/")
        };
        let small = |id: &'static str, color: u32, text: String| {
            div()
                .id((id, s.id.0))
                .role(Role::Status)
                .text_size(gpui::rems(11. / 16.))
                .text_color(rgb(look::ink(color)))
                .child(text)
        };
        div()
            .flex()
            .flex_col()
            .gap(gpui::rems(2. / 16.))
            .child(if heard {
                // the tick is a word of the line, held to the last one, so it wraps with it
                small("daw-check", GREEN, "Your DAW comes through\u{a0}✓".into())
            } else {
                small("daw-check", AMBER, "Press play in your DAW…".into())
            })
            .when(!heard, |d| {
                d.child(small(
                    "daw-steps",
                    pal().muted,
                    super::daw::steps(self.daw_app, &device),
                ))
            })
            .when(!heard && self.vm.cable_links, |d| {
                d.child(
                    chip(
                        ("daw-cable", s.id.0),
                        format!("{cable}: a free virtual cable for your DAW's output"),
                        cable.into(),
                    )
                    .on_click(move |_, _, cx| crate::platform::open_url(url, cx)),
                )
            })
            .when_some(s.hear_warning.clone(), |d, warning| {
                d.child(small("daw-hear", AMBER, warning))
            })
            .when_some(s.hear_why.clone(), |d, why| d.child(small("daw-why", pal().muted, why)))
    }

    #[allow(clippy::too_many_lines)] // one slot's row, each state in turn
    fn slot_row(
        &self,
        s: &StripVm,
        slot: &SlotVm,
        at: SlotAt,
        this: &WeakEntity<MixerWindow>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let n = s.number;
        let row = div()
            .id(SharedId::slot(at))
            .role(Role::ListItem)
            .aria_label(slot.label.clone())
            .flex()
            .gap(gpui::rems(2. / 16.))
            .h(gpui::rems(20. / 16.))
            .text_size(gpui::rems(11. / 16.))
            .drag_over::<DragSlot>(|st, _, _, _| st.bg(rgb(pal().accent)))
            .on_drop(cx.listener(move |m, d: &DragSlot, w, _| {
                m.send(C::MoveInsert {
                    from: d.0,
                    to: at,
                    copy: w.modifiers().alt,
                });
            }));
        let Some(name) = &slot.name else {
            let t = this.clone();
            let add = div()
                // the filled slot's id: the focus the picker gives back stays on the slot once it's filled
                .id(SharedId::editor(at))
                .role(Role::Button)
                .aria_label(format!("Input {n} slot {}: add a plug-in", at.slot + 1))
                .focusable()
                .tab_stop(true)
                .map(focus_ring)
                .flex_1()
                .rounded(px(5.))
                .border_1()
                .border_color(look::tint(pal().muted, 0.35))
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(pal().muted))
                .child(crate::widgets::icons::icon("plus", 12., rgb(pal().muted)));
            return row.child(disclosure(add, self.open == Some(Open::Picker(at)), move |_, cx| {
                t.update(cx, |m, cx| m.toggle(Open::Picker(at), cx)).ok();
            }));
        };
        if slot.unavailable {
            // a cut built-in (#993): its name, and Remove; its uid stays saved until then
            return row
                .child(
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .px_1()
                        .bg(rgb(0x0045_2a2f))
                        .text_color(rgb(pal().muted))
                        .child(format!("{name} (gone)")),
                )
                .child(
                    chip(
                        SharedId::menu(at),
                        format!("Remove {name} from input {n} slot {}", at.slot + 1),
                        "Remove".into(),
                    )
                    .flex_none()
                    .on_click(sends(this, C::Place { at, uid: None })),
                );
        }
        let ghost: gpui::SharedString = name.clone().into();
        row.child(
            // the status dot (a11y wiring must match `lamp()`): green and glowing when on, grey when bypassed
            div()
                .id(SharedId::bypass(at))
                .role(Role::Switch)
                .aria_label(format!("Input {n} slot {} on", at.slot + 1))
                .aria_toggled(if slot.bypass {
                    accesskit::Toggled::False
                } else {
                    accesskit::Toggled::True
                })
                .focusable()
                .tab_stop(true)
                .map(focus_ring)
                .flex_none()
                .w(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(px(6.))
                        .rounded_full()
                        .bg(rgb(if slot.bypass { pal().muted } else { look::LED_GREEN }))
                        .when(!slot.bypass, |d| d.shadow(vec![look::glow(look::LED_GREEN, 6., 0.8)])),
                )
                .on_click(sends(this, C::Bypass { at, on: !slot.bypass })),
        )
        .child(
            div()
                .id(SharedId::editor(at))
                .role(Role::Button)
                .aria_label(slot.label.clone())
                .aria_keyshortcuts("Enter")
                .focusable()
                .tab_stop(true)
                .map(focus_ring)
                .flex_1()
                .overflow_hidden()
                .px_1()
                .rounded(px(5.))
                .bg(rgb(if slot.problem.is_some() { 0x0045_2a2f } else { pal().row }))
                .text_color(rgb(if slot.bypass { pal().muted } else { pal().text }))
                .child(name.clone())
                .on_drag(DragSlot(at, ghost), |d, _, _, cx| {
                    cx.new(|_| Ghost(d.1.clone(), pal().accent))
                })
                // a click opens its editor; the keyboard opens its menu (the same actions)
                .on_click(sends(this, C::OpenEditor(at)))
                .on_key_down(cx.listener(move |m, e: &gpui::KeyDownEvent, _, cx| {
                    if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                        m.toggle(Open::Actions(at), cx);
                        cx.stop_propagation();
                    }
                })),
        )
        .child(
            icon_chip(
                SharedId::menu(at),
                format!("Input {n} slot {} actions", at.slot + 1),
                "ellipsis",
                "",
            )
            .debug_selector(move || format!("menu-{}-{}", at.strip.0, at.slot))
            .flex_none()
            .on_click(cx.listener(move |m, _, _, cx| m.toggle(Open::Actions(at), cx))),
        )
    }

    /// The scanned plug-ins as chips, by name; any plug-in in any slot.
    fn picker(&self, at: SlotAt, n: usize, this: &WeakEntity<MixerWindow>) -> impl IntoElement {
        let mut p = div()
            .id(SharedId::picker(at))
            .role(Role::Dialog)
            .aria_label(format!("Input {n} slot {}: pick a plug-in", at.slot + 1))
            .track_focus(&self.focus.first)
            .flex()
            .flex_col()
            .gap(gpui::rems(2. / 16.))
            .p_1()
            .bg(rgb(pal().bg));
        // today's empty-rack hint, less the built-in effects (cut: plug-ins cover them)
        p = p.child(
            div()
                .text_size(gpui::rems(11. / 16.))
                .text_color(rgb(pal().muted))
                .child(if self.vm.plugins.is_empty() {
                    "Add effects: any VST3 you've installed. None found yet"
                } else {
                    "Add effects: any VST3 you've installed"
                }),
        );
        // empty, or not: the free ones are one click away (Windows: BYOD and ChowTapeModel come from their sites)
        p = p.when(!super::fx_install::pinned().is_empty() && !self.scanning, |p| {
            p.child(
                chip(
                    ("get-free-effects", at.strip.0 * 100 + at.slot as u32),
                    "Get free effects".into(),
                    if self.fx_busy {
                        self.fx_status.clone().unwrap_or_default()
                    } else {
                        self.fx_status.clone().unwrap_or_else(|| "Get free effects".into())
                    },
                )
                .on_click({
                    let t = this.clone();
                    move |_, _, cx| {
                        t.update(cx, super::MixerWindow::get_free_effects).ok();
                    }
                }),
            )
        });
        // the amp comes from the user's own TONE3000 plug-in: without it, the link and a rescan
        let has_t3k = self.vm.plugins.iter().any(|x| {
            format!("{} {}", x.name, x.vendor)
                .to_ascii_uppercase()
                .contains("TONE3000")
        });
        p = p.when(!has_t3k && !self.scanning, |p| {
            p.child(
                chip(
                    ("get-tone3000", at.strip.0 * 100 + at.slot as u32),
                    "Install the TONE3000 plug-in (free)".into(),
                    "Install the TONE3000 plug-in (free)".into(),
                )
                .h_auto() // it wraps on a narrow strip
                .py_1()
                .on_click(|_, _, cx| crate::platform::open_url("https://www.tone3000.com/plugin/download", cx)),
            )
            .child(
                chip(
                    ("check-tone3000", at.strip.0 * 100 + at.slot as u32),
                    "Check again for the plug-in".into(),
                    "Check again".into(),
                )
                .on_click({
                    let t = this.clone();
                    move |_, _, cx| {
                        t.update(cx, super::MixerWindow::rescan).ok();
                    }
                }),
            )
        });
        for (k, plugin) in self.vm.plugins.iter().enumerate() {
            let t = this.clone();
            let uid = plugin.uid.clone();
            p = p.child(
                menu_row(
                    (SharedId::picker(at), k),
                    format!("{} by {}", plugin.name, plugin.vendor),
                    plugin.name.clone(),
                )
                .on_click(move |_, _, cx| {
                    t.update(cx, |m, cx| {
                        m.send(C::Place {
                            at,
                            uid: Some(uid.clone()),
                        });
                        m.open = None;
                        cx.notify();
                    })
                    .ok();
                }),
            );
        }
        p
    }
}

/// The strip's input on the device, one chip each: the picked one lit, on the surface.
fn channel_chips(s: &StripVm, taking: bool, this: &WeakEntity<MixerWindow>) -> impl IntoElement {
    let (id, n) = (s.id, s.number);
    let mut row = div()
        .id(("channels", id.0))
        .role(Role::RadioGroup)
        .aria_label(format!("Input {n} input on the device"))
        .flex()
        .flex_wrap()
        .gap(px(2.));
    for (k, c) in s.channels.iter().enumerate() {
        row = row.child(take_locked(
            div()
                .id(SharedId::channel(id.0, k))
                .role(Role::RadioButton)
                .aria_label(format!("Input {n}: {}", c.text))
                .aria_toggled(if c.picked {
                    accesskit::Toggled::True
                } else {
                    accesskit::Toggled::False
                })
                .focusable()
                .tab_stop(true)
                .map(|e| face(e, c.picked).px_1())
                .child(c.text.clone()),
            taking,
            sends(
                this,
                C::Channel {
                    strip: id,
                    channel: c.channel,
                },
            ),
        ));
    }
    row
}

/// The device line on the strip whose input it is: where it runs, why the buffer moved, and what went wrong (with
/// Retry).
fn device_line(d: &AudioDeviceVm, id: pf_core::StripId, n: usize, this: &WeakEntity<MixerWindow>) -> impl IntoElement {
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
fn device_tools(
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

/// The next (or last) tab stop inside `inside`, wrapping at its ends.
fn walk(inside: &gpui::FocusHandle, back: bool, window: &mut Window, cx: &mut gpui::App) {
    if back {
        window.focus_prev(cx);
    } else {
        window.focus_next(cx);
    }
    if !inside.is_focused(window) && inside.contains_focused(window, cx) {
        return;
    }
    window.focus(inside, cx);
    window.focus_next(cx);
    if back {
        // on past the last one, then one back (bounded: nothing here has this many)
        for _ in 0..64 {
            window.focus_next(cx);
            if !inside.contains_focused(window, cx) {
                window.focus_prev(cx);
                break;
            }
        }
    }
}

/// A filled slot's actions, for the keyboard: bypass, open editor, replace, remove, move up and down.
fn actions(
    slot: &SlotVm,
    at: SlotAt,
    n: usize,
    this: &WeakEntity<MixerWindow>,
    first: &gpui::FocusHandle,
) -> impl IntoElement + use<> {
    let label = |what: &str| format!("Input {n} slot {}: {what}", at.slot + 1);
    let t = this.clone();
    let mut row = div()
        .id(SharedId::actions(at))
        .role(Role::Menu)
        .aria_label(label("actions"))
        .track_focus(first)
        // the arrows walk a menu's rows, as Tab does, and wrap at its ends
        .on_key_down({
            let menu = first.clone();
            move |e, w, cx| {
                match e.keystroke.key.as_str() {
                    "down" | "right" => walk(&menu, false, w, cx),
                    "up" | "left" => walk(&menu, true, w, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }
        })
        .flex()
        .flex_wrap()
        .gap(gpui::rems(2. / 16.))
        .child(
            chip(
                (SharedId::actions(at), 0),
                label("bypass"),
                if slot.bypass { "Turn on" } else { "Bypass" }.into(),
            )
            .on_click(sends(this, C::Bypass { at, on: !slot.bypass })),
        )
        .child(
            chip((SharedId::actions(at), 1), label("open editor"), "Open".into())
                .on_click(sends(this, C::OpenEditor(at))),
        )
        .child(
            chip((SharedId::actions(at), 2), label("replace"), "Replace".into()).on_click(move |_, _, cx| {
                t.update(cx, |m, cx| m.toggle(Open::Picker(at), cx)).ok();
            }),
        )
        .child(
            chip((SharedId::actions(at), 3), label("remove"), "Remove".into())
                .on_click(sends(this, C::Place { at, uid: None })),
        );
    if at.slot > 0 {
        let to = SlotAt {
            slot: at.slot - 1,
            ..at
        };
        row = row.child(
            icon_chip((SharedId::actions(at), 4), label("move up"), "chevron-up", "").on_click(sends(
                this,
                C::MoveInsert {
                    from: at,
                    to,
                    copy: false,
                },
            )),
        );
    }
    if at.slot + 1 < pf_core::SLOTS {
        let to = SlotAt {
            slot: at.slot + 1,
            ..at
        };
        row = row.child(
            icon_chip((SharedId::actions(at), 5), label("move down"), "chevron-down", "").on_click(sends(
                this,
                C::MoveInsert {
                    from: at,
                    to,
                    copy: false,
                },
            )),
        );
    }
    row
}

/// A live level on its own bar over a slider, on a −100 to 0 dB scale: neither covers the other.
fn level_bar(db: f64) -> gpui::Div {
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

/// A processing-well slot: an LED and a value (mixer.js `.set-slot`).
fn set_slot(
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

/// Element ids for a strip's slots and colours, unique in the window.
struct SharedId;

impl SharedId {
    fn of(kind: &str, at: SlotAt) -> gpui::ElementId {
        gpui::ElementId::Name(format!("{kind}-{}-{}", at.strip.0, at.slot).into())
    }
    fn slot(at: SlotAt) -> gpui::ElementId {
        Self::of("slot", at)
    }
    fn bypass(at: SlotAt) -> gpui::ElementId {
        Self::of("bypass", at)
    }
    fn editor(at: SlotAt) -> gpui::ElementId {
        Self::of("editor", at)
    }
    fn menu(at: SlotAt) -> gpui::ElementId {
        Self::of("menu", at)
    }
    fn picker(at: SlotAt) -> gpui::SharedString {
        format!("picker-{}-{}", at.strip.0, at.slot).into()
    }
    fn actions(at: SlotAt) -> gpui::SharedString {
        format!("actions-{}-{}", at.strip.0, at.slot).into()
    }
    fn channel(strip: u32, k: usize) -> gpui::ElementId {
        gpui::ElementId::Name(format!("channel-{strip}-{k}").into())
    }
    fn color(strip: u32, name: &str) -> gpui::ElementId {
        gpui::ElementId::Name(format!("color-{strip}-{name}").into())
    }
}

/// One segment of a strip's noise suppression: a radio button, lit when picked.
fn noise_choice(
    id: impl Into<gpui::ElementId>,
    label: String,
    text: &'static str,
    on: bool,
) -> gpui::Stateful<gpui::Div> {
    let choice = div()
        .id(id)
        .role(Role::RadioButton)
        .aria_label(label)
        .aria_selected(on)
        .focusable()
        .tab_stop(on);
    face(choice, on).flex_1().px_0().child(text)
}
