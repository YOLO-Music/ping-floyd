//! People (#998): avatars and styled names (also for chat bylines), the member list with its folding groups, your own
//! row (picture, name, status line, rename) and the status ticks (auto idle, the DAW, Clear after). People.ts, me.ts.
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable, Image, ImageFormat, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, Window, div, img, prelude::*,
    px, rgb,
};
use pf_core::people::{self, Idle, MyStatus, Shown, color_of, ink_on, letter_of, name_color, name_font, presence_of};
use pf_core::{Command, PersonVm, Phase};
use pf_proto::MemberId;
use pf_proto::Profile;

use super::{PANEL, Shell};
use crate::me::MeFile;
use crate::widgets::TextInput;

const MUTED: u32 = 0x00a6_adc8;

/// What the people views keep between frames.
pub(crate) struct PeopleUi {
    pub me: MeFile,
    idle: Idle,
    daw: Option<&'static str>,
    sent: Option<Command>,
    /// Online, Guests, Offline folded.
    folded: [bool; 3],
    /// The person card open, and the open conversation.
    pub card: Option<MemberId>,
    pub dm: Option<MemberId>,
    /// The conversations, from the chat view model.
    pub dms: Vec<pf_core::DmVm>,
    renaming: bool,
    pub rename: Entity<TextInput>,
    pub dm_box: Entity<TextInput>,
    pub about: Entity<TextInput>,
    pub status_text: Entity<TextInput>,
    pub status_emoji: Entity<TextInput>,
    /// The custom status dialog's Clear after.
    pub clear_after: people::ClearAfter,
    /// Our dialog that is open, saved when it closes.
    pub pending: Option<super::profile::Pending>,
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The next local midnight (ms): "Today" and "Until tomorrow" end there.
pub(crate) fn next_midnight() -> u64 {
    jiff::ZonedDateTime::now()
        .tomorrow()
        .and_then(|d| d.start_of_day())
        .map_or(now_ms() + 86_400_000, |d| d.timestamp().as_millisecond().max(0) as u64)
}

/// Whole local days between `ms` and today (an Offline row's "Last seen …").
fn days_ago(ms: u64) -> i64 {
    let tz = jiff::tz::TimeZone::system();
    let day = |ms: u64| {
        jiff::Timestamp::from_millisecond(i64::try_from(ms).unwrap_or(i64::MAX))
            .ok()
            .map(|t| t.to_zoned_datetime(tz.clone()).date())
    };
    match (day(ms), day(now_ms())) {
        (Some(then), Some(today)) => today.since(then).map_or(0, |s| i64::from(s.get_days())),
        _ => 0,
    }
}

thread_local! {
    static PICS: RefCell<HashMap<String, Arc<Image>>> = RefCell::new(HashMap::new());
}

/// A `data:image/…;base64,` picture as an image, decoded once per picture.
pub(crate) fn pic_image(url: &str) -> Option<Arc<Image>> {
    if let Some(i) = PICS.with(|p| p.borrow().get(url).cloned()) {
        return Some(i);
    }
    let (head, b64) = url.split_once(";base64,")?;
    let format = match head {
        "data:image/jpeg" => ImageFormat::JPEG,
        "data:image/png" => ImageFormat::PNG,
        "data:image/gif" => ImageFormat::GIF,
        "data:image/webp" => ImageFormat::WEBP,
        _ => return None,
    };
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    let image = Arc::new(Image::from_bytes(format, bytes));
    PICS.with(|p| {
        let mut p = p.borrow_mut();
        if p.len() > 256 {
            p.clear(); // shortcut: a full clear past 256 pictures, an LRU if rooms ever get that big
        }
        p.insert(url.to_string(), image.clone());
    });
    Some(image)
}

fn dot_color(s: Shown) -> u32 {
    match s {
        Shown::Online => 0x0023_a55a,
        Shown::Idle => 0x00f0_b232,
        Shown::Dnd => 0x00f2_3f43,
        Shown::Offline => 0x0080_848e,
    }
}

/// A round picture (or the name's coloured letter) with an optional status dot. Chat bylines use it too.
pub(crate) fn avatar(name: &str, pic: Option<&str>, shown: Option<Shown>, size: f32) -> gpui::Div {
    let face: AnyElement = match pic.and_then(pic_image) {
        Some(i) => img(i).size_full().rounded_full().into_any_element(),
        None => div()
            .size_full()
            .rounded_full()
            .bg(rgb(color_of(name)))
            .text_color(rgb(ink_on(color_of(name))))
            .text_size(px(size * 0.45))
            .flex()
            .items_center()
            .justify_center()
            .child(letter_of(name))
            .into_any_element(),
    };
    let mut d = div().relative().flex_none().size(px(size)).child(face);
    if let Some(s) = shown {
        let dot = (size * 0.34).max(8.);
        d = d.child(
            div()
                .absolute()
                .right(px(-1.))
                .bottom(px(-1.))
                .size(px(dot))
                .rounded_full()
                .border_2()
                .border_color(rgb(PANEL))
                .bg(rgb(dot_color(s))),
        );
    }
    d
}

/// The installed family for a name or chat font key (today's lists, first that each system has).
pub(crate) fn font_family(key: &str) -> &'static str {
    let mac = cfg!(target_os = "macos");
    match key {
        "serif" => "Georgia",
        "mono" if mac => "Menlo",
        "mono" => "Consolas",
        "rounded" => "Arial Rounded MT Bold",
        "hand" if mac => "Bradley Hand",
        "hand" => "Segoe Print",
        "narrow" if mac => "Avenir Next Condensed",
        "narrow" => "Arial Narrow",
        _ => "Verdana", // readable
    }
}

