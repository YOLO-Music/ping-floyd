//! The message box under the open channel: the markdown editor, its Aa formatting bar and its right-click menu
//! (Cut, Copy, Paste, Select all, and the OS spell checker's fixes). The edit-in-place box is the same editor.
use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement, IntoElement, ParentElement, Pixels,
    Point, Role, StatefulInteractiveElement, Styled, Toggled, WeakEntity, Window, div, px, rgb,
};
use std::time::{Duration, Instant};

use pf_core::chat::compose::Mark;
use pf_core::{Command, Phase};

use super::{PANEL, Shell};
use crate::spell;
use crate::widgets::editor::Word;
use crate::widgets::{Editor, MenuItem};

mod pop;

/// "Typing" goes to the room at most this often (chat-send.ts).
const TYPING_EVERY: Duration = Duration::from_secs(3);

/// The message box's own state on the shell.
#[derive(Default)]
pub(super) struct Composer {
    /// The Aa bar is open.
    bar: bool,
    /// The suggestion list, while open.
    pop: Option<pop::Pop>,
    /// When "typing" last went to the room.
    typing_sent: Option<Instant>,
}

/// Which of the two boxes a callback is for.
#[derive(Clone, Copy)]
enum Which {
    Message,
    Edit,
}

impl Shell {
    fn editor(&self, which: Which) -> Entity<Editor> {
        match which {
            Which::Message => self.message.clone(),
            Which::Edit => self.edit.clone(),
        }
    }

    /// After each change in the message box: the suggestions, and "typing" to the room.
    fn typed(&mut self, cx: &mut Context<Self>) {
        self.suggest(cx);
        let text = self.message.read(cx).text();
        if text.trim().is_empty()
            || text.starts_with('/')
            || self.room.phase != Phase::Joined
            || self.composer.typing_sent.is_some_and(|t| t.elapsed() < TYPING_EVERY)
        {
            return;
        }
        if let Some(channel) = self.chat.channels.get(self.channel).map(|c| c.name.clone()) {
            self.composer.typing_sent = Some(Instant::now());
            self.send_command(Command::Typing { channel });
        }
    }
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

/// The message box and the edit box.
pub(super) fn boxes(this: &WeakEntity<Shell>, cx: &mut Context<Shell>) -> (Entity<Editor>, Entity<Editor>) {
    let message = cx.new(|cx| {
        Editor::new("Message", "Message", cx)
            .on_submit(later(this, |s, _, cx| s.send_typed(cx)))
            .on_change(later(this, |s, _, cx| s.typed(cx)))
            .on_menu(on_menu(this, Which::Message))
    });
    let edit = cx.new(|cx| {
        Editor::new("Edit message", "", cx)
            .on_submit(later(this, |s, _, cx| s.save_edit(cx)))
            .on_menu(on_menu(this, Which::Edit))
    });
    (message, edit)
}

/// The Aa bar's buttons, then the ⋯ menu's rows: (mark, label, what it shows, shortcut).
const BAR: [(Mark, &str, &str, &str); 7] = [
    (Mark::Bold, "Bold", "B", "B"),
    (Mark::Italic, "Italic", "I", "I"),
    (Mark::Underline, "Underline", "U", "U"),
    (Mark::Strike, "Strikethrough", "S", "Shift+X"),
    (Mark::Code, "Code", "</>", "E"),
    (Mark::Link, "Link", "Link", "K"),
    (Mark::Ul, "Bulleted list", "•", "Shift+8"),
];
const MORE: [(Mark, &str, &str); 6] = [
    (Mark::Ol, "Numbered list", "Shift+7"),
    (Mark::Block, "Code block", "Shift+C"),
    (Mark::Quote, "Quote", "Shift+9"),
    (Mark::Spoiler, "Spoiler", ""),
    (Mark::H1, "Heading 1", ""),
    (Mark::H2, "Heading 2", ""),
];

fn key_hint(k: &str) -> String {
    let m = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" };
    if k.is_empty() {
        String::new()
    } else {
        format!("{m}+{k}")
    }
}

impl Shell {
    /// Applies `mark` to the message box and gives it the keyboard back.
    fn format_box(&mut self, mark: Mark, window: &mut Window, cx: &mut Context<Self>) {
        let ed = self.message.clone();
        ed.update(cx, |e, cx| e.format(mark, window, cx));
        window.focus(&ed.focus_handle(cx), cx);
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
            && let Some(fixes) = spell::fixes(&word)
        {
            for fix in fixes {
                let (ed, range) = (ed.clone(), range.clone());
                items.push(MenuItem::new(fix.clone(), move |w, cx| {
                    ed.update(cx, |e, cx| e.replace(range.clone(), &fix, w, cx));
                }));
            }
            items.push(MenuItem::new("Add to dictionary", move |_, _| spell::learn(&word)));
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

    fn more_menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let active = self.message.read(cx).active();
        let items = MORE
            .iter()
            .map(|&(mark, label, k)| {
                let this = this.clone();
                MenuItem::new(label, move |w, cx| {
                    this.update(cx, |s, cx| s.format_box(mark, w, cx)).ok();
                })
                .checked(active & mark.bit() != 0)
                .hint(key_hint(k))
            })
            .collect();
        self.open_menu("More formatting", at, items, window, cx);
    }

    /// The message box with its Aa toggle and, while open, the formatting bar over it.
    pub(super) fn render_composer(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut col = div().flex().flex_col();
        if self.composer.bar {
            let active = self.message.read(cx).active();
            let mut bar = div()
                .id("format-bar")
                .role(Role::Toolbar)
                .aria_label("Formatting")
                .flex()
                .gap_1()
                .px_2()
                .bg(rgb(PANEL));
            for (mark, label, face, k) in BAR {
                let on = active & mark.bit() != 0;
                bar = bar.child(
                    tool(label, face, on)
                        .aria_keyshortcuts(key_hint(k))
                        .on_click(cx.listener(move |s, _, w, cx| s.format_box(mark, w, cx))),
                );
            }
            bar = bar.child(
                tool("More formatting", "⋯", false)
                    .on_click(cx.listener(|s, e: &gpui::ClickEvent, w, cx| s.more_menu(e.position(), w, cx))),
            );
            col = col.child(bar);
        }
        let aa = tool("Formatting", "Aa", self.composer.bar).on_click(cx.listener(|s, _, w, cx| {
            s.composer.bar = !s.composer.bar;
            window_focus(&s.message, w, cx);
            cx.notify();
        }));
        let boxed = Self::pop_keys(div().flex_1().relative(), cx)
            .child(self.message.clone())
            .children(self.render_pop(cx));
        col.child(div().flex().items_end().gap_1().child(boxed).child(aa))
    }
}

fn window_focus(ed: &Entity<Editor>, window: &mut Window, cx: &mut App) {
    window.focus(&ed.focus_handle(cx), cx);
}

/// A small toggle button of the Aa bar.
fn tool(label: &'static str, face: &'static str, on: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(gpui::SharedString::from(format!("fmt-{label}")))
        .role(Role::Button)
        .aria_label(label)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .px_2()
        .py(px(2.))
        .rounded(px(4.))
        .bg(rgb(if on { 0x0045_475a } else { PANEL }))
        .child(face)
}
