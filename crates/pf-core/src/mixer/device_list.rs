//! The device picker's list (#1450): the devices grouped by the real one behind them, in the order every picker shows
//! them (strips, Output, User settings, the call bar).

use super::DeviceChoiceVm;
use super::device::{is_cable, is_driver, is_interface};

/// One real device and the ways into it, the best first.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceGroup {
    pub heading: String,
    /// Virtual cables and other software: folded unless the one in use, or the system's default, is among them.
    pub virtual_: bool,
    pub rows: Vec<DeviceRow>,
}

/// One way into a device.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceRow {
    /// The device's id, as [`DeviceChoiceVm::id`].
    pub id: String,
    /// Its name under the heading: `Analogue 1 + 2`, `ASIO`.
    pub name: String,
    /// The whole name, with `#2` for the second of two alike: what a screen reader and a test know it by.
    pub full: String,
    /// Only what matters: `lowest delay`, `8 in`, `system default`.
    pub note: String,
    pub picked: bool,
}

/// What Windows puts in brackets after a device's name (`Microphone (2- Blue Yeti)`: `2- Blue Yeti`), else the name.
fn base(name: &str) -> &str {
    let Some(inner) = name.strip_suffix(')') else {
        return name;
    };
    let mut depth = 0;
    for (i, c) in inner.char_indices().rev() {
        match c {
            ')' => depth += 1,
            '(' if depth == 0 => return &inner[i + 1..],
            '(' => depth -= 1,
            _ => {}
        }
    }
    name
}

/// `base` as two names of one device share it: lowercased, without a trailing "Audio" or "ASIO".
fn key(base: &str) -> String {
    let k = base.to_lowercase();
    let k = k.trim_end();
    k.strip_suffix(" asio")
        .or_else(|| k.strip_suffix(" audio"))
        .unwrap_or(k)
        .to_owned()
}

