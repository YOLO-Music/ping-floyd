//! The strips and racks as they're kept: loading, adding a strip from what was saved, and writing back.

use serde_json::{Map, Value};

use crate::platform::Storage;
use crate::presets::{Json, input_of};

use super::{
    BUFFERS, Device, Input, MAX_STRIPS, Mixer, PlaysFor, RackFile, SLOTS, Sent, Slot, Strip, StripId, device, song_db,
};

/// A jam rack's Dry flips in its file and its input (today's racks already have a `dry` key of their own).
pub(super) const JAM_DRY: &str = "jamDry";

/// Today's saved `type` for a Low latency strip: the current app reads this file too, so the value stays.
pub(super) const LOW_LATENCY_TYPE: &str = "guitar";

/// 16 random bytes as hex, a strip's rack key.
pub(super) fn new_key() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b); // shortcut: no randomness only makes keys repeat (all zero), never panics
    format!("{:032x}", u128::from_le_bytes(b))
}

pub(super) fn new_input(id: String, label: String, low_latency: bool) -> Input {
    Input {
        id,
        label: Some(label).filter(|l| !l.is_empty()),
        app: None,
        name: None,
        color: None,
        kind: low_latency.then(|| LOW_LATENCY_TYPE.to_owned()),
        key: None,
        gain: 1.0,
        channel: None,
        threshold: None,
        trim: None,
        pan: None,
        muted: false,
        send: true,
        gate: false,
        rest: Map::new(),
    }
}

pub(super) fn clean_name(name: &str) -> Option<String> {
    let n: String = name.trim().chars().take(24).collect();
    Some(n.trim().to_owned()).filter(|n| !n.is_empty())
}

impl Mixer {
    /// The saved mix, or one default input (the system's mic) when nothing is saved.
    pub fn load(st: &impl Storage) -> Self {
        let inputs: Vec<Input> = st
            .get("inputs")
            .and_then(|t| serde_json::from_str::<Vec<Value>>(&t).ok())
            .unwrap_or_default()
            .iter()
            .filter_map(|v| input_of(&Json::from_value(v)))
            .filter_map(|j| serde_json::from_value(j.to_value()).ok())
            .take(MAX_STRIPS)
            .collect();
        let mut m = Self {
            strips: Vec::new(),
            deafened: false,
            jam: Vec::new(),
            jam_routes: Vec::new(),
            next: 0,
            protect: st.get("protect").as_deref() != Some("off"),
            first_output: st.get("monitorOutput").and_then(|t| t.parse().ok()).unwrap_or(0),
            other_output: (st.get("monitorDeviceOutput").and_then(|t| t.parse().ok())).unwrap_or(0),
            track_delay: None,
            plugins: Vec::new(),
            scanned: false,
            devices: None,
            device: Device::default(),
            drivers: device::saved_drivers(st),
            gone_drivers: std::collections::BTreeMap::new(),
            output_pick: st.get("monitorDevice").filter(|d| !d.is_empty()),
            output_name: st.get("monitorDeviceName").filter(|d| !d.is_empty()),
            output_problem: None,
            app_problems: Default::default(),
            sent: Sent::default(),
            held: (false, false, false),
            channel: None,
            taking: (false, false),
            held_list: None,
            take_output: None,
            twins: (st.get("twins").and_then(|t| serde_json::from_str(&t).ok())).unwrap_or_default(),
            buffer_note: None,
            idle: None,
            call_let_go: false,
            engine_problem: None,
            buffer: st
                .get("buffer")
                .and_then(|b| b.parse().ok())
                .filter(|b| BUFFERS.contains(b))
                .unwrap_or(128),
            shared_inputs: st
                .get("shared")
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default(),
            scenes: Vec::new(),
            presets: Vec::new(),
            account_racks: None,
            racks_saving: None,
            rack_names: std::collections::BTreeMap::new(),
            last_scene: None,
            scene_status: None,
            plays_for: PlaysFor::Me,
            plays_was: None,
            song: (
                (st.get("songVolume").and_then(|t| t.parse().ok())).map_or(0.0, song_db),
                st.get("songMute").as_deref() == Some("on"),
            ),
        };
        m.reread(st);
        let unnamed = inputs.is_empty() || inputs.iter().any(|i| !i.rest.contains_key("arm"));
        for input in inputs {
            m.push(input, st);
        }
        if m.strips.is_empty() {
            m.push(new_input(String::new(), String::new(), false), st);
        }
        m.settle_lone();
        if unnamed {
            m.save_inputs(st); // kept at once, or the next launch would name them anew
        }
        m
    }

    pub(super) fn push(&mut self, input: Input, st: &impl Storage) {
        let strip = self.strip_of(input, st);
        self.strips.push(strip);
    }

    /// A new strip for `input`, its saved rack loaded (a cut built-in stays, shown unavailable).
    pub(super) fn strip_of(&mut self, input: Input, st: &impl Storage) -> Strip {
        let mut strip = Strip {
            id: StripId(self.next),
            input,
            slots: [const { None }; SLOTS],
            listen: false,
            solo: false,
            latency: 0,
        };
        self.next += 1;
        // the strip's id restarts with each launch: what outlasts it, for the jam room's arms
        strip.input.rest.entry("arm").or_insert_with(|| new_key().into());
        let rack: RackFile = strip
            .rack_key()
            .and_then(|k| st.get(&k))
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        // a jam rack's Dry flips ride in its file
        if let Some(d) = rack.rest.get(JAM_DRY) {
            strip.input.rest.insert(JAM_DRY.into(), d.clone());
        }
        for (slot, saved) in strip.slots.iter_mut().zip(rack.slots.into_iter().take(SLOTS)) {
            *slot = saved.map(|saved| Slot {
                saved,
                failed: None,
                turns: 0,
            });
        }
        strip
    }

    pub(super) fn save_rack(&mut self, i: usize, st: &impl Storage) {
        let Some(s) = self.place_mut(i) else { return };
        // a random key, as today's app (`crypto.randomUUID()`): a strip's place or id would land on another's rack
        let key = format!("rack:{}", s.input.key.get_or_insert_with(new_key));
        let dry = s
            .input
            .rest
            .get(JAM_DRY)
            .filter(|d| d.as_array().is_some_and(|a| !a.is_empty()));
        if s.slots.iter().all(Option::is_none) && dry.is_none() {
            st.remove(&key);
            return;
        }
        let mut file: RackFile = st
            .get(&key)
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        file.slots = s.slots.iter().map(|x| x.as_ref().map(|x| x.saved.clone())).collect();
        match dry {
            Some(d) => file.rest.insert(JAM_DRY.into(), d.clone()),
            None => file.rest.remove(JAM_DRY),
        };
        if let Ok(text) = serde_json::to_string(&file) {
            st.set(&key, &text);
        }
    }

    pub(super) fn save_inputs(&self, st: &impl Storage) {
        let inputs: Vec<&Input> = self.strips.iter().map(|s| &s.input).collect();
        if let Ok(text) = serde_json::to_string(&inputs) {
            st.set("inputs", &text);
        }
    }
}