/// A name in its owner's colour and font, as plain text. Chat bylines use it too.
pub(crate) fn styled_name(name: &str, profile: Option<&Profile>) -> gpui::Div {
    let mut d = div().child(name.to_string());
    if let Some(c) = name_color(profile) {
        d = d.text_color(rgb(c));
    }
    if let Some(f) = name_font(profile) {
        d = d.font_family(font_family(f));
    }
    d
}

/// A tooltip's text.
struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .bg(rgb(0x0011_1214))
            .text_color(rgb(0x00cd_d6f4))
            .child(self.0.clone())
    }
}

/// A message's sender among the people here: by id, else by name (a byline from history).
pub(crate) fn who_is<'a>(people: &'a [PersonVm], from: Option<&MemberId>, name: &str) -> Option<&'a PersonVm> {
    from.and_then(|id| people.iter().find(|p| &p.id == id))
        .or_else(|| people.iter().find(|p| p.name == name))
}

pub(crate) fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

impl PeopleUi {
    pub fn new(settings: &std::path::Path, cx: &mut Context<Shell>) -> Self {
        let field = |label: &str, hint: &str, f: fn(&mut Shell, &str, &mut Context<Shell>), cx: &mut Context<Shell>| {
            let t = cx.weak_entity();
            let (label, hint) = (label.to_string(), hint.to_string());
            cx.new(move |cx| {
                TextInput::new(label, hint, cx).on_submit(move |text, _, cx| {
                    // deferred: the field is mid-update while its key action runs
                    let (t, text) = (t.clone(), text.to_string());
                    cx.defer(move |cx| {
                        t.update(cx, |s, cx| f(s, &text, cx)).ok();
                    });
                })
            })
        };
        let rename = field("Your name", "your name", |s, _, cx| s.end_rename(true, cx), cx);
        let dm_box = field("Message", "Message", |s, _, cx| s.submit_dm(cx), cx);
        let about = field("About me", "a line or two about you", Shell::about_typed, cx);
        let status_text = field("Custom status", "What's up?", |s, _, cx| s.save_custom(cx), cx);
        let status_emoji = field("Emoji", "🙂", |s, _, cx| s.save_custom(cx), cx);
        Self {
            me: MeFile::load(settings),
            idle: Idle::new(now_ms()),
            daw: None,
            sent: None,
            folded: [false; 3],
            card: None,
            dm: None,
            dms: Vec::new(),
            renaming: false,
            rename,
            dm_box,
            about,
            status_text,
            status_emoji,
            clear_after: people::ClearAfter::Never,
            pending: None,
        }
    }
}