/// Without Windows' number for another of one model (`2- `): what a driver's name is matched against.
fn unnumbered(k: &str) -> &str {
    k.split_once("- ")
        .filter(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .map_or(k, |(_, rest)| rest)
}

/// Software posing as a device: a cable, or a mixer ("… Virtual Audio Device").
fn is_software(name: &str) -> bool {
    is_cable(name) || name.to_lowercase().contains("virtual audio device")
}

/// The last input of a pair the name says (`Quad Cortex (5+6)`, `Analogue 1 + 2`): 6, 2.
fn pair_end(name: &str) -> Option<u16> {
    let n = name.replace(' ', "");
    let b = n.as_bytes();
    (1..b.len().saturating_sub(1))
        .rev()
        .find(|&i| matches!(b[i], b'+' | b'-') && b[i - 1].is_ascii_digit() && b[i + 1].is_ascii_digit())
        .and_then(|i| {
            let digits: String = n[i + 1..].chars().take_while(char::is_ascii_digit).collect();
            digits.parse().ok()
        })
}

/// `list` grouped: the group in use first, then interfaces, other mics and speakers, virtual cables last. `inputs`:
/// an input list (else outputs). A pair Windows made of an interface that has a driver here is left out: the driver's
/// row and its inputs cover it.
#[must_use]
pub fn device_groups(list: &[DeviceChoiceVm], inputs: bool) -> Vec<DeviceGroup> {
    // (key, heading, devices); the drivers join once every listed one has its group
    let mut groups: Vec<(String, &str, Vec<&DeviceChoiceVm>)> = Vec::new();
    let (drivers, listed): (Vec<_>, Vec<_>) = list.iter().partition(|d| is_driver(&d.id));
    for d in listed {
        let k = key(base(&d.name));
        match groups.iter_mut().find(|g| g.0 == k) {
            Some(g) => g.2.push(d),
            None => groups.push((k, base(&d.name), vec![d])),
        }
    }
    for d in drivers {
        let k = key(&d.name);
        let mut like = groups.iter_mut().filter(|g| unnumbered(&g.0) == k);
        match (like.next(), like.next()) {
            (Some(g), None) => g.2.push(d),
            _ => groups.push((k, &d.name, vec![d])),
        }
    }
    let keys: Vec<String> = groups.iter().map(|g| g.0.clone()).collect();
    let mut out: Vec<(u8, DeviceGroup)> = (groups.into_iter())
        .map(|(k, heading, mut devices)| {
            let driver = devices.iter().find(|d| is_driver(&d.id)).map(|d| d.inputs);
            if let Some(most) = driver.filter(|_| inputs) {
                devices.retain(|d| is_driver(&d.id) || d.picked || pair_end(&d.name).is_none_or(|end| end > most));
            }
            devices.sort_by(|a, b| (!is_driver(&a.id), &a.name, &a.id).cmp(&(!is_driver(&b.id), &b.name, &b.id)));
            let virtual_ = devices.iter().all(|d| is_software(&d.name) && !d.default);
            let interface = driver.is_some() || devices.iter().any(|d| is_interface(&d.name));
            let class = match (devices.iter().any(|d| d.picked), virtual_, interface) {
                (true, ..) => 0,
                (_, true, _) => 3,
                (_, _, true) => 1,
                _ => 2,
            };
            let rows = (devices.iter()).map(|d| row(d, heading, inputs, list)).collect();
            // Windows' number stays only where it tells two of one model apart
            let alone = keys.iter().filter(|o| unnumbered(o) == unnumbered(&k)).count() == 1;
            let heading = if alone { unnumbered(heading) } else { heading }.to_owned();
            (
                class,
                DeviceGroup {
                    heading,
                    virtual_,
                    rows,
                },
            )
        })
        .collect();
    out.sort_by_cached_key(|(class, g)| (*class, g.heading.to_lowercase()));
    out.into_iter().map(|g| g.1).collect()
}

fn row(d: &DeviceChoiceVm, heading: &str, inputs: bool, all: &[DeviceChoiceVm]) -> DeviceRow {
    // which one it is among those named alike, by id, so it keeps its number
    let mut alike: Vec<_> = all.iter().filter(|o| o.name == d.name).map(|o| &o.id).collect();
    alike.sort_unstable();
    let number = (alike.len() > 1)
        .then(|| alike.iter().position(|id| **id == d.id).map_or(1, |k| k + 1))
        .map_or_else(String::new, |k| format!(" #{k}"));
    let driver = is_driver(&d.id);
    let short = if driver {
        "ASIO".to_owned()
    } else {
        let short = d
            .name
            .strip_suffix(&format!("({heading})"))
            .unwrap_or(&d.name)
            .trim_end();
        if short.is_empty() { heading } else { short }.to_owned()
    };
    let (count, word) = if inputs { (d.inputs, "in") } else { (d.outputs, "out") };
    let mut notes = Vec::new();
    if driver {
        notes.push("lowest delay".to_owned());
    }
    if count != 2 {
        notes.push(format!("{count} {word}"));
    }
    if d.default {
        notes.push("system default".to_owned());
    }
    DeviceRow {
        id: d.id.clone(),
        name: format!("{short}{number}"),
        full: format!("{}{number}", d.name),
        note: notes.join(" · "),
        picked: d.picked,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(id: &str, name: &str, inputs: u16) -> DeviceChoiceVm {
        DeviceChoiceVm {
            id: id.into(),
            name: name.into(),
            detail: String::new(),
            picked: false,
            label: String::new(),
            inputs,
            outputs: 2,
            default: false,
        }
    }

    /// Twenty made-up devices like a real Windows computer's.
    fn twenty() -> Vec<DeviceChoiceVm> {
        let mut list = vec![
            d("asio:Northwind USB ASIO", "Northwind USB ASIO", 8),
            d("asio:Acme Amp Modeller", "Acme Amp Modeller", 8),
            d("w1", "Analogue 1 + 2 (Northwind USB Audio)", 2),
            d("w2", "Analogue 3 + 4 (Northwind USB Audio)", 2),
            d("w3", "Loopback 9 + 10 (Northwind USB Audio)", 2),
            d("q1", "Input (1+2) (Acme Amp Modeller)", 2),
            d("q2", "Input (3+4) (Acme Amp Modeller)", 2),
            d("cam", "Microphone (HD Webcam C900)", 2),
            d("set", "Headset Microphone (Contoso Wireless Headset)", 1),
            d("yeti1", "Microphone (Tundra USB Mic)", 2),
            d("yeti2", "Microphone (2- Tundra USB Mic)", 2),
        ];
        for k in 1..=4 {
            list.push(d(
                &format!("c{k}"),
                &format!("CABLE-{k} Output (VB-Audio Virtual Cable)"),
                2,
            ));
            list.push(d(
                &format!("v{k}"),
                &format!("Voicemeeter Out B{k} (VB-Audio Voicemeeter VAIO)"),
                8,
            ));
        }
        list.push(d("mix", "Line (Fabrikam Digital Mixer)", 2));
        assert_eq!(list.len(), 20);
        list
    }

    fn headings(g: &[DeviceGroup]) -> Vec<&str> {
        g.iter().map(|g| g.heading.as_str()).collect()
    }

    #[test]
    fn devices_group_by_the_real_one_interfaces_first_virtual_cables_last() {
        let groups = device_groups(&twenty(), true);
        assert_eq!(
            headings(&groups),
            [
                "Acme Amp Modeller",
                "Northwind USB Audio",
                "2- Tundra USB Mic",
                "Contoso Wireless Headset",
                "Fabrikam Digital Mixer",
                "HD Webcam C900",
                "Tundra USB Mic",
                "VB-Audio Virtual Cable",
                "VB-Audio Voicemeeter VAIO",
            ]
        );
        // the driver is the way in, its pairs are covered by it
        let rows = |k: usize| groups[k].rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>();
        assert_eq!(rows(0), ["ASIO"]);
        assert_eq!(
            rows(1),
            ["ASIO", "Loopback 9 + 10"],
            "past the driver's 8 inputs: not covered by it"
        );
        assert_eq!(groups[0].rows[0].note, "lowest delay · 8 in");
        assert_eq!(groups[3].rows[0].note, "1 in");
        assert!(groups[7].virtual_ && groups[8].virtual_ && !groups[0].virtual_);
        // with no driver an interface lists its pairs, by name
        let mut list = twenty();
        list.retain(|d| !is_driver(&d.id));
        let groups = device_groups(&list, true);
        let north = groups.iter().find(|g| g.heading == "Northwind USB Audio").unwrap();
        let names: Vec<_> = north.rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Analogue 1 + 2", "Analogue 3 + 4", "Loopback 9 + 10"]);
    }

    #[test]
    fn the_one_in_use_comes_first_even_from_the_virtual_ones_or_a_pair_its_driver_covers() {
        let mut list = twenty();
        list.iter_mut().find(|d| d.id == "c3").unwrap().picked = true;
        let groups = device_groups(&list, true);
        assert_eq!(groups[0].heading, "VB-Audio Virtual Cable");
        assert!(groups[0].virtual_);
        let mut list = twenty();
        list.iter_mut().find(|d| d.id == "w2").unwrap().picked = true;
        let first = &device_groups(&list, true)[0];
        let ids: Vec<_> = first.rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["asio:Northwind USB ASIO", "w2", "w3"]);
    }

    #[test]
    fn software_goes_last_unless_its_the_default_and_a_lone_device_has_no_number() {
        let mut list = vec![
            d("m", "Tone - Microphone (Contoso Tone Virtual Audio Device)", 2),
            d("h", "Microphone (3- Zephyr Headset)", 2),
        ];
        let groups = device_groups(&list, true);
        assert_eq!(
            headings(&groups),
            ["Zephyr Headset", "Contoso Tone Virtual Audio Device"]
        );
        assert_eq!(groups[0].rows[0].name, "Microphone");
        assert!(groups[1].virtual_);
        list[0].default = true;
        let groups = device_groups(&list, true);
        assert!(groups.iter().all(|g| !g.virtual_), "the default is never folded away");
    }

    #[test]
    fn two_alike_are_numbered_and_names_are_never_guessed() {
        let list = [
            d("b", "Mic (Same)", 2),
            d("a", "Mic (Same)", 2),
            d("x", "Northwind", 2),
            d("y", "Northwind Pro", 2),
        ];
        let groups = device_groups(&list, true);
        assert_eq!(headings(&groups), ["Northwind", "Northwind Pro", "Same"]);
        let names: Vec<_> = groups[2]
            .rows
            .iter()
            .map(|r| (r.id.as_str(), r.name.as_str()))
            .collect();
        assert_eq!(names, [("a", "Mic #1"), ("b", "Mic #2")]);
        assert_eq!(base("Line (Thing (R) Audio)"), "Thing (R) Audio");
        assert_eq!(pair_end("Input (3+4)"), Some(4));
        assert_eq!(pair_end("HD Webcam C900"), None);
    }
}
