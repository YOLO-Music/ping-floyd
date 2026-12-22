//! The browser's host for pf-core's `Notifier` and the Saved list: the page says where the user looks and what they
//! change, the core decides (DND, mutes, levels, the switches) and says what to show (`notifyAlerts`, `notifyVm`).
//! Showing is the page's: a browser notification while the tab is away, an in-app toast otherwise, the title count.
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use pf_core::notify::{MUTES, Notifier, Switch, View, read_all, title_of};
use pf_core::saved::{Remind, Saved, SavedItem};
use pf_core::{ChatVm, Level};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::watch;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::browser::{LocalStore, tell};

fn now() -> u64 {
    js_sys::Date::now() as u64
}

/// What the page tells about where the user looks.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Looking {
    url: String,
    #[serde(flatten)]
    view: View,
    dnd: bool,
    deafened: bool,
}

/// What the user changes in Notifications.
#[derive(Deserialize)]
#[serde(tag = "t", content = "c", rename_all = "camelCase")]
enum Change {
    /// A channel an admin renamed (#667): its bell, mute and alerts follow.
    Rename {
        url: String,
        from: String,
        to: String,
    },
    Level {
        url: String,
        channel: String,
        level: String,
    },
    RoomLevel {
        url: String,
        level: String,
    },
    SongLevel {
        level: String,
    },
    /// `ms`: none unmutes, 0 until turned back on.
    Mute {
        url: String,
        channel: Option<String>,
        ms: Option<u64>,
    },
    Switch {
        key: String,
        on: bool,
    },
}

#[derive(Clone)]
pub(crate) struct Host {
    n: Rc<RefCell<Notifier<LocalStore>>>,
    url: Rc<RefCell<String>>,
    base: Rc<str>,
    cb: js_sys::Function,
    /// The inbox's unread (#625): counted in the tab title beside the room's.
    dms: Rc<Cell<u32>>,
}

impl Host {
    /// Feeds every chat to the core from now on.
    pub(crate) fn spawn(mut chat: watch::Receiver<ChatVm>, cb: js_sys::Function) -> Host {
        let base = web_sys::window()
            .and_then(|w| w.document())
            .map_or_else(String::new, |d| d.title());
        let host = Host {
            n: Rc::new(RefCell::new(Notifier::new(LocalStore))),
            url: Rc::default(),
            base: base.into(),
            cb,
            dms: Rc::default(),
        };
        let h = host.clone();
        spawn_local(async move {
            loop {
                let alerts = h.n.borrow_mut().feed(&h.url.borrow(), &chat.borrow_and_update(), now());
                if !alerts.toasts.is_empty() || alerts.sound || alerts.attention {
                    tell(&h.cb, "notifyAlerts", &alerts);
                }
                h.emit();
                if chat.changed().await.is_err() {
                    break;
                }
            }
        });
        host
    }

    /// Everything the Notifications sheet and the title need, as of now.
    pub(crate) fn emit(&self) {
        let n = self.n.borrow();
        let vm = n.vm(now());
        let mut v = serde_json::to_value(&vm).unwrap_or_default();
        v["title"] = title_of(vm.title_count + self.dms.get(), &self.base).into();
        v["switches"] = Switch::ALL
            .iter()
            .map(|s| json!({"key": s.key(), "label": s.label(), "on": n.switch(*s)}))
            .collect();
        v["mutes"] = MUTES.iter().map(|(label, ms)| json!([label, ms])).collect();
        v["levels"] = Level::ALL
            .iter()
            .map(|l| json!({"key": l.key(), "name": l.name()}))
            .collect();
        v["songLevel"] = n.song_level().key().into();
        tell(&self.cb, "notifyVm", &v);
    }

    pub(crate) fn set_dms(&self, unread: u32) {
        if self.dms.replace(unread) != unread {
            self.emit();
        }
    }

    pub(crate) fn looking(&self, json: &str) -> Result<(), JsError> {
        let l: Looking = serde_json::from_str(json).map_err(|e| JsError::new(&e.to_string()))?;
        let mut n = self.n.borrow_mut();
        (n.view, n.dnd, n.deafened) = (l.view, l.dnd, l.deafened);
        *self.url.borrow_mut() = l.url;
        drop(n);
        self.emit();
        Ok(())
    }

