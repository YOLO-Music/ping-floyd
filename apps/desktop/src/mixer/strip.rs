//! One channel strip, top to bottom: head (grip, name, ×), source, the Low latency lamp, the processing
//! well (Trim, Gate), the 15 insert slots (Logic-style), pan, the fader with its meter, the lamps, the note.
use super::rows::{LONE, MUTED, MUTED_AND_OFF, Rows, asks_remove};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Bounds, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Role,
    StatefulInteractiveElement, Styled, WeakEntity, Window, div, px, rgb,
};
use pf_core::{MixerCommand as C, StripVm};

use super::look;
use super::{AMBER, DragStrip, GREEN, Ghost, MixerWindow, Open, chip, hex, lamp, sends, x_chip};
use crate::palette::pal;
use crate::widgets::a11y::{disclosure, focus_ring};
use crate::widgets::fader::{fader, scale};
use crate::widgets::icon;
use crate::widgets::motion::{Eased, Enter, Motion as _, T_3};
use crate::widgets::strip::WIDTH;
pub(super) use crate::widgets::strip::{fader_value, fader_zone, foot, frame, head_name, pan_row, peak_readout, plate};

/// Below this window height strips' feet go short: the fader, meter, name, Mute and Hear, with
/// small lamps for Send and Solo.
const COMPACT_BELOW: f32 = 600.0;
/// One slot of a rack.
pub(super) const SLOT_H: f32 = 28.0;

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

/// The app's zoom: text is in rems, so the strips' widths grow with it.
pub(crate) fn zoom(window: &Window) -> f32 {
    f32::from(window.rem_size()) / 16.
}

/// Whether the window is short enough for compact strips (by size, no setting).
pub(super) fn compact(window: &Window) -> bool {
    f32::from(window.viewport_size().height) / zoom(window) < COMPACT_BELOW
}

/// A lamp whose default is on (Send, Protect): an outline in its colour and no fill; off is dashed (today's `.lamp.send`).
pub(super) fn quiet_default(lamp: Eased, on: bool, color: u32) -> Eased {
    if on {
        lamp.selected_ease(true, move |s| {
            s.bg(gpui::transparent_black())
                .border_color(look::tint(color, 0.45))
                .text_color(rgb(look::lamp_text(color)))
        })
    } else {
        lamp.border_dashed()
    }
}

