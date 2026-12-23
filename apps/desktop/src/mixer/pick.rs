//! What [`crate::widgets::picker`] shows for the mixer: a strip's and the output's devices (#1450), a slot's plug-ins.
use std::collections::BTreeMap;

use gpui::{App, AppContext as _, Entity};
use pf_core::{DeviceChoiceVm, MixerCommand as C, MixerVm, Plugin, StripVm, device_groups};

use crate::widgets::picker::{Chip, Choice, Content, Face, Picked, Picker, Section};

use super::SendTo;

/// A driver's id starts with this: the engine opens it, and it has the lowest delay.
const ASIO: &str = "asio:";

fn sections(list: &[DeviceChoiceVm], inputs: bool, row: impl Fn(pf_core::DeviceRow) -> Choice) -> Vec<Section> {
    (device_groups(list, inputs).into_iter())
        .map(|g| Section {
            heading: g.heading,
            folded: g.virtual_,
            rows: g.rows.into_iter().map(&row).collect(),
        })
        .collect()
}

/// The strip's button and its devices. `None` for an app's sound, which has no device.
#[allow(clippy::too_many_lines)] // one button and its list, top to bottom
pub(super) fn input(vm: &MixerVm, s: &StripVm) -> Option<Content> {
    s.record_dry?;
    let n = s.number;
    // the strip's own device is the picked one here (a cable has no `source_id`: it's known by its name)
    // (a strip with none of its own, "Default mic", runs on the device the mixer does)
    let named = vm.devices.iter().any(|d| s.source_id.as_deref() == Some(d.id.as_str()));
    let mine = |d: &DeviceChoiceVm| {
        s.source_id.as_deref() == Some(d.id.as_str())
            || (s.cable && s.source == d.name)
            || (!named && !s.cable && !s.unplugged && !s.pick_mic && d.picked)
    };
    let list: Vec<_> = (vm.devices.iter())
        .map(|d| DeviceChoiceVm {
            picked: mine(d),
            ..d.clone()
        })
        .collect();
    let chips: Vec<_> = (s.channels.iter())
        .map(|c| Chip {
            label: format!("Input {n}: {}", c.text),
            text: c.text.clone(),
            on: c.picked,
        })
        .collect();
    let mut sections = sections(&list, true, |r| {
        // which strips are on it already
        let used = (vm.strips.iter())
            .filter(|o| o.id != s.id && o.source_id.as_deref() == Some(r.id.as_str()))
            .map(|o| format!(" · Input {}", o.number))
            .collect::<Vec<_>>()
            .concat();
        Choice {
            label: format!("Input {n}: use {}", r.full),
            note: format!("{}{used}", r.note).trim_start_matches(" · ").to_owned(),
            chips: if r.picked { chips.clone() } else { Vec::new() },
            key: r.id,
            name: r.name,
            picked: r.picked,
            disabled: None,
            icon: Some("mic"),
            tint: None,
        }
    });
    if s.unplugged {
        let row = Choice {
            name: s.source.clone(),
            label: format!("{}, unplugged", s.source),
            picked: true,
            disabled: Some("Unplugged".into()),
            ..Choice::default()
        };
        sections.insert(
            0,
            Section {
                rows: vec![row],
                ..Section::default()
            },
        );
    }
    // what runs: the device's heading, then the input on it
    let (heading, full) = (sections.iter())
        .flat_map(|g| g.rows.iter().map(move |r| (g.heading.clone(), r)))
        .find(|(_, r)| r.picked)
        .map_or_else(Default::default, |(heading, r)| (heading, r.label.clone()));
    let full = full
        .split_once(": use ")
        .map_or_else(|| s.source.clone(), |(_, f)| f.to_owned());
    let number = full.strip_prefix(s.source.as_str()).unwrap_or_default();
    let full_name = format!("{}{number}", s.source);
    let default = s.source.starts_with("Default");
    let top = match (heading.is_empty() || s.unplugged, default) {
        (true, _) => full_name.clone(),
        (false, true) => format!("Default: {heading}"),
        (false, false) => format!("{heading}{number}"),
    };
    let channel = s.channels.iter().find(|c| c.picked).map(|c| c.text.clone());
    let asio = s
        .source_id
        .as_deref()
        .filter(|id| id.starts_with(ASIO))
        .map(|_| "ASIO".to_owned());
    let under: Vec<_> = channel.into_iter().chain(asio).collect();
    let state = if s.pick_mic {
        Some(("Pick your mic".to_owned(), true))
    } else {
        s.unplugged.then(|| ("Unplugged".to_owned(), false))
    };
    let said = match (&state, vm.taking) {
        (_, true) => ", stop the take to change it".to_owned(),
        (Some((state, _)), false) => format!(", {}", state.to_lowercase()),
        (None, false) => String::new(),
    };
    Some(Content {
        face: Face {
            icon: None,
            tint: None,
            // a warning takes the second line's place, so the button keeps its height
            lines: (top, state.as_ref().map_or_else(|| under.join(" · "), |_| String::new())),
            label: format!("Input {n} device: {full_name}{said}"),
            tip: full,
            selector: format!("source-{}", s.id.0),
            warn: state,
            locked: vm.taking.then(|| "Stop the take to change".into()),
            small: false,
        },
        title: format!("Input {n}: pick its device"),
        sections,
        note: (s.moves > 0).then(|| format!("Moves all {} strips to this device", s.moves + 1)),
        empty: vm.devices_text.clone().unwrap_or_else(|| "No input device".into()),
        foot: Vec::new(),
    })
}

