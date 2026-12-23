//! The message box under the open channel (today's composer.ts and chat-send.ts): the markdown editor with its live
//! look, the Aa formatting bar (also over the edit box), the right-click menu (Cut, Copy, Paste and Select all), the emoji picker, drafts kept per channel, ↑ recall of your earlier messages, and the
//! `@ # : /` suggestions (pop.rs). Message bodies' shared state (rich.rs) lives here too.
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement, IntoElement, ParentElement, Pixels,
    Point, Role, SharedString, StatefulInteractiveElement, Styled, Toggled, WeakEntity, Window, div,
    prelude::FluentBuilder as _, rgb,
};
use pf_core::chat::compose::{self, Edit, Mark, Marks};
use pf_core::chat::drafts::{Drafts, Recall, down_moves, right_edits, slow_down_restores, up_recalls};
use pf_core::chat::emoji::{self, Emoji};
use pf_core::chat::suggest;
use pf_core::{Command, Phase};

use super::people::now_ms;
use super::rich::Rich;
use super::{Shell, pal};
use crate::widgets::button::face_btn;
use crate::widgets::emoji_grid::Face;
use crate::widgets::tokens::{self as t, u};
use crate::widgets::{Editor, MenuItem, TextInput};
use crate::widgets::{EmojiGrid, emoji_grid};

mod pop;

/// "Typing" goes to the room at most this often (chat-send.ts).
const TYPING_EVERY: Duration = Duration::from_secs(3);
/// When "typing" last went to the room, for a message box (a channel's, and the song chat's).
#[derive(Debug, Default)]
pub(in crate::views) struct TypingNote(Option<Instant>);

impl TypingNote {
    /// The note to send `channel` now that its box reads `text`, if one is due: not for an empty box or a command.
    pub(in crate::views) fn typed(&mut self, channel: String, text: &str) -> Option<Command> {
        if text.trim().is_empty() || text.starts_with('/') || self.0.is_some_and(|t| t.elapsed() < TYPING_EVERY) {
            return None;
        }
        self.0 = Some(Instant::now());
        Some(Command::Typing { channel })
    }
}

/// The message box's state on the shell.
pub(super) struct Compose {
    /// The Aa bar is open.
    bar: bool,
    /// The suggestion list, while open.
    pop: Option<pop::Pop>,
    typing_sent: TypingNote,
    /// Every room's drafts, and their file.
    drafts: Drafts,
    file: PathBuf,
    /// ↑ recall, while the box shows one of your messages.
    recall: Option<Recall>,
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
            typing_sent: TypingNote::default(),
            drafts,
            file,
            recall: None,
            link: None,
            last_sent: None,
            rich,
        }
    }
}

impl Compose {
    /// The key of the message ↑ has in the box, lit in the list.
    pub(super) fn recalled(&self) -> Option<String> {
        self.recall.as_ref().map(|r| r.current().key.clone())
    }
}

/// Which of the boxes a callback is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Which {
    Message,
    Edit,
    Dm,
}