/// A small state lamp of a compact strip: it says what the hidden rows would.
fn tag(id: (&'static str, u32), label: String, text: &'static str, color: u32) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(label)
        .px_1()
        .h(crate::widgets::tokens::u(look::TAG_H))
        .flex()
        .items_center()
        .rounded(crate::widgets::tokens::u(4.))
        .text_size(crate::widgets::tokens::u(10.))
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
            mic: fit > 0,
            noise: fit > 1,
            effects: fit > 2 || slot_open,
            pan: fit > 3,
            latency: fit > 4,
            track: fit > 5,
            say: fit > 6,
            settings: false,
            spare: self.spare_slots(window),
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
        let mut head = div().relative().flex().items_center().gap(gpui::rems(3. / 16.));
        // the grip stays on a compact strip: drag reorder needs no open settings
        if s.removable {
            head = head.child(grip);
        }
        head = head.child(
            div()
                .flex_none()
                .size(crate::widgets::tokens::u(18.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(hex(&s.color)))
                .text_color(rgb(pf_core::people::ink_on(hex(&s.color))))
                .text_size(crate::widgets::tokens::u(10.))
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
            .tooltip(crate::widgets::tooltip::tip(s.name.clone()))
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
                    // shows when the strip is pointed at, or it has the keyboard's focus; over the name's end, so it
                    // takes no room from it (never clicked unseen: the pointer on it is on the strip)
                    .absolute()
                    .right(px(0.))
                    .opacity(0.)
                    .group_hover(gpui::SharedString::from(format!("strip-{}", id.0)), |s| s.opacity(1.))
                    .focus_visible(|s| s.opacity(1.).shadow(vec![look::ring()]))
                    .on_click(asks_remove(this, id)),
            );
        }

        let mut col = frame(("strip", id.0), hex(&s.color))
            .role(Role::Group)
            .aria_label(format!("Input {n}: {}", s.name))
            .group(gpui::SharedString::from(format!("strip-{}", id.0)))
            // the others make room: a gap opens on the side the dragged strip will land
            .drag_over::<DragStrip>(move |st, d, _, _| {
                if d.0 == id {
                    st.opacity(0.4) // the lifted strip's place
                } else if d.2 < i {
                    st.mr(crate::widgets::tokens::u(32.))
                } else {
                    st.pl(crate::widgets::tokens::u(32.))
                        .w(crate::widgets::tokens::u(WIDTH + 32.)) // padding, not margin: the strip keeps the pointer under it
                }
            })
            .on_drop(cx.listener(move |m, d: &DragStrip, _, cx| m.move_strip(d.0, i, cx)))
            .child(head);
        // the rows take what's left: the pan, fader and foot under them sit at the same height on every strip
        let upper = div().flex_1().flex().flex_col().child(self.rows(&s, i, rows, this, cx));
        col = col.child(upper.when(!self.grows(window), |d| d.min_h(px(0.)).overflow_hidden()));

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
                    .child(scale(f64::from(s.fader_max_db)))
                    .child(bar),
            );
        let c = hex(&s.color);
        let send = lamp(
            ("send", id.0),
            format!("Input {n} send to call"),
            "Send",
            s.send,
            pal().accent,
        )
        .map(|d| quiet_default(d, s.send, pal().accent))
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
        let solo = lamp(
            ("solo", id.0),
            format!("Input {n} solo"),
            "Solo",
            s.solo,
            look::LED_GREEN,
        )
        .on_click(sends(this, C::Solo { strip: id, on: !s.solo }));
        let row = |a: Eased, b: Eased| div().flex().gap_1().child(a).child(b);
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
                .h(crate::widgets::tokens::u(look::TAG_H))
                .flex()
                .gap(crate::widgets::tokens::u(2.))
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
        if self.born.rising(id.0, cx) {
            col = col.enter(Enter::RISE, T_3);
        }
        // its settings open beside it, over the console: the strip doesn't move, and its level stays in sight
        let at = window
            .use_keyed_state(("strip-at", id.0), cx, |_, _| Rc::new(Cell::new(Bounds::default())))
            .read(cx)
            .clone();
        col = col.relative().child(mark(at.clone(), open));
        // open, or just shut and fading out (today's popovers)
        let closing = (self.shut.get(cx)).and_then(|(shut, closing)| (*shut == id.0).then_some(closing));
        if let Some(closing) = closing {
            col = col.child(self.settings_panel(&s, i, rows.others(), at.get(), closing, this, window, cx));
        }
        col.into_any_element()
    }

    pub(super) fn pan(
        s: &StripVm,
        this: &WeakEntity<MixerWindow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let (id, n) = (s.id, s.number);
        let t = this.clone();
        pan_row()
            .debug_selector(move || format!("pan-{}", id.0))
            .child(crate::widgets::knob::knob(
                ("pan", id.0),
                &format!("Input {n} pan"),
                f64::from(s.pan),
                hex(&s.color),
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
                    .w(crate::widgets::tokens::u(46.))
                    .text_size(gpui::rems(11. / 16.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(pal().muted))
                    .child(s.pan_text.clone()),
            )
    }

    /// The strip's device: its name opens the list of inputs (an app strip has none, so just its name). What's
    /// wrong with it, or why it can't be changed now, is said on it.
    /// Its device and input, as one button that opens the picker; an app's sound only says which app.
    pub(super) fn source(&self, s: &StripVm, cx: &mut Context<Self>) -> AnyElement {
        match (super::pick::input(&self.vm, s), self.pickers.get(&s.id)) {
            (Some(content), Some(picker)) => {
                picker.update(cx, |p, _| p.set(content));
                picker.clone().into_any_element()
            }
            _ => look::well()
                .px_2()
                .min_h(crate::widgets::tokens::u(24.))
                .flex()
                .items_center()
                .text_size(gpui::rems(11. / 16.))
                .text_color(rgb(pal().muted))
                .child(
                    div()
                        .id(("source-name", s.id.0))
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .child(s.source.clone()),
                )
                .into_any_element(),
        }
    }

    /// A DAW strip's hookup: the signal check (its meter), the steps for the DAW found running, and a warning
    /// while Hear is on (the DAW already plays on this device), or why Hear is off.
    pub(super) fn daw_help(&self, s: &StripVm, i: usize) -> impl IntoElement + use<> {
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
                .aria_label(text.clone())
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
}
