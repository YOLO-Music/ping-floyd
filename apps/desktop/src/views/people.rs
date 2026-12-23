//! People (#998): avatars and styled names (chat bylines too), the member list with its folding groups, your own row
//! (picture, name, status line, rename) and the status ticks (auto idle, the DAW, Clear after). Today's people.ts and
//! me.ts.
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable, Image, ImageFormat,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Role, SharedString,
    StatefulInteractiveElement, Styled, Transformation, Window, canvas, div, img, prelude::*, px, radians, rgb,
};
use pf_core::people::{
    self, ABOUT_MAX, Idle, MyStatus, Shown, color_of, ink_on, letter_of, name_color, name_font, presence_of,
};
use pf_core::{Command, PersonVm, Phase};
use pf_proto::{MemberId, Profile};

use super::Shell;
use crate::me::MeFile;
use crate::palette::pal;
use crate::widgets::a11y::{FocusRule, disclosure, focus_ring};
use crate::widgets::editor::Editor;
use crate::widgets::motion::{Presence, T_1};
use crate::widgets::picker::{Picked, Picker};
use crate::widgets::tokens as t;
use crate::widgets::{Motion as _, TextInput};

/// What the people views keep between frames.
pub(crate) struct PeopleUi {
    pub me: MeFile,
    pub(super) idle: Idle,
    daw: Option<&'static str>,
    sent: Option<Command>,
    /// Online, Guests, Offline folded.
    folded: [bool; 3],
    /// The person card open, and its focus (the card itself first, back to what opened it on close).
    pub card: Option<MemberId>,
    /// Or the card of someone in the Offline list, by account.
    pub(super) offline_card: Option<String>,
    /// Whichever of the two is drawn, kept while it fades.
    pub(super) shown_card: Presence<(Option<MemberId>, Option<String>)>,
    pub card_focus: FocusRule,
    /// The open conversation, shown in place of the channel; its scroll, and how many messages it had.
    pub dm_scroll: gpui::ScrollHandle,
    /// The rename box is open; its blur saves (dropped with it).
    renaming: Option<gpui::Subscription>,
    pub rename: Entity<TextInput>,
    pub dm_box: Entity<crate::widgets::Editor>,
    pub about: Entity<Editor>,
    pub status_text: Entity<TextInput>,
    pub status_pick: Entity<Picker>,
    pub presence_clear: Entity<Picker>,
    pub custom_clear: Entity<Picker>,
    /// The status dialog's emoji button, and the picker over it while open.
    pub emoji_button: FocusHandle,
    pub emoji_focus: FocusHandle,
    pub emoji_open: bool,
    pub emoji_left: Presence<()>,
    /// The profile's picture button, and whether the pointer is on it.
    pub pic_button: FocusHandle,
    pub pic_hover: bool,
    /// Where your picture by your name was drawn: the status menu hangs there.
    pub me_at: Rc<Cell<Bounds<Pixels>>>,
    pub me_focus: FocusHandle,
    /// The status dialog's emoji search, and the emoji picked there (empty: none).
    pub emoji_search: Entity<TextInput>,
    pub emoji_pick: String,
    /// The status picker's open group.
    /// The status dialog's Clear after picks: `None` keeps the time it has.
    pub presence_after: Option<people::ClearAfter>,
    pub custom_after: Option<people::ClearAfter>,
    /// Our dialog that is open, saved when it closes.
    pub pending: Option<super::profile::Pending>,
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The next local midnight (ms): "Today" and "Until tomorrow" end there.
pub(crate) fn next_midnight() -> u64 {
    jiff::ZonedDateTime::now()
        .tomorrow()
        .and_then(|d| d.start_of_day())
        .map_or(now_ms() + 86_400_000, |d| {
            u64::try_from(d.timestamp().as_millisecond()).unwrap_or(0)
        })
}

/// A person in the member list, as a button that opens their card.
fn person_row(id: String, name: &str) -> gpui::Stateful<gpui::Div> {
    focus_ring(
        div()
            .id(SharedString::from(id))
            .role(Role::Button)
            .aria_label(name.to_owned())
            .focusable()
            .tab_stop(true),
    )
}

/// A member list row (today's `.members li`): a light wash under the pointer; `off`: someone who isn't here.
fn member_line(row: gpui::Stateful<gpui::Div>, off: bool) -> crate::widgets::motion::Eased {
    let p = pal();
    row.flex()
        .flex_none()
        .items_center()
        .gap_3()
        .px_2()
        .py(t::u(5.))
        // a phone's: a finger's height, level with the headings
        .when(super::frame::touch(), |d| {
            d.min_h(t::u(48.)).px_0().text_size(t::FS_BASE)
        })
        .rounded(t::R_XS)
        .text_color(rgb(if off { p.muted } else { p.text_2 }))
        // at once: today's `li` has no transition (only buttons do)
        .hover(move |s| {
            s.bg(gpui::rgba(p.wash_1))
                .text_color(rgb(if off { p.muted } else { p.text }))
        })
        .eased()
}

/// Whole local days between `ms` and today (an Offline row's "Last seen …").
pub(super) fn days_ago(ms: u64) -> i64 {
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

/// The computer's idle time (Mac: the event source, Windows: `GetLastInputInfo`); elsewhere only our own window's input counts.
fn os_idle_ms() -> Option<u64> {
    #[cfg(target_os = "macos")]
    return pf_mac::idle_ms();
    #[cfg(windows)]
    return pf_win::idle_ms();
    #[cfg(not(any(target_os = "macos", windows)))]
    None
}

/// The first known DAW running. Only a name from pf-core's fixed `DAW_NAMES` ever leaves here, never a process's own
/// name (today's `runningDaws`). Slow (a process list): off the UI thread, once a minute.
fn running_daw() -> Option<&'static str> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut sys = System::new();
    let kind = ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet);
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
    // the path where there is one: Ableton's process is only "Live", its path says "Ableton Live"
    let names: Vec<String> = sys
        .processes()
        .values()
        .map(|p| {
            p.exe()
                .map_or_else(|| p.name().to_string_lossy(), |e| e.to_string_lossy())
                .into_owned()
        })
        .collect();
    people::daw_of(&names)
}