/// The direct message box: the message box's editor, sending to the open conversation.
pub(super) fn dm_box(this: &WeakEntity<Shell>, cx: &mut Context<Shell>) -> Entity<Editor> {
    cx.new(|cx| {
        let paste = this.clone();
        Editor::new("Message", "Message", cx)
            .on_paste_files(move |item, window, cx| {
                let (this, item) = (paste.clone(), item.clone());
                window.defer(cx, move |_, cx| {
                    this.update(cx, |s, cx| s.paste_files(&item, cx)).ok();
                });
            })
            .on_submit(later(this, |s, _, cx| s.submit_dm(cx)))
            .on_menu(on_menu(this, Which::Dm))
            .on_link(on_link(this, Which::Dm))
    })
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

fn on_menu(this: &WeakEntity<Shell>, which: Which) -> impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static {
    let this = this.clone();
    move |at, window, cx| {
        let this = this.clone();
        window.defer(cx, move |w, cx| {
            this.update(cx, |s, cx| s.open_box_menu(which, at, w, cx)).ok();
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
            Which::Dm => self.people_ui.dm_box.clone(),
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
        if self.room.phase != Phase::Joined {
            return;
        }
        if let Some(c) = self.open_name().and_then(|n| self.compose.typing_sent.typed(n, &text)) {
            self.send_command(c);
        }
    }

    /// The open channel's draft becomes `text` (blank drops it), kept in the drafts file.
    fn keep_draft(&mut self, text: &str) {
        let (Some(channel), room) = (self.open_name(), self.room_key()) else {
            return;
        };
        self.compose.drafts.set(&room, &channel, text, now_ms());
        self.write_drafts();
    }

    /// A renamed channel's draft follows it (#667).
    pub(super) fn rename_draft(&mut self, from: &str, to: &str) {
        let room = self.room_key();
        self.compose.drafts.rename(&room, from, to);
        self.write_drafts();
    }

    fn write_drafts(&self) {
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

    fn open_box_menu(&mut self, which: Which, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let ed = self.editor(which);
        let mut items = Vec::new();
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
                TextInput::new(label, hint, cx)
                    .compact()
                    .on_submit(move |_, window, cx| {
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

    /// The emoji picker, today's dialog: into the box, or a reaction to `key`.
    pub(super) fn open_picker(&mut self, react: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let search = cx.new(|cx| {
            let (t1, t2, react) = (this.clone(), this.clone(), react.clone());
            TextInput::new("Search emoji", "Search emoji", cx)
                .search()
                .on_change(move |_, _, cx| {
                    t1.update(cx, |_, cx| cx.notify()).ok();
                })
                .on_submit(move |q, w, cx| {
                    let q = q.to_string();
                    t2.update(cx, |s, cx| {
                        let room = s.room_emoji();
                        if let Some(e) = suggest::emoji_pick(&q, &room) {
                            let e = e.e.clone();
                            s.pick_emoji(&e, react.as_deref(), w, cx);
                        }
                    })
                    .ok();
                })
        });
        let field = search.clone();
        self.open_modal(
            "Emoji",
            move |s, w, cx| {
                s.modal_wide = Some(420.);
                s.emoji_body(&field, react.as_deref(), w, cx)
            },
            window,
            cx,
        );
        window.focus(&search.focus_handle(cx), cx);
    }

    /// Into the open conversation's box at the caret, or a reaction to the message keyed `react`.
    pub(super) fn pick_emoji(&mut self, e: &str, react: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.close_modal(window, cx);
        let into = if let Some(key) = react {
            self.react(key, e, cx);
            Which::Message
        } else {
            let into = if self.dm_open().is_some() {
                Which::Dm
            } else {
                Which::Message
            };
            self.editor(into).update(cx, |ed, cx| ed.insert(e, window, cx));
            into
        };
        window.focus(&self.editor(into).focus_handle(cx), cx);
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

    fn emoji_body(
        &self,
        search: &Entity<TextInput>,
        react: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let room = self.room_emoji();
        let (rich, pictures) = (self.compose.rich.clone(), self.chat.emoji.clone());
        let (chosen, react) = (cx.weak_entity(), react.map(str::to_owned));
        let typed = search.read(cx).text().to_owned();
        let grid = EmojiGrid {
            search: &typed,
            room: &room,
            picked: "",
            on_pick: Rc::new(move |e, w, cx| {
                chosen.update(cx, |s, cx| s.pick_emoji(e, react.as_deref(), w, cx)).ok();
            }),
        };
        let face: Face = Rc::new(move |e, cx| {
            e.pic
                .as_ref()
                .and_then(|_| super::rich::emoji_picture(&rich, &e.e, &pictures, 28., cx))
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(search.clone())
            .child(emoji_grid(&grid, face, window, cx))
            .into_any_element()
    }

    /// The message box with its buttons and, while open, the formatting bar over it.
    pub(super) fn render_composer(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut col = div().flex().flex_col().children(self.riff_bar(cx));
        let p = super::pal();
        let recording = self.riff_recording();
        let mic = box_btn("riff-btn", "Record a riff", recording)
            .child(box_icon("mic", if recording { p.red } else { p.muted }))
            .on_click(cx.listener(|s, _, _, cx| s.riff_button(cx)));
        // today: shown while you have commands of your own to run (an admin, or the room has none)
        let cmds = (self.am_admin() || !self.people.members.iter().any(|p| p.admin)).then(|| {
            box_btn("cmd-btn", "Commands", false)
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(rgb(p.muted_2))
                .child("/")
                .on_click(cx.listener(|s, _, w, cx| {
                    s.message.update(cx, |e, cx| e.set_text("/", cx));
                    w.focus(&s.message.focus_handle(cx), cx);
                    s.suggest(cx);
                    cx.notify();
                }))
        });
        let hint =
            (self.chat.channels.get(self.channel)).map_or_else(|| "Message".into(), |c| format!("Message #{}", c.name));
        self.message.update(cx, |e, _| e.set_placeholder(hint));
        let boxed = Self::box_keys(div().flex_1().min_w(gpui::rems(5.)), cx).child(self.message.clone());
        let mut buttons = self.box_buttons(Which::Message, cx);
        if let Some(cmds) = cmds {
            buttons.insert(1, cmds.into_any_element());
        }
        buttons.insert(0, mic.into_any_element()); // before today's four, which keep their places
        col.extend(self.boxed(Which::Message, boxed, buttons, window, cx));
        col
    }

    /// The direct message box: the channel box's buttons that a direct message takes (words, links and pictures; a
    /// riff or a file needs a channel).
    pub(super) fn render_dm_composer(&mut self, name: &str, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let hint = format!("Message @{name}");
        self.people_ui.dm_box.update(cx, |e, _| e.set_placeholder(hint));
        let boxed = div()
            .flex_1()
            .min_w(gpui::rems(10.))
            .child(self.people_ui.dm_box.clone());
        let buttons = self.box_buttons(Which::Dm, cx);
        let mut col = div().flex().flex_col();
        col.extend(self.boxed(Which::Dm, boxed, buttons, window, cx));
        col
    }

    /// Aa, emoji, GIF and the paperclip.
    fn box_buttons(&mut self, which: Which, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let p = super::pal();
        let clip = box_btn("file-btn", "Send a file", false)
            .child(box_icon("paperclip", p.muted))
            .on_click(cx.listener(|s, _, _, cx| s.pick_files(cx)));
        // words, not icons: quieter than the icons until hovered
        let gif = box_btn("gif-btn", "GIF", false)
            .font_weight(gpui::FontWeight::BOLD)
            .text_size(t::FS_SM)
            .text_color(rgb(if p.light() { p.muted } else { p.muted_2 }))
            .child(crate::widgets::lettering::spaced("GIF", 0.5 / 12.))
            .on_click(cx.listener(|s, _, w, cx| s.gif_dialog(false, w, cx)));
        let aa = box_btn("aa", "Formatting", self.compose.bar)
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child(crate::widgets::lettering::spaced("Aa", -0.02))
            .on_click(cx.listener(move |s, _, w, cx| {
                s.compose.bar = !s.compose.bar;
                w.focus(&s.editor(which).focus_handle(cx), cx);
                cx.notify();
            }));
        let smiley = box_btn("emoji-btn", "Emoji", false)
            .child(box_icon("smile", p.muted))
            .on_click(cx.listener(|s, _, w, cx| s.open_picker(None, w, cx)));
        vec![
            aa.into_any_element(),
            smiley.into_any_element(),
            gif.into_any_element(),
            clip.into_any_element(),
        ]
    }

    /// The formatting bar, while open, and under it one rounded field: the box, its buttons inside on the right.
    fn boxed(
        &mut self,
        which: Which,
        boxed: gpui::Div,
        buttons: Vec<gpui::AnyElement>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let p = super::pal();
        let ed = self.editor(which);
        let bar = self.compose.bar.then(|| {
            let active = ed.read(cx).active();
            format_bar(
                "format-bar",
                &ed,
                active,
                ed.read(cx).block_lang(),
                &cx.weak_entity(),
                false,
            )
            .into_any_element()
        });
        let pop = (which == Which::Message).then(|| self.render_pop(cx)).flatten();
        // a quiet edge when the pointer put you there (it nearly always has the focus); the keyboard gets the ring
        let edge = if !ed.focus_handle(cx).contains_focused(window, cx) {
            gpui::transparent_black()
        } else if !self.by_pointer {
            rgb(p.focus).into()
        } else {
            gpui::rgba(p.line_2).into()
        };
        // today's .composer: the width of the column; square on top under the reply or riff bar
        let joined = which == Which::Message && (self.reply.is_some() || self.riff_unsent());
        let field = Self::drop_target(div(), cx)
            .relative()
            .w_full()
            .flex()
            .flex_wrap()
            .items_end()
            .gap(u(2.))
            .pr(u(6.))
            .rounded(t::R_MD)
            .when(joined, |d| d.rounded_t(u(0.)))
            .bg(rgb(p.input))
            .child(boxed)
            .children(buttons)
            // the ring is an overlay: it takes no room
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(t::R_MD)
                    .when(joined, |d| d.rounded_t(u(0.)))
                    .border_1()
                    .border_color(edge),
            )
            .children(pop);
        bar.into_iter().chain([field.into_any_element()]).collect()
    }
}

/// A button inside the message box (today's `.composer-btn`): muted until hovered, lit while its panel is open.
fn box_btn(id: &'static str, label: &'static str, on: bool) -> crate::widgets::motion::Eased {
    // today's `title`s
    let title = if label == "GIF" { "Send a GIF" } else { label };
    face_btn(SharedString::from(format!("fmt-{id}")), label, on)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .tooltip(crate::widgets::tooltip::tip(title))
        .group("box-btn")
        .w_auto()
        .min_w(t::CTL_MD)
        .my(u(6.))
        .px(u(6.))
}

/// A box button's icon: the text colour with the pointer on the button.
fn box_icon(name: &'static str, color: u32) -> gpui::Svg {
    let text = super::pal().text;
    crate::widgets::icon(name, 20., rgb(color)).group_hover("box-btn", move |s| s.text_color(rgb(text)))
}

/// The Aa bar's toggles: (mark, label, icon, shortcut); the rest are in its ⋯.
const BAR: [(Mark, &str, &str, &str); 8] = [
    (Mark::Bold, "Bold", "bold", "B"),
    (Mark::Italic, "Italic", "italic", "I"),
    (Mark::Underline, "Underline", "underline", "U"),
    (Mark::Strike, "Strikethrough", "strikethrough", "Shift+X"),
    (Mark::Code, "Inline code", "code", "E"),
    (Mark::Link, "Link", "link", "K"),
    (Mark::Ul, "Bulleted list", "list", "Shift+8"),
    (Mark::Ol, "Numbered list", "list-ordered", "Shift+7"),
];
const MORE: [(Mark, &str, &str); 6] = [
    (Mark::Block, "Code block", "Shift+C"),
    (Mark::Quote, "Quote", "Shift+9"),
    (Mark::Spoiler, "Spoiler", ""),
    (Mark::H1, "Heading 1", ""),
    (Mark::H2, "Heading 2", ""),
    (Mark::H3, "Heading 3", ""),
];
/// A code block's languages: (fence word, name).
const LANGS: [(&str, &str); 13] = [
    ("", "Plain text"),
    ("js", "JavaScript"),
    ("ts", "TypeScript"),
    ("py", "Python"),
    ("json", "JSON"),
    ("html", "HTML"),
    ("css", "CSS"),
    ("sh", "Shell"),
    ("ps", "PowerShell"),
    ("sql", "SQL"),
    ("lua", "Lua"),
    ("yaml", "YAML"),
    ("diff", "Diff"),
];

/// Opens `items` as a menu where the press was.
fn drop_menu(
    this: &WeakEntity<Shell>,
    label: &'static str,
    at: gpui::Point<gpui::Pixels>,
    items: Vec<MenuItem>,
    w: &mut Window,
    cx: &mut App,
) {
    this.update(cx, |s, cx| s.open_menu(label, at, items, w, cx)).ok();
}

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

/// Today's `.rich-bar`: its own raised strip over the message box, or (`inside`) a quiet one under an edit box.
pub(super) fn format_bar(
    id: &'static str,
    ed: &Entity<Editor>,
    active: Marks,
    lang: Option<String>,
    this: &WeakEntity<Shell>,
    inside: bool,
) -> gpui::Stateful<gpui::Div> {
    let p = pal();
    let mut bar = div()
        .id(id)
        .role(Role::Toolbar)
        .aria_label("Formatting")
        .flex()
        .items_center()
        // one row, as today's: a narrow window scrolls it sideways
        .overflow_x_scroll()
        .gap(u(2.))
        .p(t::S_1)
        .rounded(t::R_MD);
    bar = if inside {
        bar.mt(t::S_1).bg(gpui::rgba(p.wash_1))
    } else {
        bar.mb(t::S_1).bg(rgb(p.raised)).shadow(t::elev_1())
    };
    for (mark, label, icon, k) in BAR {
        let ed = ed.clone();
        bar = bar.child(
            tool(label, label, icon, active & mark.bit() != 0)
                .tooltip(crate::widgets::tooltip::tip(format!("{label} ({})", key_hint(k))))
                .aria_keyshortcuts(key_hint(k))
                .on_click(move |_, w, cx| format(&ed, mark, w, cx)),
        );
    }
    let (menu_ed, shell) = (ed.clone(), this.clone());
    bar = bar.child(
        tool("more", "More formatting", "ellipsis", false)
            .tooltip(crate::widgets::tooltip::tip("More formatting"))
            .on_click(move |e, w, cx| {
                let items = MORE.iter().map(|&(mark, label, k)| {
                    let ed = menu_ed.clone();
                    let mut item = MenuItem::new(label, move |w, cx| format(&ed, mark, w, cx));
                    item.hint = Some(key_hint(k).into()).filter(|h: &SharedString| !h.is_empty());
                    item
                });
                drop_menu(&shell, "More formatting", e.position(), items.collect(), w, cx);
            }),
    );
    // only in a ``` block
    if let Some(lang) = lang {
        let name = LANGS.iter().find(|l| l.0 == lang).map_or(lang.as_str(), |l| l.1);
        let (menu_ed, shell) = (ed.clone(), this.clone());
        bar = bar.child(
            face_btn("fmt-lang", "Code language", false)
                .aria_value(name.to_owned())
                .w_auto()
                .flex_none()
                .h(u(26.))
                .ml_auto()
                .pl(u(10.))
                .pr(u(6.))
                .rounded_full()
                .bg(gpui::rgba(p.wash_1))
                .gap(t::S_1)
                .text_size(t::FS_SM)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(p.text))
                .child(name.to_owned())
                .child(crate::widgets::icon("chevrons-up-down", 14., rgb(p.muted)))
                .on_click(move |e, w, cx| {
                    let items = LANGS.iter().map(|&(word, name)| {
                        let ed = menu_ed.clone();
                        let mut item = MenuItem::new(name, move |w, cx| {
                            ed.update(cx, |ed, cx| ed.set_lang(word, w, cx));
                            w.focus(&ed.focus_handle(cx), cx);
                        });
                        item.checked = Some(word == lang);
                        item
                    });
                    drop_menu(&shell, "Code language", e.position(), items.collect(), w, cx);
                }),
        );
    }
    bar
}

/// A small toggle button: one fixed name, its pressed state on the surface.
fn tool(id: &'static str, label: &'static str, icon: &'static str, on: bool) -> crate::widgets::motion::Eased {
    let p = pal();
    let tint = |alpha: u32| gpui::rgba((p.accent << 8) | alpha);
    face_btn(SharedString::from(format!("fmt-{id}")), label, on)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .w_auto()
        .flex_none()
        .h(u(32.))
        .min_w(u(32.))
        .px(t::S_1)
        .border_1()
        .border_color(if on { tint(0x99) } else { gpui::rgba(0) })
        // inside the button, as today's: the bar's scroll would cut a ring outside it
        .focus_visible(crate::widgets::a11y::inside)
        .when(on, |d| d.bg(tint(0x38)))
        .text_color(rgb(if on { p.text } else { p.text_2 }))
        .group("fmt-tool")
        .child(
            crate::widgets::icon(icon, 18., rgb(if on { p.text } else { p.text_2 }))
                .group_hover("fmt-tool", move |s| s.text_color(rgb(p.text))),
        )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod picker_tests {
    use super::*;

    fn press(v: &mut gpui::VisualTestContext, key: &'static str) {
        v.simulate_keystrokes(key);
        // a button presses on the key's release
        v.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap(),
        });
        v.run_until_parked();
    }

    /// The list draws only the rows that show: arrows from a tabbed-to cell reach the rest, Enter picks, Escape closes.
    #[gpui::test]
    fn arrows_reach_past_what_shows_and_enter_picks(cx: &mut gpui::TestAppContext) {
        let h = super::super::harness::shell("picker", false, cx);
        cx.update(crate::widgets::bind_text_field_keys);
        cx.update(super::super::bind_keys);
        cx.run_until_parked();
        h.window.update(cx, |s, w, cx| s.open_picker(None, w, cx)).unwrap();
        let mut v = gpui::VisualTestContext::from_window(h.window.into(), cx);
        v.run_until_parked();
        // the search box, then the first emoji
        press(&mut v, "tab");
        for _ in 0..15 {
            press(&mut v, "down");
        }
        press(&mut v, "right");
        press(&mut v, "enter");
        // as many to a row as the grid fits beside this platform's scrollbar
        let cells = ((372. - cx.update(|cx| crate::widgets::gutter(cx))) / 40.) as usize;
        let want = pf_core::chat::emoji::all()
            .iter()
            .filter(|e| e.group == "Smileys & Emotion")
            .nth(15 * cells + 1)
            .unwrap();
        let got = h
            .window
            .update(cx, |s, _, cx| s.editor(Which::Message).read(cx).text().to_owned())
            .unwrap();
        assert_eq!(got, want.e, "far past the first screen");
        h.window.update(cx, |s, w, cx| s.open_picker(None, w, cx)).unwrap();
        v.run_until_parked();
        v.simulate_keystrokes("tab down escape");
        v.run_until_parked();
        h.window.update(cx, |s, _, _| assert!(s.modal.is_none())).unwrap();
    }

    /// The list draws only what shows, so a focused cell scrolled away is gone, and its keys with it.
    #[gpui::test]
    fn escape_still_closes_after_the_focused_cell_scrolls_away(cx: &mut gpui::TestAppContext) {
        let h = super::super::harness::shell("picker-scroll", false, cx);
        cx.update(crate::widgets::bind_text_field_keys);
        cx.update(super::super::bind_keys);
        cx.run_until_parked();
        let mut v = gpui::VisualTestContext::from_window(h.window.into(), cx);
        // a cell Tab reached, and one the arrows did
        for keys in [&["tab"][..], &["tab", "down"]] {
            h.window.update(&mut v, |s, w, cx| s.open_picker(None, w, cx)).unwrap();
            v.run_until_parked();
            for key in keys {
                press(&mut v, key);
            }
            let size = h.window.update(&mut v, |_, w, _| w.viewport_size()).unwrap();
            for _ in 0..3 {
                v.simulate_event(gpui::ScrollEvent {
                    position: gpui::point(size.width / 2., size.height / 2.),
                    delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-2000.))),
                    ..Default::default()
                });
                v.run_until_parked();
            }
            press(&mut v, "escape");
            let open = h.window.update(&mut v, |s, _, _| s.modal.is_some()).unwrap();
            assert!(!open, "after {keys:?}");
        }
    }
}
