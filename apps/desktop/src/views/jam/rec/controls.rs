//! Recording's controls: the bar's lamps, a track's input and R, the offset and count-in.
use super::super::keymap::{self, Do};
use super::super::model::Track;
use super::super::{JamView, btn, fx_chip, u};
use super::arm::Arm;
use super::{Phase, REC};
use crate::mixer::look::mix;
use crate::palette::pal;
use crate::widgets::button::{record_key, tool_btn};
use crate::widgets::motion::Motion as _;
use crate::widgets::{MenuItem, TextInput};
use gpui::{
    ClickEvent, Context, Focusable, IntoElement, Length, Role, StatefulInteractiveElement, Styled, Window, div,
    prelude::*, rgb,
};
use pf_core::{MixerCommand, StripVm};
use std::time::Instant;

/// The amber ! by an armed R whose strip isn't Low latency (today's #645): a click says why in the status line
/// and offers the fix, Low latency on, else the recording Offset.
pub(super) fn late_bang(
    track: &str,
    i: usize,
    why: String,
    s: &StripVm,
    cx: &mut Context<JamView>,
) -> crate::widgets::motion::Eased {
    let (strip, can) = (s.id, s.can_low_latency);
    btn(("jam-late", i), "Latency", &format!("Timing warning for {track}"))
        .flex_none()
        .py_0()
        .text_size(u(11.))
        .text_color(rgb(crate::mixer::look::ink(crate::palette::AMBER)))
        .tooltip(crate::views::people::tip(why.clone()))
        .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
            s.status = Some(why.clone());
            let me = cx.weak_entity();
            let fix = if can {
                MenuItem::new("Turn on Low latency", move |_, cx| {
                    me.update(cx, |s, _| s.player.mixer(MixerCommand::LowLatency { strip, on: true }))
                        .ok();
                })
            } else {
                MenuItem::new("Set recording offset", move |w, cx| {
                    me.update(cx, |s, cx| s.open_offset(w, cx)).ok();
                })
            };
            s.open_menu("Timing warning", e.position(), vec![fix], w, cx);
            cx.notify();
        }))
}

/// Why an armed strip's takes may be late, when it isn't Low latency (today's `lateWhy`).
pub(super) fn late_why(s: &StripVm) -> Option<String> {
    let n = &s.name;
    (!s.low_latency).then(|| {
        if s.can_low_latency {
            format!("{n} isn't Low latency: you'll hear yourself late, and takes may land a few ms off. Turn on Low latency in the mixer for tight takes.")
        } else {
            format!("{n} isn't Low latency: if its takes sound early or late, set the recording Offset.")
        }
    })
}

impl JamView {
    /// Opens the click menu on its recording Offset field.
    pub(in crate::views::jam) fn open_offset(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.bars.is_none() {
            self.toggle_bars(w, cx); // the field is in the click menu
        }
        let me = cx.weak_entity();
        w.on_next_frame(move |w, _| {
            w.on_next_frame(move |w, cx| {
                let f = me.upgrade().and_then(|m| m.read(cx).rec.offset_field.get().cloned());
                if let Some(f) = f {
                    w.focus(&f.read(cx).focus_handle(cx), cx);
                }
            });
        });
    }