/// The status dialog's emoji for a search: Unicode's list only.
pub(crate) fn status_emoji_found(q: &str) -> Vec<&'static pf_core::chat::emoji::Emoji> {
    use pf_core::chat::emoji;
    emoji::find(&emoji::query_of(q), &[], emoji::all())
}

/// A status's emoji must be one of Unicode's (or none).
pub(super) fn is_status_emoji(e: &str) -> bool {
    e.is_empty() || pf_core::chat::emoji::all().iter().any(|x| x.e == e)
}

thread_local! {
    static PICS: RefCell<HashMap<String, Arc<Image>>> = RefCell::new(HashMap::new());
}

/// The square from the middle of a picture that isn't one, as PNG.
fn cropped(bytes: &[u8]) -> Option<Vec<u8>> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let (w, h) = reader.into_dimensions().ok()?;
    if w == h {
        return None; // every picture the apps make
    }
    let side = w.min(h);
    let all = image::load_from_memory(bytes).ok()?;
    let square = all.crop_imm((w - side) / 2, (h - side) / 2, side, side);
    let mut out = std::io::Cursor::new(Vec::new());
    square.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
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
    if !crate::images::fits(&bytes) {
        return None;
    }
    // today's `.avatar img { object-fit: cover }`: a picture that isn't square is cut to its middle
    let image = Arc::new(match cropped(&bytes) {
        Some(png) => Image::from_bytes(ImageFormat::PNG, png),
        None => Image::from_bytes(format, bytes),
    });
    PICS.with(|p| {
        let mut p = p.borrow_mut();
        if p.len() > 256 {
            p.clear(); // shortcut: a full clear past 256 pictures; an LRU if rooms ever get that big
        }
        p.insert(url.to_string(), image.clone());
    });
    Some(image)
}

pub(crate) fn dot_color(s: Shown) -> u32 {
    let p = pal();
    match s {
        Shown::Online => p.green,
        Shown::Idle => p.st_idle,
        Shown::Dnd => p.red,
        Shown::Offline => p.st_offline,
    }
}

/// An initial's size on a picture `size` CSS px across (today's `.avatar` rules).
fn initial_size(size: f32) -> gpui::Rems {
    match size {
        s if s <= 20. => t::FS_2XS,
        s if s <= 23. => t::FS_XS,
        s if s <= 28. => t::FS_SM,
        s if s <= 34. => t::FS_UI,
        s if s <= 44. => t::FS_BASE,
        // the profile's own picture button
        s if (s - 56.).abs() < 0.5 => t::FS_2XL,
        s if s <= 60. => t::FS_XL,
        _ => t::FS_2XL,
    }
}

/// The status badge on a picture's corner (today's `.avatar[data-presence]`), ringed in the surface's colour.
pub(crate) fn status_dot(shown: Shown, size: f32, ring: u32) -> gpui::Div {
    dot_of(shown, dot_color(shown), size, ring)
}

fn dot_of(shown: Shown, fill: u32, size: f32, ring: u32) -> gpui::Div {
    let d = (size * 0.34).clamp(8., 16.);
    let dot = div().relative().size(t::u(d)).rounded_full();
    let dot = match shown {
        Shown::Online => dot.bg(rgb(fill)),
        Shown::Idle => dot.child(crate::widgets::icon("badge-idle", d, rgb(fill))),
        Shown::Dnd => dot.bg(rgb(fill)).child(
            div()
                .absolute()
                .left(t::u(0.22 * d))
                .top(t::u(0.39 * d))
                .w(t::u(0.56 * d))
                .h(t::u(0.22 * d))
                .bg(rgb(pal().on_accent)),
        ),
        Shown::Offline => dot.bg(rgb(ring)).border_2().border_color(rgb(fill)),
    };
    // 2 px of the ring around it, 2 px past the picture's corner
    div()
        .absolute()
        .right(t::u(-4.))
        .bottom(t::u(-4.))
        .p(t::u(2.))
        .rounded_full()
        .bg(rgb(ring))
        .child(dot)
}

