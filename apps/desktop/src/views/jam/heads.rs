//! The track headers at the timeline's left.
use super::bar::chip;
use super::dragging::drop_index;
use super::groups::group_mark;
use super::model::{RULER_H, Row, Song, mute_op, pan_op, pan_text, volume_db, volume_op};
use super::status::phase;
use super::{INK, JamView, color_of, model, u, un};
use crate::jam_export::drag;
use crate::mixer::look::{LED_AMBER, shadow};
use crate::palette::pal;
use crate::widgets::a11y::focus_ring;
use crate::widgets::icons::icon;
use crate::widgets::lamp::lamp;
use crate::widgets::{Slider, slider_capped};
use gpui::{
    App, ClickEvent, Context, CursorStyle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, div, prelude::*, rgb,
};
use pf_core::jam::state::JamCmd;
use pf_core::jam::vm::TrackSize;
use serde_json::Value;

/// Each row's y in the tracks: a lifted row follows the pointer while the others slide into the places they would take.
pub(super) fn slots(rows: &[Row], lifted: Option<(usize, f32, f32)>) -> Vec<f32> {
    let Some((f, py, g)) = lifted.filter(|(f, ..)| *f < rows.len()) else {
        return rows.iter().map(|r| r.y).collect();
    };
    let mut order: Vec<usize> = (0..rows.len()).filter(|k| *k != f).collect();
    order.insert(drop_index(rows, f, py), f);
    let mut y = 0.;
    let mut out = vec![0.; rows.len()];
    for k in order {
        // the group header's gap goes with the row under it
        y += rows[k].y - k.checked_sub(1).map_or(0., |p| rows[p].y + rows[p].h);
        out[k] = y;
        y += rows[k].h;
    }
    out[f] = py - g;
    out
}

impl JamView {
    /// Each row's y as drawn: a header just let go still on its way to its place.
    pub(super) fn tops(&self, rows: &[Row]) -> Vec<f32> {
        let mut tops = slots(rows, self.lifted());
        if let (Some((id, from, _)), Some(s)) = (&self.landing, &self.song)
            && let Some(i) = s
                .tracks
                .iter()
                .position(|t| t.id.as_u64().is_some_and(|n| id.parse() == Ok(n)))
            && let Some(top) = tops.get_mut(i)
        {
            *top += (from - *top) * self.glide;
        }
        tops
    }
}

/// The number beside a volume fader in the track heads.
pub(super) fn db_value(db: f64) -> gpui::Div {
    div()
        .flex_none()
        .w(u(32.))
        .text_right()
        .text_size(u(11.))
        .text_color(rgb(pal().muted))
        .child(if db <= -59.9 {
            "−∞".to_owned()
        } else {
            format!("{db:+.1}").replace('-', "−")
        })
}

impl JamView {
    /// A header's ⇱: the whole track dragged out as a file.
    fn track_grip(&self, t: &model::Track, me: &WeakEntity<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        if t.clips.is_empty() {
            return None;
        }
        let (out, song) = (self.drag_out.as_ref()?, self.src.as_ref()?);
        let (song, id) = (song.clone(), t.id.clone());
        let me = me.clone();
        let of = move |cx: &App| {
            Some(drag::Region {
                track: model::track_raw(&song, &id)?,
                song: song.clone(),
                clip: Value::Null,
                heard: me.read_with(cx, |s, _| s.heard()).unwrap_or_default(),
            })
        };
        let tip = "Drag the whole track out as a file, through your inserts";
        let label = format!("Drag {} out as a file", t.name);
        let grip = drag::grip(
            out,
            SharedString::from(format!("jam-track-out-{}", t.id)),
            label,
            of,
            false,
        );
        Some(grip.flex_none().tooltip(crate::views::people::tip(tip.to_owned())))
    }

