//! A group's header in the track heads: fold, colour, name, M S R and the fader for all its tracks.
use gpui::{
    ClickEvent, Context, CursorStyle, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement,
    Role, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::*, rgb,
};

use super::super::bar::chip;
use super::super::heads::db_value;
use super::super::mix::rack_key;
use super::super::model::{RULER_H, Song, volume_db};
use super::super::track::Naming;
use super::super::{JamView, u};
use super::{HEAD_H, TrackGroup};
use crate::mixer::look::{LED_AMBER, shadow};
use crate::palette::pal;
use crate::widgets::a11y::focus_ring;
use crate::widgets::icons::icon;
use crate::widgets::lamp::lamp;
use crate::widgets::{Slider, slider_capped};

impl JamView {
    /// The group headers, over the gaps the rows leave for them.
    pub(in crate::views::jam) fn render_group_heads(
        &self,
        s: &Song,
        rows: &[super::Row],
        view_h: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        s.group_heads(rows)
            .into_iter()
            .filter_map(|(k, y, h)| {
                let g = &s.groups[k];
                let lifted = self.group_lift.as_ref().filter(|l| l.id == g.id && l.moved);
                let top = lifted.map_or(y, |l| l.y - l.grab) - self.y0;
                (top + h >= 0. && top <= view_h).then(|| self.group_head(s, k, g, top, y, lifted.is_some(), window, cx))
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)] // one header, left to right
    fn group_head(
        &self,
        s: &Song,
        k: usize,
        g: &TrackGroup,
        top: f32,
        y: f32,
        up: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let (ro, gid, members) = (self.read_only(), g.id.clone(), s.members(g));
        let key = gid.to_string();
        let grip = (!ro).then(|| {
            let id = gid.clone();
            div()
                .id(SharedString::from(format!("jam-group-grip-{key}")))
                .role(Role::Button)
                .aria_label(SharedString::from(format!("Move group {}", g.name)))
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
                        let at = s.local(e.position).1 - RULER_H + s.y0;
                        s.lift_group(id.clone(), at, at - y, cx);
                    }),
                )
        });
        let fold = {
            let id = gid.clone();
            let (verb, mark) = if g.folded { ("Unfold", "▸") } else { ("Fold", "▾") };
            focus_ring(div().id(SharedString::from(format!("jam-group-fold-{key}"))))
                .role(Role::Button)
                .aria_label(SharedString::from(format!("{verb} group {}", g.name)))
                .aria_expanded(!g.folded)
                .focusable()
                .tab_stop(true)
                .flex_none()
                .w(u(14.))
                .text_center()
                .cursor(CursorStyle::PointingHand)
                .child(mark)
                .on_click(cx.listener(move |s, _, _, cx| s.toggle_fold(&id, cx)))
        };
        let name = self.name_box(&Naming::Group(gid.clone())).unwrap_or_else(|| {
            let (id, now) = (gid.clone(), g.name.clone());
            div()
                .id(SharedString::from(format!("jam-group-name-{key}")))
                .min_w(u(0.))
                .truncate()
                .text_size(u(12.))
                .font_weight(gpui::FontWeight::BOLD)
                .child(g.name.clone())
                .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                    if e.click_count() >= 2 {
                        s.rename(Naming::Group(id.clone()), &now, w, cx);
                    }
                }))
                .into_any_element()
        });
        let small = |d: gpui::Stateful<gpui::Div>| d.flex_none().w(u(22.)).h(u(20.));
        let muted = !members.is_empty() && members.iter().all(|t| t.mute);
        let solo = !g.tracks.is_empty() && g.tracks.iter().all(|t| self.solo.contains(&t.to_string()));
        let armed = members.iter().any(|t| self.armed_here(&t.id).is_some());
        let m = {
            let id = gid.clone();
            small(lamp(
                ("jam-group-mute", k),
                format!("Mute group {} for everyone", g.name),
                "M",
                muted,
                LED_AMBER,
            ))
            .when(!ro, |d| d.on_click(cx.listener(move |s, _, _, _| s.group_mute(&id))))
        };
        let so = {
            let id = gid.clone();
            small(lamp(
                ("jam-group-solo", k),
                format!("Solo group {} (only you hear it)", g.name),
                "S",
                solo,
                pal().accent,
            ))
            .on_click(cx.listener(move |s, _, _, cx| s.group_solo(&id, cx)))
        };
        let r = {
            let id = gid.clone();
            small(lamp(
                ("jam-group-arm", k),
                format!("Record on group {}", g.name),
                "R",
                armed,
                super::super::rec::REC,
            ))
            .when(!ro, |d| {
                d.on_click(cx.listener(move |s, _, _, cx| s.group_arm(&id, cx)))
            })
        };
        let db = members.iter().map(|t| volume_db(t)).fold(-60.0, f64::max);
        let fader = {
            let (me, id) = (cx.weak_entity(), gid.clone());
            slider_capped(
                ("jam-group-volume", k),
                &format!("Group {} volume, every track by the same amount", g.name),
                db,
                Slider {
                    min: -60.0,
                    max: 6.0,
                    step: 0.5,
                },
                move |v, _, cx| {
                    me.update(cx, |s, _| s.group_volume(&id, v)).ok();
                },
                window,
                cx,
                g.hex(),
            )
            .flex_1()
            .min_w(u(30.))
            .h(u(16.))
            .when(ro, |d| d.opacity(0.5))
        };
        let more = (!ro).then(|| {
            let id = gid.clone();
            chip(
                SharedString::from(format!("jam-group-more-{key}")),
                format!("More for group {}", g.name),
                false,
                pal().accent,
                18.,
            )
            .child(icon("ellipsis", 14., rgb(pal().text)))
            .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| s.group_menu(&id, e.position(), w, cx)))
        });
        let chain = (!ro).then(|| {
            let (id, on) = (gid.clone(), g.linked);
            chip(
                SharedString::from(format!("jam-group-link-{key}")),
                format!(
                    "Linked editing of group {}: a region edit goes to all its tracks",
                    g.name
                ),
                on,
                pal().accent,
                18.,
            )
            .child(icon("link", 12., rgb(if on { pal().accent } else { pal().muted })))
            .on_click(cx.listener(move |s, _, _, cx| s.toggle_linked(&id, cx)))
        });
        let fx = {
            let id = gid.clone();
            let key = rack_key(&gid);
            let on = (self.mix.racks.iter()).any(|r| r.track == key && r.slots.iter().any(|s| s.name.is_some()));
            chip(
                SharedString::from(format!("jam-group-fx-{key}")),
                format!("Effects on group {}: volume and mute act before them", g.name),
                on,
                pal().accent,
                18.,
            )
            .text_size(u(10.))
            .text_color(rgb(if on { pal().accent } else { pal().muted }))
            .child("FX")
            .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| s.group_fx(&id, e.position(), w, cx)))
        };
        let line = || div().flex().flex_none().items_center().gap(u(3.));
        let title = line()
            .h(u(22.))
            .child(fold)
            .child(div().flex_1().min_w(u(0.)).flex().child(name));
        let controls = line()
            .h(u(22.))
            .child(m)
            .child(so)
            .child(r)
            .child(fader)
            .child(db_value(db));
        let body = div()
            .flex()
            .flex_col()
            .justify_center()
            .gap(u(2.))
            .child(title.child(fx).children(chain).children(more))
            .child(controls);
        let id = gid.clone();
        div()
            .id(SharedString::from(format!("jam-group-{key}")))
            .absolute()
            .left_0()
            .top(u(top))
            .w_full()
            .h(u(HEAD_H))
            .flex()
            .items_center()
            .gap_2()
            .px_1()
            .overflow_hidden()
            .border_b_1()
            .border_color(rgb(pal().row))
            .bg(rgb(pal().row))
            .when(up, |d| d.shadow(vec![shadow(4., 12., 0.4, false)]))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    s.group_menu(&id, e.position, w, cx);
                }),
            )
            .child(group_mark(g.hex()))
            .children(grip)
            .child(div().flex_none().w(u(5.)).h_full().bg(rgb(g.hex())))
            .child(body.flex_1().min_w(u(0.)).h_full())
            .into_any_element()
    }
}

/// The bar down the left edge of a group's header and of each member's, so where the group ends shows.
pub(in crate::views::jam) fn group_mark(hex: u32) -> gpui::Div {
    div().absolute().left_0().top_0().bottom_0().w(u(4.)).bg(rgb(hex))
}