/// A round picture (or the name's coloured letter) with an optional status dot, `size` CSS px at 100% zoom. Chat
/// bylines use it too. Off the member list's surface, ring the dot with [`avatar_on`].
pub(crate) fn avatar(name: &str, pic: Option<&str>, shown: Option<Shown>, size: f32) -> gpui::Div {
    avatar_on(pal().panel, name, pic, shown, size)
}

/// [`avatar`] on a surface of another colour (`--dot-ring`).
pub(crate) fn avatar_on(ring: u32, name: &str, pic: Option<&str>, shown: Option<Shown>, size: f32) -> gpui::Div {
    face(name, pic, size, false).children(shown.map(|s| status_dot(s, size, ring)))
}

/// Someone who is away from the room: greyed (`.members li.offline .avatar`).
pub(crate) fn offline_avatar(name: &str, pic: Option<&str>, size: f32) -> gpui::Div {
    let panel = pal().panel;
    let fill = faded(panel, dot_color(Shown::Offline));
    face(name, pic, size, true).child(dot_of(Shown::Offline, fill, size, panel))
}

/// CSS `opacity: .5; filter: grayscale(1)` on a colour over `under`. Mixed by hand: GPUI's opacity fades each layer by
/// itself, so a letter at half opacity over its own half-faded circle stays too light.
fn faded(under: u32, c: u32) -> u32 {
    crate::palette::mix(under, grey(c), 0.5)
}

/// `c` without its hue (CSS `grayscale(1)`).
#[allow(clippy::many_single_char_names)]
fn grey(c: u32) -> u32 {
    let [r, g, b] = [16, 8, 0].map(|s| f64::from((c >> s) & 0xff));
    let v = (0.2126 * r + 0.7152 * g + 0.0722 * b).round() as u32;
    v * 0x01_01_01
}

fn face(name: &str, pic: Option<&str>, size: f32, off: bool) -> gpui::Div {
    // baby talk: everyone a baby while it's on, popping as it changes
    let (baby, scale) = super::effects::avatar_pic(name);
    let face: AnyElement = if let Some(i) = baby {
        // today's --baby-bg circle behind it
        div()
            .size_full()
            .rounded_full()
            .bg(rgb(pal().baby_bg))
            .child(img(i).size_full().rounded_full().grayscale(off))
            .when(off, |d| d.opacity(0.5))
            .into_any_element()
    } else if let Some(i) = pic.and_then(pic_image) {
        let pic = img(i).size_full().rounded_full().grayscale(off);
        pic.when(off, |d| d.opacity(0.5)).into_any_element()
    } else {
        let (mut color, mut ink) = (color_of(name), ink_on(color_of(name)));
        if off {
            (color, ink) = (faded(pal().panel, color), faded(pal().panel, ink));
        }
        div()
            .size_full()
            .rounded_full()
            .bg(rgb(color))
            // your own row's picture is a button: today's `button:hover { filter: brightness(1.1) }`
            .group_hover("me-pic", |s| s.bg(rgb(crate::palette::brightness(color, 1.1))))
            .text_color(rgb(ink))
            .text_size(initial_size(size))
            .font_weight(gpui::FontWeight::BOLD)
            .line_height(gpui::relative(1.))
            .flex()
            .items_center()
            .justify_center()
            .child(letter_of(name))
            .into_any_element()
    };
    let face = if (scale - 1.0).abs() > f32::EPSILON {
        // grown or shrunk about its middle, the row keeps its place
        let inset = t::u(size * (1.0 - scale) / 2.0);
        div()
            .absolute()
            .left(inset)
            .top(inset)
            .size(t::u(size * scale))
            .child(face)
            .into_any_element()
    } else {
        face
    };
    div().relative().flex_none().size(t::u(size)).child(face)
}

/// The installed family for a name or chat font key (today's lists, the first each system has).
pub(crate) fn font_family(key: &str) -> &'static str {
    let mac = cfg!(target_os = "macos");
    match key {
        "serif" => "Georgia",
        "mono" if mac => "Menlo",
        "mono" => "Consolas",
        "rounded" => "Arial Rounded MT Bold",
        "hand" if mac => "Bradley Hand",
        "hand" => "Segoe Print",
        "narrow" => "Arial Narrow",
        _ => "Verdana", // readable
    }
}