    /// A track's M (for everyone) and S (yours), for its head and its Mix strip.
    pub(super) fn track_lamps(
        &self,
        t: &model::Track,
        (m_id, s_id): (&'static str, &'static str),
        (m_text, s_text): (&'static str, &'static str),
        i: usize,
        cx: &mut Context<Self>,
    ) -> (crate::widgets::motion::Eased, crate::widgets::motion::Eased) {
        let (op, ro) = (mute_op(t), self.read_only());
        let mute = lamp(
            (m_id, i),
            format!("Mute {} for everyone", t.name),
            m_text,
            t.mute,
            LED_AMBER,
        )
        .when(!ro, |d| {
            d.on_click(cx.listener(move |s, _, _, _| s.send(JamCmd::Op(op.clone()))))
        });
        let key = t.id.to_string();
        let solo = lamp(
            (s_id, i),
            format!("Solo {} (only you hear it)", t.name),
            s_text,
            self.solo.contains(&key),
            pal().accent,
        )
        .on_click(cx.listener(move |s, _, _, cx| {
            if !s.solo.remove(&key) {
                s.solo.insert(key.clone());
            }
            let ids = s.solo_ids();
            s.player.solo(ids);
            cx.notify();
        }));
        (mute, solo)
    }

    /// A track's header: its colour, name and maker, REC while someone records on it; M (the song's), S (yours), R
    /// (#1102's menu) and its volume for everyone.
    #[allow(clippy::too_many_lines)] // one header, top to bottom
    pub(super) fn render_heads(
        &self,
        s: &Song,
        rows: &[Row],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut col = div().relative().overflow_hidden().flex_1().min_h(u(0.));
        let view_h = un(self.bounds.get().size.height);
        let ro = self.read_only();
        // a lifted header follows the pointer while the others slide into the places they would take
        let lifted = self.lifted().filter(|(f, ..)| *f < rows.len());
        let slots = self.tops(rows);
        // the lifted one is added last, so it paints over the rows it passes
        let order = (0..s.tracks.len().min(rows.len())).filter(|k| Some(*k) != lifted.map(|l| l.0));
        for i in order.chain(lifted.map(|l| l.0)) {
            let (t, r) = (&s.tracks[i], &rows[i]);
            let picked = if self.heads.is_empty() {
                self.inspector && i == self.picked_track(s)
            } else {
                self.heads.contains(&t.id.to_string())
            };
            let up = matches!(lifted, Some((f, ..)) if f == i);
            let top = slots[i] - self.y0;
            let ry = r.y;
            if r.h <= 0. || top + r.h < 0. || top > view_h {
                continue;
            }
            let (mute, solo) = self.track_lamps(t, ("jam-mute", "jam-solo"), ("M", "S"), i, cx);
            let mute = mute.flex_none().w(u(24.)).h(u(22.));
            let solo = solo.flex_none().w(u(24.)).h(u(22.));
            let db = volume_db(t);
            let me = cx.weak_entity();
            let track = t.clone();
            let volume = slider_capped(
                self.hold_id("jam-volume", &t.id),
                &format!("{} volume for everyone", t.name),
                db.max(-60.0),
                Slider {
                    min: -60.0,
                    max: 6.0,
                    step: 0.5,
                },
                move |v, _, cx| {
                    me.update(cx, |s, _| {
                        if !s.read_only() {
                            s.send(JamCmd::Op(volume_op(&track, v)));
                        }
                    })
                    .ok();
                },
                window,
                cx,
                color_of(t),
            )
            .debug_selector(move || format!("jam-volume-{i}"))
            .flex_1()
            .min_w(u(30.))
            .h(u(16.))
            .when(ro, |d| d.opacity(0.5));
            let pan = {
                let (me, track) = (cx.weak_entity(), t.clone());
                crate::widgets::knob::knob(
                    self.hold_id("jam-pan", &t.id),
                    &format!("{} pan for everyone (centre is 0)", t.name),
                    t.pan,
                    move |v, _, cx| {
                        me.update(cx, |s, _| {
                            if !s.read_only() {
                                s.send(JamCmd::Op(pan_op(&track, v)));
                            }
                        })
                        .ok();
                    },
                    false,
                    window,
                    cx,
                )
                .tooltip(crate::views::people::tip(format!(
                    "Pan {} (double-click: centre)",
                    pan_text(t.pan)
                )))
                .when(ro, |d| d.opacity(0.5))
            };
            let value = db_value(db);
            let ring = self.xfer.busy.contains(&i).then(|| {
                div()
                    .id(("jam-busy", i))
                    .role(Role::Status)
                    .aria_label("Uploading or downloading a take")
                    .flex_none()
                    .size(u(12.))
                    .rounded_full()
                    .border_2()
                    .border_color(rgb(color_of(t)))
                    .opacity(0.35 + 0.65 * (phase() * std::f32::consts::TAU).sin().abs())
            });
            let rec = self.track_recording(t).then(|| {
                div()
                    .px_1()
                    .rounded_sm()
                    .bg(rgb(pal().error))
                    .text_color(rgb(INK))
                    .text_size(u(10.))
                    .child("REC")
            });
            // ids by track, not place: the focus stays on a moved track's grip
            let tid = t.id.to_string();
            let grip = (!ro && s.tracks.len() > 1).then(|| {
                let (id, key_id) = (t.id.to_string(), t.id.to_string());
                focus_ring(div().id(SharedString::from(format!("jam-grip-{tid}"))))
                    .key_context("Slider") // nothing to press: it steps with Up and Down
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("Move {} (drag, or Up and Down)", t.name)))
                    .debug_selector({
                        let tid = tid.clone();
                        move || format!("jam-grip-{tid}")
                    })
                    .focusable()
                    .tab_stop(true)
                    .flex_none()
                    .w(u(10.))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::OpenHand)
                    .text_color(rgb(pal().muted))
                    .child("⋮")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                            let y = s.local(e.position).1 - RULER_H + s.y0;
                            s.lift(id.clone(), y, y - ry, cx);
                        }),
                    )
                    .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                        match e.keystroke.key.as_str() {
                            "up" | "down" if e.is_held => {} // held: one move, not thirty a second
                            "up" => s.step_track(&key_id, false),
                            "down" => s.step_track(&key_id, true),
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
            });
            // one grid for every state: the name and its input; M S R, stereo and what an armed input adds; the
            // volume with its value, the inserts under it, and the pan knob beside them
            let big = r.base >= model::row_h(TrackSize::M);
            let (r_lamp, mut extras, quiet) = match self.track_arm(t, i, u(22.).into(), cx) {
                Some(a) => (Some(a.r), a.extras, a.quiet),
                None => (None, Vec::new(), None),
            };
            // a small row has no room for them beside the fader: they sit by the name
            let by_name = if big { Vec::new() } else { std::mem::take(&mut extras) };
            let input = if let Some(q) = quiet {
                q
            } else if let Some(input) = self.track_input(t) {
                input.into_any_element() // armed: what it records, in the maker's place
            } else if t.instrument {
                self.instrument_name(t)
            } else {
                div()
                    .flex_none()
                    .max_w(u(90.))
                    .text_size(u(11.))
                    .truncate()
                    .text_color(rgb(pal().muted))
                    .child(t.by.clone())
                    .into_any_element()
            };
            let name_line = div()
                .flex()
                .flex_none()
                .h(u(18.))
                .items_center()
                .gap_1()
                .overflow_hidden()
                .child(div().flex_1().min_w(u(0.)).flex().child(self.track_name(t, cx)))
                .child(input)
                .children(by_name)
                .children(ring)
                .children(rec)
                .children(self.track_grip(t, &cx.weak_entity()))
                .children((!ro).then(|| {
                    chip(
                        SharedString::from(format!("jam-more-{tid}")),
                        format!("More for {}", t.name),
                        false,
                        pal().accent,
                        18.,
                    )
                    .child(icon("ellipsis", 14., rgb(pal().text)))
                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| s.track_menu(i, e.position(), w, cx)))
                }));
            let lamps = div()
                .flex()
                .flex_none()
                .h(u(22.))
                .items_center()
                .gap(u(3.))
                .child(mute)
                .child(solo)
                // an instrument or read-only track has no R: its place stays
                .child(r_lamp.unwrap_or_else(|| div().flex_none().w(u(24.)).into_any_element()))
                .child(self.track_stereo(t, i, cx));
            let body = if big {
                div()
                    .flex()
                    .flex_col()
                    .gap(u(1.))
                    .child(name_line)
                    .child(lamps.children(extras))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .h(u(26.))
                            .items_center()
                            .gap(u(4.))
                            .child(volume)
                            .child(value)
                            .child(pan),
                    )
                    .children(self.head_inserts(t, cx))
            } else {
                div().flex().flex_col().gap(u(2.)).child(name_line).child(
                    lamps
                        .h(u(26.))
                        .child(volume)
                        .child(value)
                        .child(div().flex_none().h(u(26.)).flex().items_center().child(pan)),
                )
            };
            col = col.child(
                div()
                    .id(SharedString::from(format!("jam-head-{tid}")))
                    .absolute()
                    .left_0()
                    .top(u(top))
                    .w_full()
                    .h(u(r.base))
                    .flex()
                    .gap_2()
                    .px_1()
                    .py(u(2.))
                    .overflow_hidden()
                    .border_b_1()
                    .border_color(rgb(pal().row))
                    .bg(rgb(if up { pal().row } else { pal().panel }))
                    .children(s.group_at(i).map(|k| group_mark(s.groups[k].hex())))
                    // opaque: a tint would let the column under it through
                    .when(picked && !up, |d| {
                        d.bg(rgb(crate::mixer::look::mix(pal().panel, pal().accent, 0.16)))
                    })
                    .capture_any_mouse_down({
                        let tid = tid.clone();
                        cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                            s.select_head(&tid, e.modifiers, cx);
                            s.pick_head(&tid);
                            cx.notify();
                        })
                    })
                    .when(up, |d| d.shadow(vec![shadow(4., 12., 0.4, false)]))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |s, e: &MouseDownEvent, w, cx| s.track_menu(i, e.position, w, cx)),
                    )
                    .children(grip)
                    .child(self.track_chip(t, i, cx))
                    .child(body.flex_1().min_w(u(0.))),
            );
            // its bottom edge: drag to give this track its own height, double-click to give it the song's back
            let (key, base) = (model::height_key(t), r.base);
            let typed = key.clone();
            col = col.child(
                focus_ring(div().id(SharedString::from(format!("jam-edge-{tid}"))))
                    .key_context("Slider")
                    .role(Role::Slider)
                    .aria_label(SharedString::from(format!(
                        "{} height (drag, or Up and Down; double-click resets)",
                        t.name
                    )))
                    .aria_numeric_value(f64::from(base))
                    .focusable()
                    .tab_stop(true)
                    .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                        let step = match e.keystroke.key.as_str() {
                            "up" => 8.0,
                            "down" => -8.0,
                            _ => return,
                        };
                        s.set_track_h(&typed, Some(model::clamp_h(base + step)));
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .absolute()
                    .left_0()
                    .top(u(top + base - 4.))
                    .w_full()
                    .h(u(6.))
                    .cursor(CursorStyle::ResizeUpDown)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                            if e.click_count >= 2 {
                                s.set_track_h(&key, None);
                            } else {
                                s.live = s.own_heights().clone();
                                s.size_drag = Some((key.clone(), s.local(e.position).1, base as u32));
                            }
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ),
            );
        }
        col.children(self.render_group_heads(s, rows, view_h, window, cx))
    }
}
