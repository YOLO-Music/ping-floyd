//! Save for later: bookmarked messages (`saved.json` in the settings folder, at most 50, newest first) in today's shape
//! (`localStorage.saved`: refs plus a short snippet, never the whole text, so an account sync can carry it), each with
//! an optional reminder (in 1 hour, 3 hours, tomorrow morning) that notifies once.
//! shortcut: the list stays on this device until the desktop runs the account's sync (which already carries `saved`).
use crate::widgets::tooltip::tip;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window, div, rgb,
};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _};
use pf_core::MessageVm;
use pf_core::notify::Target;
use pf_proto::{Ms, MsgId};
use serde::{Deserialize, Serialize};

use super::people::now_ms;
use super::{Shell, pal};
use crate::widgets::MenuItem;
use crate::widgets::tokens as t;

/// The Saved list's length (as today: it keeps the synced settings under their cap).
const MAX: usize = 50;

/// A saved message: enough to list it and jump back to it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct SavedMsg {
    /// The room's URL.
    #[serde(default)]
    pub room: String,
    pub channel: String,
    pub id: MsgId,
    #[serde(default)]
    pub ts: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub snippet: String,
    #[serde(rename = "remindAt", default, skip_serializing_if = "Option::is_none")]
    pub remind_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Remind {
    None,
    Minutes(u64),
    Tomorrow,
}

/// A reminder's choices, as today's.
const REMIND: [(Remind, &str); 4] = [
    (Remind::None, "No reminder"),
    (Remind::Minutes(60), "In 1 hour"),
    (Remind::Minutes(180), "In 3 hours"),
    (Remind::Tomorrow, "Tomorrow morning"),
];

/// When a reminder picked at `now` (ms) is due: tomorrow morning is 9:00 in `tz`.
fn remind_at(r: Remind, now: u64, tz: &TimeZone) -> Option<u64> {
    match r {
        Remind::None => None,
        Remind::Minutes(m) => Some(now + m * 60_000),
        Remind::Tomorrow => {
            let today = Timestamp::from_millisecond(i64::try_from(now).ok()?)
                .ok()?
                .to_zoned_datetime(tz.clone())
                .date();
            let nine = today
                .checked_add(1.day())
                .ok()?
                .at(9, 0, 0, 0)
                .to_zoned_datetime(tz.clone())
                .ok()?;
            u64::try_from(nine.timestamp().as_millisecond()).ok()
        }
    }
}

/// The list as a synced value must be read: at most 50, fields capped (today's `laterList`).
fn clean(list: Vec<SavedMsg>) -> Vec<SavedMsg> {
    let cap = |s: &str, n: usize| s.chars().take(n).collect::<String>();
    list.into_iter()
        .take(MAX)
        .map(|s| SavedMsg {
            room: cap(&s.room, 200),
            channel: cap(&s.channel, 40),
            name: cap(&s.name, 32),
            snippet: cap(&s.snippet, 80),
            ..s
        })
        .collect()
}

/// The reminders due at `now` and not yet sent, marked sent.
fn take_due(list: &mut [SavedMsg], now: u64) -> Vec<SavedMsg> {
    let mut due = Vec::new();
    for s in list.iter_mut() {
        if s.done.is_none() && s.remind_at.is_some_and(|t| t <= now) {
            s.done = Some(1);
            due.push(s.clone());
        }
    }
    due
}

impl Shell {
    pub(super) fn load_saved(settings: &std::path::Path) -> Vec<SavedMsg> {
        clean(crate::rooms::read_json(&settings.join("saved.json")))
    }

    fn write_saved(&mut self) {
        let done = serde_json::to_vec(&self.saved_msgs)
            .map_err(std::io::Error::other)
            .and_then(|b| crate::rooms::write_atomic(&self.settings.join("saved.json"), &b));
        if let Err(e) = done {
            self.not_saved("Saved", &e);
        }
    }

    fn saved_here(&self, s: &SavedMsg) -> bool {
        self.current_url.as_deref() == Some(s.room.as_str())
    }

    pub(super) fn is_saved(&self, m: &MessageVm) -> bool {
        let channel = self.chat.channels.get(self.channel).map(|c| c.name.as_str());
        self.saved_msgs
            .iter()
            .any(|s| self.saved_here(s) && Some(s.channel.as_str()) == channel && Some(&s.id) == m.id.as_ref())
    }