    pub(crate) fn change(&self, json: &str) -> Result<(), JsError> {
        let c: Change = serde_json::from_str(json).map_err(|e| JsError::new(&e.to_string()))?;
        let level = |s: &str| Level::parse(s).ok_or_else(|| JsError::new("unknown level"));
        {
            let n = self.n.borrow();
            match c {
                Change::Rename { url, from, to } => {
                    drop(n); // a rename needs the notifier to itself
                    self.n.borrow_mut().rename(&url, &from, &to);
                }
                Change::Level { url, channel, level: l } => n.set_level(&url, &channel, level(&l)?),
                Change::RoomLevel { url, level: l } => n.set_room_level(&url, level(&l)?),
                Change::SongLevel { level: l } => n.set_song_level(level(&l)?),
                Change::Mute { url, channel, ms } => n.mute(&url, channel.as_deref(), ms, now()),
                Change::Switch { key, on } => {
                    let s = Switch::ALL.into_iter().find(|s| s.key() == key);
                    n.set_switch(s.ok_or_else(|| JsError::new("unknown switch"))?, on);
                }
            }
        }
        self.emit();
        Ok(())
    }
}

/// A background room's own Notifier (#543): its levels and mutes, with the page's focus, Do Not Disturb and Deafen.
pub(crate) struct LiteNotify {
    n: Notifier<LocalStore>,
    host: Rc<RefCell<Notifier<LocalStore>>>,
    url: String,
}

impl Host {
    pub(crate) fn lite(&self, url: String) -> LiteNotify {
        LiteNotify {
            n: Notifier::new(LocalStore),
            host: self.n.clone(),
            url,
        }
    }
}

impl LiteNotify {
    /// The rail's pill (channels set to Nothing or muted don't count), what Mark as read would send, and the alerts for
    /// what's new, as the page's `lite` update.
    pub(crate) fn feed(&mut self, chat: &ChatVm) -> (serde_json::Value, Vec<pf_core::Command>) {
        let now = now();
        {
            let h = self.host.borrow();
            // never "here": the room isn't on screen. Toasts while the window is away, as the shown room's and the
            // desktop's background rooms (`lite_alert`); focused, the sound and the pill say it
            self.n.view = View {
                away: h.view.away,
                ..View::default()
            };
            (self.n.dnd, self.n.deafened) = (h.dnd, h.deafened);
        }
        let alerts = self.n.feed(&self.url, chat, now);
        let loud = self
            .n
            .vm(now)
            .channels
            .into_values()
            .filter(|c| c.level != Level::Nothing && c.muted.is_none());
        let (unread, mentions) = loud.fold((0, 0), |(u, m), c| (u + c.unread, m + c.mentions));
        // DMs count on the inbox's button, not on the room's
        let reads = read_all(chat);
        let v =
            json!({ "unread": unread, "mentions": mentions, "reads": reads.len(), "alerts": alerts, "refused": false });
        (v, reads)
    }
}

/// The saved list, as JSON.
pub(crate) fn saved_list() -> String {
    serde_json::to_string(&Saved(LocalStore).list()).unwrap_or_else(|_| "[]".into())
}

/// Saves or unsaves one message: `true` when it's saved now; throws the words when the list is full.
pub(crate) fn saved_toggle(json: &str) -> Result<bool, JsError> {
    let item: SavedItem = serde_json::from_str(json).map_err(|e| JsError::new(&e.to_string()))?;
    Saved(LocalStore).toggle(item).map_err(|e| JsError::new(&e))
}

pub(crate) fn saved_remove(room: &str, channel: &str, id: u32) {
    Saved(LocalStore).remove(room, channel, id);
}

/// `when`: `none`, `inAnHour`, `inThreeHours` or `tomorrow` (9 in the morning, the browser's time zone).
pub(crate) fn saved_remind(room: &str, channel: &str, id: u32, when: &str) -> Result<(), JsError> {
    let r: Remind = serde_json::from_value(json!(when)).map_err(|e| JsError::new(&e.to_string()))?;
    let d = js_sys::Date::new_0();
    d.set_date(d.get_date() + 1);
    d.set_hours(9);
    d.set_minutes(0);
    d.set_seconds(0);
    d.set_milliseconds(0);
    Saved(LocalStore).remind(room, channel, id, r.at(now(), d.get_time() as u64));
    Ok(())
}

/// The reminders that are due now (each once), as JSON.
pub(crate) fn saved_due() -> String {
    serde_json::to_string(&Saved(LocalStore).due(now())).unwrap_or_else(|_| "[]".into())
}