/// The light themes' darker inks for the same keys (profiles.ts `NAME_COLORS_LIGHT`).
#[allow(clippy::unreadable_literal)] // colours as 0xRRGGBB
pub(super) const NAME_COLORS_LIGHT: [(&str, u32); 12] = [
    ("red", 0xc62828),
    ("orange", 0xa84b00),
    ("gold", 0x806400),
    ("lime", 0x467010),
    ("green", 0x137a3a),
    ("teal", 0x0f766e),
    ("sky", 0x0369a1),
    ("blue", 0x3451d1),
    ("violet", 0x6d4ad6),
    ("purple", 0x9333ea),
    ("pink", 0xbe185d),
    ("silver", 0x5f6670),
];

/// A name in its owner's colour and font, as plain text. Chat bylines use it too.
pub(crate) fn styled_name(name: &str, profile: Option<&Profile>) -> gpui::Div {
    let font = name_font(profile);
    let mut d = match font {
        Some(_) => div().child(crate::widgets::lettering::evened(name.to_string())),
        None => div().child(name.to_string()),
    };
    let light = pal().light().then(|| profile?.color.as_deref()).flatten();
    let light = light
        .and_then(|k| NAME_COLORS_LIGHT.iter().find(|c| c.0 == k))
        .map(|c| c.1);
    if let Some(c) = light.or_else(|| name_color(profile)) {
        d = d.text_color(rgb(c));
    }
    if let Some(f) = font {
        d = d.font_family(font_family(f));
    }
    d
}

/// A message's sender among the people here: by id, else by name (a byline from history).
pub(crate) fn who_is<'a>(people: &'a [PersonVm], from: Option<&MemberId>, name: &str) -> Option<&'a PersonVm> {
    from.and_then(|id| people.iter().find(|p| &p.id == id))
        .or_else(|| people.iter().find(|p| p.name == name))
}

/// A chat byline's picture and styled name; a click opens their card (yours: your profile).
pub(crate) fn byline(
    people: &[PersonVm],
    // the sender, and the colour a selected name is written in
    (from, name, ink): (Option<&MemberId>, &str, Option<gpui::Hsla>),
    key: &str,
    this: gpui::WeakEntity<Shell>,
    // where the picture's top sits against the name's line, CSS px
    top: f32,
) -> gpui::Stateful<gpui::Div> {
    let who = who_is(people, from, name);
    // Chrome's line over a message is taller under some name fonts: and its letters sit lower, on a Mac
    let lower = match who.and_then(|p| name_font(p.profile.as_ref())) {
        Some("mono" | "rounded") if cfg!(target_os = "macos") => 1.,
        Some("hand") if cfg!(target_os = "macos") => 2.,
        _ => 0.,
    };
    let by = div()
        .id(SharedString::from(format!("by-{key}")))
        .flex()
        .items_center()
        .gap_2()
        // today's chat: the picture sits in the row's 72 px gutter, beside the name and the text under it
        .child(
            avatar(name, who.and_then(|p| p.pic.as_deref()), None, 40.)
                .absolute()
                .left(gpui::rems(-56. / 16.))
                .top(gpui::rems(top / 16.)),
        )
        .child(
            styled_name(name, who.and_then(|p| p.profile.as_ref()))
                .pt(crate::widgets::tokens::u(lower))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .when_some(ink, gpui::Styled::text_color)
                // `strong[role=button]:hover`: only a name that opens a card
                .when(who.is_some(), |d| d.hover(gpui::Styled::underline)),
        );
    // someone still here opens their card, by mouse or keyboard; a name from history is just a name
    let Some(id) = who.map(|p| p.id.clone()) else { return by };
    focus_ring(
        by.role(Role::Button)
            .aria_label(format!("{name}: profile"))
            .focusable()
            .tab_stop(true),
    )
    .cursor_pointer()
    .on_click(move |_, w, cx| {
        this.update(cx, |s, cx| {
            // a drag that started on the name selects it
            if !s.chat_fx.select.dragged() {
                s.open_person(&id, w, cx);
            }
        })
        .ok();
    })
}

pub(crate) use crate::widgets::tooltip::tip;

/// A picker of the status dialog's, telling the shell the key picked.
fn picker(picked: fn(&mut Shell, &str, &mut Context<Shell>), cx: &mut Context<Shell>) -> Entity<Picker> {
    let to = cx.weak_entity();
    cx.new(|cx| {
        Picker::new(
            move |p, _, cx| {
                if let Picked::Row(key) = p {
                    to.update(cx, |s, cx| picked(s, &key, cx)).ok();
                }
            },
            cx,
        )
    })
}