    /// Save for later, or Remove from Saved.
    pub(super) fn toggle_saved(&mut self, channel: &str, m: &MessageVm) {
        let (Some(id), Some(room)) = (m.id.clone(), self.current_url.clone()) else {
            return;
        };
        let had = self.saved_msgs.len();
        self.saved_msgs
            .retain(|s| !(s.room == room && s.channel == channel && s.id == id));
        if self.saved_msgs.len() == had {
            if had >= MAX {
                self.chat_note = Some(format!("Saved holds {MAX} messages. Remove one first.").into());
                return;
            }
            self.saved_msgs.insert(
                0,
                SavedMsg {
                    room,
                    channel: channel.to_owned(),
                    id,
                    ts: m.ts.0,
                    name: m.name.clone(),
                    snippet: pf_core::chat::tools::quote_text(&m.text).chars().take(80).collect(),
                    remind_at: None,
                    done: None,
                },
            );
            self.chat_note = Some("Saved for later. Find it under the bookmark.".into());
        }
        self.write_saved();
    }

    /// The 30 s check: each due reminder is a notice and a desktop notification, once.
    pub(super) fn remind_due(&mut self, cx: &mut Context<Self>) {
        let due = take_due(&mut self.saved_msgs, now_ms());
        if due.is_empty() {
            return;
        }
        self.write_saved();
        for s in &due {
            let text = format!("Reminder: {}: {}", s.name, s.snippet);
            self.announcer.say(&text);
            self.chat_note = Some(text.into());
            // another room's: the click only brings the window forward (no channel has an empty name)
            let channel = if self.saved_here(s) {
                s.channel.clone()
            } else {
                String::new()
            };
            self.notify_ui
                .remind(&format!("Reminder: {}", s.name), &s.snippet, Target::Channel(channel));
        }
        cx.notify();
    }

    fn set_reminder(&mut self, i: usize, r: Remind, cx: &mut Context<Self>) {
        if let Some(s) = self.saved_msgs.get_mut(i) {
            s.remind_at = remind_at(r, now_ms(), &TimeZone::system());
            s.done = None;
            self.write_saved();
            cx.notify();
        }
    }

    fn open_saved(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.saved_msgs.get(i).cloned() else {
            return;
        };
        self.close_modal(window, cx);
        if let Some(c) = self.chat.channels.iter().position(|c| c.name == s.channel) {
            self.show_channel(c, cx);
            self.jump_to(&s.id, cx);
        }
    }

