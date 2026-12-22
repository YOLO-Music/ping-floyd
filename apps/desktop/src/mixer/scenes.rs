//! The Scenes panel under the header (save the mix, load, rename, delete; the strip presets kept the same way) and
//! the strip presets in a strip's settings.

use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div, prelude::FluentBuilder as _, rgb,
};
use pf_core::{MixerCommand as C, RacksVm, SavedVm, SceneCommand as S, StripVm};

use super::{GREEN, MixerWindow, chip, lamp, picked_chip, sends, x_chip};
use crate::palette::pal;
use crate::widgets::TextInput;

/// The open Scenes panel: its name field, and what the field is for.
pub(crate) struct Scenes {
    pub(super) field: Entity<TextInput>,
    /// Renaming a scene (`false`) or a strip preset (`true`) with this id, instead of saving a new scene.
    renaming: Option<(bool, String)>,
    /// A scene waiting for "Load it" (this mix isn't saved).
    confirm: Option<SavedVm>,
    /// Loading the account's racks, or replacing them, waiting for its answer.
    confirm_racks: Option<S>,
}

/// Now, in ms since 1970, as today's `Date.now()`.
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn small(text: impl Into<gpui::SharedString>) -> gpui::Div {
    div()
        .text_size(gpui::rems(11. / 16.))
        .text_color(rgb(pal().muted))
        .child(text.into())
}

impl MixerWindow {
    pub(crate) fn toggle_scenes(&mut self, cx: &mut Context<Self>) {
        if self.scenes.take().is_none() {
            let this = cx.weak_entity();
            let field = cx.new(|cx| {
                TextInput::new("Scene name", "Name it, or leave it Scene N", cx).on_submit(move |_, _, cx| {
                    // after the field is done with Enter: saving reads it
                    let this = this.clone();
                    cx.defer(move |cx| {
                        this.update(cx, MixerWindow::save_or_rename).ok();
                    });
                })
            });
            self.scenes = Some(Scenes {
                field,
                renaming: None,
                confirm: None,
                confirm_racks: None,
            });
            self.send(C::Scene(S::Open));
        }
        cx.notify();
    }

    fn save_or_rename(&mut self, cx: &mut Context<Self>) {
        let Some(sc) = self.scenes.as_mut() else { return };
        let name = sc.field.read(cx).text().to_owned();
        let cmd = match sc.renaming.take() {
            Some((false, id)) => S::Rename { id, name },
            Some((true, id)) => S::RenamePreset { id, name },
            None => S::Save { name, at: now() },
        };
        sc.field.update(cx, |f, cx| f.set_text("", cx));
        self.send(C::Scene(cmd));
        cx.notify();
    }

