//! A room's own magic word, added or edited (today's `#magic-dialog`, admin.ts `editMagic`): the word, a style from
//! live tiles, one to three emoji and a sound.
use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, AppContext as _, Context, Entity, FocusHandle, Focusable as _,
    FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _, Role, StatefulInteractiveElement as _,
    Styled as _, Toggled, Window, div, prelude::FluentBuilder as _, px, rgb, rgba,
};
use pf_proto::{AdminReq, MagicChange, MagicOp, MagicWord};
use pf_relay::rules::text::{MAGIC_SOUNDS, MAGIC_STYLES};
use serde_json::json;

use super::super::effects::RoomFx;
use super::super::{Shell, button, pal, quiet};
use super::{beside, beside_picker, named};
use crate::widgets::a11y::focus_ring;
use crate::widgets::motion::{held_loop, mix};
use crate::widgets::picker::{Choice, Content, Face, Picked, Picker, Section};
use crate::widgets::tokens as t;
use crate::widgets::{TextInput, icon};

const SOUND_ICONS: [&str; 5] = ["volume-x", "audio-lines", "music", "bell-ring", "metronome"];

/// The dialog's state, kept between openings (the tiles' pictures with it).
pub(in crate::views) struct MagicEditor {
    word: Entity<TextInput>,
    sound: Entity<Picker>,
    add: FocusHandle,
    /// The word being edited; `None` adds one.
    was: Option<String>,
    style: usize,
    heard: usize,
    emoji: Vec<String>,
    error: Option<&'static str>,
    taken: Option<String>,
    /// One per style, looping in its tile.
    minis: Vec<RoomFx>,
    /// The style tiles': only the picked one is a Tab stop.
    tiles: Vec<FocusHandle>,
}

impl MagicEditor {
    fn new(cx: &mut Context<Shell>) -> Self {
        let t = cx.weak_entity();
        let to = cx.weak_entity();
        Self {
            word: cx.new(|cx| {
                TextInput::new("Word or phrase", "e.g. purple monkey", cx)
                    .flush()
                    .on_submit(move |_, w, cx| {
                        let t = t.clone();
                        w.defer(cx, move |w, cx| {
                            t.update(cx, |s, cx| s.save_magic(w, cx)).ok();
                        });
                    })
            }),
            sound: cx.new(|cx| {
                Picker::new(
                    move |p, _, cx| {
                        let Picked::Row(key) = p else { return };
                        to.update(cx, |s, cx| {
                            if let Some(e) = &mut s.magic_editor {
                                e.heard = MAGIC_SOUNDS.iter().position(|x| x.0 == key).unwrap_or(0);
                            }
                            cx.notify();
                        })
                        .ok();
                    },
                    cx,
                )
            }),
            add: cx.focus_handle(),
            was: None,
            style: 0,
            heard: 0,
            emoji: Vec::new(),
            error: None,
            taken: None,
            minis: Vec::new(),
            tiles: MAGIC_STYLES.iter().map(|_| cx.focus_handle()).collect(),
        }
    }

    fn sounds(&self) -> Content {
        let (key, name, note) = MAGIC_SOUNDS[self.heard];
        Content {
            face: Face {
                label: format!("Sound: {name}"),
                tip: name.into(),
                lines: (name.into(), note.into()),
                selector: "pick-sound".into(),
                icon: Some(SOUND_ICONS[self.heard]),
                ..Face::default()
            },
            title: "Sound".into(),
            sections: vec![Section {
                rows: MAGIC_SOUNDS
                    .iter()
                    .zip(SOUND_ICONS)
                    .map(|(&(k, name, note), mark)| Choice {
                        key: k.into(),
                        name: name.into(),
                        note: note.into(),
                        icon: Some(mark),
                        label: format!("Sound: {name}"),
                        picked: k == key,
                        ..Choice::default()
                    })
                    .collect(),
                ..Section::default()
            }],
            ..Content::default()
        }
    }
}

