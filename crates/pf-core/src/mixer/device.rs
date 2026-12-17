//! The device picker (#957): the devices the engine lists, the one the strips run on, and each strip's input on it.
//! The engine runs one device, so a pick moves every device strip onto it; each strip then picks its input.

use super::{EngineChange, Mixer, MixerCommand, StripId};
use crate::platform::Storage;

/// Most input chips on a strip: In 1 to In 8.
const CHANNELS: u16 = 8;

/// A device the engine listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDevice {
    /// The engine's id for it.
    pub id: String,
    pub name: String,
    pub inputs: u16,
    pub outputs: u16,
}

/// One device in the picker.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceChoiceVm {
    pub name: String,
    /// `2 in · 2 out`.
    pub detail: String,
    /// The strips run on it.
    pub picked: bool,
    /// For screen readers.
    pub label: String,
}

/// One of a strip's input choices on the device: In 1 + 2 (`None`), or one input.
#[derive(Clone, Debug, PartialEq)]
pub struct InputChoiceVm {
    pub channel: Option<u16>,
    pub text: String,
    pub picked: bool,
}

impl Mixer {
    /// The device picker's commands.
    pub(super) fn picker_command(&mut self, cmd: MixerCommand, st: &impl Storage) -> Vec<EngineChange> {
        match cmd {
            // input devices only: the strips read inputs
            MixerCommand::Devices(list) => {
                self.devices = list.into_iter().filter(|d| d.inputs > 0).collect();
                vec![]
            }
            MixerCommand::Device(name) => self.pick_device(&name, st),
            MixerCommand::Channel { strip, channel } => self.pick_channel(strip, channel, st),
            _ => vec![],
        }
    }

    /// Runs the strips on `name`: every device strip's source becomes it, and an input it doesn't have goes back to
    /// In 1 + 2.
    fn pick_device(&mut self, name: &str, st: &impl Storage) -> Vec<EngineChange> {
        let Some(d) = self.devices.iter().find(|d| d.name == name).cloned() else {
            return vec![];
        };
        for s in self.strips.iter_mut().filter(|s| s.input.app.is_none()) {
            s.input.id.clone_from(&d.id);
            s.input.label = Some(d.name.clone());
            if s.input.channel.is_some_and(|c| c >= f64::from(d.inputs)) {
                s.input.channel = None;
            }
        }
        self.save_inputs(st);
        let mut out = vec![self.layout()];
        out.extend(self.reopen());
        out
    }

    /// A strip's input on the device: one channel, or `None` for In 1 + 2.
    fn pick_channel(&mut self, strip: StripId, channel: Option<u16>, st: &impl Storage) -> Vec<EngineChange> {
        let Some(i) = self.at(strip).filter(|&i| self.strips[i].input.app.is_none()) else {
            return vec![];
        };
        self.strips[i].input.channel = channel.map(f64::from);
        self.save_inputs(st);
        vec![self.layout()]
    }

    /// The device the strips run on, by name: the one the engine opened, else the one they ask for.
    fn device_name(&self) -> Option<String> {
        self.device
            .name
            .clone()
            .or_else(|| self.wanted().map(|(_, o)| o.label).filter(|l| !l.is_empty()))
    }

    pub(super) fn devices_vm(&self) -> Vec<DeviceChoiceVm> {
        let on = self.device_name();
        self.devices
            .iter()
            .map(|d| {
                let picked = on.as_deref() == Some(d.name.as_str());
                let detail = format!("{} in · {} out", d.inputs, d.outputs);
                DeviceChoiceVm {
                    label: format!("Run the mixer on {}, {detail}", d.name),
                    name: d.name.clone(),
                    detail,
                    picked,
                }
            })
            .collect()
    }

    /// A device strip's input chips, once the engine listed the device; none for an app.
    pub(super) fn channels_vm(&self, i: usize) -> Vec<InputChoiceVm> {
        let s = &self.strips[i];
        let on = self.device_name();
        let Some(d) = self.devices.iter().find(|d| Some(&d.name) == on.as_ref()) else {
            return vec![];
        };
        if s.input.app.is_some() {
            return vec![];
        }
        // a DAW (music) strip holds a pair from its channel, as today's
        let pair = s.input.rest.get("music").and_then(serde_json::Value::as_bool) == Some(true);
        let now = s.input.channel.map(|c| c as u16);
        let mut out = Vec::new();
        if d.inputs >= 2 {
            out.push(InputChoiceVm {
                channel: None,
                text: "In 1 + 2".into(),
                picked: now.is_none() || (pair && now == Some(0)),
            });
        }
        for c in u16::from(pair)..d.inputs.min(CHANNELS) {
            if pair && c + 1 >= d.inputs {
                break;
            }
            out.push(InputChoiceVm {
                channel: Some(c),
                text: if pair {
                    format!("In {} + {}", c + 1, c + 2)
                } else {
                    format!("In {}", c + 1)
                },
                picked: now == Some(c),
            });
        }
        out
    }
}
