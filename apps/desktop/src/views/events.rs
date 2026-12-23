//! Scheduled jams (parity.md "Scheduled jams"; `renderer/events.ts` today): the calendar button's dialog with the list
//! (time, channel, who's going, your answer as segments), the form to add or change one with a month calendar and time
//! chips (pickers, no typed dates), Add to calendar (an .ics through a save-file dialog) and the reminder. The rules
//! and the .ics are pf-core's `schedule`; this is the dialog.
use std::cell::RefCell;
use std::rc::Rc;

use gpui::Focusable as _;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, rems, rgb,
};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _};
use pf_core::Command;
use pf_core::notify::Target;
use pf_core::schedule::{JamEventVm, Rsvp, ScheduleCmd, file_name, ics};
use pf_proto::Ms;

use super::people::now_ms;
use super::{Shell, pal};
use crate::widgets::TextInput;
use crate::widgets::a11y::focus_ring;
use crate::widgets::button::{danger, ghost, quiet};
use crate::widgets::tokens as t;

/// What the shell keeps: the dialog is wanted (a reminder's click, with no window in hand to open it).
#[derive(Default)]
pub(super) struct EventsUi {
    pub want: bool,
}

/// The add or change form.
struct Form {
    /// The jam being changed; `None`: a new one.
    editing: Option<String>,
    title: Entity<TextInput>,
    day: Date,
    /// The month the calendar shows (its first day).
    month: Date,
    /// 1 to 12, minutes in fives, and PM.
    hour: i8,
    minute: i8,
    pm: bool,
    voice: Option<String>,
    error: Option<String>,
    /// The jam's own start when editing: kept if the pickers still say what they said (they round to 5 minutes).
    orig: Option<u64>,
}

#[derive(Default)]
struct State {
    /// The add form under the list, or the jam being changed (today's `#event-form`).
    form: Option<Form>,
    /// The calendar and clock are out, under the When field.
    picking: bool,
    /// What the last save-to-file said.
    saved: Option<String>,
}

fn zone() -> TimeZone {
    TimeZone::system()
}

fn at(ms: u64) -> jiff::ZonedDateTime {
    Timestamp::from_millisecond(i64::try_from(ms).unwrap_or(0))
        .unwrap_or_default()
        .to_zoned_datetime(zone())
}

/// `Sat, Dec 19, 8:00 PM`, in this computer's zone.
fn when_text(ms: u64) -> String {
    at(ms).strftime("%a, %b %-d, %-I:%M %p").to_string()
}

/// The form's moment as ms, in this computer's zone (`None`: no such local time).
fn moment(day: Date, hour: i8, minute: i8, pm: bool) -> Option<u64> {
    local(day, hour % 12 + if pm { 12 } else { 0 }, minute)
}

/// A 24-hour local time on `day` as ms.
fn local(day: Date, hour: i8, minute: i8) -> Option<u64> {
    let z = day.at(hour, minute, 0, 0).to_zoned_datetime(zone()).ok()?;
    u64::try_from(z.timestamp().as_millisecond()).ok()
}

/// The month's days laid out in weeks that start on Sunday: blanks before the 1st and after the last.
fn month_grid(month: Date) -> Vec<Option<Date>> {
    let first = month.first_of_month();
    let lead = usize::try_from(first.weekday().to_sunday_zero_offset()).unwrap_or(0);
    let mut cells: Vec<Option<Date>> = vec![None; lead];
    cells.extend((0..first.days_in_month()).map(|d| first.checked_add(i32::from(d).days()).ok()));
    while !cells.len().is_multiple_of(7) {
        cells.push(None);
    }
    cells
}

/// The next whole hour after `now`.
fn next_hour(now: u64) -> u64 {
    let z = at(now);
    local(z.date(), z.hour(), 0).map_or(now, |h| h + 3_600_000)
}

impl Form {
    fn new(title: Entity<TextInput>, ms: u64, editing: Option<String>, voice: Option<String>) -> Self {
        let editing_when = editing.as_ref().map(|_| ms);
        let z = at(ms);
        let h = z.hour() % 12;
        Self {
            editing,
            title,
            day: z.date(),
            month: z.date().first_of_month(),
            hour: if h == 0 { 12 } else { h },
            minute: z.minute() / 5 * 5,
            pm: z.hour() >= 12,
            voice,
            error: None,
            orig: editing_when,
        }
    }
}

