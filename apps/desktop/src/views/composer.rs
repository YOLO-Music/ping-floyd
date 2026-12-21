//! The message box under the open channel (today's composer.ts and chat-send.ts): the markdown editor with its live
//! look, the Aa formatting bar (also over the edit box), the right-click menu (Cut, Copy, Paste, Select all and the
//! OS spell checker's fixes), the emoji picker, drafts kept per channel, ↑ recall of your earlier messages, and the
//! `@ # : /` suggestions (pop.rs). Message bodies' shared state (rich.rs) lives here too.
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement, IntoElement, ParentElement, Pixels,
    Point, Role, SharedString, StatefulInteractiveElement, Styled, Toggled, WeakEntity, Window, div,
    prelude::FluentBuilder as _, rgb,
};
use pf_core::chat::compose::{self, Edit, Mark, Marks};
use pf_core::chat::drafts::{Drafts, Recall, down_moves, right_edits, slow_down_restores, up_recalls};
use pf_core::chat::suggest;
use pf_core::helpers::emoji::{self, Emoji};
use pf_core::{Command, Phase};

use super::rich::Rich;
use super::{Shell, pal};
use crate::widgets::a11y::focus_ring;
use crate::widgets::editor::Word;
use crate::widgets::{Editor, MenuItem, TextInput};

mod pop;

/// "Typing" goes to the room at most this often (chat-send.ts).
const TYPING_EVERY: Duration = Duration::from_secs(3);
/// The picker shows this many at most (a search finds the rest).
const PICKER_MAX: usize = 160;

/// What a pick in the emoji picker does.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PickFor {
    /// Into the message box at the caret.
    Insert,
    /// A reaction to the message with this key.
    React(String),
}

/// The open emoji picker.
struct Picker {
    to: PickFor,
    search: Entity<TextInput>,
}

/// The message box's state on the shell.
pub(super) struct Compose {
    /// The Aa bar is open.
    bar: bool,
    /// The suggestion list, while open.
    pop: Option<pop::Pop>,
    /// When "typing" last went to the room.
    typing_sent: Option<Instant>,
    /// Every room's drafts, and their file.
    drafts: Drafts,
    file: PathBuf,
    /// ↑ recall, while the box shows one of your messages.
    recall: Option<Recall>,
    picker: Option<Picker>,
    link: Option<LinkAsk>,
    /// The last text sent and when: a "Slow down" refusal puts it back.
    last_sent: Option<(String, Instant)>,
    /// Message bodies' pictures, spoilers and viewer.
    pub(super) rich: Entity<Rich>,
}

impl Compose {
    pub(super) fn new(
        settings: &std::path::Path,
        commands: tokio::sync::mpsc::UnboundedSender<Command>,
        shell: WeakEntity<Shell>,
        cx: &mut Context<Shell>,
    ) -> Self {
        let file = settings.join("drafts.json");
        let drafts = std::fs::read_to_string(&file).map_or_else(|_| Drafts::default(), |s| Drafts::parse(&s, now_ms()));
        let rich = cx.new(|cx| Rich::new(commands, shell, cx));
        cx.observe(&rich, |_, _, cx| cx.notify()).detach();
        Self {
            bar: false,
            pop: None,
            typing_sent: None,
            drafts,
            file,
            recall: None,
            picker: None,
            link: None,
            last_sent: None,
            rich,
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Which of the two boxes a callback is for.
#[derive(Clone, Copy)]
enum Which {
    Message,
    Edit,
}

/// An editor callback that runs `f` on the shell once the editor is done (it is mid-update while its keys run).
fn later(
    this: &WeakEntity<Shell>,
    f: fn(&mut Shell, &mut Window, &mut Context<Shell>),
) -> impl Fn(&str, usize, &mut Window, &mut App) + 'static {
    let this = this.clone();
    move |_, _, window, cx| {
        let this = this.clone();
        window.defer(cx, move |w, cx| {
            this.update(cx, |s, cx| f(s, w, cx)).ok();
        });
    }
}

fn on_menu(this: &WeakEntity<Shell>, which: Which) -> impl Fn(Point<Pixels>, Word, &mut Window, &mut App) + 'static {
    let this = this.clone();
    move |at, word, window, cx| {
        let this = this.clone();
        window.defer(cx, move |w, cx| {
            this.update(cx, |s, cx| s.open_box_menu(which, at, word, w, cx)).ok();
        });
    }
}

fn on_link(this: &WeakEntity<Shell>, which: Which) -> impl Fn(&mut Window, &mut App) + 'static {
    let this = this.clone();
    move |window, cx| {
        let this = this.clone();
        window.defer(cx, move |w, cx| {
            this.update(cx, |s, cx| s.link_dialog(which, w, cx)).ok();
        });
    }
}