    /// The bar's record controls, in order: Record, Click, Count-in, Punch, then one arm per mixer strip.
    #[allow(clippy::too_many_lines)] // the bar's record controls, one after another
    pub(in crate::views::jam) fn render_rec(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let tip = match self.rec.phase {
            Phase::Idle => keymap::tip(cx, "Record the armed inputs", Do::Record),
            Phase::Locking(_) => "Waiting for the room's record lock: click to give up".into(),
            Phase::Recording { .. } => {
                let keys: Vec<String> = [Do::Record, Do::Play]
                    .map(|d| keymap::hint(cx, d))
                    .into_iter()
                    .filter(|k| !k.is_empty())
                    .collect();
                match keys.join(" or ") {
                    k if k.is_empty() => "Stop recording".into(),
                    k => format!("Stop recording ({k})"),
                }
            }
            Phase::Stopping { .. } => "Saving the take".into(),
        };
        let on = self.rec.busy();
        let mut out = vec![
            record_key("jam-rec", &tip, on, on && now_lights(cx).0, REC)
                .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                .on_click(cx.listener(|s, _, _, cx| s.record(cx)))
                .into_any_element(),
            tool_btn("jam-click", "metronome", "The metronome", self.rec.click, REC)
                .aria_toggled(if self.rec.click {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .on_click(cx.listener(|s, _, _, cx| s.toggle_metronome(cx)))
                .into_any_element(),
        ];
        let n = self.count_in();
        out.push(
            tool_btn(
                "jam-count-in",
                "timer",
                "Bars counted in before a take (none, 1, 2)",
                n > 0,
                REC,
            )
            .relative()
            .when(n > 0, |d| {
                d.child(
                    div()
                        .absolute()
                        .right(gpui::px(1.))
                        .bottom(gpui::px(0.))
                        .text_size(crate::widgets::tokens::u(9.))
                        .child(n.to_string()),
                )
            })
            .on_click(cx.listener(|s, _, _, cx| s.set_count_in((s.count_in() + 1) % 3, cx)))
            .into_any_element(),
        );
        out.push(
            tool_btn(
                "jam-punch",
                "arrow-right-to-line",
                "Punch: record only inside the red punch brace under the cycle's, after a bar of pre-roll",
                self.rec.punch,
                REC,
            )
            .aria_toggled(if self.rec.punch {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .on_click(cx.listener(|s, _, _, cx| {
                s.rec.punch = !s.rec.punch;
                s.punch_default();
                cx.notify();
            }))
            .into_any_element(),
        );
        let strips = self.player.strips();
        for (i, (key, name)) in strips.into_iter().enumerate() {
            let arm = self.rec.arms.iter().find(|a| a.0 == key);
            let on = arm.is_some();
            let to = arm.and_then(|a| a.1.as_ref()).and_then(|t| {
                self.song
                    .as_ref()
                    .and_then(|s| s.tracks.iter().find(|x| &x.id == t).map(|x| x.name.clone()))
            });
            let text = match &to {
                Some(t) => format!("R {name} → {t}"),
                None => format!("R {name}"),
            };
            let k = key.clone();
            out.push(
                super::super::chip(
                    ("jam-arm", i),
                    format!("Arm {name} to record onto a new track"),
                    on,
                    REC,
                    26.,
                )
                .flex_shrink(1.)
                .min_w(u(44.))
                .child(div().min_w(u(0.)).truncate().child(text))
                .on_click(cx.listener(move |s, _, _, cx| s.press_arm(&k, cx)))
                .into_any_element(),
            );
        }
        out
    }

    /// The recording offset of the device the strips run on (today's ⚙ field), in the click menu.
    pub(in crate::views::jam) fn render_offset(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let dev = self.player.device()?;
        let field = (self.rec.offset_field)
            .get_or_init(|| {
                let me = cx.weak_entity();
                cx.new(|cx| {
                    TextInput::new("Recording offset in milliseconds: more moves takes earlier", "0", cx).on_change(
                        move |text, _, cx| {
                            me.update(cx, |s, cx| {
                                s.rec_offset(text);
                                cx.notify();
                            })
                            .ok();
                        },
                    )
                })
            })
            .clone();
        if self.rec.offset_shown.borrow().as_deref() != Some(&dev) {
            let ms = self.rec.offsets.get(&dev).copied().unwrap_or(0.0);
            field.update(cx, |f, cx| f.set_text(&ms.to_string(), cx));
            self.rec.offset_shown.replace(Some(dev));
        }
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .text_size(crate::widgets::tokens::u(11.))
                .child("Offset")
                .child(div().w(crate::widgets::tokens::u(44.)).child(field))
                .child("ms")
                .into_any_element(),
        )
    }

    /// An armed track's input, on its name line: the strip's colour, name and input meter (green, amber, red, a peak
    /// line, a clip lamp).
    pub(in crate::views::jam) fn track_input(&self, t: &Track) -> Option<gpui::Div> {
        let key = &self.rec.arms.iter().find(|a| a.1.as_ref() == Some(&t.id))?.0;
        let (_, v) = self.player.strip_vm(key)?;
        let name = self.player.strips().into_iter().find(|s| &s.0 == key)?.1;
        let hue = u32::from_str_radix(v.color.trim_start_matches('#'), 16).unwrap_or(0x0089_b4fa);
        let m = self.rec.levels.borrow().get(key).cloned().unwrap_or_default();
        let bar = crate::mixer::look::meter(
            gpui::SharedString::from(format!("jam-in-meter-{}", t.id)),
            format!("{name} input level"),
            m.now_db,
            m.held_db,
            m.clipping(Instant::now()),
            0.0,
            10.0,
            0.0,
        )
        .h(u(16.))
        .min_h(u(0.));
        Some(
            div()
                .flex()
                .flex_none()
                .max_w(u(100.))
                .items_center()
                .gap(u(3.))
                .text_size(u(11.))
                .child(div().flex_none().size(u(7.)).rounded_full().bg(rgb(hue)))
                .child(div().min_w(u(0.)).truncate().child(name))
                .child(bar),
        )
    }

    /// An armed Low latency input's rack, from the song (it works during a take): each plug-in opens, bypasses or
    /// goes; an empty slot takes one.
    fn rack_button(
        &self,
        key: &str,
        track: &str,
        i: usize,
        cx: &mut Context<Self>,
    ) -> Option<crate::widgets::motion::Eased> {
        let (_, v) = self.player.strip_vm(key).filter(|(_, s)| s.low_latency)?;
        let key = key.to_owned();
        let title = format!("Effects on input {}", v.name);
        let on = v.slots.iter().any(|s| s.name.is_some());
        Some(
            fx_chip(("jam-rack", i), format!("{title}, armed on {track}"), "Input FX", on).on_click(cx.listener(
                move |s, e: &gpui::ClickEvent, w, cx| {
                    let items = s.rack_items(&key, cx);
                    s.open_menu(title.clone(), e.position(), items, w, cx);
                },
            )),
        )
    }

    /// A track's R (#1102, today's `inputItems`): each of the mixer's strips, ticked on the one armed here, and
    /// No input. Not on an instrument track.
    #[allow(clippy::too_many_lines)] // one R: its menu, its warnings
    pub(in crate::views::jam) fn track_arm(
        &self,
        t: &Track,
        i: usize,
        h: Length,
        cx: &mut Context<Self>,
    ) -> Option<Arm> {
        if t.instrument || self.read_only() {
            return None;
        }
        let strips = self.player.strips();
        let here = self.armed_here(&t.id);
        let (id, track) = (t.id.clone(), t.name.clone());
        // armed: a strip that isn't Low latency gets the amber ! (not mid-take: its fix waits for it), a silent one
        // says No signal
        let late = (here.as_ref())
            .filter(|_| !self.rec.busy())
            .and_then(|k| self.player.strip_vm(k))
            .and_then(|(_, s)| late_why(&s).map(|why| (why, s)));
        let quiet = here.as_ref().and_then(|k| {
            let n = strips.iter().find(|s| &s.0 == k)?.1.clone();
            self.rec_quiet(k, cx).then_some(n)
        });
        let pulse = (self.taking() && here.is_some()).then(|| now_lights(cx));
        let r = crate::widgets::lamp::lamp(
            ("jam-track-arm", i),
            format!("Record on {track}…"),
            "R",
            here.is_some(),
            REC,
        )
        .flex_none()
        .w(u(24.))
        .h(h) // as tall as the M and S beside it
        .map(|r| match pulse {
            Some((lit, p)) => r
                .selected_ease(true, move |s| {
                    s.bg(rgb(mix(pal().panel, REC, 0.2 + 0.25 * p)))
                        .shadow(vec![crate::mixer::look::glow(REC, 12., 0.4)])
                        .border_color(rgb(REC))
                        .text_color(rgb(pal().led_red_text))
                })
                .opacity(if lit { 1. } else { 0.7 }),
            None => r,
        })
        .on_click(cx.listener(move |s, e: &gpui::ClickEvent, w, cx| {
            if s.rec.busy() {
                s.status = Some("The arms wait for the take.".into());
                return cx.notify();
            }
            let me = cx.weak_entity();
            let id2 = id.clone();
            let arm = move |key: Option<String>| {
                let (me, id) = (me.clone(), id2.clone());
                move |_: &mut Window, cx: &mut gpui::App| {
                    me.update(cx, |s, cx| {
                        s.drop_dead_arms();
                        s.rec.arms.retain(|a| a.1.as_ref() != Some(&id));
                        if let Some(k) = &key {
                            // one strip records onto one place
                            s.rec.arms.retain(|a| &a.0 != k);
                            s.rec.arms.push((k.clone(), Some(id.clone())));
                        }
                        s.rec_save();
                        cx.notify();
                    })
                    .ok();
                }
            };
            let mut items: Vec<MenuItem> = s
                .player
                .strips()
                .into_iter()
                .map(|(k, n)| {
                    let on = s.rec.arms.iter().any(|a| a.0 == k && a.1.as_ref() == Some(&id));
                    let low = s.player.strip_vm(&k).is_some_and(|(_, v)| v.low_latency);
                    let mut item = MenuItem::new(n, arm(Some(k))).checked(on);
                    item.hint = low.then(|| "⚡ LL".into());
                    item
                })
                .collect();
            if items.is_empty() {
                items.push(MenuItem::new("Add an input in the mixer to record", |_, _| {}));
            }
            // today's Record a dry copy (#1121): the strip's input before its rack too, to re-amp later
            // (the strip's own setting, as its DRY chip in the mixer)
            if let Some((strip, on)) = s.dry_of(&id) {
                let me = cx.weak_entity();
                items.push(
                    MenuItem::new("Record a dry copy too (re-amp later)", move |_, cx| {
                        me.update(cx, |s, _| s.player.mixer(MixerCommand::RecordDry { strip, on: !on }))
                            .ok();
                    })
                    .checked(on),
                );
            }
            items.push(MenuItem::new("No input", arm(None)).icon("mic-off"));
            s.open_menu(format!("Record on {track}"), e.position(), items, w, cx);
        }));
        let bang = late.map(|(why, s)| late_bang(&t.name, i, why, &s, cx));
        let rack = here.as_ref().and_then(|k| self.rack_button(k, &t.name, i, cx));
        // today's tiny DRY tag (#639): armed here, and its strip also records a dry copy
        let dry = (here.as_ref())
            .and_then(|k| self.player.strip_vm(k))
            .filter(|(_, v)| v.record_dry == Some(true))
            .map(|(_, v)| {
                let n = v.name;
                div()
                    .id(("jam-dry-tag", i))
                    .aria_label(format!("{n} also records a dry copy"))
                    .px(u(3.))
                    .rounded(u(3.))
                    .text_size(u(9.))
                    .text_color(rgb(pal().positive))
                    .border_1()
                    .border_color(rgb(pal().positive))
                    .child("DRY")
            });
        let quiet = quiet.map(|n| {
            div()
                .id(("jam-no-signal", i))
                .role(Role::Status)
                .aria_label(format!(
                    "Nothing from {n} for 3 s: check its input and fader in the Mixer"
                ))
                .flex_none()
                .text_size(u(11.))
                .text_color(rgb(pal().caution))
                .child("No signal")
                .into_any_element()
        });
        let extras = [
            bang.map(IntoElement::into_any_element),
            rack.map(IntoElement::into_any_element),
            dry.map(IntoElement::into_any_element),
        ];
        Some(Arm {
            r: r.into_any_element(),
            extras: extras.into_iter().flatten().collect(),
            quiet,
        })
    }
}

/// Today's recording lights are CSS `steps(2)` and `ease-in-out` over a second, worked from the clock: a take redraws
/// every frame anyway (the playhead), so they cost none. Gives (lit, the pulse 0 to 1).
fn lights(ms: u128) -> (bool, f32) {
    #[allow(clippy::cast_precision_loss)] // under 1000
    let x = (ms % 1000) as f32 / 1000.;
    (x < 0.5, (1. - (x * std::f32::consts::TAU).cos()) / 2.)
}

pub(in crate::views::jam) fn now_lights(cx: &gpui::App) -> (bool, f32) {
    static EPOCH: std::sync::OnceLock<gpui::Instant> = std::sync::OnceLock::new();
    let now = cx.background_executor().now();
    if cx.reduce_motion() {
        return (true, 0.);
    }
    lights(now.duration_since(*EPOCH.get_or_init(|| now)).as_millis())
}

#[cfg(test)]
mod light_tests {
    #[test]
    fn a_recording_light_is_on_half_of_each_second_and_breathes_once() {
        assert!(super::lights(0).0 && super::lights(499).0 && !super::lights(500).0);
        assert!(super::lights(1000).1 < 0.01 && super::lights(500).1 > 0.99);
    }
}