/// The form as it is this frame.
struct Snap {
    day: Date,
    month: Date,
    hour: i8,
    minute: i8,
    pm: bool,
    voice: Option<String>,
    error: Option<String>,
    editing: Option<String>,
    title: Entity<TextInput>,
}

/// The calendar's width at 100% zoom: seven 34 px days and their gaps.
/// The dialog with Day and Time side by side.
const WIDE: f32 = 620.;
const GRID_W: f32 = 262.;

fn chip(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, on: bool) -> crate::widgets::motion::Eased {
    crate::widgets::button::pick(id, label, on).aria_toggled(on.into())
}

impl Shell {
    /// The calendar button, or a reminder's click.
    pub(super) fn events_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let st = Rc::new(RefCell::new(State::default()));
        self.open_modal("Scheduled jams", move |s, w, cx| s.events_body(&st, w, cx), window, cx);
    }

    /// A reminder's click asked for the dialog: open it now that a window is in hand.
    pub(super) fn events_if_wanted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.events_ui.want) && self.modal.is_none() {
            self.events_dialog(window, cx);
        }
    }

    /// A reminder: a notice in the room, a notification, and a screen reader's line.
    pub(super) fn reminded(&mut self, text: &str, cx: &mut Context<Self>) {
        self.notice = Some(text.to_owned());
        self.announcer.say(text);
        self.notify_ui.remind("Scheduled jam", text, Target::Schedule);
        cx.notify();
    }

    fn events_body(&mut self, st: &Rc<RefCell<State>>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if st.borrow().form.is_none() {
            let voice = self
                .room
                .call
                .voice
                .clone()
                .filter(|v| self.room.voice_channels.contains(v));
            let title = cx.new(|cx| TextInput::new("Jam title", "Thursday jam", cx).labelled());
            st.borrow_mut().form = Some(Form::new(title, next_hour(now_ms()), None, voice));
        }
        let now = now_ms();
        let admin = self.am_admin();
        let room = self.current.clone().unwrap_or_default();
        let mut col = div().flex().flex_col().gap_3();
        let list: Vec<JamEventVm> = self
            .room
            .schedule
            .events
            .iter()
            .filter(|e| e.when.0 + 3_600_000 > now) // an hour after its start it leaves the list
            .cloned()
            .collect();
        if list.is_empty() {
            col = col.child(
                div()
                    .my(t::S_1)
                    .text_size(t::FS_SM)
                    .line_height(gpui::relative(t::LH))
                    .text_color(rgb(pal().muted))
                    .child("Nothing planned yet. Everyone going gets a reminder 10 minutes before."),
            );
        }
        for (i, e) in list.into_iter().enumerate() {
            col = col.child(Self::event_row(i, &e, admin, &room, st, cx));
        }
        if let Some(t) = st.borrow().saved.clone() {
            col = col.child(
                div()
                    .id("events-saved")
                    .role(Role::Status)
                    .text_color(rgb(pal().muted))
                    .aria_label(t.clone())
                    .child(t),
            );
        }
        col.child(self.events_form(st, window, cx)).into_any_element()
    }

    fn event_row(
        i: usize,
        e: &JamEventVm,
        admin: bool,
        room: &str,
        st: &Rc<RefCell<State>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = pal();
        let id = e.id.clone();
        let going = if e.going.is_empty() {
            "Nobody going yet".to_owned()
        } else {
            format!("Going: {}", e.going.join(", "))
        };
        let segs = Rsvp::ALL.iter().enumerate().map(|(k, &r)| {
            let id = id.clone();
            let on = e.me == Some(r);
            chip(("rsvp", i * 3 + k), r.label(), on)
                .when(on, |c| c.bg(rgb(p.green_fill)))
                .on_click(cx.listener(move |s, _, _, _| {
                    s.send_command(Command::Schedule(ScheduleCmd::Rsvp {
                        id: id.clone(),
                        rsvp: r,
                    }));
                }))
        });
        let said = |label: &str| SharedString::from(format!("{label}: {}", e.title));
        let save = {
            let (e, room) = (e.clone(), room.to_owned());
            let st = st.clone();
            ghost(("event-ics", i), "Add to calendar")
                .aria_label(said("Add to calendar"))
                .on_click(cx.listener(move |_, _, _, cx| {
                    save_ics(&e, &room, &st, cx);
                }))
        };
        let mut tools = div().flex().flex_wrap().gap_1().child(save);
        if e.mine || admin {
            let edit = {
                let (e, st) = (e.clone(), st.clone());
                quiet(("event-edit", i), "Edit")
                    .aria_label(said("Edit"))
                    .on_click(cx.listener(move |_, _, w, cx| {
                        let title = e.title.clone();
                        let field = cx.new(|cx| TextInput::new("Jam title", "What are you jamming?", cx));
                        field.update(cx, |t, cx| t.set_text(&title, cx));
                        w.focus(&field.focus_handle(cx), cx);
                        st.borrow_mut().form = Some(Form::new(field, e.when.0, Some(e.id.clone()), e.voice.clone()));
                        cx.notify();
                    }))
            };
            let delete = {
                let (id, title) = (id.clone(), e.title.clone());
                danger(("event-delete", i), "Delete")
                    .aria_label(said("Delete"))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let id = id.clone();
                        let then = move |s: &mut Shell, _: &mut Context<Shell>| {
                            s.send_command(Command::Schedule(ScheduleCmd::Delete { id }));
                        };
                        s.ask(
                            format!("Delete the scheduled jam \"{title}\" for everyone?"),
                            "Delete",
                            then,
                            cx,
                        );
                    }))
            };
            tools = tools.child(edit).child(delete);
        }
        let small = |line: String| div().text_size(t::FS_MD).text_color(rgb(p.text_2)).child(line);
        div()
            .flex()
            .flex_col()
            .gap(t::S_1)
            .px(t::S_3)
            .py(t::u(10.))
            .rounded(t::R_MD)
            .bg(rgb(p.panel))
            .child(small(format!(
                "{}{}",
                when_text(e.when.0),
                e.voice.as_ref().map_or_else(String::new, |v| format!(" · {v}"))
            )))
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(e.title.clone()))
            .child(small(going))
            .child(
                div()
                    .id(("rsvp-row", i))
                    .role(Role::Group)
                    .aria_label("Your answer")
                    .flex()
                    .gap_1()
                    .children(segs),
            )
            .child(tools)
            .into_any_element()
    }

    #[allow(clippy::too_many_lines)] // the form's pickers, top to bottom
    fn events_form(&mut self, st: &Rc<RefCell<State>>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = pal();
        let now = now_ms();
        let today = at(now).date();
        let channels = self.room.voice_channels.clone();
        let state = st.borrow();
        let Some(f) = state.form.as_ref() else {
            return div().into_any_element();
        };
        let f = Snap {
            day: f.day,
            month: f.month,
            hour: f.hour,
            minute: f.minute,
            pm: f.pm,
            voice: f.voice.clone(),
            error: f.error.clone(),
            editing: f.editing.clone(),
            title: f.title.clone(),
        };
        drop(state);
        self.modal_typed = !f.title.read(cx).text().is_empty();
        // the month's calendar
        let nav = |id: &'static str, label: &'static str, step: i32| {
            let st = st.clone();
            focus_ring(
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label(label)
                    .focusable()
                    .tab_stop(true),
            )
            .px_2()
            .child(crate::widgets::icon(
                if step < 0 { "chevron-left" } else { "chevron-right" },
                16.,
                rgb(pal().text),
            ))
            .on_click(cx.listener(move |_, _, _, cx| {
                if let Some(form) = st.borrow_mut().form.as_mut() {
                    form.month = form
                        .month
                        .checked_add(i32::from(step.signum() as i8).months())
                        .unwrap_or(form.month);
                }
                cx.notify();
            }))
        };
        let mut grid = div().flex().flex_col().gap_1();
        for (w, week) in month_grid(f.month).chunks(7).enumerate() {
            let mut row = div().flex().gap_1();
            for (d, cell) in week.iter().enumerate() {
                let slot = div()
                    .w(rems(34. / 16.))
                    .h(rems(28. / 16.))
                    .flex()
                    .items_center()
                    .justify_center();
                row = row.child(match cell {
                    None => slot.into_any_element(),
                    Some(day) => {
                        let day = *day;
                        let past = day < today;
                        let on = day == f.day;
                        let st = st.clone();
                        let label = at_day(day);
                        let b = slot
                            .id(("day", w * 7 + d))
                            .role(Role::Button)
                            .aria_label(SharedString::from(label))
                            .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                            .rounded(rems(6. / 16.))
                            .when(on, |b| b.bg(rgb(p.accent)).text_color(rgb(p.on_accent)))
                            .when(day == today && !on, |b| b.border_1().border_color(rgb(p.focus)))
                            .child(day.day().to_string());
                        if past {
                            b.text_color(rgb(p.muted)).into_any_element()
                        } else {
                            focus_ring(b.focusable().tab_stop(true))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    if let Some(form) = st.borrow_mut().form.as_mut() {
                                        form.day = day;
                                    }
                                    cx.notify();
                                }))
                                .into_any_element()
                        }
                    }
                });
            }
            grid = grid.child(row);
        }
        let week_head = div()
            .flex()
            .gap_1()
            .children(["S", "M", "T", "W", "T", "F", "S"].map(|l| {
                div()
                    .w(rems(34. / 16.))
                    .flex()
                    .justify_center()
                    .text_color(rgb(p.muted))
                    .child(l)
            }));
        let hours = (1..=12i8).map(|h| {
            let st = st.clone();
            chip(("hour", usize::from(h.unsigned_abs())), h.to_string(), f.hour == h)
                .w(rems(40. / 16.))
                .px_0()
                .on_click(cx.listener(move |_, _, _, cx| {
                    if let Some(form) = st.borrow_mut().form.as_mut() {
                        form.hour = h;
                    }
                    cx.notify();
                }))
        });
        let minutes = (0..12i8).map(|k| {
            let m = k * 5;
            let st = st.clone();
            chip(
                ("minute", usize::from(m.unsigned_abs())),
                format!(":{m:02}"),
                f.minute == m,
            )
            .w(rems(40. / 16.))
            .px_0()
            .on_click(cx.listener(move |_, _, _, cx| {
                if let Some(form) = st.borrow_mut().form.as_mut() {
                    form.minute = m;
                }
                cx.notify();
            }))
        });
        let voices = std::iter::once(None)
            .chain(channels.into_iter().map(Some))
            .enumerate()
            .map(|(i, v)| {
                let st = st.clone();
                let label = v.clone().unwrap_or_else(|| "No channel".into());
                chip(("voice", i), label, f.voice == v).on_click(cx.listener(move |_, _, _, cx| {
                    if let Some(form) = st.borrow_mut().form.as_mut() {
                        form.voice.clone_from(&v);
                    }
                    cx.notify();
                }))
            });
        let when = moment(f.day, f.hour, f.minute, f.pm);
        let summary = when.map_or_else(|| "No such time".to_owned(), when_text);
        let (editing, title) = (f.editing.clone(), f.title.clone());
        let field = title.clone();
        let head = format!("{} {}", month_name(f.month), f.month.year());
        let ampm = [false, true].map(|pm| {
            let st = st.clone();
            chip(("ampm", usize::from(pm)), if pm { "PM" } else { "AM" }, f.pm == pm).on_click(cx.listener(
                move |_, _, _, cx| {
                    if let Some(form) = st.borrow_mut().form.as_mut() {
                        form.pm = pm;
                    }
                    cx.notify();
                },
            ))
        });
        let error = f.error.clone();
        let save = {
            let st = st.clone();
            super::button("event-save", if editing.is_some() { "Save" } else { "Schedule" })
                .debug_selector(|| "event-save".into())
                .on_click(cx.listener(move |s, _, w, cx| {
                    let title_text = field.read(cx).text().trim().to_owned();
                    let mut state = st.borrow_mut();
                    let Some(f) = state.form.as_mut() else { return };
                    let now = now_ms();
                    f.error = match moment(f.day, f.hour, f.minute, f.pm) {
                        _ if title_text.is_empty() => Some("Give the jam a title.".into()),
                        Some(ms) if f.orig.is_some_and(|o| same_pick(o, ms)) || ms + 60_000 >= now => {
                            let ms = f.orig.filter(|&o| same_pick(o, ms)).unwrap_or(ms);
                            let (when, voice) = (Ms(ms), f.voice.clone());
                            let cmd = match f.editing.clone() {
                                Some(id) => ScheduleCmd::Edit {
                                    id,
                                    title: title_text,
                                    when,
                                    voice,
                                },
                                None => ScheduleCmd::Add {
                                    title: title_text,
                                    when,
                                    voice,
                                },
                            };
                            s.send_command(Command::Schedule(cmd));
                            state.form = None;
                            s.focus_modal(w, cx);
                            cx.notify();
                            return;
                        }
                        _ => Some("Pick a time that hasn't passed.".into()),
                    };
                    cx.notify();
                }))
        };
        // only a change can be given up: the add form stays
        let back = editing.is_some().then(|| {
            let st = st.clone();
            crate::widgets::button::quiet("event-back", "Cancel")
                .debug_selector(|| "event-back".into())
                .on_click(cx.listener(move |s, _, w, cx| {
                    st.borrow_mut().form = None;
                    s.focus_modal(w, cx);
                    cx.notify();
                }))
        });
        // today's .event-form label: small capitals, 6 px over its control and 10 under the one before
        let label = |text: &'static str| {
            div()
                .pt(t::u(2.))
                .mb(t::u(-2.))
                .text_size(t::FS_SM)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(pal().muted))
                .child(text.to_uppercase())
        };
        let picking = st.borrow().picking;
        // Day and Time side by side when the window has room, so the form fits without scrolling
        let wide = window.viewport_size().width >= window.rem_size() * (WIDE / 16. + 2.);
        self.modal_wide = (wide && picking).then_some(WIDE);
        let column = || div().flex().flex_col().gap_2();
        let day = column()
            .child(label("Day"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .w(rems(GRID_W / 16.))
                    .child(nav("month-prev", "Previous month", -1))
                    .child(div().flex_1().flex().justify_center().child(head))
                    .child(nav("month-next", "Next month", 1)),
            )
            .child(week_head)
            .child(grid);
        let time = column()
            .child(
                div()
                    .flex()
                    .pt_2()
                    .items_center()
                    .justify_between()
                    .w(rems(GRID_W / 16.))
                    .child(div().font_weight(gpui::FontWeight::BOLD).child("Time"))
                    .child(
                        div()
                            .id("ampm")
                            .role(Role::Group)
                            .aria_label("AM or PM")
                            .flex()
                            .gap_1()
                            .children(ampm),
                    ),
            )
            .child(
                div()
                    .id("hours")
                    .role(Role::Group)
                    .aria_label("Hour")
                    .flex()
                    .flex_wrap()
                    .w(rems(GRID_W / 16.))
                    .gap_1()
                    .children(hours),
            )
            .child(
                div()
                    .id("minutes")
                    .role(Role::Group)
                    .aria_label("Minute")
                    .flex()
                    .flex_wrap()
                    .w(rems(GRID_W / 16.))
                    .gap_1()
                    .children(minutes),
            );
        let when = if wide {
            div().flex().items_start().gap(rems(32. / 16.))
        } else {
            column()
        };
        // today's When: one field, its calendar and clock behind it
        let pick = {
            let st = st.clone();
            focus_ring(div().id("event-when"))
                .debug_selector(|| "event-when".into())
                .role(Role::Button)
                .aria_label(SharedString::from(format!("When: {summary}")))
                .aria_expanded(picking)
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .h(t::u(34.))
                .px(t::S_2)
                .rounded(t::u(4.))
                .bg(rgb(p.deep))
                .text_size(t::FS_SM)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(summary)
                .child(crate::widgets::icon("calendar-days", 16., rgb(p.muted)))
                .on_click(cx.listener(move |_, _, _, cx| {
                    let mut state = st.borrow_mut();
                    state.picking = !state.picking;
                    cx.notify();
                }))
        };
        column()
            .child(label("Title"))
            .child(title)
            .child(label("When"))
            .child(pick)
            .children(picking.then(|| when.child(day).child(time)))
            .child(label("Voice channel"))
            .child(
                div()
                    .id("voices")
                    .role(Role::Group)
                    .aria_label("Voice channel")
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(voices),
            )
            .children(error.map(|e| {
                div()
                    .id("event-error")
                    .role(Role::Alert)
                    .aria_label(e.clone())
                    .text_color(rgb(p.error))
                    .child(e)
            }))
            .child(div().pt_2().flex().justify_end().gap_2().children(back).child(save))
            .into_any_element()
    }
}