/// The open link dialog: the selection it replaces, its two fields and whether the address was refused.
struct LinkAsk {
    which: Which,
    at: Edit,
    text: Entity<TextInput>,
    url: Entity<TextInput>,
    refused: bool,
}

/// The message box and the edit box.
pub(super) fn boxes(this: &WeakEntity<Shell>, cx: &mut Context<Shell>) -> (Entity<Editor>, Entity<Editor>) {
    let message = cx.new(|cx| {
        let paste = this.clone();
        Editor::new("Message", "Message", cx)
            .on_paste_files(move |item, window, cx| {
                let (this, item) = (paste.clone(), item.clone());
                window.defer(cx, move |_, cx| {
                    this.update(cx, |s, cx| s.paste_files(&item, cx)).ok();
                });
            })
            .on_submit(later(this, |s, _, cx| s.send_typed(cx)))
            .on_change(later(this, Shell::typed))
            .on_menu(on_menu(this, Which::Message))
            .on_link(on_link(this, Which::Message))
    });
    let edit = cx.new(|cx| {
        Editor::new("Edit message", "", cx)
            .on_submit(later(this, |s, _, cx| s.save_edit(cx)))
            .on_menu(on_menu(this, Which::Edit))
            .on_link(on_link(this, Which::Edit))
    });
    (message, edit)
}

impl Shell {
    fn editor(&self, which: Which) -> Entity<Editor> {
        match which {
            Which::Message => self.message.clone(),
            Which::Edit => self.edit.clone(),
        }
    }

    fn room_key(&self) -> String {
        self.current_url.clone().unwrap_or_default()
    }

