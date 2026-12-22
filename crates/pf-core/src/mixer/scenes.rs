//! Scenes (the whole mix) and strip presets (one strip's processing), as today's `renderer/scenes.ts` keeps them:
//! `scenes`, `stripPresets` and `presetsGone` in today's shapes (`helpers::presets` checks and maps them), and the
//! Low latency strips' racks of each under `presetRacks:<uuid>` (`{racks: {<key>: rack}}`, today's
//! `presets/<uuid>.json`), which never leave the computer.

use serde_json::Value;

use super::{EngineChange, Input, Mixer, StripId, new_key};
use crate::helpers::presets::{
    GONE_MAX, Json, PRESETS_CHARS, PRESETS_MAX, Recall, SCENES_CHARS, SCENES_MAX, gone_from, low_of, mix_sig,
    preset_fits, preset_from, preset_onto, presets_from, recall_scene, scene_inputs, scene_name, scenes_from,
};
use crate::platform::Storage;

/// A saved scene or strip preset, as the Scenes panel lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedVm {
    pub id: String,
    pub name: String,
    /// A strip preset for Low latency strips.
    pub low_latency: bool,
}

/// What the Scenes panel and the strip settings ask.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SceneCommand {
    /// Save the whole mix; an empty name is `Scene N`. `at`: now, in ms since 1970.
    Save {
        name: String,
        at: u64,
    },
    Load(String),
    Rename {
        id: String,
        name: String,
    },
    Delete(String),
    /// Save one strip's processing, and its fader, pan, name and colour with `looks`.
    SavePreset {
        strip: StripId,
        name: String,
        looks: bool,
        at: u64,
    },
    LoadPreset {
        strip: StripId,
        id: String,
    },
    RenamePreset {
        id: String,
        name: String,
    },
    DeletePreset(String),
}

fn json_of(input: &Input) -> Json {
    serde_json::to_value(input).map_or(Json::Null, |v| Json::from_value(&v))
}

fn input_of(j: &Json) -> Option<Input> {
    serde_json::from_value(j.to_value()).ok()
}

fn list_text(list: &[Json]) -> String {
    Json::Arr(list.to_vec()).stringify()
}

fn id_of(x: &Json) -> &str {
    x.get("id").and_then(Json::as_str).unwrap_or("")
}

fn name_of(x: &Json) -> String {
    x.get("name").and_then(Json::as_str).unwrap_or("").to_owned()
}

/// A version 4 uuid, as `crypto.randomUUID()`.
pub(crate) fn uuid() -> String {
    let k = new_key();
    format!(
        "{}-{}-4{}-a{}-{}",
        &k[..8],
        &k[8..12],
        &k[13..16],
        &k[17..20],
        &k[20..32]
    )
}