/// The pickers still say the jam's own start (to the 5 minutes they show).
fn same_pick(orig: u64, picked: u64) -> bool {
    let z = at(orig);
    local(z.date(), z.hour(), z.minute() / 5 * 5) == Some(picked)
}

fn month_name(d: Date) -> String {
    d.strftime("%B").to_string()
}

fn at_day(d: Date) -> String {
    d.strftime("%A, %B %-d").to_string()
}

/// Add to calendar: the .ics into a file the user picks (Downloads by default).
fn save_ics(e: &JamEventVm, room: &str, st: &Rc<RefCell<State>>, cx: &mut Context<Shell>) {
    let body = ics(e, room, now_ms());
    let name = file_name(&e.title);
    let ask = cx.prompt_for_new_path(&crate::jam_export::downloads(), Some(&name));
    let st = st.clone();
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(path))) = ask.await else { return };
        let said = match std::fs::write(&path, body) {
            Ok(()) => format!("Saved {}.", path.display()),
            Err(e) => format!("Couldn't save it: {e}"),
        };
        st.borrow_mut().saved = Some(said);
        this.update(cx, |_, cx| cx.notify()).ok();
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    #[test]
    fn the_month_grid_starts_on_its_weekday_and_fills_weeks() {
        // December 2026 starts on a Tuesday
        let g = month_grid(date(2026, 12, 1));
        assert_eq!(g.len() % 7, 0);
        assert_eq!(g.iter().take_while(|c| c.is_none()).count(), 2);
        assert_eq!(g.iter().flatten().count(), 31);
        assert_eq!(g.iter().flatten().last(), Some(&date(2026, 12, 31)));
        // February 2026 (28 days) starting on a Sunday is four whole weeks
        assert_eq!(month_grid(date(2026, 2, 1)).len(), 28);
    }

    #[test]
    fn the_pickers_make_a_local_moment_and_back() {
        let ms = moment(date(2026, 12, 19), 8, 30, true).unwrap();
        let z = at(ms);
        assert_eq!((z.hour(), z.minute(), z.date()), (20, 30, date(2026, 12, 19)));
        let form_h = z.hour() % 12;
        assert_eq!(if form_h == 0 { 12 } else { form_h }, 8);
        // 12 AM is midnight, 12 PM is noon
        assert_eq!(at(moment(date(2026, 12, 19), 12, 0, false).unwrap()).hour(), 0);
        assert_eq!(at(moment(date(2026, 12, 19), 12, 0, true).unwrap()).hour(), 12);
        assert!(next_hour(ms) > ms);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod shell_tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext, px, size};

    use super::super::harness::shell;

    #[gpui::test]
    fn the_schedule_forms_buttons_are_in_view_at_the_first_window_size(cx: &mut TestAppContext) {
        let h = shell("schedule-form", false, cx);
        h.room.send_modify(|r| r.phase = pf_core::Phase::Joined);
        h.window.update(cx, |s, _, _| s.entered = true).unwrap();
        let mut v = VisualTestContext::from_window(h.window.into(), cx);
        v.simulate_resize(size(px(1280.), px(800.)));
        h.window.update(&mut v, super::super::Shell::events_dialog).unwrap();
        v.run_until_parked();
        let at = v.debug_bounds("event-when").unwrap().center();
        v.simulate_click(at, Modifiers::none());
        v.run_until_parked();
        {
            let button = "event-save";
            let b = v.debug_bounds(button).unwrap();
            // the card is at most 90% of the window, in its middle, with 24 px under its last row
            assert!(b.bottom() <= px(800. * 0.95 - 24.), "{button} ends at {:?}", b.bottom());
        }
    }

    #[gpui::test]
    fn escape_still_closes_the_dialog_after_going_to_the_form_and_back(cx: &mut TestAppContext) {
        let h = shell("schedule-escape", false, cx);
        h.room.send_modify(|r| r.phase = pf_core::Phase::Joined);
        h.window.update(cx, |s, _, _| s.entered = true).unwrap();
        cx.update(crate::widgets::bind_text_field_keys);
        let mut v = VisualTestContext::from_window(h.window.into(), cx);
        v.simulate_resize(size(px(1280.), px(800.)));
        for path in [&["event-when"][..], &["event-when", "event-when"]] {
            h.window.update(&mut v, super::super::Shell::events_dialog).unwrap();
            v.run_until_parked();
            for button in path {
                let at = v.debug_bounds(button).unwrap().center();
                v.simulate_click(at, Modifiers::none());
                v.run_until_parked();
            }
            v.simulate_keystrokes("escape");
            v.run_until_parked();
            let open = h.window.update(&mut v, |s, _, _| s.modal.is_some()).unwrap();
            assert!(!open, "Escape after {path:?}");
        }
    }
}
