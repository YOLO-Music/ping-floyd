//! A strip's plug-in slots, their picker and menu.

use super::look;
use super::{DragSlot, Ghost, MixerWindow, Open, chip, icon_chip, menu_row, sends};
use crate::palette::pal;
use crate::widgets::a11y::{disclosure, focus_ring};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, Context, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled,
    WeakEntity, Window, div, px, rgb,
};
use pf_core::{MixerCommand as C, SlotAt, SlotVm, StripVm};

/// The next (or last) tab stop inside `inside`, wrapping at its ends.
pub(super) fn walk(inside: &gpui::FocusHandle, back: bool, window: &mut Window, cx: &mut gpui::App) {
    if back {
        window.focus_prev(cx);
    } else {
        window.focus_next(cx);
    }
    if !inside.is_focused(window) && inside.contains_focused(window, cx) {
        return;
    }
    window.focus(inside, cx);
    window.focus_next(cx);
    if back {
        // on past the last one, then one back (bounded: nothing here has this many)
        for _ in 0..64 {
            window.focus_next(cx);
            if !inside.contains_focused(window, cx) {
                window.focus_prev(cx);
                break;
            }
        }
    }
}

/// A filled slot's actions, for the keyboard: bypass, open editor, replace, remove, move up and down.
pub(super) fn actions(
    slot: &SlotVm,
    at: SlotAt,
    n: usize,
    this: &WeakEntity<MixerWindow>,
    first: &gpui::FocusHandle,
) -> impl IntoElement + use<> {
    let label = |what: &str| format!("Input {n} slot {}: {what}", at.slot + 1);
    let t = this.clone();
    let mut row = div()
        .id(SharedId::actions(at))
        .role(Role::Menu)
        .aria_label(label("actions"))
        .track_focus(first)
        // the arrows walk a menu's rows, as Tab does, and wrap at its ends
        .on_key_down({
            let menu = first.clone();
            move |e, w, cx| {
                match e.keystroke.key.as_str() {
                    "down" | "right" => walk(&menu, false, w, cx),
                    "up" | "left" => walk(&menu, true, w, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }
        })
        .flex()
        .flex_wrap()
        .gap(gpui::rems(2. / 16.))
        .child(
            chip(
                (SharedId::actions(at), 0),
                label("bypass"),
                if slot.bypass { "Turn on" } else { "Bypass" }.into(),
            )
            .on_click(sends(this, C::Bypass { at, on: !slot.bypass })),
        )
        .child(
            chip((SharedId::actions(at), 1), label("open editor"), "Open".into())
                .on_click(sends(this, C::OpenEditor(at))),
        )
        .child(
            chip((SharedId::actions(at), 2), label("replace"), "Replace".into()).on_click(move |_, _, cx| {
                t.update(cx, |m, cx| m.toggle(Open::Picker(at), cx)).ok();
            }),
        )
        .child(
            chip((SharedId::actions(at), 3), label("remove"), "Remove".into())
                .on_click(sends(this, C::Place { at, uid: None })),
        );
    if at.slot > 0 {
        let to = SlotAt {
            slot: at.slot - 1,
            ..at
        };
        row = row.child(
            icon_chip((SharedId::actions(at), 4), label("move up"), "chevron-up", "").on_click(sends(
                this,
                C::MoveInsert {
                    from: at,
                    to,
                    copy: false,
                },
            )),
        );
    }
    if at.slot + 1 < pf_core::SLOTS {
        let to = SlotAt {
            slot: at.slot + 1,
            ..at
        };
        row = row.child(
            icon_chip((SharedId::actions(at), 5), label("move down"), "chevron-down", "").on_click(sends(
                this,
                C::MoveInsert {
                    from: at,
                    to,
                    copy: false,
                },
            )),
        );
    }
    row
}

/// Element ids for a strip's slots and colours, unique in the window.
pub(super) struct SharedId;

impl SharedId {
    pub(super) fn of(kind: &str, at: SlotAt) -> gpui::ElementId {
        gpui::ElementId::Name(format!("{kind}-{}-{}", at.strip.0, at.slot).into())
    }
    pub(super) fn slot(at: SlotAt) -> gpui::ElementId {
        Self::of("slot", at)
    }
    pub(super) fn bypass(at: SlotAt) -> gpui::ElementId {
        Self::of("bypass", at)
    }
    pub(super) fn editor(at: SlotAt) -> gpui::ElementId {
        Self::of("editor", at)
    }
    pub(super) fn menu(at: SlotAt) -> gpui::ElementId {
        Self::of("menu", at)
    }
    pub(super) fn picker(at: SlotAt) -> gpui::SharedString {
        format!("picker-{}-{}", at.strip.0, at.slot).into()
    }
    pub(super) fn actions(at: SlotAt) -> gpui::SharedString {
        format!("actions-{}-{}", at.strip.0, at.slot).into()
    }
    pub(super) fn color(strip: u32, name: &str) -> gpui::ElementId {
        gpui::ElementId::Name(format!("color-{strip}-{name}").into())
    }
}

impl MixerWindow {
    #[allow(clippy::too_many_lines)] // one slot's row, each state in turn
    pub(super) fn slot_row(
        &self,
        s: &StripVm,
        slot: &SlotVm,
        at: SlotAt,
        this: &WeakEntity<MixerWindow>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let n = s.number;
        let row = div()
            .id(SharedId::slot(at))
            .role(Role::ListItem)
            .aria_label(slot.label.clone())
            .flex()
            .gap(gpui::rems(2. / 16.))
            .h(gpui::rems(20. / 16.))
            .text_size(gpui::rems(11. / 16.))
            .drag_over::<DragSlot>(|st, _, _, _| st.bg(rgb(pal().accent)))
            .on_drop(cx.listener(move |m, d: &DragSlot, w, _| {
                m.send(C::MoveInsert {
                    from: d.0,
                    to: at,
                    copy: w.modifiers().alt,
                });
            }));
        let Some(name) = &slot.name else {
            let t = this.clone();
            let add = div()
                // the filled slot's id: the focus the picker gives back stays on the slot once it's filled
                .id(SharedId::editor(at))
                .role(Role::Button)
                .aria_label(format!("Input {n} slot {}: add a plug-in", at.slot + 1))
                .focusable()
                .tab_stop(true)
                .map(focus_ring)
                .flex_1()
                .rounded(px(5.))
                .border_1()
                .border_color(look::tint(pal().muted, 0.35))
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(pal().muted))
                .child(crate::widgets::icons::icon("plus", 12., rgb(pal().muted)));
            return row.child(disclosure(add, self.open == Some(Open::Picker(at)), move |_, cx| {
                t.update(cx, |m, cx| m.toggle(Open::Picker(at), cx)).ok();
            }));
        };
        if slot.unavailable {
            // a cut built-in (#993): its name, and Remove; its uid stays saved until then
            return row
                .child(
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .px_1()
                        .bg(rgb(0x0045_2a2f))
                        .text_color(rgb(pal().muted))
                        .child(format!("{name} (gone)")),
                )
                .child(
                    chip(
                        SharedId::menu(at),
                        format!("Remove {name} from input {n} slot {}", at.slot + 1),
                        "Remove".into(),
                    )
                    .flex_none()
                    .on_click(sends(this, C::Place { at, uid: None })),
                );
        }
        let ghost: gpui::SharedString = name.clone().into();
        row.child(
            // the status dot (a11y wiring must match `lamp()`): green and glowing when on, grey when bypassed
            div()
                .id(SharedId::bypass(at))
                .role(Role::Switch)
                .aria_label(format!("Input {n} slot {} on", at.slot + 1))
                .aria_toggled(if slot.bypass {
                    accesskit::Toggled::False
                } else {
                    accesskit::Toggled::True
                })
                .focusable()
                .tab_stop(true)
                .map(focus_ring)
                .flex_none()
                .w(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(px(6.))
                        .rounded_full()
                        .bg(rgb(if slot.bypass { pal().muted } else { look::LED_GREEN }))
                        .when(!slot.bypass, |d| d.shadow(vec![look::glow(look::LED_GREEN, 6., 0.8)])),
                )
                .on_click(sends(this, C::Bypass { at, on: !slot.bypass })),
        )
        .child(
            div()
                .id(SharedId::editor(at))
                .role(Role::Button)
                .aria_label(slot.label.clone())
                .aria_keyshortcuts("Enter")
                .focusable()
                .tab_stop(true)
                .map(focus_ring)
                .flex_1()
                .overflow_hidden()
                .px_1()
                .rounded(px(5.))
                .bg(rgb(if slot.problem.is_some() { 0x0045_2a2f } else { pal().row }))
                .text_color(rgb(if slot.bypass { pal().muted } else { pal().text }))
                .child(name.clone())
                .on_drag(DragSlot(at, ghost), |d, _, _, cx| {
                    cx.new(|_| Ghost(d.1.clone(), pal().accent))
                })
                // a click opens its editor; the keyboard opens its menu (the same actions)
                .on_click(sends(this, C::OpenEditor(at)))
                .on_key_down(cx.listener(move |m, e: &gpui::KeyDownEvent, _, cx| {
                    if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                        m.toggle(Open::Actions(at), cx);
                        cx.stop_propagation();
                    }
                })),
        )
        .child(
            icon_chip(
                SharedId::menu(at),
                format!("Input {n} slot {} actions", at.slot + 1),
                "ellipsis",
                "",
            )
            .debug_selector(move || format!("menu-{}-{}", at.strip.0, at.slot))
            .flex_none()
            .on_click(cx.listener(move |m, _, _, cx| m.toggle(Open::Actions(at), cx))),
        )
    }

    /// The scanned plug-ins as chips, by name; any plug-in in any slot.
    pub(super) fn picker(&self, at: SlotAt, n: usize, this: &WeakEntity<MixerWindow>) -> impl IntoElement {
        let mut p = div()
            .id(SharedId::picker(at))
            .role(Role::Dialog)
            .aria_label(format!("Input {n} slot {}: pick a plug-in", at.slot + 1))
            .track_focus(&self.focus.first)
            .flex()
            .flex_col()
            .gap(gpui::rems(2. / 16.))
            .p_1()
            .bg(rgb(pal().bg));
        // today's empty-rack hint, less the built-in effects (cut: plug-ins cover them)
        p = p.child(
            div()
                .text_size(gpui::rems(11. / 16.))
                .text_color(rgb(pal().muted))
                .child(if self.vm.plugins.is_empty() {
                    "Add effects: any VST3 you've installed. None found yet"
                } else {
                    "Add effects: any VST3 you've installed"
                }),
        );
        // empty, or not: the free ones are one click away (Windows: BYOD and ChowTapeModel come from their sites)
        p = p.when(!super::fx_install::pinned().is_empty() && !self.scanning, |p| {
            p.child(
                chip(
                    ("get-free-effects", at.strip.0 * 100 + at.slot as u32),
                    "Get free effects".into(),
                    if self.fx_busy {
                        self.fx_status.clone().unwrap_or_default()
                    } else {
                        self.fx_status.clone().unwrap_or_else(|| "Get free effects".into())
                    },
                )
                .on_click({
                    let t = this.clone();
                    move |_, _, cx| {
                        t.update(cx, super::MixerWindow::get_free_effects).ok();
                    }
                }),
            )
        });
        // the amp comes from the user's own TONE3000 plug-in: without it, the link and a rescan
        let has_t3k = self.vm.plugins.iter().any(|x| {
            format!("{} {}", x.name, x.vendor)
                .to_ascii_uppercase()
                .contains("TONE3000")
        });
        p = p.when(!has_t3k && !self.scanning, |p| {
            p.child(
                chip(
                    ("get-tone3000", at.strip.0 * 100 + at.slot as u32),
                    "Install the TONE3000 plug-in (free)".into(),
                    "Install the TONE3000 plug-in (free)".into(),
                )
                .h_auto() // it wraps on a narrow strip
                .py_1()
                .on_click(|_, _, cx| crate::platform::open_url("https://www.tone3000.com/plugin/download", cx)),
            )
            .child(
                chip(
                    ("check-tone3000", at.strip.0 * 100 + at.slot as u32),
                    "Check again for the plug-in".into(),
                    "Check again".into(),
                )
                .on_click({
                    let t = this.clone();
                    move |_, _, cx| {
                        t.update(cx, super::MixerWindow::rescan).ok();
                    }
                }),
            )
        });
        for (k, plugin) in self.vm.plugins.iter().enumerate() {
            let t = this.clone();
            let uid = plugin.uid.clone();
            p = p.child(
                menu_row(
                    (SharedId::picker(at), k),
                    format!("{} by {}", plugin.name, plugin.vendor),
                    plugin.name.clone(),
                )
                .on_click(move |_, _, cx| {
                    t.update(cx, |m, cx| {
                        m.send(C::Place {
                            at,
                            uid: Some(uid.clone()),
                        });
                        m.open = None;
                        cx.notify();
                    })
                    .ok();
                }),
            );
        }
        p
    }
}
