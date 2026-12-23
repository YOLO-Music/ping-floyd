//! Song settings (#629), the gear's menu: what everyone hears (saved in the song, or played for the channel) on the
//! left, what is yours on this device on the right.
use gpui::{
    App, ClickEvent, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, Window, anchored, deferred, div, rgb,
};
use pf_core::jam::state::JamCmd;
use serde_json::{Value, json};

use super::model::Song;
use super::{Ask, JamView, btn, lcd, side, u};
use crate::mixer::look::{line, shadow};
use crate::palette::pal;
use crate::widgets::lamp::lamp;
use crate::widgets::segmented::{segment, segment_off};
use crate::widgets::switch::switch;
use crate::widgets::tooltip::tip;

/// The keys' roots; `m` after one is minor.
const ROOTS: [&str; 12] = ["C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];

/// Your click's level while you have picked none.
pub(super) const CLICK_LEVEL: f64 = 0.5;

/// `key`'s note (its place in [`ROOTS`]) and whether it is minor; none for no key, or another app's own text.
fn key_parts(key: &str) -> Option<(usize, bool)> {
    let (root, minor) = key.strip_suffix('m').map_or((key, false), |r| (r, true));
    ROOTS.iter().position(|r| *r == root).map(|at| (at, minor))
}

/// The song's key: its note in two rows of six, then none, major or minor.
fn key_rows(key: &str, off: bool, cx: &mut Context<JamView>) -> gpui::Div {
    let now = key_parts(key);
    let minor = now.is_some_and(|k| k.1);
    let pick = move |s: &mut JamView, root: usize, cx: &mut Context<JamView>| {
        let key = format!("{}{}", ROOTS[root], if minor { "m" } else { "" });
        s.edit_song("key", json!(key), cx);
    };
    let notes = |id: &'static str, from: usize, cx: &mut Context<JamView>| {
        let list: [(Option<usize>, &'static str); 6] = std::array::from_fn(|i| (Some(from + i), ROOTS[from + i]));
        let pick = move |s: &mut JamView, to: Option<usize>, cx: &mut Context<JamView>| {
            pick(s, to.unwrap_or(0), cx);
        };
        choices(div().flex().gap_1(), id, now.map(|k| k.0), &list, off, pick, cx)
    };
    let kinds = [
        (Some(None), "No key"),
        (Some(Some(false)), "Major"),
        (Some(Some(true)), "Minor"),
    ];
    let kind = if key.is_empty() {
        Some(None)
    } else {
        now.map(|k| Some(k.1))
    };
    let root = now.map_or(0, |k| k.0);
    let pick_kind = move |s: &mut JamView, to: Option<Option<bool>>, cx: &mut Context<JamView>| {
        let key = to.flatten().map_or_else(String::new, |minor| {
            format!("{}{}", ROOTS[root], if minor { "m" } else { "" })
        });
        s.edit_song("key", json!(key), cx);
    };
    let rows = div()
        .flex()
        .flex_col()
        .gap_1()
        .child(notes("jam-set-key-a", 0, cx))
        .child(notes("jam-set-key-b", 6, cx))
        .child(choices(
            div().flex().gap_1(),
            "jam-set-key-kind",
            kind,
            &kinds,
            off,
            pick_kind,
            cx,
        ))
        // a key off the list (another app's text) still shows
        .children((!key.is_empty() && now.is_none()).then(|| quiet_line(key.to_owned())));
    row("Key").items_start().child(rows)
}

/// A row of the menu: its controls start at the same edge as every other row's.
fn row(label: &'static str) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(div().w(u(64.)).flex_none().child(label))
}

/// A row of yours: no shared edge to keep.
fn named(label: &'static str) -> gpui::Div {
    div().flex().items_center().gap_1().child(label)
}

/// `row` with one segment a choice, `now` picked; each segment's test name is `id-n`.
fn choices<T: Copy + PartialEq + 'static>(
    mut row: gpui::Div,
    id: &'static str,
    now: T,
    list: &[(T, &'static str)],
    off: bool,
    pick: impl Fn(&mut JamView, T, &mut Context<JamView>) + Copy + 'static,
    cx: &mut Context<JamView>,
) -> gpui::Div {
    for (i, &(to, label)) in list.iter().enumerate() {
        let seg = if off {
            segment_off((id, i), label, now == to).into_any_element()
        } else {
            let on_click = cx.listener(move |s, _: &ClickEvent, _, cx| pick(s, to, cx));
            segment((id, i), label, now == to, on_click).into_any_element()
        };
        row = row.child(div().debug_selector(move || format!("{id}-{i}")).child(seg));
    }
    row
}

/// `el` with its click, or dimmed and dead while `off`.
fn live(
    el: crate::widgets::motion::Eased,
    off: bool,
    h: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> crate::widgets::motion::Eased {
    if off {
        el.opacity(0.4).aria_disabled(true)
    } else {
        el.on_click(h)
    }
}

fn heading(text: &'static str) -> gpui::Div {
    div()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(pal().muted))
        .child(text)
}

fn quiet_line(text: impl Into<gpui::SharedString>) -> gpui::Div {
    div().text_size(u(11.)).text_color(rgb(pal().muted)).child(text.into())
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
        if to != now {
            self.edit_song(field, json!(to), cx);
        }
        cx.notify();
    }

    /// One of the song's settings (#629) as the room sent it.
    fn song_setting(&self, field: &str) -> Option<&Value> {
        self.src.as_ref()?.get(field)
    }

    /// The song's key, if it has one.
    pub(super) fn song_key(&self) -> Option<&str> {
        self.song_setting("key")?.as_str().filter(|k| !k.is_empty())
    }

    /// You are the song's maker (its `mine` names it) or a room admin.
    fn song_maker(&self) -> bool {
        let made = || {
            let id = self.song_setting("id")?;
            Some(self.song_setting("mine")?.as_array()?.contains(id))
        };
        self.vm.admin || made() == Some(true)
    }

    /// Whether a list offers Delete for the song `id`: to its maker or an admin, the only ones the room lets. The open
    /// song says whether you made it; of another the list knows only the name it was made under (today's `owns`).
    pub(super) fn may_delete(&self, id: &str) -> bool {
        if self.src.is_some() && self.song_id.as_deref() == Some(id) {
            return self.song_maker();
        }
        self.vm.admin || self.vm.songs.iter().any(|r| r.id == id && r.by == self.vm.me)
    }

    /// Why you can't change the song's own settings now.
    pub(super) fn song_off(&self) -> Option<String> {
        if self.song_setting("editors").and_then(Value::as_str) == Some("creator") && !self.song_maker() {
            return Some("Only the song's maker or a room admin can change the song.".to_owned());
        }
        let locks = self.vm.open.as_ref().map_or(&[][..], |o| &o.locks[..]);
        let who = match locks.iter().find(|l| !l.mine) {
            Some(l) => format!("{} is", l.name),
            None if self.rec.busy() || !locks.is_empty() => "You are".to_owned(),
            None => return None,
        };
        Some(format!("{who} recording: the song's settings wait for the take."))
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

    /// Sends one change to the song, or says why it can't be changed now.
    pub(super) fn edit_song(&mut self, field: &str, to: Value, cx: &mut Context<Self>) {
        if let Some(why) = self.song_off() {
            self.status = Some(why);
        } else if !self.read_only() {
            let mut op = json!({ "do": "edit" });
            op[field] = to;
            self.send(JamCmd::Op(op));
        }
        cx.notify();
    }

    /// Key, count-in, default loop and who edits.
    fn settings_song(&self, off: bool, cx: &mut Context<Self>) -> gpui::Div {
        let key = self.song_key().unwrap_or("").to_owned();
        let count = choices(
            row("Count-in"),
            "jam-set-song-count",
            self.song_count_in(),
            &[
                (None, "Each person's"),
                (Some(0), "Off"),
                (Some(1), "1 bar"),
                (Some(2), "2 bars"),
            ],
            off,
            |s, to, cx| s.edit_song("countIn", json!(to), cx),
            cx,
        );
        let bars = |k: &str| self.song_setting("loop").and_then(|l| l.get(k)).and_then(Value::as_u64);
        let range = bars("from").zip(bars("to"));
        let use_mine = cx.listener(|s, _: &ClickEvent, _, cx| {
            let span = s.cycle.zip(s.song.as_ref().map(|g| g.bar()));
            if let Some(((a, b), bar)) = span {
                let from = (a / bar).round().max(0.0) as u32;
                let to = ((b / bar).round() as u32).max(from + 1);
                s.edit_song("loop", json!({ "from": from, "to": to }), cx);
            } else {
                s.status = Some("Set a loop first: drag along the top of the ruler.".into());
                cx.notify();
            }
        });
        let clear = cx.listener(|s, _: &ClickEvent, _, cx| s.edit_song("loop", Value::Null, cx));
        let looped = row("Loop")
            .child(range.map_or_else(|| "none".to_owned(), |(a, b)| format!("bars {}–{b}", a + 1)))
            .child(live(
                btn("jam-set-loop", "Use mine", "Make your loop the song's default loop")
                    .debug_selector(|| "jam-set-loop".into()),
                off,
                use_mine,
            ))
            .children(range.map(|_| {
                live(
                    btn("jam-set-loop-clear", "Clear", "No default loop")
                        .debug_selector(|| "jam-set-loop-clear".into()),
                    off,
                    clear,
                )
            }));
        let limited = self.song_setting("editors").and_then(Value::as_str) == Some("creator");
        let maker = self.song_maker();
        let who = choices(
            row("Editing"),
            "jam-set-editors",
            limited,
            &[(false, "Everyone"), (true, "Maker + admins")],
            off || !maker,
            |s, to, cx| s.edit_song("editors", json!(if to { "creator" } else { "everyone" }), cx),
            cx,
        );
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .child(key_rows(&key, off, cx))
            .child(count)
            .child(looped)
            .child(who)
            .children((!off && !maker).then(|| quiet_line("Only the song's maker or a room admin can change Editing.")))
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
        let why = self.song_off();
        let off = why.is_some();
        let step = |id: &'static str, label: &'static str, tip: &'static str, field: &'static str, by: f64| {
            let h = cx.listener(move |s, e: &ClickEvent, _, cx| {
                s.step_song(field, if e.modifiers().shift { by * 10.0 } else { by }, cx);
            });
            live(btn(id, label, tip).debug_selector(move || id.into()), off, h)
        };
        let value = |v: String| div().w(u(36.)).flex().justify_center().child(v);
        let name = if off {
            div().opacity(0.6).child(s.name.clone())
        } else {
            div().w(u(160.)).child(b.name.clone())
        };
        let tempo = row("Tempo")
            .child(step("jam-set-bpm-down", "−", "Tempo down (Shift: 10)", "bpm", -1.0))
            .child(value(s.bpm.to_string()))
            .child(step("jam-set-bpm-up", "+", "Tempo up (Shift: 10)", "bpm", 1.0));
        let meter = row("Meter")
            .child(step("jam-set-beats-down", "−", "Fewer beats in a bar", "beats", -1.0))
            .child(value(format!("{}/4", s.beats)))
            .child(step("jam-set-beats-up", "+", "More beats in a bar", "beats", 1.0));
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
        let maker = self.song_maker();
        let delete_tip = if maker {
            "Delete song"
        } else {
            "Only whoever made the song (or an admin) can delete it."
        };
        let delete = cx.listener(move |s, _: &ClickEvent, _, cx| {
            s.name_apply(cx);
            s.bars = None;
            if let Some(id) = id.clone() {
                s.ask(Ask::Song(id), cx);
            }
            cx.notify();
        });
        div()
            .w(u(340.))
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .child(heading("Song · for everyone"))
            .children(why.map(|why| quiet_line(why).debug_selector(|| "jam-set-why".into())))
            .child(row("Name").child(name))
            .child(tempo)
            .child(meter)
            .child(self.settings_song(off, cx))
            .child(click_all)
            .child(quiet_line(self.sync_status()))
            .child(live(
                btn("jam-set-delete", "Delete song…", delete_tip)
                    .debug_selector(|| "jam-set-delete".into())
                    .text_color(rgb(pal().error))
                    .tooltip(tip(delete_tip)),
                !maker,
                delete,
            ))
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
                .aria_label(r.clone())
                .text_color(rgb(pal().muted))
                .child(r)
        });
        let click_level = choices(
            named("Click volume"),
            "jam-set-click-level",
            self.rec.click_level.unwrap_or(CLICK_LEVEL),
            &[(0.25, "Quiet"), (CLICK_LEVEL, "Normal"), (1.0, "Loud")],
            false,
            JamView::set_click_level,
            cx,
        );
        let count_in = match self.song_count_in() {
            Some(_) => div().child("Count-in: set by the song"),
            None => choices(
                named("Count-in"),
                "jam-set-count",
                self.rec.count_in,
                &[(0, "Off"), (1, "1 bar"), (2, "2 bars")],
                false,
                JamView::set_count_in,
                cx,
            ),
        };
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
            .child(click_level)
            .child(count_in)
            .child(choices(
                named("Upload takes"),
                "jam-set-upload",
                self.rec.ask_upload,
                &[(false, "Right away"), (true, "Ask each time")],
                false,
                JamView::set_ask_upload,
                cx,
            ))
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
                .on_click(cx.listener(|s, e: &gpui::ClickEvent, _, cx| {
                    s.name_apply(cx);
                    s.bars = None;
                    cx.emit(side::SongBell(e.position()));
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
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use pf_core::Command;
    use pf_core::jam::state::JamCmd;
    use pf_core::jam::vm::LockVm;
    use serde_json::{Value, json};

    use super::super::window_tests::{draw, jam, jam_window, open};
    use super::key_parts;
    use crate::views::harness::Harness;

    #[test]
    fn a_key_is_a_note_and_major_or_minor() {
        assert_eq!(key_parts("F#m"), Some((6, true)));
        assert_eq!(key_parts("Bb"), Some((10, false)));
        assert_eq!(key_parts(""), None);
        assert_eq!(key_parts("D dorian"), None, "another app's text");
    }

    /// The menu open on a song with `extra` fields, `lock` held on it.
    fn menu(name: &str, extra: &Value, lock: Option<LockVm>, cx: &mut TestAppContext) -> (Harness, VisualTestContext) {
        let (h, mut v) = jam_window(name, &json!([]), cx);
        let mut vm = open(&json!([]));
        let mut song = json!({ "id": "s1", "name": "Blue", "bpm": 120, "beats": 4, "tracks": [] });
        for (k, x) in extra.as_object().unwrap() {
            song[k] = x.clone();
        }
        let o = vm.open.as_mut().unwrap();
        o.song = Some(std::sync::Arc::new(song));
        o.locks = lock.into_iter().collect();
        jam(&h, &mut v, |j, w, cx| {
            j.set_vm(vm, cx);
            j.toggle_bars(w, cx);
        });
        draw(&mut v);
        (h, v)
    }

    fn click(v: &mut VisualTestContext, what: &'static str) {
        let at = v.debug_bounds(what).unwrap_or_else(|| panic!("no {what}")).center();
        v.simulate_click(at, Modifiers::none());
        draw(v);
    }

    fn edits(h: &mut Harness) -> Vec<Value> {
        std::iter::from_fn(|| h.commands.try_recv().ok())
            .filter_map(|c| match c {
                Command::Jam(JamCmd::Op(op)) => Some(op),
                _ => None,
            })
            .collect()
    }

    #[gpui::test]
    fn a_key_is_picked_with_its_note_and_minor(cx: &mut TestAppContext) {
        let (mut h, mut v) = menu("set-key", &json!({ "key": "D" }), None, cx);
        assert!(v.debug_bounds("jam-set-why").is_none());
        assert!(v.debug_bounds("jam-set-loop-clear").is_none(), "nothing to clear");
        click(&mut v, "jam-set-key-a-1");
        assert_eq!(edits(&mut h), [json!({ "do": "edit", "key": "C#" })]);
        click(&mut v, "jam-set-key-kind-2");
        assert_eq!(edits(&mut h), [json!({ "do": "edit", "key": "Dm" })]);
        click(&mut v, "jam-set-editors-1");
        assert_eq!(edits(&mut h).len(), 0, "not the maker");
    }

    #[gpui::test]
    fn escape_closes_song_settings_and_the_gear_has_the_keys_again(cx: &mut TestAppContext) {
        let (h, mut v) = jam_window("set-escape", &json!([]), cx);
        click(&mut v, "jam-bars");
        let focused = |v: &mut VisualTestContext| jam(&h, v, |_, w, cx| w.focused(cx));
        let gear = focused(&mut v);
        v.simulate_keystrokes("tab");
        draw(&mut v);
        assert_ne!(focused(&mut v), gear);
        v.simulate_keystrokes("escape");
        draw(&mut v);
        assert!(jam(&h, &mut v, |j, _, _| j.bars.is_none()));
        assert_eq!(focused(&mut v), gear);
    }

    #[gpui::test]
    fn the_songs_controls_are_off_for_who_may_not_edit_and_say_why(cx: &mut TestAppContext) {
        let (mut h, mut v) = menu("set-closed", &json!({ "editors": "creator" }), None, cx);
        assert!(v.debug_bounds("jam-set-why").is_some());
        for what in [
            "jam-set-bpm-up",
            "jam-set-song-count-2",
            "jam-set-loop",
            "jam-set-key-a-1",
        ] {
            click(&mut v, what);
        }
        assert_eq!(edits(&mut h).len(), 0);
        click(&mut v, "jam-set-delete");
        assert!(jam(&h, &mut v, |j, _, _| j.ask.is_none()), "not yours to delete");
        click(&mut v, "jam-set-count-2");
        assert_eq!(jam(&h, &mut v, |j, _, _| j.rec.count_in), 2, "your own stays usable");
    }

    #[gpui::test]
    fn the_maker_edits_and_a_take_holds_the_settings(cx: &mut TestAppContext) {
        let made = json!({ "editors": "creator", "mine": ["s1"] });
        let (mut h, mut v) = menu("set-maker", &made, None, cx);
        click(&mut v, "jam-set-editors-0");
        assert_eq!(edits(&mut h), [json!({ "do": "edit", "editors": "everyone" })]);
        let lock = LockVm {
            name: "bob".into(),
            tracks: Some(vec![json!(1)]),
            mine: false,
        };
        let (mut h, mut v) = menu("set-locked", &made, Some(lock), cx);
        assert!(v.debug_bounds("jam-set-why").is_some());
        click(&mut v, "jam-set-bpm-up");
        click(&mut v, "jam-set-editors-0");
        assert_eq!(edits(&mut h).len(), 0);
    }

    #[gpui::test]
    fn the_top_bar_shows_the_key_where_there_is_room(cx: &mut TestAppContext) {
        let (_h, mut v) = menu("set-bar-key", &json!({ "key": "F#m" }), None, cx);
        for (width, shown) in [(1440., true), (940., false), (1440., true)] {
            v.simulate_resize(gpui::size(gpui::px(width), gpui::px(700.)));
            v.run_until_parked(); // nothing but the resize asks for a frame
            assert_eq!(v.debug_bounds("jam-lcd-key").is_some(), shown, "{width}");
        }
    }
}