/// Today's `.mw-mini-shake`: the Shake tile's picture jiggles (`mw-jiggle`, .45 s, eased between its stops).
fn jiggling(d: gpui::Div) -> AnyElement {
    const LOOP: Duration = Duration::from_millis(450);
    d.with_animation("magic-jiggle", Animation::new(LOOP).repeat(), |d, x| {
        let (x, y) = jiggle(held_loop(x, LOOP));
        d.left(px(x)).top(px(y))
    })
    .into_any_element()
}

/// Where the jiggle has it at `t` of its loop.
fn jiggle(t: f32) -> (f32, f32) {
    const AT: [(f32, f32); 5] = [(0., 0.), (-2., 1.), (2., -1.), (-1., -1.), (0., 0.)];
    let s = t.clamp(0., 1.) * 4.;
    let i = (s as usize).min(3);
    let f = s - i as f32;
    let f = f * f * (3. - 2. * f);
    let ((ax, ay), (bx, by)) = (AT[i], AT[i + 1]);
    (ax + (bx - ax) * f, ay + (by - ay) * f)
}

/// What a custom word says under it (`magicSays`).
pub(super) fn magic_says_custom(c: &MagicWord) -> String {
    let style = MAGIC_STYLES
        .iter()
        .find(|s| s.0 == c.style)
        .map_or(c.style.as_str(), |s| s.1);
    let sound = MAGIC_SOUNDS.iter().find(|s| s.0 == c.sound).map_or("None", |s| s.1);
    format!("{style} · {sound} sound")
}

/// Where an arrow key takes a radio group of `len` from `i`: it goes round.
fn arrowed(i: usize, key: &str, len: usize) -> Option<usize> {
    match key {
        "left" | "up" => Some((i + len - 1) % len),
        "right" | "down" => Some((i + 1) % len),
        _ => None,
    }
}