/// The output's button and devices: where friends and Hear play.
pub(crate) fn output(vm: &MixerVm) -> Content {
    let chips: Vec<_> = (vm.outputs.iter())
        .map(|c| Chip {
            label: format!("Hear friends on {}", c.text),
            text: c.text.clone(),
            on: c.picked,
        })
        .collect();
    let sections = sections(&vm.output_devices, false, |r| Choice {
        label: format!("Hear friends on {}", r.full),
        chips: if r.picked { chips.clone() } else { Vec::new() },
        key: r.id,
        name: r.name,
        note: r.note,
        picked: r.picked,
        disabled: None,
        icon: Some("headphones"),
        tint: None,
    });
    let on = vm.output_devices.iter().find(|d| d.picked);
    let heading = (sections.iter())
        .find(|g| g.rows.iter().any(|r| r.picked))
        .map(|g| g.heading.clone());
    let none = vm.devices_text.clone().unwrap_or_else(|| "No output device".into());
    let top = heading.unwrap_or_else(|| none.clone());
    let pair = vm.outputs.iter().find(|c| c.picked).map(|c| c.text.clone());
    let name = on.map_or_else(|| none.clone(), |d| d.name.clone());
    Content {
        face: Face {
            icon: None,
            tint: None,
            lines: (top, pair.unwrap_or_default()),
            label: format!("Output: {name}"),
            tip: name,
            selector: "output".into(),
            warn: None,
            locked: vm.taking.then(|| "Stop the take to change the output".into()),
            small: false,
        },
        title: "Which device you hear friends on".into(),
        sections,
        note: vm.output_problem.clone(),
        empty: none,
        foot: Vec::new(),
    }
}

/// The installed effects for a slot.
pub(crate) fn plugins(list: &[Plugin], title: String, note: Option<String>, foot: Vec<String>) -> Content {
    Content {
        title,
        sections: by_maker(list, false),
        note,
        empty: "No plug-ins found".into(),
        foot,
        ..Content::default()
    }
}

/// The instruments, or the effects: one group per maker, by name.
pub(crate) fn by_maker(list: &[Plugin], instruments: bool) -> Vec<Section> {
    let mut makers: BTreeMap<String, Vec<Choice>> = BTreeMap::new();
    for p in list.iter().filter(|p| p.instrument == instruments) {
        makers.entry(p.vendor.clone()).or_default().push(Choice {
            key: p.uid.clone(),
            name: p.name.clone(),
            label: format!("{} by {}", p.name, p.vendor),
            ..Choice::default()
        });
    }
    (makers.into_iter())
        .map(|(heading, mut rows)| {
            rows.sort_by_key(|r| r.name.to_lowercase());
            Section {
                heading,
                folded: false,
                rows,
            }
        })
        .collect()
}

/// An output picker that sends its picks to `send`; `vm` is read at the pick, for which pair a chip is.
pub(crate) fn output_picker(
    send: SendTo,
    vm: impl Fn(&App) -> Option<MixerVm> + 'static,
    cx: &mut App,
) -> Entity<Picker> {
    cx.new(|cx| {
        Picker::new(
            move |picked, _, cx| match picked {
                Picked::Row(id) => send(C::OutputDevice(Some(id).filter(|id| !id.is_empty())), cx),
                Picked::Chip(k) => {
                    if let Some(first) = vm(cx).and_then(|vm| vm.outputs.get(k).and_then(|c| c.channel)) {
                        send(C::Output(first), cx);
                    }
                }
                Picked::Foot(_) | Picked::Closed => {}
            },
            cx,
        )
    })
}