    fn rename_in_field(&mut self, preset: bool, saved: &SavedVm, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sc) = self.scenes.as_mut() else { return };
        sc.renaming = Some((preset, saved.id.clone()));
        sc.field.update(cx, |f, cx| f.set_text(&saved.name, cx));
        window.focus(&sc.field.focus_handle(cx), cx);
        cx.notify();
    }

    /// A load that would lose an unsaved mix asks first.
    fn load_scene(&mut self, s: &SavedVm, cx: &mut Context<Self>) {
        let Some(sc) = self.scenes.as_mut() else { return };
        if self.vm.ask_before_load && sc.confirm.as_ref() != Some(s) {
            sc.confirm = Some(s.clone());
        } else {
            sc.confirm = None;
            self.send(C::Scene(S::Load(s.id.clone())));
        }
        cx.notify();
    }

    /// One saved scene or preset: its chip, then rename and delete.
    fn saved_row(preset: bool, k: usize, s: &SavedVm, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let kind = if preset { "strip preset" } else { "scene" };
        let (a, b) = (s.clone(), s.clone());
        let mut row = div().flex().gap(gpui::rems(1. / 16.));
        if preset {
            let text = if s.low_latency {
                format!("{} · Low latency", s.name)
            } else {
                s.name.clone()
            };
            row = row.child(div().px_2().flex().items_center().bg(rgb(pal().panel)).child(text));
        } else {
            row = row.child(
                chip(("scene", k), format!("Load scene {}", s.name), s.name.clone())
                    .on_click(cx.listener(move |m, _, _, cx| m.load_scene(&a, cx))),
            );
        }
        let gone = if preset {
            S::DeletePreset(s.id.clone())
        } else {
            S::Delete(s.id.clone())
        };
        let this = cx.weak_entity();
        row.child(
            chip(
                ((if preset { "rename-preset" } else { "rename-scene" }), k),
                format!("Rename {kind} {}", s.name),
                "Rename".into(),
            )
            .on_click(cx.listener(move |m, _, window, cx| m.rename_in_field(preset, &b, window, cx))),
        )
        .child(
            x_chip(
                ((if preset { "delete-preset" } else { "delete-scene" }), k),
                format!("Delete {kind} {}", s.name),
            )
            .on_click(sends(&this, C::Scene(gone))),
        )
    }

    /// The Scenes panel: the saved scenes (a click loads one), the name field with Save (or Rename), the strip
    /// presets to rename or delete, and the last word.
    pub(crate) fn render_scenes(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let sc = self.scenes.as_ref()?;
        let vm = &self.vm;
        let mut scenes = div().flex().flex_wrap().gap_1().items_center().child(small("Scenes"));
        if vm.scenes.is_empty() {
            scenes = scenes.child(small("None saved yet: name this mix and Save"));
        }
        for (k, s) in vm.scenes.iter().enumerate() {
            scenes = scenes.child(Self::saved_row(false, k, s, cx));
        }
        let mut panel = div()
            .id("scenes-panel")
            .role(Role::Group)
            .aria_label("Scenes")
            .flex()
            .flex_col()
            .gap_1()
            .mx_2()
            .p_2()
            .bg(rgb(pal().panel))
            .child(scenes);
        if let Some(s) = &sc.confirm {
            let again = s.clone();
            panel = panel.child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .child(format!(
                        "Load {}? This mix isn't a saved scene, and its plug-in tweaks go.",
                        s.name
                    ))
                    .child(
                        picked_chip("confirm-load", format!("Load scene {}", s.name), "Load it".into(), true)
                            .on_click(cx.listener(move |m, _, _, cx| m.load_scene(&again, cx))),
                    )
                    .child(
                        chip("cancel-load", "Keep this mix".into(), "Keep this mix".into()).on_click(cx.listener(
                            |m, _, _, cx| {
                                if let Some(sc) = m.scenes.as_mut() {
                                    sc.confirm = None;
                                }
                                cx.notify();
                            },
                        )),
                    ),
            );
        }
        panel = panel.children(vm.account_racks.as_ref().map(|r| Self::account_racks(sc, r, cx)));
        let (label, text) = match &sc.renaming {
            Some(_) => ("Rename to the name in the field", "Rename"),
            None => ("Save this mix as a scene", "Save"),
        };
        panel = panel.child(
            div()
                .flex()
                .gap_1()
                .items_center()
                .child(div().w(gpui::rems(220. / 16.)).child(sc.field.clone()))
                .child(
                    chip("save-scene", label.into(), text.into())
                        .on_click(cx.listener(|m, _, _, cx| m.save_or_rename(cx))),
                ),
        );
        if !vm.presets.is_empty() {
            let mut presets = div()
                .flex()
                .flex_wrap()
                .gap_1()
                .items_center()
                .child(small("Strip presets"));
            for (k, p) in vm.presets.iter().enumerate() {
                presets = presets.child(Self::saved_row(true, k, p, cx));
            }
            panel = panel.child(presets);
        }
        if let Some(status) = &vm.scene_status {
            panel = panel.child(small(status.clone()));
        }
        Some(panel)
    }

    /// The account's effect racks: keep these there, or (after a question) start from what it holds.
    fn account_racks(sc: &Scenes, saved: &RacksVm, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let row = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .items_center()
            .child(small("Racks on your account"));
        if let (Some(ask), Some(from)) = (&sc.confirm_racks, &saved.from) {
            let (question, yes, no) = if *ask == S::LoadRacks {
                (
                    format!("Replace this mix with the racks from your {from}? Its plug-in settings go."),
                    "Load them",
                    "Keep this mix",
                )
            } else {
                (
                    format!("Replace the racks saved from your {from} with this mix's?"),
                    "Replace them",
                    "Keep them",
                )
            };
            let ask = ask.clone();
            return row
                .child(question)
                .child(
                    picked_chip("confirm-racks", yes.into(), yes.into(), true).on_click(cx.listener(
                        move |m, _, _, cx| {
                            m.ask_racks(None, cx);
                            m.send(C::Scene(ask.clone()));
                        },
                    )),
                )
                .child(
                    chip("cancel-racks", no.into(), no.into())
                        .on_click(cx.listener(|m, _, _, cx| m.ask_racks(None, cx))),
                );
        }
        let this = cx.weak_entity();
        let row = row.children(saved.from.as_ref().map(|from| {
            let text = format!("Start from my {from}'s racks");
            chip("load-racks", text.clone(), text)
                .on_click(cx.listener(|m, _, _, cx| m.ask_racks(Some(S::LoadRacks), cx)))
        }));
        // the first save has nothing to replace, so it asks nothing
        row.child(if saved.checking {
            chip(
                "save-racks",
                "Checking your account…".into(),
                "Checking your account…".into(),
            )
        } else if saved.from.is_some() {
            chip("save-racks", "Save these instead".into(), "Save these instead".into())
                .on_click(cx.listener(|m, _, _, cx| m.ask_racks(Some(S::SaveRacks), cx)))
        } else {
            chip("save-racks", "Save my racks".into(), "Save my racks".into())
                .on_click(sends(&this, C::Scene(S::SaveRacks)))
        })
    }

    fn ask_racks(&mut self, ask: Option<S>, cx: &mut Context<Self>) {
        if let Some(sc) = self.scenes.as_mut() {
            sc.confirm_racks = ask;
        }
        cx.notify();
    }

    /// A strip's presets in its settings: those that fit it (a click loads one onto it), and Save with or
    /// without its looks (fader, pan, name, colour).
    pub(crate) fn strip_presets(&self, s: &StripVm, this: &WeakEntity<MixerWindow>) -> impl IntoElement + use<> {
        let (id, n) = (s.id, s.number);
        let mut list = div().flex().flex_wrap().gap(gpui::rems(2. / 16.));
        for (k, p) in s.presets.iter().enumerate() {
            list = list.child(
                chip(
                    gpui::ElementId::Name(format!("preset-{}-{k}", id.0).into()),
                    format!("Load strip preset {} onto input {n}", p.name),
                    p.name.clone(),
                )
                .on_click(sends(
                    this,
                    C::Scene(S::LoadPreset {
                        strip: id,
                        id: p.id.clone(),
                    }),
                )),
            );
        }
        let looks = self.looks;
        let (name, w) = (s.name.clone(), this.clone());
        div()
            .flex()
            .flex_col()
            .gap(gpui::rems(2. / 16.))
            .child(small("Presets"))
            .when(s.presets.is_empty(), |d| {
                d.child(small(if s.other_presets > 0 {
                    "None for this kind of strip"
                } else {
                    "None saved yet"
                }))
            })
            .child(list)
            .child(
                div()
                    .flex()
                    .gap(gpui::rems(2. / 16.))
                    .child(
                        chip(
                            ("save-preset", id.0),
                            format!("Save input {n} as a strip preset"),
                            "Save".into(),
                        )
                        .on_click(move |_, _, cx: &mut App| {
                            w.update(cx, |m, _| {
                                m.send(C::Scene(S::SavePreset {
                                    strip: id,
                                    name: name.clone(),
                                    looks,
                                    at: now(),
                                }));
                            })
                            .ok();
                        }),
                    )
                    .child({
                        let w = this.clone();
                        lamp(
                            ("preset-looks", id.0),
                            "Save its fader, pan, name and colour too".into(),
                            "With looks",
                            looks,
                            GREEN,
                        )
                        .on_click(move |_, _, cx: &mut App| {
                            w.update(cx, |m, cx| {
                                m.looks = !m.looks;
                                cx.notify();
                            })
                            .ok();
                        })
                    }),
            )
    }
}