/// The word as the room keeps it.
fn spelled(typed: &str) -> String {
    typed.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

impl Shell {
    /// + Add magic word, or a custom one's Edit.
    pub(super) fn edit_magic(&mut self, was: Option<&MagicWord>, window: &mut Window, cx: &mut Context<Self>) {
        let mut e = self.magic_editor.take().unwrap_or_else(|| MagicEditor::new(cx));
        let at = |list: &[(&str, &str, &str)], k: &str| list.iter().position(|x| x.0 == k).unwrap_or(0);
        e.was = was.map(|c| c.word.clone());
        e.style = was.map_or(0, |c| at(&MAGIC_STYLES, &c.style));
        e.heard = was.map_or(0, |c| at(&MAGIC_SOUNDS, &c.sound));
        e.emoji = was.map_or_else(Vec::new, |c| c.emoji.clone());
        e.error = None;
        e.minis.iter_mut().for_each(RoomFx::stop);
        let word = was.map_or("", |c| &c.word);
        e.word.update(cx, |t, cx| t.set_text(word, cx));
        let field = e.word.focus_handle(cx);
        self.magic_editor = Some(e);
        let title = if was.is_some() {
            "Edit magic word"
        } else {
            "Add magic word"
        };
        self.open_modal(title, Self::magic_dialog, window, cx);
        window.focus(&field, cx);
    }

    fn magic_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.modal_wide = Some(560.);
        self.modal_typed = true;
        let Some(mut e) = self.magic_editor.take() else {
            return div().into_any_element();
        };
        let sounds = e.sounds();
        e.sound.update(cx, |p, _| p.set(sounds));
        let styles = Self::magic_tiles(&mut e, window, cx);
        let mut chips = div().flex().flex_wrap().items_center().gap_2();
        for (i, emoji) in e.emoji.iter().enumerate() {
            chips = chips.child(
                quiet(("magic-chip", i), "")
                    .aria_label(format!("Remove {emoji}"))
                    .flex()
                    .items_center()
                    .h(t::u(32.))
                    .py_0()
                    .px(t::S_2)
                    // today's `.ui-chip`: a pill, its colour a fifth over the dialog's
                    .rounded_full()
                    .bg(mix(rgb(pal().panel).into(), rgb(pal().text_2).into(), 0.2))
                    .text_size(t::FS_LG)
                    .child(div().mr(t::S_1).child(emoji.clone()))
                    .child(icon("x", 12., rgb(pal().muted)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(e) = &mut s.magic_editor
                            && i < e.emoji.len()
                        {
                            e.emoji.remove(i);
                            e.minis.iter_mut().for_each(RoomFx::stop);
                        }
                        cx.notify();
                    })),
            );
        }
        if e.emoji.len() < 3 {
            chips = chips.child(
                quiet("magic-add-emoji", "")
                    .aria_label("Add emoji")
                    .track_focus(&e.add)
                    .flex()
                    .items_center()
                    .child(icon("smile-plus", 16., rgb(pal().on_accent)).mr(t::u(6.)))
                    .child("Add emoji")
                    .on_click(cx.listener(|s, _, w, cx| s.open_emoji_over(w, cx))),
            );
        }
        let part = |name: &'static str| {
            div()
                .py(t::S_2)
                .flex()
                .flex_col()
                .gap(t::u(6.))
                .child(div().text_size(t::FS_MD).font_weight(FontWeight::SEMIBOLD).child(name))
        };
        let body = div()
            .flex()
            .flex_col()
            .child(beside(
                named("Word or phrase", "2–40 letters, numbers and spaces, any case"),
                div().w(t::u(200.)).child(e.word.clone()),
            ))
            .child(part("Style").child(styles))
            .child(part("Emoji (one to three)").child(chips))
            .child(beside_picker(
                named("Sound", "For those with message sounds on"),
                e.sound.clone(),
            ))
            .children(e.error.map(|m| super::super::join::error_line(m.into())))
            .children(e.taken.clone().map(super::super::join::error_line))
            .child(
                (div().flex().justify_end().gap_2().mt(t::u(20.)))
                    .child(
                        quiet("magic-preview", "Preview")
                            .aria_label("Preview this magic word")
                            .debug_selector(|| "magic-preview".into())
                            .on_click(cx.listener(|s, _, _, cx| s.preview_edited(cx))),
                    )
                    .child(quiet("magic-cancel", "Cancel").on_click(cx.listener(|s, _, w, cx| s.close_modal(w, cx))))
                    .child(
                        button("magic-add", if e.was.is_some() { "Save" } else { "Add" })
                            .aria_label(if e.was.is_some() {
                                "Save magic word"
                            } else {
                                "Add magic word"
                            })
                            .on_click(cx.listener(|s, _, w, cx| s.save_magic(w, cx))),
                    ),
            );
        self.magic_editor = Some(e);
        let popup = self.emoji_popup(Self::magic_emoji_chosen, window, cx);
        body.children(popup).into_any_element()
    }

    /// The eight styles, each playing the chosen emoji (today's radio tiles).
    fn magic_tiles(e: &mut MagicEditor, window: &mut Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let p = pal();
        let emoji = if e.emoji.is_empty() {
            vec!["✨".to_owned()]
        } else {
            e.emoji.clone()
        };
        e.minis.resize_with(MAGIC_STYLES.len(), RoomFx::default);
        let mut grid = div()
            .id("magic-styles")
            .role(Role::RadioGroup)
            .aria_label("Style")
            .flex()
            .flex_wrap()
            .gap_2();
        for (i, (&(id, name, says), mini)) in MAGIC_STYLES.iter().zip(&mut e.minis).enumerate() {
            let on = i == e.style;
            let marker = json!({ "style": id, "emoji": emoji }).to_string();
            let live = (!cx.reduce_motion())
                .then(|| mini.mini(&marker, (112., 56.), window, cx))
                .flatten();
            grid = grid.child(
                // a radio group: one Tab stop, the arrows pick (and go round)
                focus_ring(div().id(("magic-style", i)).rounded(t::R_MD))
                    .debug_selector(move || format!("magic-style-{i}"))
                    .role(Role::RadioButton)
                    .aria_label(format!("{name}: {says}"))
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .track_focus(&e.tiles[i].clone().tab_stop(on))
                    .on_key_down(cx.listener(move |s, k: &gpui::KeyDownEvent, window, cx| {
                        let Some(e) = &mut s.magic_editor else { return };
                        let Some(next) = arrowed(i, &k.keystroke.key, MAGIC_STYLES.len()) else {
                            return;
                        };
                        e.style = next;
                        window.focus(&e.tiles[next], cx);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .cursor_pointer()
                    .w(t::u(122.))
                    // today's 6 px inside a 1 px ring, 2 px when picked
                    .p(t::u(if on { 4. } else { 5. }))
                    .flex()
                    .flex_col()
                    .bg(rgb(p.panel))
                    .map(|d| if on { d.border_2() } else { d.border_1() })
                    .border_color(if on { rgb(p.accent) } else { rgba(p.line_2) })
                    .when(!on, |d| d.hover(|s| s.border_color(rgb(p.text_2))))
                    .child(
                        div()
                            .relative()
                            .h(t::u(56.))
                            .overflow_hidden()
                            .rounded(t::R_SM)
                            .bg(rgb(p.deep))
                            .map(|d| match live {
                                Some(fx) if id == "shake" => jiggling(d.child(fx)),
                                Some(fx) => d.child(fx).into_any_element(),
                                None => d
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(emoji.concat())
                                    .into_any_element(),
                            }),
                    )
                    // today's grid shares a taller card's extra height among its three rows
                    .child(div().flex_1())
                    .child(
                        div()
                            .mt(t::u(6.))
                            .text_size(t::FS_MD)
                            .font_weight(FontWeight::BOLD)
                            .child(name),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .mt(t::u(2.))
                            .text_size(t::FS_XS)
                            .text_color(rgb(p.muted))
                            .child(says),
                    )
                    .child(div().flex_1())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(e) = &mut s.magic_editor {
                            e.style = i;
                        }
                        cx.notify();
                    })),
            );
        }
        grid
    }

    fn magic_emoji_chosen(&mut self, emoji: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(e) = &mut self.magic_editor {
            if !e.emoji.iter().any(|x| x == emoji) && e.emoji.len() < 3 {
                e.emoji.push(emoji.to_owned());
                e.minis.iter_mut().for_each(RoomFx::stop);
            }
            e.error = None;
        }
        self.close_emoji_over(window, cx);
    }

    /// Where the focus goes back to when the emoji dialog closes over this one.
    pub(in crate::views) fn magic_add_focus(&self) -> Option<FocusHandle> {
        self.modal.as_ref()?;
        self.magic_editor.as_ref().map(|e| e.add.clone())
    }

    fn preview_edited(&mut self, cx: &mut Context<Self>) {
        let Some(e) = &mut self.magic_editor else { return };
        if e.emoji.is_empty() {
            e.error = Some("Pick an emoji first.");
            return cx.notify();
        }
        let (style, sound) = (MAGIC_STYLES[e.style].0, MAGIC_SOUNDS[e.heard].0);
        let marker = json!({ "style": style, "emoji": e.emoji, "sound": sound });
        self.preview_magic(&marker, cx);
    }

    fn save_magic(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let custom = self.room.magic.as_ref().map_or(&[][..], |m| m.custom.as_slice());
        let Some(e) = &mut self.magic_editor else { return };
        let word = spelled(e.word.read(cx).text());
        e.error = None;
        e.taken = None;
        // counted here, as the field has no `maxlength`: the room refuses a longer one after the dialog has gone
        if !(2..=40).contains(&word.chars().count()) {
            e.error = Some("A magic word is 2–40 letters, numbers and spaces.");
        } else if e.emoji.is_empty() {
            e.error = Some("Pick an emoji.");
        } else if custom.iter().any(|c| c.word == word && Some(&c.word) != e.was.as_ref()) {
            e.taken = Some(format!("\"{word}\" is already a magic word."));
        }
        if e.error.is_some() || e.taken.is_some() {
            return cx.notify();
        }
        let change = MagicChange {
            op: MagicOp::Save,
            id: None,
            word: Some(word),
            on: None,
            was: e.was.clone(),
            style: Some(MAGIC_STYLES[e.style].0.into()),
            emoji: Some(e.emoji.clone()),
            sound: Some(MAGIC_SOUNDS[e.heard].0.into()),
        };
        self.admin(AdminReq::Magic(change)); // the room says why if it can't
        self.close_modal(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use pf_core::{Command, Phase};
    use pf_proto::{AdminReq, MagicWord, MagicWords};

    use super::super::super::harness::shell;
    use crate::settings_nav::Section;

    #[gpui::test]
    fn a_word_too_long_stays_to_be_shortened(cx: &mut gpui::TestAppContext) {
        let h = shell("magic-long", false, cx);
        h.window
            .update(cx, |s, window, cx| {
                s.edit_magic(None, window, cx);
                let e = s.magic_editor.as_mut().unwrap();
                e.emoji = vec!["🐒".into()];
                e.word.clone().update(cx, |t, cx| t.set_text(&"a".repeat(41), cx));
                s.save_magic(window, cx);
                assert!(s.magic_editor.as_ref().unwrap().error.is_some() && s.modal.is_some());
            })
            .unwrap();
    }

    #[gpui::test]
    fn the_dialog_checks_what_it_saves_and_renames(cx: &mut gpui::TestAppContext) {
        let word = MagicWord {
            word: "purple monkey".into(),
            style: "float".into(),
            emoji: vec!["🐒".into()],
            sound: "pop".into(),
            on: true,
        };
        assert_eq!(super::magic_says_custom(&word), "Float · Pop sound");
        assert_eq!(super::spelled("  Blue   Cow "), "blue cow");
        assert_eq!(super::jiggle(0.25), (-2., 1.));
        assert_eq!(super::jiggle(1.), (0., 0.));
        assert_eq!(super::arrowed(0, "left", 8), Some(7));
        assert_eq!(super::arrowed(7, "down", 8), Some(0));
        assert_eq!(super::arrowed(3, "tab", 8), None);
        let mut h = shell("magic-editor", false, cx);
        let custom = vec![word.clone()];
        h.room.send_modify(move |r| {
            r.phase = Phase::Joined;
            r.magic = Some(MagicWords {
                off: Vec::new(),
                custom,
            });
        });
        cx.run_until_parked();
        h.window
            .update(cx, |s, w, cx| {
                s.entered = true;
                s.open_settings(Section::Magic, cx);
                s.edit_magic(None, w, cx);
                let e = s.magic_editor.as_ref().unwrap();
                e.word.update(cx, |t, cx| t.set_text("x", cx));
                s.save_magic(w, cx);
                assert!(s.magic_editor.as_ref().unwrap().error.is_some() && s.modal.is_some());
                let e = s.magic_editor.as_ref().unwrap();
                e.word.update(cx, |t, cx| t.set_text("Purple  Monkey", cx));
                s.magic_editor.as_mut().unwrap().emoji = vec!["🐵".into()];
                s.save_magic(w, cx);
                assert!(s.magic_editor.as_ref().unwrap().taken.is_some() && s.modal.is_some());
                s.edit_magic(Some(&word), w, cx);
                let e = s.magic_editor.as_ref().unwrap();
                e.word.update(cx, |t, cx| t.set_text("green monkey", cx));
                s.save_magic(w, cx);
                assert!(s.modal.is_none());
            })
            .unwrap();
        let saved: Vec<_> = std::iter::from_fn(|| h.commands.try_recv().ok())
            .filter_map(|c| match c {
                Command::Admin(AdminReq::Magic(m)) => Some((m.was, m.word, m.style)),
                _ => None,
            })
            .collect();
        let s = |v: &str| Some(v.to_owned());
        assert_eq!(saved, [(s("purple monkey"), s("green monkey"), s("float"))]);
    }
}
