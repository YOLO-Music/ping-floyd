//! The Scenes panel under the header (save the mix, load, rename in place, delete; the strip presets kept the same way) and
//! the strip presets in a strip's settings.

use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div, prelude::FluentBuilder as _, rgb,
};
use pf_core::{MixerCommand as C, RacksVm, SavedVm, SceneCommand as S, StripVm};

use super::{GREEN, MixerWindow, chip, lamp, sends, x_chip};
use crate::palette::pal;
use crate::widgets::TextInput;
use crate::widgets::rename::Rename;

/// The open Scenes panel: its name field, and the row being renamed.
pub(crate) struct Scenes {
    pub(super) field: Entity<TextInput>,
    /// The scene (`false`) or strip preset (`true`) being renamed in its row.
    renaming: Option<(bool, String, Rename)>,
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
                        this.update(cx, MixerWindow::save_scene).ok();
                    });
                })
            });
            self.scenes = Some(Scenes { field, renaming: None });
            self.send(C::Scene(S::Open));
        }
        cx.notify();
    }

    fn save_scene(&mut self, cx: &mut Context<Self>) {
        let Some(sc) = self.scenes.as_mut() else { return };
        let name = sc.field.read(cx).text().to_owned();
        sc.field.update(cx, |f, cx| f.set_text("", cx));
        self.send(C::Scene(S::Save { name, at: now() }));
        cx.notify();
    }

    fn start_rename(&mut self, preset: bool, saved: &SavedVm, window: &mut Window, cx: &mut Context<Self>) {
        let label = if preset { "Strip preset name" } else { "Scene name" };
        window.focus(&self.root, cx); // what opened it is gone until the field is
        let field = Rename::new(label, &saved.name, window, cx, Self::end_rename);
        if let Some(sc) = self.scenes.as_mut() {
            sc.renaming = Some((preset, saved.id.clone(), field));
        }
        self.new_field = true;
        cx.notify();
    }

    fn end_rename(&mut self, keep: bool, _: &mut Window, cx: &mut Context<Self>) {
        let Some((preset, id, field)) = self.scenes.as_mut().and_then(|sc| sc.renaming.take()) else {
            return;
        };
        if keep && let Some(name) = field.value(cx) {
            self.send(C::Scene(if preset {
                S::RenamePreset { id, name }
            } else {
                S::Rename { id, name }
            }));
        }
        cx.notify();
    }

    /// A load that would lose an unsaved mix asks first.
    fn load_scene(&mut self, s: &SavedVm, window: &mut Window, cx: &mut Context<Self>) {
        let load = C::Scene(S::Load(s.id.clone()));
        if !self.vm.ask_before_load {
            return self.send(load);
        }
        let text = format!(
            "Load {}? This mix isn't a saved scene, and its plug-in tweaks go.",
            s.name
        );
        self.ask(text, "Load it", move |m, _| m.send(load), window, cx);
    }

    /// One saved scene or preset: its chip, then rename and delete.
    fn saved_row(sc: &Scenes, preset: bool, k: usize, s: &SavedVm, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let kind = if preset { "strip preset" } else { "scene" };
        let (a, b) = (s.clone(), s.clone());
        let mut row = div().flex().gap(gpui::rems(1. / 16.));
        let renaming = (sc.renaming.as_ref()).filter(|(p, id, _)| *p == preset && *id == s.id);
        if let Some((_, _, field)) = renaming {
            row = row.child(div().w(gpui::rems(160. / 16.)).child(field.element()));
        } else if preset {
            let text = if s.low_latency {
                format!("{} · Low latency", s.name)
            } else {
                s.name.clone()
            };
            row = row.child(div().px_2().flex().items_center().bg(rgb(pal().panel)).child(text));
        } else {
            row = row.child(
                chip(("scene", k), format!("Load scene {}", s.name), s.name.clone())
                    .on_click(cx.listener(move |m, _, w, cx| m.load_scene(&a, w, cx))),
            );
        }
        let gone = if preset {
            S::DeletePreset(s.id.clone())
        } else {
            S::Delete(s.id.clone())
        };
        let name = s.name.clone();
        row.child(
            chip(
                ((if preset { "rename-preset" } else { "rename-scene" }), k),
                format!("Rename {kind} {}", s.name),
                "Rename".into(),
            )
            .on_click(cx.listener(move |m, _, window, cx| m.start_rename(preset, &b, window, cx))),
        )
        .child(
            x_chip(
                ((if preset { "delete-preset" } else { "delete-scene" }), k),
                format!("Delete {kind} {}", s.name),
            )
            .on_click(cx.listener(move |m, _, w, cx| {
                // neither can be made again
                let (text, gone) = (format!("Delete the {kind} {name}?"), C::Scene(gone.clone()));
                m.ask(text, "Delete", move |m, _| m.send(gone), w, cx);
            })),
        )
    }

    /// The Scenes panel: the saved scenes (a click loads one), the name field with Save, the strip
    /// presets to rename or delete, and the last word.
    pub(crate) fn render_scenes(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let sc = self.scenes.as_ref()?;
        let vm = &self.vm;
        let mut scenes = div().flex().flex_wrap().gap_1().items_center().child(small("Scenes"));
        if vm.scenes.is_empty() {
            scenes = scenes.child(small("None saved yet: name this mix and Save"));
        }
        for (k, s) in vm.scenes.iter().enumerate() {
            scenes = scenes.child(Self::saved_row(sc, false, k, s, cx));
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
        panel = panel.children(vm.account_racks.as_ref().map(|r| Self::account_racks(r, cx)));
        panel = panel.child(
            div()
                .flex()
                .gap_1()
                .items_center()
                .child(div().w(gpui::rems(220. / 16.)).child(sc.field.clone()))
                .child(
                    chip("save-scene", "Save this mix as a scene".into(), "Save".into())
                        .on_click(cx.listener(|m, _, _, cx| m.save_scene(cx))),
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
                presets = presets.child(Self::saved_row(sc, true, k, p, cx));
            }
            panel = panel.child(presets);
        }
        if let Some(status) = &vm.scene_status {
            panel = panel.child(small(status.clone()));
        }
        Some(panel)
    }

    /// The account's effect racks: keep these there, or (after a question) start from what it holds.
    fn account_racks(saved: &RacksVm, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let row = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .items_center()
            .child(small("Racks on your account"));
        let this = cx.weak_entity();
        let from = saved.from.clone().unwrap_or_default();
        let (load_from, save_from) = (from.clone(), from);
        let row = row.children(saved.from.as_ref().map(|from| {
            let text = format!("Start from my {from}'s racks");
            chip("load-racks", text.clone(), text)
                .on_click(cx.listener(move |m, _, w, cx| m.ask_racks(S::LoadRacks, &load_from, w, cx)))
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
                .on_click(cx.listener(move |m, _, w, cx| m.ask_racks(S::SaveRacks, &save_from, w, cx)))
        } else {
            chip("save-racks", "Save my racks".into(), "Save my racks".into())
                .on_click(sends(&this, C::Scene(S::SaveRacks)))
        })
    }

    /// Either way loses racks: asks first.
    fn ask_racks(&mut self, what: S, from: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (text, yes) = if what == S::LoadRacks {
            let text = format!("Replace this mix with the racks from your {from}? Its plug-in settings go.");
            (text, "Load them")
        } else {
            (
                format!("Replace the racks saved from your {from} with this mix's?"),
                "Replace them",
            )
        };
        self.ask(text, yes, move |m, _| m.send(C::Scene(what)), window, cx);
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
