//! A strip's plug-in slots, their menu and plug-in list.

use std::rc::Rc;

use super::look;
use super::{DragSlot, Ghost, MixerWindow, Open, SendTo, chip, icon_chip, sends};
use crate::palette::pal;
use crate::widgets::a11y::{disclosure, focus_ring};
use crate::widgets::picker::{Content, Picked, Picker};
use crate::widgets::{Menu, MenuItem};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyView, App, AppContext as _, Context, FocusHandle, Focusable as _, InteractiveElement, IntoElement,
    ParentElement, Role, StatefulInteractiveElement, Styled, WeakEntity, Window, anchored, deferred, div, rgb, rgba,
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

/// A filled slot's menu, the same in the mixer and in a song's Mix view. `replace` opens the plug-in list on it.
pub(crate) fn slot_menu(
    at: SlotAt,
    bypassed: bool,
    send: &SendTo,
    replace: impl Fn(&mut Window, &mut App) + 'static,
) -> Vec<MenuItem> {
    let act = |label: &'static str, cmd: C| {
        let send = send.clone();
        MenuItem::new(label, move |_, cx| send(cmd.clone(), cx))
    };
    let to = |slot| C::MoveInsert {
        from: at,
        to: SlotAt { slot, ..at },
        copy: false,
    };
    let mut items = vec![
        act("Open the plug-in", C::OpenEditor(at)),
        act("Bypass", C::Bypass { at, on: !bypassed }).checked(bypassed),
        MenuItem::new("Replace\u{2026}", replace),
        act("Remove", C::Place { at, uid: None }).danger(),
    ];
    if at.slot > 0 {
        items.push(act("Move up", to(at.slot - 1)));
    }
    if at.slot + 1 < pf_core::SLOTS {
        items.push(act("Move down", to(at.slot + 1)));
    }
    items
}

/// A slot's open menu or plug-in list, and what had the focus before it.
pub(crate) struct Popup {
    pub(crate) of: Open,
    view: AnyView,
    back: Option<FocusHandle>,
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
                .rounded(crate::widgets::tokens::u(5.))
                .border_1()
                .border_dashed()
                .border_color(rgba(pal().line_2))
                .bg(rgb(pal().well))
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
                        .bg(rgb(look::mix(pal().panel, look::LED_RED, 0.2)))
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
                .w(crate::widgets::tokens::u(18.))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(crate::widgets::tokens::u(6.))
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
                .rounded(crate::widgets::tokens::u(5.))
                .bg(rgb(if slot.problem.is_some() {
                    look::mix(pal().panel, look::LED_RED, 0.2)
                } else {
                    pal().raised
                }))
                .text_color(rgb(if slot.bypass { pal().muted_2 } else { pal().text }))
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

    /// The open slot's popup, to draw under its slot.
    pub(super) fn popup_at(&self, at: SlotAt) -> Option<impl IntoElement + use<>> {
        let p = self.popup.as_ref()?;
        matches!(p.of, Open::Actions(o) | Open::Picker(o) if o == at).then(|| {
            // under the slot's row, over whatever is there, and in the window
            match p.of {
                Open::Actions(_) => div()
                    .h_0()
                    .child(deferred(anchored().snap_to_window().child(p.view.clone())))
                    .into_any_element(),
                _ => p.view.clone().into_any_element(),
            }
        })
    }