    /// The bookmark button's dialog: every saved message with its reminder and ×.
    pub(super) fn saved_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_modal(
            "Saved for later",
            |s, _, cx| {
                s.modal_wide = Some(480.);
                if s.saved_msgs.is_empty() {
                    return div()
                        .text_color(rgb(pal().muted))
                        .child("Nothing saved yet. Save a message with its bookmark button.")
                        .into_any_element();
                }
                let mut col = div().flex().flex_col().gap(t::u(6.));
                for (i, m) in s.saved_msgs.clone().iter().enumerate() {
                    col = col.child(s.saved_row(i, m, cx));
                }
                col.into_any_element()
            },
            window,
            cx,
        );
    }

    /// Today's `.saved-row`: the message as a pin's card, then its reminder, when it is due and ×.
    fn saved_row(&self, i: usize, m: &SavedMsg, cx: &mut Context<Self>) -> impl IntoElement {
        let here = self.saved_here(m) && self.chat.channels.iter().any(|c| c.name == m.channel);
        let label = format!("{} in #{}: {}", m.name, m.channel, m.snippet);
        let p = pal();
        let place = if m.channel.starts_with("jam:") {
            "in a song".to_owned()
        } else {
            format!("#{}", m.channel)
        };
        let jump = super::chat::card_row(("saved", i), label.clone())
            .debug_selector(|| "saved".into())
            .tooltip(tip(if here {
                "Show it in the chat"
            } else {
                "Saved in another room"
            }))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(t::S_2)
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(m.name.clone()))
                    .child(div().text_size(t::FS_SM).text_color(rgb(p.muted)).child(place)),
            )
            .child(div().mt(t::u(2.)).child(m.snippet.clone()));
        let jump = if here {
            jump.on_click(cx.listener(move |s, _, w, cx| s.open_saved(i, w, cx)))
        } else {
            jump.opacity(0.55)
                .cursor_default()
                .aria_label(format!("{label}, saved in another room"))
        };
        let when = if m.done.is_some() {
            "Reminder sent".to_owned()
        } else {
            m.remind_at.map_or_else(String::new, |t| {
                format!("Reminder {}", super::time::dated(&Ms(t), true))
            })
        };
        // today's select: it reads "No reminder" whatever was picked, and the line beside it says when
        let remind = crate::widgets::button::face_btn(
            ("saved-remind", i),
            format!("Remind me about the message from {}", m.name),
            false,
        )
        .debug_selector(|| "saved-remind".into())
        .w_full()
        .h(t::u(40.))
        .px(t::u(12.))
        .justify_between()
        .rounded(t::R_MD)
        .bg(rgb(p.deep))
        .text_color(rgb(p.text))
        .child("No reminder")
        .child(crate::widgets::icon("chevron-down", 14., rgb(p.text)))
        .on_click(cx.listener(move |s, e: &gpui::ClickEvent, w, cx| {
            let items = REMIND
                .iter()
                .map(|&(r, label)| {
                    let t = cx.weak_entity();
                    MenuItem::new(label, move |_, cx| {
                        t.update(cx, |s, cx| s.set_reminder(i, r, cx)).ok();
                    })
                })
                .collect();
            s.open_menu("Remind me", e.position(), items, w, cx);
        }));
        let remove = crate::widgets::button::icon_btn(("saved-x", i), "x", "Remove from Saved", None)
            // a ghost button's height with its padding, as today's
            .h(t::u(36.))
            .debug_selector(|| "saved-x".into())
            .on_click(cx.listener(move |s, _, _, cx| {
                if i < s.saved_msgs.len() {
                    s.saved_msgs.remove(i);
                    s.write_saved();
                }
                cx.notify();
            }));
        div()
            .debug_selector(|| "saved-row".into())
            .flex()
            .flex_col()
            .gap(t::S_1)
            .child(jump)
            .child(remind)
            .child(
                div()
                    // `.saved-ctl` wraps under the picker, its own 8px apart
                    .mt(t::S_1)
                    .flex()
                    .items_center()
                    .gap(t::S_2)
                    .pr(t::u(6.))
                    .child(div().flex_1().text_size(t::FS_SM).text_color(rgb(p.muted)).child(when))
                    .child(remove),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_reminder_leaves_the_rows_buttons_in_the_dialog(cx: &mut gpui::TestAppContext) {
        let h = super::super::harness::shell("saved-reminder", false, cx);
        h.room.send_modify(|r| r.phase = pf_core::Phase::Joined);
        h.window
            .update(cx, |s, w, cx| {
                s.entered = true;
                let mut m = saved(Some(100));
                m.snippet = "a long line about the bridge ".repeat(4);
                s.saved_msgs = vec![m];
                s.saved_dialog(w, cx);
            })
            .unwrap();
        let mut v = gpui::VisualTestContext::from_window(h.window.into(), cx);
        v.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(800.)));
        v.run_until_parked();
        let row = v.debug_bounds("saved-row").unwrap();
        for button in ["saved-remind", "saved-x"] {
            let b = v.debug_bounds(button).unwrap();
            assert!(
                b.right() <= row.right(),
                "{button} ends at {:?}, the row at {:?}",
                b.right(),
                row.right()
            );
        }
    }

    fn saved(remind_at: Option<u64>) -> SavedMsg {
        SavedMsg {
            room: "r".into(),
            channel: "general".into(),
            id: MsgId(1),
            ts: 0,
            name: "ann".into(),
            snippet: "hi".into(),
            remind_at,
            done: None,
        }
    }

    #[test]
    fn reminders_are_due_once() {
        let mut l = vec![saved(Some(100)), saved(Some(200)), saved(None)];
        assert_eq!(take_due(&mut l, 150).len(), 1);
        assert_eq!(take_due(&mut l, 150).len(), 0);
        assert_eq!(take_due(&mut l, 250).len(), 1);
    }

    #[test]
    fn tomorrow_morning_is_nine_the_next_day() -> Result<(), jiff::Error> {
        let tz = TimeZone::UTC;
        let now: Timestamp = "2026-12-16T22:30:00Z".parse()?;
        let ms = u64::try_from(now.as_millisecond()).unwrap_or(0);
        let nine: Timestamp = "2026-12-17T09:00:00Z".parse()?;
        assert_eq!(
            remind_at(Remind::Tomorrow, ms, &tz),
            u64::try_from(nine.as_millisecond()).ok()
        );
        assert_eq!(remind_at(Remind::Minutes(60), ms, &tz), Some(ms + 3_600_000));
        assert_eq!(remind_at(Remind::None, ms, &tz), None);
        Ok(())
    }

    #[test]
    fn reads_todays_saved_list_and_caps_it() -> Result<(), serde_json::Error> {
        let json = r#"[{"room":"wss://x/room/a","channel":"general","id":7,"ts":5,"name":"ann","snippet":"hi","remindAt":9,"done":1}]"#;
        let l = clean(serde_json::from_str(json)?);
        assert_eq!((l[0].id.clone(), l[0].remind_at), (MsgId(7), Some(9)));
        assert_eq!(serde_json::to_string(&l)?, json);
        let many: Vec<SavedMsg> = (0..60).map(|_| saved(None)).collect();
        assert_eq!(clean(many).len(), MAX);
        Ok(())
    }
}
