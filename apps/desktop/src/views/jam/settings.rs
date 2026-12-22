//! Song settings (#629), the gear's menu: what everyone hears (saved in the song, or played for the channel) on the
//! left, what is yours on this device on the right.
use gpui::{
    ClickEvent, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, anchored, deferred, div, rgb,
};
use pf_core::jam::state::JamCmd;

use super::model::Song;
use super::{Ask, JamView, btn, lcd, side, u};
use crate::mixer::look::{line, shadow};
use crate::palette::pal;
use crate::widgets::lamp::lamp;
use crate::widgets::switch::switch;

fn heading(text: &'static str) -> gpui::Div {
    div()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(pal().muted))
        .child(text)
}

impl JamView {
    /// One step of the song's tempo (`bpm`) or meter (`beats`), for everyone.
    pub(super) fn step_song(&mut self, field: &str, by: f64, cx: &mut Context<Self>) {
        let Some(s) = &self.song else { return };
        let (now, lo, hi) = if field == "bpm" {
            (s.bpm, 30.0, 300.0)
        } else {
            (s.beats, 1.0, 12.0)
        };
        let to = (now.round() + by).clamp(lo, hi);
        if to != now && !self.read_only() {
            let mut op = serde_json::json!({ "do": "edit" });
            op[field] = serde_json::json!(to);
            self.send(JamCmd::Op(op));
        }
        cx.notify();
    }

    pub(super) fn render_song_settings(&self, s: &Song, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let bars = self.render_bars(s, cx)?;
        let b = self.bars.as_ref()?;
        // another's rename shows in the box unless you have typed something else there
        let (seen, sent) = b.name_seen.borrow().clone();
        if seen != s.name {
            let text = b.name.read(cx).text().trim();
            if text == seen.trim() || text == sent {
                b.name.update(cx, |t, cx| t.set_text(&s.name, cx));
            }
            *b.name_seen.borrow_mut() = (s.name.clone(), String::new());
        }
        let panel = div()
            .occlude() // what is under it takes no click
            .flex()
            .gap_4()
            .p_3()
            .text_size(u(12.))
            .rounded(u(9.))
            .bg(rgb(pal().panel))
            .border_1()
            .border_color(rgb(line()))
            .shadow(vec![shadow(6., 18., 0.5, false)])
            .child(self.settings_everyone(s, b, cx))
            .child(self.settings_yours(bars, cx));
        Some(deferred(anchored().snap_to_window().child(panel)).with_priority(1))
    }

    fn settings_everyone(&self, s: &Song, b: &lcd::Bars, cx: &mut Context<Self>) -> gpui::Div {
        let step = |id: &'static str, label: &'static str, tip: &'static str, field: &'static str, by: f64| {
            btn(id, label, tip).on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                s.step_song(field, if e.modifiers().shift { by * 10.0 } else { by }, cx);
            }))
        };
        let row = |label: &'static str| div().flex().items_center().gap_1().child(div().w(u(44.)).child(label));
        let value = |v: String| div().w(u(36.)).flex().justify_center().child(v);
        let click_on = self.vm.together.click.is_some();
        let click_all = lamp(
            "jam-click-all",
            "Click for everyone in your voice channel, on the song's tempo".to_owned(),
            "Click for everyone",
            click_on,
            pal().accent,
        )
        .flex_none()
        .h(u(22.))
        .px(u(8.))
        .on_click(cx.listener(|s, _, _, cx| {
            if s.vm.together.click.is_some() {
                s.send(JamCmd::StopClick);
            } else {
                let (bpm, beats) = s
                    .song
                    .as_ref()
                    .map_or((None, None), |g| (Some(g.bpm), Some(g.beats as u32)));
                s.send(JamCmd::Click { bpm, beats });
            }
            cx.notify();
        }));
        let id = self.song_id.clone();
        div()
            .w(u(220.))
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .child(heading("Song · for everyone"))
            .child(row("Name").child(div().w(u(160.)).child(b.name.clone())))
            .child(
                row("Tempo")
                    .child(step("jam-set-bpm-down", "−", "Tempo down (Shift: 10)", "bpm", -1.0))
                    .child(value(s.bpm.to_string()))
                    .child(step("jam-set-bpm-up", "+", "Tempo up (Shift: 10)", "bpm", 1.0)),
            )
            .child(
                row("Meter")
                    .child(step("jam-set-beats-down", "−", "Fewer beats in a bar", "beats", -1.0))
                    .child(value(format!("{}/4", s.beats)))
                    .child(step("jam-set-beats-up", "+", "More beats in a bar", "beats", 1.0)),
            )
            .child(
                div()
                    .text_size(u(11.))
                    .text_color(rgb(pal().muted))
                    .child("Tempo and meter wait while someone records."),
            )
            .child(click_all)
            .child(
                div()
                    .text_size(u(11.))
                    .text_color(rgb(pal().muted))
                    .child(self.sync_status()),
            )
            .child(div().h(u(8.)))
            .child(
                btn("jam-set-delete", "Delete song…", "Delete song (its maker or an admin)")
                    .debug_selector(|| "jam-set-delete".into())
                    .text_color(rgb(pal().error))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.ask = id.clone().map(Ask::Song);
                        s.name_apply(cx);
                        s.bars = None;
                        cx.notify();
                    })),
            )
    }

    fn settings_yours(&self, bars: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        // Measure: the engine keeps what it finds per device and places takes by it (today's recording offset)
        let device = self
            .player
            .mixer_vms()
            .and_then(|v| v.borrow().strips.iter().find_map(|s| s.device.clone()));
        let measure = device.as_ref().filter(|d| d.can_measure).map(|_| {
            btn(
                "jam-measure",
                "Measure round trip",
                "Measure the round trip: a loud click out on Out 1, found again on your input through a cable; takes land by it",
            )
            .on_click(cx.listener(|s, _, _, _| s.player.mixer(pf_core::MixerCommand::Measure)))
        });
        let trip = device.and_then(|d| d.round_trip).map(|r| {
            div()
                .id("jam-round-trip")
                .role(Role::Status)
                .text_color(rgb(pal().muted))
                .child(r)
        });
        div()
            .w(u(400.))
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .child(heading("Yours · on this device"))
            .child(switch("jam-set-click", "Click", "", self.rec.click, {
                let me = cx.weak_entity();
                move |_, _, cx| {
                    me.update(cx, JamView::toggle_metronome).ok();
                }
            }))
            .child(self.count_in_choice(cx))
            .child(switch("jam-set-notes", "Show notes", "", !self.vm.layout.hide_notes, {
                let me = cx.weak_entity();
                move |_, _, cx| {
                    me.update(cx, JamView::toggle_show_notes).ok();
                }
            }))
            .child(switch("jam-set-follow", "Follow the playhead", "", self.follow, {
                let me = cx.weak_entity();
                move |_, _, cx| {
                    me.update(cx, JamView::toggle_follow).ok();
                }
            }))
            .child(
                btn(
                    "jam-set-notify",
                    "Notifications…",
                    "Notifications for this song's chat and notes",
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    s.name_apply(cx);
                    s.bars = None;
                    cx.emit(side::SongBell);
                    cx.notify();
                })),
            )
            .child(bars)
            .children(measure)
            .children(trip)
            .children(self.render_offset(cx))
    }
}