    /// After each change in the message box: the draft, the suggestions, a recall ends, and "typing" to the room.
    fn typed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.message.read(cx).text().to_string();
        if self.compose.recall.as_ref().is_some_and(|r| r.current().text != text) {
            self.compose.recall = None; // typed into: it's a new message now
        }
        if self.compose.recall.is_none() {
            self.keep_draft(&text);
        }
        self.suggest(cx);
        if text.trim().is_empty()
            || text.starts_with('/')
            || self.room.phase != Phase::Joined
            || self.compose.typing_sent.is_some_and(|t| t.elapsed() < TYPING_EVERY)
        {
            return;
        }
        if let Some(channel) = self.open_name() {
            self.compose.typing_sent = Some(Instant::now());
            self.send_command(Command::Typing { channel });
        }
    }

    /// The open channel's draft becomes `text` (blank drops it), kept in the drafts file.
    fn keep_draft(&mut self, text: &str) {
        let (Some(channel), room) = (self.open_name(), self.room_key()) else {
            return;
        };
        self.compose.drafts.set(&room, &channel, text, now_ms());
        if let Err(e) = crate::rooms::write_atomic(&self.compose.file, self.compose.drafts.to_json().as_bytes()) {
            tracing::warn!("keeping the draft: {e}");
        }
    }

    /// The channels with a draft (a pencil in the list).
    pub(super) fn has_draft(&self, channel: &str) -> bool {
        self.compose.drafts.get(&self.room_key(), channel, now_ms()).is_some()
    }

    /// A channel just opened: its draft (or nothing) in the box.
    pub(super) fn load_draft(&mut self, cx: &mut Context<Self>) {
        let text = self
            .open_name()
            .and_then(|c| {
                self.compose
                    .drafts
                    .get(&self.room_key(), &c, now_ms())
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        self.compose.recall = None;
        self.compose.pop = None;
        self.message.update(cx, |e, cx| e.set_text(&text, cx));
    }

    /// The box was sent: it empties and its draft goes; a "Slow down" can put `sent` back.
    pub(super) fn clear_box(&mut self, sent: &str, cx: &mut Context<Self>) {
        self.compose.recall = None;
        self.compose.pop = None;
        self.compose.last_sent = Some((sent.to_owned(), Instant::now()));
        self.keep_draft("");
        self.message.update(cx, |e, cx| e.set_text("", cx));
    }

    /// A room notice: a "Slow down" for what we just sent puts the text back in an empty box.
    pub(super) fn box_notice(&mut self, notice: &str, cx: &mut Context<Self>) {
        let Some((text, at)) = self.compose.last_sent.clone() else {
            return;
        };
        let ago = u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX);
        if slow_down_restores(notice, ago) && self.message.read(cx).text().is_empty() {
            self.message.update(cx, |e, cx| e.set_text(&text, cx));
            self.keep_draft(&text);
        }
    }

    /// ↑ in the box: your earlier messages, newest first (`true`: the key was used).
    fn recall_up(&mut self, cx: &mut Context<Self>) -> bool {
        let e = self.message.read(cx).edit();
        if !up_recalls(&e.value, e.start, e.end, self.compose.recall.is_some()) {
            return false;
        }
        match &mut self.compose.recall {
            Some(r) => r.older(),
            None => match Recall::start(self.open_messages(), &e.value) {
                Some(r) => self.compose.recall = Some(r),
                None => return false,
            },
        }
        self.show_recall(cx);
        true
    }

    /// ↓ while recalling: a newer one, or past the newest the box as it was.
    fn recall_down(&mut self, cx: &mut Context<Self>) -> bool {
        let e = self.message.read(cx).edit();
        let Some(r) = &mut self.compose.recall else {
            return false;
        };
        if !down_moves(&e.value, e.end) {
            return false;
        }
        if r.newer() {
            self.show_recall(cx);
        } else {
            self.recall_back(cx);
        }
        true
    }

    /// Esc while recalling: the box gets what it held before.
    fn recall_back(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = self.compose.recall.take() {
            self.message.update(cx, |e, cx| e.set_text(&r.before, cx));
            self.selected_key = None;
            cx.notify();
        }
    }

    /// → at the end of a recalled message: edit that message in place.
    fn recall_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let e = self.message.read(cx).edit();
        if self.compose.recall.is_none() || !right_edits(&e.value, e.start, e.end) {
            return false;
        }
        let Some(r) = self.compose.recall.take() else {
            return false;
        };
        let cur = r.current().clone();
        self.message.update(cx, |e, cx| e.set_text(&r.before, cx));
        self.editing = Some(cur.key);
        self.edit.update(cx, |e, cx| e.set_text(&cur.text, cx));
        window.focus(&self.edit.focus_handle(cx), cx);
        cx.notify();
        true
    }

    fn show_recall(&mut self, cx: &mut Context<Self>) {
        let Some(r) = &self.compose.recall else { return };
        let (cur, said) = (r.current().clone(), r.said());
        self.message.update(cx, |e, cx| e.set_text(&cur.text, cx));
        self.selected_key = Some(cur.key); // highlighted in the list
        self.announcer.say(&said);
        cx.notify();
    }

    fn open_box_menu(
        &mut self,
        which: Which,
        at: Point<Pixels>,
        word: Word,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ed = self.editor(which);
        let mut items = Vec::new();
        if let Some((range, word)) = word
            && let Some(fixes) = ed.read(cx).spelling_fixes(&word)
        {
            for fix in fixes {
                let (ed, range) = (ed.clone(), range.clone());
                items.push(MenuItem::new(fix.clone(), move |w, cx| {
                    ed.update(cx, |e, cx| e.replace(range.clone(), &fix, w, cx));
                }));
            }
            let (learn, skip, w1, w2) = (ed.clone(), ed.clone(), word.clone(), word);
            items.push(MenuItem::new("Learn spelling", move |_, cx| {
                learn.update(cx, |e, cx| e.learn(&w1, cx));
            }));
            items.push(MenuItem::new("Ignore", move |_, cx| {
                skip.update(cx, |e, cx| e.ignore(&w2, cx));
            }));
        }
        let has_sel = !ed.read(cx).selection().is_empty();
        for (label, what, needs_sel) in [
            ("Cut", "cut", true),
            ("Copy", "copy", true),
            ("Paste", "paste", false),
            ("Select all", "all", false),
        ] {
            if needs_sel && !has_sel {
                continue;
            }
            let ed = ed.clone();
            items.push(MenuItem::new(label, move |w, cx| {
                ed.update(cx, |e, cx| e.clip(what, w, cx));
            }));
        }
        self.open_menu("Message box", at, items, window, cx);
    }

    /// Ctrl+K or the Aa bar's Link: the text to show (the selection) and the address.
    fn link_dialog(&mut self, which: Which, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.editor(which).read(cx).edit();
        let sel = &at.value[at.start..at.end];
        let is_url = (sel.trim().starts_with("https://") || sel.trim().starts_with("http://"))
            && !sel.trim().contains(char::is_whitespace);
        let (shown, address) = if is_url { ("", sel.trim()) } else { (sel, "") };
        let this = cx.weak_entity();
        let field = |label: &'static str, hint: &'static str, value: &str, cx: &mut Context<Self>| {
            let this = this.clone();
            let input = cx.new(|cx| {
                TextInput::new(label, hint, cx).on_submit(move |_, window, cx| {
                    let this = this.clone();
                    window.defer(cx, move |w, cx| {
                        this.update(cx, |s, cx| s.add_link(w, cx)).ok();
                    });
                })
            });
            input.update(cx, |t, cx| t.set_text(value, cx));
            input
        };
        let text = field("Text to show", "Text to show", shown, cx);
        let url = field("Address", "https://", address, cx);
        let first = if shown.is_empty() { &text } else { &url }.clone();
        self.compose.link = Some(LinkAsk {
            which,
            at,
            text,
            url,
            refused: false,
        });
        self.open_modal("Add a link", |s, _, cx| s.link_body(cx), window, cx);
        window.focus(&first.focus_handle(cx), cx);
    }

    fn link_body(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(l) = &self.compose.link else {
            return div().into_any_element();
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(l.text.clone())
            .child(l.url.clone())
            .children(l.refused.then(|| {
                div()
                    .id("link-error")
                    .role(Role::Alert)
                    .aria_label("That isn’t a web address")
                    .text_color(rgb(pal().error))
                    .child("That isn’t a web address")
            }))
            .child(super::button("link-add", "Add link").on_click(cx.listener(|s, _, w, cx| s.add_link(w, cx))))
            .into_any_element()
    }

    fn add_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(l) = &mut self.compose.link else { return };
        let Some(md) = compose::md_link(l.text.read(cx).text(), l.url.read(cx).text()) else {
            l.refused = true;
            let url = l.url.focus_handle(cx);
            window.focus(&url, cx);
            return cx.notify();
        };
        let (which, at) = (l.which, l.at.clone());
        self.compose.link = None;
        let ed = self.editor(which);
        let value = format!("{}{md}{}", &at.value[..at.start], &at.value[at.end..]);
        let caret = at.start + md.len();
        self.close_modal(window, cx);
        ed.update(cx, |e, cx| e.apply(Edit::new(&value, caret, caret), window, cx));
        window.focus(&ed.focus_handle(cx), cx);
    }

    /// The emoji picker: into the box, or a reaction to `key`.
    pub(super) fn open_picker(&mut self, react: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let search = cx.new(|cx| {
            let (t1, t2) = (this.clone(), this.clone());
            TextInput::new("Search emoji", "Find an emoji", cx)
                .on_change(move |_, _, cx| {
                    t1.update(cx, |_, cx| cx.notify()).ok();
                })
                .on_submit(move |q, w, cx| {
                    let q = q.to_string();
                    t2.update(cx, |s, cx| {
                        let room = s.room_emoji();
                        if let Some(e) = suggest::emoji_pick(&q, &room) {
                            let e = e.e.clone();
                            s.pick_emoji(&e, w, cx);
                        }
                    })
                    .ok();
                })
        });
        window.focus(&search.focus_handle(cx), cx);
        self.compose.picker = Some(Picker {
            to: react.map_or(PickFor::Insert, PickFor::React),
            search,
        });
        cx.notify();
    }

    fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.compose.picker.take().is_some() {
            window.focus(&self.message.focus_handle(cx), cx);
            cx.notify();
        }
    }

    fn pick_emoji(&mut self, e: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.compose.picker.take() else { return };
        match p.to {
            PickFor::Insert => self.message.update(cx, |ed, cx| ed.insert(e, window, cx)),
            PickFor::React(key) => self.react(&key, e),
        }
        window.focus(&self.message.focus_handle(cx), cx);
        cx.notify();
    }

    /// The room's own emoji as the picker and suggestions list them (first).
    pub(super) fn room_emoji(&self) -> Vec<Emoji> {
        let pairs: Vec<(String, String)> = self
            .chat
            .emoji
            .iter()
            .map(|e| (e.name.clone(), e.pic.clone()))
            .collect();
        emoji::room_emoji(&pairs)
    }

    fn render_emoji_picker(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let p = self.compose.picker.as_ref()?;
        let q = emoji::query_of(p.search.read(cx).text());
        let room = self.room_emoji();
        let found: Vec<Emoji> = emoji::find(&q, &room, emoji::all())
            .into_iter()
            .take(PICKER_MAX)
            .cloned()
            .collect();
        let rich = self.compose.rich.clone();
        let mut grid = div()
            .id("emoji-grid")
            .flex()
            .flex_wrap()
            .max_h(gpui::rems(240. / 16.))
            .overflow_y_scroll();
        for (i, e) in found.iter().enumerate() {
            let face = match &e.pic {
                Some(_) => super::rich::emoji_picture(&rich, &e.e, &self.chat.emoji, 22., cx),
                None => None,
            }
            .unwrap_or_else(|| div().child(e.e.clone()).into_any_element());
            let pick = e.e.clone();
            grid = grid.child(
                focus_ring(div().id(("emoji", i)))
                    .role(Role::Button)
                    .aria_label(SharedString::from(e.name.clone()))
                    .focusable()
                    .w(gpui::rems(32. / 16.))
                    .h(gpui::rems(32. / 16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(gpui::rems(20. / 16.))
                    .rounded(gpui::rems(4. / 16.))
                    .hover(|s| s.bg(rgb(pal().row)))
                    .child(face)
                    .on_click(cx.listener(move |s, _, w, cx| s.pick_emoji(&pick, w, cx))),
            );
        }
        let search = p.search.clone();
        Some(
            div()
                .id("emoji-picker")
                .role(Role::Dialog)
                .aria_label("Emoji")
                .absolute()
                .bottom_full()
                .right_0()
                .w(gpui::rems(340. / 16.))
                .p_2()
                .flex()
                .flex_col()
                .gap_1()
                .rounded(gpui::rems(8. / 16.))
                .bg(rgb(pal().panel))
                .occlude()
                .on_key_down(cx.listener(|s, e: &gpui::KeyDownEvent, w, cx| {
                    if e.keystroke.key == "escape" {
                        s.close_picker(w, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(search)
                .child(if found.is_empty() {
                    div()
                        .text_color(rgb(pal().muted))
                        .child("No emoji found")
                        .into_any_element()
                } else {
                    grid.into_any_element()
                })
                .into_any_element(),
        )
    }

    /// The message box with its Aa and emoji buttons and, while open, the formatting bar over it.
    pub(super) fn render_composer(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut col = div().flex().flex_col().children(self.riff_bar(cx));
        if self.compose.bar {
            let active = self.message.read(cx).active();
            col = col.child(format_bar("format-bar", &self.message, active));
        }
        let p = super::pal();
        let clip = box_btn("file-btn", "Send a file", false)
            .child(crate::widgets::icon("paperclip", 20., rgb(p.muted)))
            .on_click(cx.listener(|_, _, _, cx| Shell::pick_files(cx)));
        let recording = self.riff_recording();
        let mic = box_btn("riff-btn", "Record a riff", recording)
            .child(crate::widgets::icon(
                "mic",
                20.,
                rgb(if recording { p.text } else { p.muted }),
            ))
            .on_click(cx.listener(|s, _, _, cx| s.riff_button(cx)));
        let gif = box_btn("gif-btn", "GIF", false)
            .font_weight(gpui::FontWeight::BOLD)
            .child("GIF")
            .on_click(cx.listener(|s, _, w, cx| s.gif_dialog(w, cx)));
        let aa = box_btn("aa", "Formatting", self.compose.bar)
            .font_weight(gpui::FontWeight::BOLD)
            .child("Aa")
            .on_click(cx.listener(|s, _, w, cx| {
                s.compose.bar = !s.compose.bar;
                w.focus(&s.message.focus_handle(cx), cx);
                cx.notify();
            }));
        let smiley = box_btn("emoji-btn", "Emoji", self.compose.picker.is_some())
            .child(crate::widgets::icon("smile", 20., rgb(p.muted)))
            .on_click(cx.listener(|s, _, w, cx| {
                if s.compose.picker.is_some() {
                    s.close_picker(w, cx);
                } else {
                    s.open_picker(None, w, cx);
                }
            }));
        // today: shown while you have commands of your own to run (an admin, or the room has none)
        let cmds = (self.am_admin() || !self.people.members.iter().any(|p| p.admin)).then(|| {
            box_btn("cmd-btn", "Commands", false)
                .font_weight(gpui::FontWeight::BOLD)
                .child("/")
                .on_click(cx.listener(|s, _, w, cx| {
                    s.message.update(cx, |e, cx| e.set_text("/", cx));
                    w.focus(&s.message.focus_handle(cx), cx);
                    s.suggest(cx);
                    cx.notify();
                }))
        });
        let picker = self.render_emoji_picker(cx);
        let hint =
            (self.chat.channels.get(self.channel)).map_or_else(|| "Message".into(), |c| format!("Message #{}", c.name));
        self.message.update(cx, |e, _| e.set_placeholder(hint));
        let boxed = Self::box_keys(div().flex_1().min_w(gpui::rems(10.)).relative(), cx)
            .child(self.message.clone())
            .children(self.render_pop(cx));
        // today's .composer: one rounded field the width of the column, its buttons inside on the right
        col.child(
            Self::drop_target(div(), cx)
                .relative()
                .w_full()
                .flex()
                .flex_wrap()
                .items_end()
                .gap(gpui::rems(2. / 16.))
                .pr(gpui::rems(6. / 16.))
                .rounded(gpui::rems(8. / 16.))
                .border_2()
                .border_color(if self.message.focus_handle(cx).contains_focused(window, cx) {
                    rgb(p.focus).into()
                } else {
                    gpui::transparent_black()
                })
                .bg(rgb(p.input))
                .child(boxed)
                .child(aa)
                .child(smiley)
                .child(gif)
                .child(clip)
                .child(mic)
                .children(cmds)
                .children(picker),
        )
    }
}

/// A button inside the message box (today's `.composer-btn`): muted until hovered, lit while its panel is open.
fn box_btn(id: &'static str, label: &'static str, on: bool) -> gpui::Stateful<gpui::Div> {
    let p = super::pal();
    focus_ring(div().id(SharedString::from(format!("fmt-{id}"))))
        .role(Role::Button)
        .aria_label(label)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .flex_none()
        .min_w(gpui::rems(32. / 16.))
        .h(gpui::rems(32. / 16.))
        .my(gpui::rems(6. / 16.))
        .px(gpui::rems(6. / 16.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(gpui::rems(6. / 16.))
        .text_color(rgb(if on { p.text } else { p.muted }))
        .when(on, |d| d.bg(rgb(p.row)))
        .hover(move |s| s.bg(rgb(p.row)).text_color(rgb(p.text)))
}

/// The Aa bar's toggles, every mark on the surface: (mark, label, what it shows, shortcut).
const BAR: [(Mark, &str, &str, &str); 13] = [
    (Mark::Bold, "Bold", "B", "B"),
    (Mark::Italic, "Italic", "I", "I"),
    (Mark::Underline, "Underline", "U", "U"),
    (Mark::Strike, "Strikethrough", "S", "Shift+X"),
    (Mark::Code, "Code", "</>", "E"),
    (Mark::Link, "Link", "Link", "K"),
    (Mark::Ul, "Bulleted list", "•", "Shift+8"),
    (Mark::Ol, "Numbered list", "1.", "Shift+7"),
    (Mark::Block, "Code block", "{ }", "Shift+C"),
    (Mark::Quote, "Quote", "❝", "Shift+9"),
    (Mark::Spoiler, "Spoiler", "▒", ""),
    (Mark::H1, "Heading 1", "H1", ""),
    (Mark::H2, "Heading 2", "H2", ""),
];

fn key_hint(k: &str) -> String {
    let m = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" };
    if k.is_empty() {
        String::new()
    } else {
        format!("{m}+{k}")
    }
}

/// Applies `mark` to a box and gives it the keyboard back.
fn format(ed: &Entity<Editor>, mark: Mark, window: &mut Window, cx: &mut App) {
    ed.update(cx, |e, cx| e.format(mark, window, cx));
    window.focus(&ed.focus_handle(cx), cx);
}

/// The Aa bar over a box: every mark a toggle, pressed where the caret is.
pub(super) fn format_bar(id: &'static str, ed: &Entity<Editor>, active: Marks) -> gpui::Stateful<gpui::Div> {
    let mut bar = div()
        .id(id)
        .role(Role::Toolbar)
        .aria_label("Formatting")
        .flex()
        .flex_wrap()
        .gap_1()
        .px_2()
        .bg(rgb(pal().panel));
    for (mark, label, face, k) in BAR {
        let ed = ed.clone();
        bar = bar.child(
            tool(label, label, face, active & mark.bit() != 0)
                .aria_keyshortcuts(key_hint(k))
                .on_click(move |_, w, cx| format(&ed, mark, w, cx)),
        );
    }
    bar
}

/// A small toggle button: one fixed name, its pressed state on the surface.
fn tool(id: &'static str, label: &'static str, face: &'static str, on: bool) -> gpui::Stateful<gpui::Div> {
    focus_ring(div().id(SharedString::from(format!("fmt-{id}"))))
        .role(Role::Button)
        .aria_label(label)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .focusable()
        .tab_stop(true)
        .px_2()
        .py(gpui::rems(2. / 16.))
        .rounded(gpui::rems(4. / 16.))
        .bg(rgb(if on { pal().row } else { pal().panel }))
        .child(face)
}