impl Shell {
    /// Start-up: our saved picture and profile go to the core (it sends them after every welcome), then the minute tick.
    pub(super) fn start_people(&mut self, cx: &mut Context<Self>) {
        let me = &self.people_ui.me.me;
        if me.pic.is_some() {
            self.send_command(Command::SetAvatar(me.pic.clone()));
        }
        if let Some(p) = me.profile.clone() {
            self.send_command(Command::SetProfile(p));
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(60)).await;
                let ask = this
                    .update(cx, |s, _| s.people_ui.me.me.status.show_daw)
                    .unwrap_or(false);
                let daw = if ask {
                    cx.background_spawn(async { crate::daw::running_daw() }).await
                } else {
                    None
                };
                if this.update(cx, |s, cx| s.status_tick(daw, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn status_tick(&mut self, daw: Option<&'static str>, cx: &mut Context<Self>) {
        let now = now_ms();
        self.people_ui.daw = daw;
        self.people_ui.idle.tick(now, crate::idle::os_idle_ms());
        if self.people_ui.me.me.status.expire(now) {
            self.save_me();
        }
        self.send_status(false);
        cx.notify();
    }

    /// Any key or pointer in the window: back from idle.
    pub(super) fn people_input(&mut self) {
        if self.people_ui.idle.input(now_ms()) {
            self.send_status(false);
        }
    }

    /// Tells the room our status when it changed (`again`: a new join, which starts with none).
    pub(super) fn send_status(&mut self, again: bool) {
        let ui = &mut self.people_ui;
        let cmd = ui.me.me.status.command(ui.idle.idle, ui.daw);
        if again || ui.sent.as_ref() != Some(&cmd) {
            ui.sent = Some(cmd.clone());
            self.send_command(cmd);
        }
    }

    pub(super) fn save_me(&self) {
        if let Err(e) = self.people_ui.me.save() {
            tracing::warn!("saving me.json: {e}");
        }
    }

    pub(super) fn my_status(&mut self) -> &mut MyStatus {
        &mut self.people_ui.me.me.status
    }

    /// Us in the roster.
    pub(super) fn me_person(&self) -> Option<&PersonVm> {
        self.people.members.iter().find(|p| p.is_me)
    }

    pub(super) fn person(&self, id: &MemberId) -> Option<&PersonVm> {
        self.people.members.iter().find(|p| &p.id == id)
    }

    fn member_row(p: &PersonVm, cx: &mut Context<Self>) -> AnyElement {
        let shown = presence_of(p.presence.as_ref());
        let line = people::shown_line(p);
        let title = people::member_title(p);
        let mut tags = Vec::new();
        if p.is_me {
            tags.push("you".to_string());
        }
        if p.admin {
            tags.push("Admin".into());
        }
        if let (pf_proto::Voice::In(c), true) = (&p.voice, shown != Shown::Offline) {
            tags.push(format!("🔊 {}", people::voice_title(c)));
        }
        let (id, me) = (p.id.clone(), p.is_me);
        let t = cx.weak_entity();
        let open = move |_: &gpui::ClickEvent, w: &mut Window, cx: &mut App| {
            let id = id.clone();
            t.update(cx, |s, cx| s.open_person(&id, me, w, cx)).ok();
        };
        let (id2, t2) = (p.id.clone(), cx.weak_entity());
        let mut who = div()
            .flex()
            .flex_col()
            .min_w(px(0.))
            .child(styled_name(&p.name, p.profile.as_ref()).truncate());
        if !line.is_empty() {
            who = who.child(div().text_size(px(12.)).text_color(rgb(MUTED)).truncate().child(line));
        }
        div()
            .id(SharedString::from(format!("member-{}", p.id.0)))
            .role(Role::Button)
            .aria_label(p.name.clone())
            .aria_description(title.clone())
            .focusable()
            .tab_stop(true)
            .tooltip(tip(title))
            .flex()
            .items_center()
            .gap_2()
            .px_1()
            .py(px(2.))
            .when(shown == Shown::Offline, |d| d.opacity(0.5))
            .hover(|d| d.bg(rgb(0x0045_475a)))
            .on_click(open)
            .on_mouse_down(MouseButton::Right, move |e, w, cx| {
                let (id, pos) = (id2.clone(), e.position);
                t2.update(cx, |s, cx| s.person_menu(&id, pos, w, cx)).ok();
            })
            .child(avatar(&p.name, p.pic.as_deref(), Some(shown), 28.))
            .child(who.flex_1())
            .child(div().text_size(px(11.)).text_color(rgb(MUTED)).child(tags.join(" · ")))
            .into_any_element()
    }

    fn group_head(&self, i: usize, title: &str, cx: &mut Context<Self>) -> AnyElement {
        let folded = self.people_ui.folded[i];
        let t = cx.weak_entity();
        div()
            .id(("people-group", i))
            .role(Role::Button)
            .aria_label(title.to_string())
            .aria_expanded(!folded)
            .focusable()
            .tab_stop(true)
            .text_size(px(12.))
            .text_color(rgb(MUTED))
            .pt_2()
            .on_click(move |_, _, cx| {
                t.update(cx, |s, cx| {
                    s.people_ui.folded[i] ^= true;
                    cx.notify();
                })
                .ok();
            })
            .child(format!("{} {title}", if folded { "▸" } else { "▾" }))
            .into_any_element()
    }

    /// The member list (people.ts `renderMembers`): Online, Guests and Offline, each folding, an empty one hidden.
    pub(super) fn render_members(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let g = people::groups(&self.people);
        let mut out = div().id("members").flex().flex_col().overflow_y_scroll().gap(px(1.));
        let lists: [(&str, Vec<&PersonVm>); 2] = [("Online", g.online.clone()), ("Guests", g.guests.clone())];
        for (i, (title, rows)) in lists.into_iter().enumerate() {
            if rows.is_empty() {
                continue;
            }
            out = out.child(self.group_head(i, &format!("{title} — {}", rows.len()), cx));
            if !self.people_ui.folded[i] {
                out = out.children(rows.into_iter().map(|p| Self::member_row(p, cx)));
            }
        }
        if g.offline_len() > 0 {
            out = out.child(self.group_head(2, &format!("Offline — {}", g.offline_len()), cx));
            if !self.people_ui.folded[2] {
                out = out.children(g.offline_here.iter().map(|p| Self::member_row(p, cx)));
                out = out.children(g.offline.iter().map(|o| {
                    let seen = people::last_seen(days_ago(o.seen.0));
                    div()
                        .id(SharedString::from(format!("offline-{}", o.who)))
                        .aria_label(o.name.clone())
                        .aria_description(seen.clone())
                        .tooltip(tip(seen))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_1()
                        .opacity(0.5)
                        .child(avatar(&o.name, o.pic.as_deref(), Some(Shown::Offline), 28.))
                        .child(o.name.clone())
                }));
            }
        }
        out
    }

    /// Your own row: picture (the status menu), name (click to rename) and status line.
    pub(super) fn render_me_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let me = self.me_person();
        let name = me.map_or_else(|| self.saved.name.clone(), |p| p.name.clone());
        let my = &self.people_ui.me.me;
        let shown = presence_of(my.status.presence.as_ref()).min_idle(self.people_ui.idle.idle);
        let line = people::status_line(
            Some(&my.status.emoji),
            Some(&my.status.text),
            my.status.show_daw.then_some(self.people_ui.daw).flatten(),
        );
        let line = if line.is_empty() && shown != Shown::Online {
            shown.label().to_string()
        } else {
            line
        };
        let t = cx.weak_entity();
        let pic = div()
            .id("me-pic")
            .role(Role::Button)
            .aria_label("Your status")
            .focusable()
            .tab_stop(true)
            .on_click(move |e, w, cx| {
                let pos = e.position();
                t.update(cx, |s, cx| s.open_status_menu(pos, w, cx)).ok();
            })
            .child(avatar(&name, my.pic.as_deref(), Some(shown), 32.));
        let t = cx.weak_entity();
        let name_el: AnyElement = if self.people_ui.renaming {
            div()
                .w(px(120.))
                .child(self.people_ui.rename.clone())
                .into_any_element()
        } else {
            div()
                .id("me-name")
                .role(Role::Button)
                .aria_label(format!("{name}: change your name"))
                .focusable()
                .tab_stop(true)
                .on_click(move |_, w, cx| {
                    t.update(cx, |s, cx| s.start_rename(w, cx)).ok();
                })
                .child(styled_name(&name, my.profile.as_ref()).truncate())
                .into_any_element()
        };
        div()
            .id("me-row")
            .flex()
            .items_center()
            .gap_2()
            .p_1()
            .bg(rgb(0x0024_2536))
            .child(pic)
            .child(
                div().flex().flex_col().min_w(px(0.)).flex_1().child(name_el).child(
                    div()
                        .id("me-status")
                        .text_size(px(12.))
                        .text_color(rgb(MUTED))
                        .truncate()
                        .child(line),
                ),
            )
    }

    fn start_rename(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let name = self
            .me_person()
            .map_or_else(|| self.saved.name.clone(), |p| p.name.clone());
        self.people_ui.rename.update(cx, |t, cx| t.set_text(&name, cx));
        self.people_ui.renaming = true;
        w.focus(&self.people_ui.rename.focus_handle(cx), cx);
        cx.notify();
    }

    /// Enter in the rename box (or /nick): the room renames us or says why not ("Someone here is already called …").
    pub(super) fn end_rename(&mut self, save: bool, cx: &mut Context<Self>) {
        if !self.people_ui.renaming {
            return;
        }
        self.people_ui.renaming = false;
        let typed = self.people_ui.rename.read(cx).text().trim().to_string();
        let old = self.me_person().map(|p| p.name.clone());
        if save && !typed.is_empty() && old.as_deref() != Some(typed.as_str()) && self.room.phase == Phase::Joined {
            self.send_command(Command::Rename(typed));
        }
        cx.notify();
    }

    fn open_person(&mut self, id: &MemberId, me: bool, w: &mut Window, cx: &mut Context<Self>) {
        if me {
            self.open_profile(w, cx);
        } else {
            self.people_ui.card = Some(id.clone());
        }
        cx.notify();
    }
}

/// Auto idle shows over Online only (a chosen status wins).
trait MinIdle {
    fn min_idle(self, idle: bool) -> Self;
}

impl MinIdle for Shown {
    fn min_idle(self, idle: bool) -> Self {
        if idle && self == Shown::Online {
            Shown::Idle
        } else {
            self
        }
    }
}