fn obj(fields: Vec<(&str, Json)>) -> Json {
    Json::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

impl Mixer {
    fn inputs_json(&self) -> Vec<Json> {
        self.strips.iter().map(|s| json_of(&s.input)).collect()
    }

    /// The mix's fingerprint, to tell whether it is a saved scene.
    fn sig(&self) -> String {
        mix_sig(&self.inputs_json(), Some(self.protect))
    }

    /// Loading a scene asks first: the mix is no saved scene and not the one last saved or loaded, or a Low latency
    /// strip is there (plug-in tweaks can't be compared, so they're never lost silently).
    pub(super) fn ask_before_load(&self) -> bool {
        let sig = self.sig();
        // plug-in tweaks can't be compared, so a strip with plug-ins always asks
        self.strips
            .iter()
            .any(|s| s.low_latency() || s.slots.iter().any(Option::is_some))
            || (self.last_scene.as_deref() != Some(sig.as_str())
                && !self.scenes.iter().any(|s| {
                    let inputs = match s.get("inputs") {
                        Some(Json::Arr(a)) => a.clone(),
                        _ => vec![],
                    };
                    let protect = match s.get("protect") {
                        Some(Json::Bool(p)) => Some(*p),
                        _ => None,
                    };
                    mix_sig(&inputs, protect) == sig
                }))
    }

    /// The saved scenes and strip presets again (after a change, and at load).
    pub(super) fn reread(&mut self, st: &impl Storage) {
        self.scenes = scenes_from(st.get("scenes").as_deref());
        self.name_scene_strips(st);
        self.presets = presets_from(st.get("stripPresets").as_deref());
    }

    pub(super) fn scenes_vm(&self) -> (Vec<SavedVm>, Vec<SavedVm>) {
        let vm = |x: &Json, low| SavedVm {
            id: id_of(x).to_owned(),
            name: name_of(x),
            low_latency: low,
        };
        let scenes = self.scenes.iter().map(|s| vm(s, false)).collect();
        let presets = self.presets.iter().map(|p| vm(p, low_of(p))).collect();
        (scenes, presets)
    }

    /// The presets that fit strip `i`, and how many are for the other kind.
    pub(super) fn presets_for(&self, i: usize) -> (Vec<SavedVm>, usize) {
        let input = json_of(&self.strips[i].input);
        let all = &self.presets;
        let fit: Vec<SavedVm> = all
            .iter()
            .filter(|p| preset_fits(p, &input))
            .map(|p| SavedVm {
                id: id_of(p).to_owned(),
                name: name_of(p),
                low_latency: low_of(p),
            })
            .collect();
        let others = all.len() - fit.len();
        (fit, others)
    }

    pub(super) fn scene_command(&mut self, cmd: SceneCommand, st: &impl Storage) -> Vec<EngineChange> {
        use SceneCommand as S;
        match cmd {
            S::Save { name, at } => self.save_scene(&name, at, st),
            S::Load(id) => {
                let out = self.load_scene(&id, st);
                self.reread(st);
                return out;
            }
            S::Rename { id, name } => Self::rename("scenes", &id, &name, st),
            S::Delete(id) => self.delete("scenes", &id, st),
            S::SavePreset { strip, name, looks, at } => self.save_preset(strip, &name, looks, at, st),
            S::LoadPreset { .. } if self.taking.0 => self.scene_status = Some("Stop the take first".into()),
            S::LoadPreset { strip, id } => {
                let out = self.load_preset(strip, &id, st);
                self.reread(st);
                return out;
            }
            S::RenamePreset { id, name } => Self::rename("stripPresets", &id, &name, st),
            S::DeletePreset(id) => self.delete("stripPresets", &id, st),
        }
        self.reread(st);
        vec![]
    }

    /// Copies the Low latency strips' racks under `presetRacks:<id>`; their keys.
    fn keep_racks(id: &str, keys: &[String], st: &impl Storage) {
        let racks: serde_json::Map<String, Value> = keys
            .iter()
            .filter_map(|k| Some((k.clone(), serde_json::from_str(&st.get(&format!("rack:{k}"))?).ok()?)))
            .collect();
        if !racks.is_empty() {
            st.set(
                &format!("presetRacks:{id}"),
                &serde_json::json!({ "racks": racks }).to_string(),
            );
        }
    }

    /// Scenes saved before strips had an `arm` name get theirs once and keep it: else every load named them anew, and
    /// the jam room's arms went with the old names.
    fn name_scene_strips(&mut self, st: &impl Storage) {
        let mut named = false;
        for scene in &mut self.scenes {
            let Json::Obj(fields) = scene else { continue };
            let Some((_, Json::Arr(inputs))) = fields.iter_mut().find(|f| f.0 == "inputs") else {
                continue;
            };
            for input in inputs {
                if let Json::Obj(i) = input
                    && !i.iter().any(|f| f.0 == "arm")
                {
                    i.push(("arm".into(), Json::Str(super::new_key())));
                    named = true;
                }
            }
        }
        // stored only if all of them still fit: `list_text` would drop the last scene
        let text = Json::Arr(self.scenes.clone()).stringify();
        if named && text.encode_utf16().count() <= SCENES_CHARS {
            st.set("scenes", &text);
        }
    }

    fn save_scene(&mut self, name: &str, at: u64, st: &impl Storage) {
        let mut list = scenes_from(st.get("scenes").as_deref());
        if list.len() >= SCENES_MAX {
            self.scene_status = Some(format!("Up to {SCENES_MAX} scenes: delete one first"));
            return;
        }
        let id = uuid();
        let name = Some(scene_name(Some(&Json::Str(name.to_owned()))))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("Scene {}", list.len() + 1));
        let inputs = self.inputs_json();
        list.push(obj(vec![
            ("id", Json::Str(id.clone())),
            ("name", Json::Str(name.clone())),
            ("at", Json::Num(at as f64)),
            ("inputs", Json::Arr(scene_inputs(&inputs))),
            ("protect", Json::Bool(self.protect)),
        ]));
        let text = list_text(&list);
        if text.encode_utf16().count() > SCENES_CHARS {
            self.scene_status = Some("Too much to keep: delete a scene first".into());
            return;
        }
        let keys: Vec<String> = self.strips.iter().filter_map(|s| s.input.key.clone()).collect();
        Self::keep_racks(&id, &keys, st);
        st.set("scenes", &text);
        self.last_scene = Some(self.sig());
        self.scene_status = Some(format!("Saved {name}"));
    }

    /// Reset strip: see [`super::MixerCommand::ResetStrip`]. A Low latency strip gets a new, empty rack; refused
    /// during a take, which it would change.
    pub(super) fn reset_strip(&mut self, strip: StripId, st: &impl Storage) -> Vec<EngineChange> {
        let Some(i) = self.at(strip).filter(|i| self.strips[*i].input.app.is_none()) else {
            return vec![];
        };
        let low = self.strips[i].low_latency();
        if self.taking.0 {
            self.scene_status = Some("Stop the take first".into());
            return vec![];
        }
        if let Some(k) = self.strips[i].rack_key() {
            st.remove(&k);
        }
        let old = &self.strips[i].input;
        let mut input = super::new_input(old.id.clone(), old.label.clone().unwrap_or_default(), low);
        input.name.clone_from(&old.name);
        input.color.clone_from(&old.color);
        input.channel = old.channel;
        input.send = old.send;
        input.muted = old.muted;
        input.key = low.then(new_key);
        // what it is, not how it sounds
        for k in ["arm", "music", "cable", "vocal", "recordDry"] {
            if let Some(v) = old.rest.get(k) {
                input.rest.insert(k.into(), v.clone());
            }
        }
        if input.rest.contains_key("vocal") {
            input.rest.insert("ns".into(), "off".into());
            input.rest.insert("nsMusic".into(), "off".into());
        }
        let mut s = self.strip_of(input, st);
        self.next -= 1;
        (s.id, s.listen, s.solo) = (self.strips[i].id, self.strips[i].listen, self.strips[i].solo);
        self.strips[i] = s;
        self.settle_lone();
        self.save_inputs(st);
        self.scene_status = Some(format!("Input {} reset", i + 1));
        let mut out = vec![self.layout()];
        out.extend(self.reload(i));
        out.extend(self.reopen());
        out
    }

    fn load_scene(&mut self, id: &str, st: &impl Storage) -> Vec<EngineChange> {
        if self.taking.0 {
            self.scene_status = Some("Stop the take first".into());
            return vec![];
        }
        let Some(scene) = scenes_from(st.get("scenes").as_deref())
            .into_iter()
            .find(|s| id_of(s) == id)
        else {
            return vec![];
        };
        let mics: Vec<(String, String)> = self.listed().iter().map(|d| (d.id.clone(), d.name.clone())).collect();
        let with = Recall {
            mics: &mics,
            low_ok: true,
            apps_ok: cfg!(windows),
        };
        let mut recalled = recall_scene(&scene, &with, new_key);
        // today's recall re-keys only Low latency strips; in Next any strip can hold plug-ins, so a mic strip saved
        // with a rack gets a new key for it too (the kept inputs are the saved ones less apps this computer can't run)
        let saved = match scene.get("inputs") {
            Some(Json::Arr(a)) => a.clone(),
            _ => vec![],
        };
        let kept = saved
            .iter()
            .filter(|s| with.apps_ok || !s.get("app").is_some_and(Json::truthy));
        for (s, r) in kept.zip(recalled.inputs.iter_mut()) {
            if let (Some(Json::Str(old)), None) = (s.get("key").filter(|k| k.truthy()), r.get("key")) {
                let fresh = new_key();
                recalled.racks.push((old.clone(), fresh.clone()));
                if let Json::Obj(fields) = r {
                    fields.push(("key".into(), Json::Str(fresh)));
                }
            }
        }
        let inputs: Vec<Input> = recalled
            .inputs
            .iter()
            .filter_map(input_of)
            .take(super::MAX_STRIPS)
            .collect();
        if inputs.is_empty() {
            self.scene_status = Some(format!("{} has no input this computer can run", name_of(&scene)));
            return vec![];
        }
        let missing = Self::copy_racks(id, &recalled.racks, st);
        // the old strips' racks go, as each strip's × takes its own
        for s in &self.strips {
            if let Some(k) = s.rack_key() {
                st.remove(&k);
            }
        }
        self.strips.clear();
        for input in inputs {
            self.push(input, st);
        }
        if let Some(Json::Bool(p)) = scene.get("protect") {
            self.protect = *p;
            st.set("protect", if *p { "on" } else { "off" });
        }
        self.settle_lone();
        self.save_inputs(st);
        self.last_scene = Some(self.sig());
        let mut said = vec![format!("Loaded {}", name_of(&scene))];
        if !recalled.skipped.is_empty() {
            said.push(format!(
                "Left out (this computer can't run them): {}",
                recalled.skipped.join(", ")
            ));
        }
        if missing {
            said.push("Plug-in settings for its strips are on the computer that saved it".into());
        }
        self.scene_status = Some(said.join(". "));
        self.adopt(st); // racks from today's app take the scanned plug-ins' uids
        let mut out = self.start();
        for i in 0..self.strips.len() {
            out.extend(self.reload(i));
        }
        out.extend(self.reopen());
        out
    }

    /// Copies saved racks (saved key → new key) from `presetRacks:<id>`; true if any wasn't on this computer.
    fn copy_racks(id: &str, pairs: &[(String, String)], st: &impl Storage) -> bool {
        let saved: Value = st
            .get(&format!("presetRacks:{id}"))
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let mut missing = false;
        for (from, to) in pairs {
            match saved.get("racks").and_then(|r| r.get(from)).filter(|r| r.is_object()) {
                Some(rack) => st.set(&format!("rack:{to}"), &rack.to_string()),
                None => missing = true,
            }
        }
        missing
    }

    fn save_preset(&mut self, strip: StripId, name: &str, looks: bool, at: u64, st: &impl Storage) {
        let Some(i) = self.at(strip) else { return };
        let mut list = presets_from(st.get("stripPresets").as_deref());
        if list.len() >= PRESETS_MAX {
            self.scene_status = Some(format!("Up to {PRESETS_MAX} strip presets: delete one first"));
            return;
        }
        let s = &self.strips[i];
        let id = uuid();
        let name = Some(scene_name(Some(&Json::Str(name.to_owned()))))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("Preset {}", list.len() + 1));
        list.push(obj(vec![
            ("id", Json::Str(id.clone())),
            ("name", Json::Str(name.clone())),
            ("at", Json::Num(at as f64)),
            ("strip", preset_from(&json_of(&s.input), looks)),
        ]));
        let text = list_text(&list);
        if text.encode_utf16().count() > PRESETS_CHARS {
            self.scene_status = Some("Too much to keep: delete a strip preset first".into());
            return;
        }
        if s.low_latency()
            && let Some(k) = s.input.key.clone()
        {
            Self::keep_racks(&id, &[k], st);
        }
        st.set("stripPresets", &text);
        self.scene_status = Some(format!("Saved {name}"));
    }

    fn load_preset(&mut self, strip: StripId, id: &str, st: &impl Storage) -> Vec<EngineChange> {
        let Some(i) = self.at(strip) else { return vec![] };
        let Some(preset) = presets_from(st.get("stripPresets").as_deref())
            .into_iter()
            .find(|p| id_of(p) == id)
        else {
            return vec![];
        };
        let Some(onto) = preset_onto(&json_of(&self.strips[i].input), &preset, new_key) else {
            return vec![];
        };
        let Some(mut input) = input_of(&onto.input) else {
            return vec![];
        };
        // what it is, not how it sounds: a preset never turns a mic into a DAW or back
        input.rest.remove("music");
        if let Some(v) = self.strips[i].input.rest.get("music") {
            input.rest.insert("music".into(), v.clone());
        }
        let mut missing = false;
        for (from, to, old) in &onto.racks {
            let copied = !Self::copy_racks(id, &[(from.clone(), to.clone())], st);
            match old.as_ref().map(|k| format!("rack:{k}")) {
                // the strip's own channels and Record a dry copy stay
                Some(old) if copied => st.remove(&old),
                // not on this computer: the strip keeps its own rack
                _ if !copied => {
                    input.key.clone_from(old);
                    missing = true;
                }
                _ => {}
            }
        }
        // the same strip (its id, place, Hear and Solo), with the preset's processing and rack
        let mut s = self.strip_of(input, st);
        self.next -= 1;
        (s.id, s.listen, s.solo) = (self.strips[i].id, self.strips[i].listen, self.strips[i].solo);
        self.strips[i] = s;
        self.settle_lone(); // a lone mic has no fader of its own to bring a preset's level back
        self.save_inputs(st);
        self.scene_status = Some(if missing {
            format!(
                "Loaded {}: its plug-in settings are on the computer that saved it",
                name_of(&preset)
            )
        } else {
            format!("Loaded {}", name_of(&preset))
        });
        self.adopt(st);
        let mut out = vec![self.layout()];
        out.extend(self.reload(i));
        out.extend(self.reopen());
        out
    }

    fn rename(key: &str, id: &str, name: &str, st: &impl Storage) {
        let name = scene_name(Some(&Json::Str(name.to_owned())));
        if name.is_empty() {
            return;
        }
        let mut list = if key == "scenes" {
            scenes_from(st.get(key).as_deref())
        } else {
            presets_from(st.get(key).as_deref())
        };
        let Some(Json::Obj(fields)) = list.iter_mut().find(|x| id_of(x) == id) else {
            return;
        };
        if let Some(f) = fields.iter_mut().find(|(k, _)| k == "name") {
            f.1 = Json::Str(name);
        }
        st.set(key, &list_text(&list));
    }

    fn delete(&mut self, key: &str, id: &str, st: &impl Storage) {
        let list = if key == "scenes" {
            scenes_from(st.get(key).as_deref())
        } else {
            presets_from(st.get(key).as_deref())
        };
        let Some(gone) = list.iter().find(|x| id_of(x) == id).map(name_of) else {
            return;
        };
        let kept: Vec<Json> = list.into_iter().filter(|x| id_of(x) != id).collect();
        st.set(key, &list_text(&kept));
        // a sync never brings it back
        let mut ids = gone_from(st.get("presetsGone").as_deref());
        ids.retain(|g| g != id);
        ids.insert(0, id.to_owned());
        ids.truncate(GONE_MAX);
        st.set(
            "presetsGone",
            &Json::Arr(ids.into_iter().map(Json::Str).collect()).stringify(),
        );
        st.remove(&format!("presetRacks:{id}"));
        self.scene_status = Some(format!("Deleted {gone}"));
    }
}