/// About me, today's `<textarea maxlength="190">`: Enter is a new line.
fn about_box(cx: &mut Context<Shell>) -> Entity<Editor> {
    cx.new(|cx| {
        let (on_enter, on_type) = (cx.weak_entity(), cx.weak_entity());
        Editor::new("About me", "", cx)
            .on_submit(move |_, _, w, cx| {
                // deferred: the box is mid-update while its key action runs
                let ed = on_enter.clone();
                w.defer(cx, move |w, cx| {
                    ed.update(cx, |e, cx| e.insert("\n", w, cx)).ok();
                });
            })
            .on_change(move |text, _, _, cx| {
                if text.chars().count() > ABOUT_MAX {
                    let (ed, cut) = (on_type.clone(), text.chars().take(ABOUT_MAX).collect::<String>());
                    cx.defer(move |cx| {
                        ed.update(cx, |e, cx| e.set_text(&cut, cx)).ok();
                    });
                }
            })
    })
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
        let dm_box = super::composer::dm_box(&cx.weak_entity(), cx);
        let about = about_box(cx);
        let status_text = field("Custom status", "What are you up to?", |s, _, cx| s.save_custom(cx), cx);
        let status_pick = picker(Shell::status_picked, cx);
        let presence_clear = picker(Shell::presence_clear_picked, cx);
        let custom_clear = picker(Shell::custom_clear_picked, cx);
        let (t1, t2) = (cx.weak_entity(), cx.weak_entity());
        let emoji_search = cx.new(|cx| {
            TextInput::new("Search emoji", "Search emoji", cx)
                .search()
                .on_change(move |_, _, cx| {
                    t1.update(cx, |_, cx| cx.notify()).ok();
                })
                .on_submit(move |q, w, cx| {
                    let (t, q) = (t2.clone(), q.to_string());
                    w.defer(cx, move |w, cx| {
                        t.update(cx, |s, cx| {
                            if let Some(e) = status_emoji_found(&q).first() {
                                s.status_emoji_chosen(&e.e, w, cx);
                            }
                        })
                        .ok();
                    });
                })
        });
        let mut me = MeFile::load(settings);
        // only an emoji from the list is a status emoji (rules.statusOf: a room's own picture or text never is)
        if !is_status_emoji(&me.me.status.emoji) {
            me.me.status.emoji.clear();
        }
        Self {
            me,
            idle: Idle::new(now_ms()),
            daw: None,
            sent: None,
            folded: [false; 3],
            card: None,
            offline_card: None,
            shown_card: Presence::default(),
            card_focus: FocusRule::new(cx),
            dm_scroll: gpui::ScrollHandle::new(),
            renaming: None,
            rename,
            dm_box,
            about,
            status_text,
            status_pick,
            presence_clear,
            custom_clear,
            emoji_button: cx.focus_handle().tab_stop(true),
            emoji_focus: cx.focus_handle(),
            emoji_open: false,
            emoji_left: Presence::default(),
            pic_button: cx.focus_handle().tab_stop(true),
            pic_hover: false,
            me_at: Rc::default(),
            me_focus: cx.focus_handle().tab_stop(true),
            emoji_search,
            emoji_pick: String::new(),
            presence_after: None,
            custom_after: None,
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
                    cx.background_spawn(async { running_daw() }).await
                } else {
                    None
                };
                let idle = cx.background_spawn(async { os_idle_ms() }).await;
                if this.update(cx, |s, cx| s.status_tick(daw, idle, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn status_tick(&mut self, daw: Option<&'static str>, idle_ms: Option<u64>, cx: &mut Context<Self>) {
        let now = now_ms();
        self.people_ui.daw = daw;
        self.people_ui.idle.tick(now, idle_ms);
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

    pub(super) fn save_me(&mut self) {
        if let Err(e) = self.people_ui.me.save() {
            self.not_saved("your profile", &e);
        }
    }

    pub(super) fn my_status(&mut self) -> &mut MyStatus {
        &mut self.people_ui.me.me.status
    }

    /// What our own row and picture show: a chosen status, else Idle on its own, else Online.
    pub(super) fn my_shown(&self) -> Shown {
        match presence_of(self.people_ui.me.me.status.presence.as_ref()) {
            Shown::Online if self.people_ui.idle.idle => Shown::Idle,
            s => s,
        }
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
        // today's member tags: "you", a crown for an admin, a speaker while in voice (the tooltip says which channel)
        let in_voice = matches!(&p.voice, pf_proto::Voice::In(_)) && shown != Shown::Offline;
        let tags = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .text_size(t::FS_SM)
            .text_color(rgb(pal().text_2))
            .when(p.is_me, |d| d.child("you"))
            .when(p.admin, |d| {
                d.child(crate::widgets::icon("crown", 14., rgb(pal().amber())))
            })
            .when(in_voice, |d| {
                d.child(crate::widgets::icon("volume-2", 14., rgb(pal().muted)))
            });
        let (id, t) = (p.id.clone(), cx.weak_entity());
        let open = move |_: &gpui::ClickEvent, w: &mut Window, cx: &mut App| {
            t.update(cx, |s, cx| s.open_person(&id, w, cx)).ok();
        };
        let (id2, t2) = (p.id.clone(), cx.weak_entity());
        let mut who = div()
            .flex()
            .flex_col()
            .min_w(px(0.))
            .child(styled_name(&p.name, p.profile.as_ref()).truncate());
        if !line.is_empty() {
            who = who.child(
                div()
                    .text_size(t::FS_XS)
                    .text_color(rgb(pal().text_2))
                    .truncate()
                    .child(line),
            );
        }
        let off = shown == Shown::Offline;
        let face = if off {
            offline_avatar(&p.name, p.pic.as_deref(), 32.)
        } else {
            avatar(&p.name, p.pic.as_deref(), Some(shown), 32.)
        };
        member_line(person_row(format!("member-{}", p.id.0), &p.name), off)
            .aria_description(title.clone())
            .tooltip(tip(title))
            .when(p.ghost, |d| d.opacity(0.5))
            .on_click(open)
            .on_mouse_down(MouseButton::Right, move |e, w, cx| {
                let (id, pos) = (id2.clone(), e.position);
                t2.update(cx, |s, cx| s.person_menu(&id, false, pos, w, cx)).ok();
            })
            .on_key_down({
                let (id, t) = (p.id.clone(), cx.weak_entity());
                move |e, w, cx| {
                    if crate::widgets::a11y::is_menu_key(e) {
                        let pos = w.mouse_position();
                        t.update(cx, |s, cx| {
                            s.menu_by_key = true;
                            s.person_menu(&id, false, pos, w, cx);
                        })
                        .ok();
                    }
                }
            })
            .child(face)
            .child(who.flex_1())
            .child(tags)
            .into_any_element()
    }

    fn group_head(&self, i: usize, title: &str, cx: &mut Context<Self>) -> AnyElement {
        let folded = self.people_ui.folded[i];
        let t = cx.weak_entity();
        let head = focus_ring(
            div()
                .id(("people-group", i))
                .role(Role::Button)
                .aria_label(title.to_string())
                .focusable()
                .tab_stop(true),
        );
        let turn = crate::widgets::motion::tween(("people-caret", i), if folded { 1. } else { 0. }, T_1, |v| {
            crate::widgets::icon("caret-down", 8., rgb(pal().muted))
                .with_transformation(Transformation::rotate(radians(-v * std::f32::consts::FRAC_PI_2)))
                .into_any_element()
        });
        disclosure(head, !folded, move |_, cx| {
            t.update(cx, |s, cx| {
                s.people_ui.folded[i] ^= true;
                cx.notify();
            })
            .ok();
        })
        .flex()
        .flex_none()
        .items_center()
        .text_size(t::FS_SM)
        .line_height(gpui::relative(t::LH_TIGHT))
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(rgb(pal().muted))
        .mx_2()
        .when(super::frame::touch(), Styled::mx_0)
        .mt_4()
        .mb_1()
        .child(div().ml(t::u(2.)).mr_2().flex_none().child(turn))
        .child(crate::widgets::lettering::spaced(title.to_uppercase(), t::LS_CAPS))
        .into_any_element()
    }

    /// The member list (people.ts `renderMembers`): Online, Guests and Offline, each folding, an empty one hidden.
    pub(super) fn render_members(&self, pad: gpui::Rems, cx: &mut Context<Self>) -> impl IntoElement {
        let _touch = super::frame::touch_scope(self.phone.narrow);
        let g = people::groups(&self.people);
        let mut out = div()
            .id("members")
            .role(Role::List)
            .aria_label("People")
            .flex_1()
            .min_h(px(0.))
            .py_2()
            .flex()
            .flex_col()
            .overflow_y_scroll();
        for (i, (title, rows)) in [("Online", &g.online), ("Guests", &g.guests)].into_iter().enumerate() {
            if rows.is_empty() {
                continue;
            }
            out = out.child(self.group_head(i, &format!("{title} — {}", rows.len()), cx));
            if !self.people_ui.folded[i] {
                out = out.children(rows.iter().map(|p| Self::member_row(p, cx)));
            }
        }
        if g.offline_len() > 0 {
            out = out.child(self.group_head(2, &format!("Offline — {}", g.offline_len()), cx));
            if !self.people_ui.folded[2] {
                out = out.children(g.offline_here.iter().map(|p| Self::member_row(p, cx)));
                // opens their card where their account means something (a hosted room's word doesn't)
                let opens = self.account_room();
                out = out.children(g.offline.iter().map(|o| {
                    let seen = people::last_seen(days_ago(o.seen.0));
                    let (who, t) = (o.who.clone(), cx.weak_entity());
                    let id = format!("offline-{}", o.who);
                    let row = if opens {
                        person_row(id, &o.name).cursor_pointer().on_click(move |_, w, cx| {
                            t.update(cx, |s, cx| s.open_offline(who.clone(), w, cx)).ok();
                        })
                    } else {
                        div().id(SharedString::from(id)).aria_label(o.name.clone())
                    };
                    member_line(row, true)
                        .aria_description(seen.clone())
                        .tooltip(tip(seen))
                        .child(offline_avatar(&o.name, o.pic.as_deref(), 32.))
                        .child(div().min_w(px(0.)).truncate().child(o.name.clone()))
                }));
            }
        }
        crate::widgets::scroll_beside("members-bar", pad, out)
    }

    /// Your own row: picture (the status menu), name (click to rename) and status line.
    pub(super) fn render_me_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self
            .me_person()
            .map_or_else(|| self.saved.name.clone(), |p| p.name.clone());
        let my = &self.people_ui.me.me;
        let shown = self.my_shown();
        let line = people::status_line(
            Some(&my.status.emoji),
            Some(&my.status.text),
            self.people_ui.daw.filter(|_| my.status.show_daw),
        );
        // today's paintMe: your status line, then the voice channel you're in
        let voice = (self.room.call.voice.as_deref()).map(|c| format!("In {}", people::voice_title(c)));
        let line: Vec<String> = [Some(line).filter(|l| !l.is_empty()), voice]
            .into_iter()
            .flatten()
            .collect();
        let line = line.join(" · ");
        let t = cx.weak_entity();
        let at = self.people_ui.me_at.clone();
        let pic = focus_ring(
            div()
                .id("me-pic")
                .track_focus(&self.people_ui.me_focus)
                .rounded_full()
                .role(Role::Button)
                .aria_label("Your status")
                .aria_description(shown.label())
                .focusable()
                .tab_stop(true),
        )
        .rounded_full()
        .relative()
        .group("me-pic")
        .on_click(move |_, w, cx| {
            t.update(cx, |s, cx| s.status_menu_at_me(w, cx)).ok();
        })
        .child(avatar_on(
            if self.phone.narrow { pal().panel } else { pal().panel_2 },
            &name,
            my.pic.as_deref(),
            Some(shown),
            if self.phone.narrow { 44. } else { 22. }, // `.avatar.mini` wins over `.me-pic`'s 26
        ))
        .child(
            canvas(move |b, _, _| at.set(b), |_, (), _, _| {})
                .absolute()
                .inset_0()
                .size_full(),
        );
        let t = cx.weak_entity();
        let name_el: AnyElement = if self.people_ui.renaming.is_some() {
            div()
                .w(gpui::rems(120. / 16.))
                .capture_key_down(cx.listener(|s, e: &gpui::KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" {
                        s.end_rename(false, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(self.people_ui.rename.clone())
                .into_any_element()
        } else {
            focus_ring(
                div()
                    .id("me-name")
                    // today's `.me-name`: padded, washed under the pointer, the column's whole width
                    .px(t::S_1)
                    .py(t::u(2.))
                    .rounded(t::R_SM)
                    .cursor_pointer()
                    .hover(|s| {
                        let text = crate::palette::brightness(pal().text, 1.1);
                        s.bg(gpui::rgba(pal().wash_1)).text_color(rgb(text))
                    })
                    .role(Role::Button)
                    .aria_label(format!("{name}: change your name"))
                    .focusable()
                    .tab_stop(true),
            )
            .on_click(move |_, w, cx| {
                t.update(cx, |s, cx| s.start_rename(w, cx)).ok();
            })
            .child(
                styled_name(&name, my.profile.as_ref())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .truncate(),
            )
            .into_any_element()
        };
        div().id("me-row").flex().items_center().gap(t::u(6.)).child(pic).child(
            div().flex().flex_col().min_w(px(0.)).flex_1().child(name_el).child(
                div()
                    .id("me-status")
                    .text_size(t::FS_XS)
                    .text_color(rgb(pal().text_2))
                    .truncate()
                    .when(line.is_empty(), gpui::Styled::hidden)
                    .child(line),
            ),
        )
    }

    pub(super) fn start_rename(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let name = self
            .me_person()
            .map_or_else(|| self.saved.name.clone(), |p| p.name.clone());
        self.people_ui.rename.update(cx, |t, cx| t.set_text(&name, cx));
        let field = self.people_ui.rename.focus_handle(cx);
        // clicking away saves, as Enter does (people.ts); Escape cancels
        self.people_ui.renaming = Some(cx.on_blur(&field, w, |s, _, cx| s.end_rename(true, cx)));
        w.focus(&field, cx);
        cx.notify();
    }

    /// Enter or a click away in the rename box (`save`), or Escape: the room renames us or says why not ("Someone here
    /// is already called …").
    pub(super) fn end_rename(&mut self, save: bool, cx: &mut Context<Self>) {
        if self.people_ui.renaming.take().is_none() {
            return;
        }
        let typed = self.people_ui.rename.read(cx).text().trim().to_string();
        let old = self.me_person().map(|p| p.name.clone());
        if save && !typed.is_empty() && old.as_deref() != Some(typed.as_str()) && self.room.phase == Phase::Joined {
            self.send_command(Command::Rename(typed));
        }
        cx.notify();
    }

    /// Our name changed in the roster (a rename, or /nick): keep it for the next launch and the join form, as today.
    pub(super) fn keep_my_name(&mut self, v: &pf_core::PeopleVm, cx: &mut Context<Self>) {
        let mine = |p: &pf_core::PeopleVm| p.members.iter().find(|m| m.is_me).map(|m| m.name.clone());
        let (Some(old), Some(new), true) = (mine(&self.people), mine(v), self.current.is_some()) else {
            return;
        };
        if old == new {
            return;
        }
        if let Err(e) = self.saved.set_name(&new) {
            self.not_saved("your new name", &e);
        }
        self.name.update(cx, |t, cx| t.set_text(&new, cx));
    }

    /// A person's row, byline or Profile: their card, or your own profile dialog.
    pub(super) fn open_person(&mut self, id: &MemberId, w: &mut Window, cx: &mut Context<Self>) {
        if self.person(id).is_some_and(|p| p.is_me) {
            self.open_profile(w, cx);
        } else {
            self.people_ui.card_focus.opening(w, cx);
            self.people_ui.offline_card = None;
            self.people_ui.card = Some(id.clone());
        }
        cx.notify();
    }

    fn open_offline(&mut self, who: String, w: &mut Window, cx: &mut Context<Self>) {
        self.close_card(cx);
        self.people_ui.card_focus.opening(w, cx);
        self.people_ui.offline_card = Some(who);
    }

    pub(super) fn close_card(&mut self, cx: &mut Context<Self>) {
        let offline = self.people_ui.offline_card.take().is_some();
        if self.people_ui.card.take().is_some() || offline {
            self.people_ui.card_focus.closing();
        }
        cx.notify();
    }
}

#[cfg(test)]
mod shell_tests {
    use std::rc::Rc;

    use gpui::{KeyDownEvent, KeyUpEvent, Keystroke, TestAppContext, VisualTestContext};
    use pf_core::{PeopleVm, PersonVm, Phase};
    use pf_proto::{MemberId, Voice};

    use super::super::harness::shell;

    #[gpui::test]
    fn tab_reaches_a_member_and_enter_opens_their_card(cx: &mut TestAppContext) {
        let h = shell("member-keys", false, cx);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, _| {
                s.current_url = Some("ws://x/room/a".into());
                s.entered = true;
            })
            .unwrap();
        h.room.send_modify(|r| r.phase = Phase::Joined);
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                s.people = Rc::new(PeopleVm {
                    members: vec![PersonVm {
                        id: MemberId(2),
                        name: "bob".into(),
                        is_me: false,
                        admin: false,
                        voice: Voice::Out,
                        muted: false,
                        deafened: false,
                        status: None,
                        emoji: None,
                        presence: None,
                        activity: None,
                        ghost: false,
                        pic: None,
                        profile: None,
                        guest: false,
                        ears: pf_core::Ears::default(),
                        devices: Vec::new(),
                        who: None,
                        lite: false,
                    }],
                    ..PeopleVm::default()
                });
                cx.notify();
            })
            .unwrap();
        cx.run_until_parked();
        let mut window = VisualTestContext::from_window(h.window.into(), cx);
        // the member list is the last thing in the Tab order, so Shift+Tab from nowhere lands on its last row
        window.update(gpui::Window::blur);
        window.update(gpui::Window::focus_prev);
        window.run_until_parked();
        // as a platform sends it: down, then up (which clicks); not as typed text
        let keystroke = Keystroke::parse("enter").unwrap();
        window.simulate_event(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        window.simulate_event(KeyUpEvent { keystroke });
        window.run_until_parked();
        let card = h.window.read_with(&window, |s, _| s.people_ui.card.clone()).unwrap();
        assert_eq!(card, Some(MemberId(2)));
    }

    #[gpui::test]
    fn someone_offline_has_a_card_until_they_come_in(cx: &mut TestAppContext) {
        let h = shell("offline-card", false, cx);
        let offline = pf_core::OfflineVm {
            who: "a:dee".into(),
            name: "Dee".into(),
            pic: None,
            seen: pf_proto::Ms(0),
        };
        h.window
            .update(cx, |s, w, cx| {
                s.people = Rc::new(PeopleVm {
                    offline: vec![offline],
                    ..PeopleVm::default()
                });
                s.open_offline("a:dee".into(), w, cx);
                assert!(s.render_people_overlays(w, cx).is_some());
                // they came in: gone from the Offline list
                s.people = Rc::new(PeopleVm::default());
                assert!(s.render_people_overlays(w, cx).is_none());
                assert_eq!(s.people_ui.offline_card, None);
            })
            .unwrap();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod pic_tests {
    use base64::Engine as _;

    /// #1448: a tiny file can claim a huge picture; GPUI would decode up to 512 MB of it.
    #[test]
    fn a_picture_too_big_to_decode_is_not_shown() {
        let data = |w: u32, h: u32| {
            let mut png = std::io::Cursor::new(Vec::new());
            image::GrayImage::new(w, h)
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
            format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(png.into_inner())
            )
        };
        assert!(super::pic_image(&data(64, 64)).is_some());
        let square = super::pic_image(&data(64, 32)).unwrap();
        let cut = image::load_from_memory(square.bytes()).unwrap();
        assert_eq!((cut.width(), cut.height()), (32, 32));
        assert!(super::pic_image(&data(5_000, 4_000)).is_none());
    }
}
