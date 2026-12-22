//! Song settings (#629), the gear's menu: what everyone hears (saved in the song, or played for the channel) on the
//! left, what is yours on this device on the right.
use gpui::{
    ClickEvent, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, anchored, deferred, div, rgb,
};
use pf_core::jam::state::JamCmd;
use serde_json::{Value, json};

use super::model::Song;
use super::{Ask, JamView, btn, lcd, side, u};
use crate::mixer::look::{line, shadow};
use crate::palette::pal;
use crate::widgets::lamp::lamp;
use crate::widgets::switch::switch;

/// The keys the steppers walk; `m` (minor) is its own switch.
const KEYS: [&str; 13] = ["", "C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];

/// `key` one step along [`KEYS`], staying major or minor; off the list (another app's text): from the start.
fn key_step(key: &str, up: bool) -> String {
    let root = key.strip_suffix('m').unwrap_or(key);
    let at = KEYS.iter().position(|k| *k == root).unwrap_or(0);
    let next = KEYS[(at + if up { 1 } else { KEYS.len() - 1 }) % KEYS.len()];
    let minor = if key.ends_with('m') && !next.is_empty() {
        "m"
    } else {
        ""
    };
    format!("{next}{minor}")
}

/// One choice of a row, as the count-in's.
fn choice(id: (&'static str, usize), label: &'static str, tip: &'static str, on: bool) -> gpui::Stateful<gpui::Div> {
    lamp(id, tip.to_owned(), label, on, pal().accent)
        .flex_none()
        .h(u(22.))
        .px(u(8.))
}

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

    /// One of the song's settings (#629) as the room sent it.
    fn song_setting(&self, field: &str) -> Option<&Value> {
        self.src.as_ref()?.get(field)
    }

    /// The count-in the song sets for everyone.
    pub(super) fn song_count_in(&self) -> Option<u32> {
        self.song_setting("countIn")?.as_u64().map(|n| n.min(2) as u32)
    }

    /// Bars counted in before a take: the song's, else your own.
    pub(super) fn count_in(&self) -> u32 {
        self.song_count_in().unwrap_or(self.rec.count_in)
    }

    /// The song's default loop braces, while you have set none of your own.
    pub(super) fn default_loop(&mut self) {
        let bars = |k: &str| self.song_setting("loop")?.get(k)?.as_f64();
        if self.cycle.is_none()
            && let (Some(from), Some(to), Some(s)) = (bars("from"), bars("to"), &self.song)
        {
            self.cycle = Some((from * s.bar(), to * s.bar()));
        }
    }

    fn edit_song(&mut self, field: &str, to: Value, cx: &mut Context<Self>) {
        if !self.read_only() {
            let mut op = json!({ "do": "edit" });
            op[field] = to;
            self.send(JamCmd::Op(op));
        }
        cx.notify();
    }

    fn settings_song(&self, cx: &mut Context<Self>) -> gpui::Div {
        let row = |label: &'static str| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(div().w(u(64.)).child(label))
        };
        let key = self
            .song_setting("key")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let minor = key.ends_with('m');
        let step = |id: &'static str, label: &'static str, tip: &'static str, to: String| {
            btn(id, label, tip).on_click(cx.listener(move |s, _, _, cx| s.edit_song("key", json!(to), cx)))
        };
        let shown = if key.is_empty() { "—".to_owned() } else { key.clone() };
        let other = match key.strip_suffix('m') {
            Some(root) => root.to_owned(),
            None if key.is_empty() => String::new(),
            None => format!("{key}m"),
        };
        let keys = row("Key")
            .child(step("jam-set-key-down", "−", "Key down", key_step(&key, false)))
            .child(div().w(u(36.)).flex().justify_center().child(shown))
            .child(step("jam-set-key-up", "+", "Key up", key_step(&key, true)))
            .child(
                choice(("jam-set-minor", 0), "Minor", "The key is minor", minor)
                    .on_click(cx.listener(move |s, _, _, cx| s.edit_song("key", json!(other), cx))),
            );
        let now = self.song_count_in();
        let mut count = row("Count-in");
        for (i, (to, label, tip)) in [
            (None, "Own", "Each person's own count-in"),
            (Some(0), "Off", "No count-in, for everyone"),
            (Some(1), "1 bar", "One bar counted in, for everyone"),
            (Some(2), "2 bars", "Two bars counted in, for everyone"),
        ]
        .into_iter()
        .enumerate()
        {
            count = count.child(
                choice(("jam-set-song-count", i), label, tip, now == to)
                    .on_click(cx.listener(move |s, _, _, cx| s.edit_song("countIn", json!(to), cx))),
            );
        }
        let bars = |k: &str| self.song_setting("loop").and_then(|l| l.get(k)).and_then(Value::as_u64);
        let range = match (bars("from"), bars("to")) {
            (Some(a), Some(b)) => format!("bars {}–{b}", a + 1),
            _ => "none".to_owned(),
        };
        let looped = row("Loop")
            .child(range)
            .child(
                btn("jam-set-loop", "Use mine", "Make your loop the song's default loop").on_click(cx.listener(
                    |s, _, _, cx| {
                        let span = s.cycle.zip(s.song.as_ref().map(|g| g.bar()));
                        if let Some(((a, b), bar)) = span {
                            let from = (a / bar).round().max(0.0) as u32;
                            let to = ((b / bar).round() as u32).max(from + 1);
                            s.edit_song("loop", json!({ "from": from, "to": to }), cx);
                        } else {
                            s.status = Some("Set a loop first: drag along the top of the ruler.".into());
                            cx.notify();
                        }
                    },
                )),
            )
            .child(
                btn("jam-set-loop-clear", "Clear", "No default loop")
                    .on_click(cx.listener(|s, _, _, cx| s.edit_song("loop", Value::Null, cx))),
            );
        let limited = self.song_setting("editors").and_then(Value::as_str) == Some("creator");
        let mut who = row("Record & edit");
        for (i, (to, label, tip)) in [
            ("everyone", "Everyone", "Everyone in the room records and edits"),
            (
                "creator",
                "Maker + admins",
                "Only the song's maker and room admins record and edit",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            who = who.child(
                choice(("jam-set-editors", i), label, tip, limited == (to == "creator"))
                    .on_click(cx.listener(move |s, _, _, cx| s.edit_song("editors", json!(to), cx))),
            );
        }
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .child(keys)
            .child(count)
            .child(looped)
            .child(who)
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
            .w(u(260.))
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
                    .child("The song's settings wait while someone records."),
            )
            .child(self.settings_song(cx))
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
            .child(match self.song_count_in() {
                Some(_) => div().child("Count-in: set by the song"),
                None => self.count_in_choice(cx),
            })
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

#[cfg(test)]
mod tests {
    use super::key_step;

    #[test]
    fn the_key_steps_wrap_and_stay_minor() {
        assert_eq!(key_step("", true), "C");
        assert_eq!(key_step("", false), "B");
        assert_eq!(key_step("Bm", true), "");
        assert_eq!(key_step("F#m", true), "Gm");
        assert_eq!(key_step("D dorian", true), "C", "another app's text");
    }
}