    /// Makes the popup `open` asks for, and drops one it no longer does (the focus goes back to what opened it).
    pub(super) fn keep_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let want = self.open.filter(|o| !matches!(o, Open::Settings(_)));
        if self.popup.as_ref().map(|p| p.of) != want {
            let old = self.popup.take();
            // a menu's Replace goes straight to the list: the button that opened the menu is still the way back
            let back = match old {
                Some(p) => p.back,
                None => window.focused(cx),
            };
            match want {
                None => {
                    if let Some(f) = back {
                        window.focus(&f, cx);
                    }
                    return;
                }
                Some(of) => {
                    let view = self.make_popup(of, window, cx);
                    self.popup = view.map(|view| Popup { of, view, back });
                }
            }
        }
        // the scan's news reaches an open list
        if let Some(Open::Picker(at)) = want
            && let Some(Ok(p)) = self.popup.as_ref().map(|p| p.view.clone().downcast::<Picker>())
        {
            let content = self.plugin_list(at);
            p.update(cx, |p, _| p.set(content));
        }
    }

    fn make_popup(&mut self, of: Open, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyView> {
        let this = cx.weak_entity();
        // closed by itself (Escape, a click outside, a pick): only if it's still the one that's open
        let shut = move |cx: &mut App| {
            this.update(cx, |m, cx| {
                if m.open == Some(of) {
                    m.open = None;
                    cx.notify();
                }
            })
            .ok();
        };
        match of {
            Open::Settings(_) => None,
            Open::Actions(at) => {
                let n = self.vm.strips.iter().find(|s| s.id == at.strip)?.number;
                let bypassed = self.slot_of(at)?.bypass;
                let this = cx.weak_entity();
                let send: SendTo = Rc::new(move |c, cx| {
                    this.update(cx, |m, _| m.send(c)).ok();
                });
                let this = cx.weak_entity();
                let items = slot_menu(at, bypassed, &send, move |_, cx| {
                    this.update(cx, |m, cx| m.toggle(Open::Picker(at), cx)).ok();
                });
                let label = format!("Input {n} slot {}: actions", at.slot + 1);
                let menu = cx.new(|cx| Menu::new(label, items, move |_, cx| shut(cx), cx));
                menu.update(cx, |m, _| m.light_first());
                window.focus(&menu.focus_handle(cx), cx);
                Some(menu.into())
            }
            Open::Picker(at) => {
                let content = self.plugin_list(at);
                let this = cx.weak_entity();
                let on_pick = move |picked, _: &mut Window, cx: &mut App| match picked {
                    Picked::Row(uid) => {
                        this.update(cx, |m, _| m.send(C::Place { at, uid: Some(uid) })).ok();
                    }
                    Picked::Foot(k) => {
                        this.update(cx, |m, cx| m.plugin_foot(k, cx)).ok();
                    }
                    Picked::Closed => shut(cx),
                    Picked::Chip(_) => {}
                };
                Some(cx.new(|cx| Picker::popup(content, None, on_pick, window, cx)).into())
            }
        }
    }

    fn slot_of(&self, at: SlotAt) -> Option<&SlotVm> {
        let strip = self.vm.strips.iter().find(|s| s.id == at.strip)?;
        strip.slots.iter().find(|s| s.index == at.slot)
    }

    /// What the list's foot offers now: the free effects, and TONE3000 while it isn't installed.
    fn foot(&self) -> Vec<Foot> {
        let mut out = Vec::new();
        if self.scanning {
            return out;
        }
        // empty, or not: the free ones are one click away (Windows: BYOD and ChowTapeModel come from their sites)
        if !super::fx_install::pinned().is_empty() {
            out.push(Foot::Free);
        }
        // the amp comes from the user's own TONE3000 plug-in: without it, the link and a rescan
        let has_t3k = self.vm.plugins.iter().any(|x| {
            format!("{} {}", x.name, x.vendor)
                .to_ascii_uppercase()
                .contains("TONE3000")
        });
        if !has_t3k {
            out.extend([Foot::Tone3000, Foot::Check]);
        }
        out
    }

    fn plugin_list(&self, at: SlotAt) -> Content {
        let n = (self.vm.strips.iter().find(|s| s.id == at.strip)).map_or(0, |s| s.number);
        let foot = self.foot().into_iter().map(|f| match f {
            Foot::Free => self.fx_status.clone().unwrap_or_else(|| "Get free effects".into()),
            Foot::Tone3000 => "Install the TONE3000 plug-in (free)".into(),
            Foot::Check => "Check again".into(),
        });
        // today's empty-rack hint, less the built-in effects (cut: plug-ins cover them)
        let note = "Add effects: any VST3 you've installed";
        super::pick::plugins(
            &self.vm.plugins,
            format!("Input {n} slot {}: pick a plug-in", at.slot + 1),
            Some(note.into()),
            foot.collect(),
        )
    }

    fn plugin_foot(&mut self, k: usize, cx: &mut Context<Self>) {
        match self.foot().get(k) {
            Some(Foot::Free) => self.get_free_effects(cx),
            Some(Foot::Tone3000) => crate::platform::open_url("https://www.tone3000.com/plugin/download", cx),
            Some(Foot::Check) => self.rescan(cx),
            None => {}
        }
    }
}

enum Foot {
    Free,
    Tone3000,
    Check,
}
