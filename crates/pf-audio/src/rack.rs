//! Saved racks: today's `racks/<key>.json` (PRE effects → amp → POST effects) and Next's 15 slots, converted
//! both ways (ADR-030 Migration). Field names are today's exactly (ADR-040).

use serde::{Deserialize, Serialize};

use crate::SLOTS;

/// The `uid` today's app gives the TONE3000 amp when it flattens a rack into a chain; Next keeps it for the amp slot.
pub const AMP_UID: &str = "amp";
/// Effects today's app keeps on each side of the amp.
const SIDE: usize = 6;

/// One saved insert: today's effect entry, and Next's slot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedInsert {
    /// Which plug-in: a scanned plug-in's uid, `builtin:<name>`, or [`AMP_UID`].
    pub uid: String,
    /// Its state, base64, as the plug-in gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// Bypassed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub bypass: bool,
}

/// Today's `racks/<key>.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyRack {
    /// The TONE3000 amp's state, base64.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amp: Option<String>,
    /// False for amp None (hardware amp); a rack that never set it has the amp on.
    #[serde(default = "on")]
    pub amp_on: bool,
    /// The input channel, or a pair, of its device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<Vec<u32>>,
    /// The monitor output pair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outputs: Option<Vec<u32>>,
    /// Effects before the amp.
    #[serde(default)]
    pub pre: Vec<SavedInsert>,
    /// Effects after the amp.
    #[serde(default)]
    pub post: Vec<SavedInsert>,
    /// Record a dry copy with each take.
    #[serde(default, skip_serializing_if = "is_false")]
    pub dry: bool,
}

/// Next's saved strip: 15 slots in order, any plug-in in any slot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rack {
    /// The slots, top to bottom.
    pub slots: [Option<SavedInsert>; SLOTS],
    /// The input channel, or a pair, of its device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<Vec<u32>>,
    /// The monitor output pair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outputs: Option<Vec<u32>>,
    /// Record a dry copy with each take.
    #[serde(default, skip_serializing_if = "is_false")]
    pub dry: bool,
}

impl Rack {
    /// Today's rack as slots: PRE…, the amp, POST…. Amp None drops the amp, unless it still holds a tone, which
    /// becomes a bypassed amp slot so nothing is lost.
    #[must_use]
    pub fn from_legacy(rack: LegacyRack) -> Self {
        let amp = (rack.amp_on || rack.amp.is_some()).then(|| SavedInsert {
            uid: AMP_UID.to_owned(),
            state: rack.amp,
            bypass: !rack.amp_on,
        });
        let mut slots = [const { None }; SLOTS];
        // today's app reads at most 6 a side; past that a hand-edited file is cut, as it cuts it
        let chain = rack
            .pre
            .into_iter()
            .take(SIDE)
            .chain(amp)
            .chain(rack.post.into_iter().take(SIDE));
        for (slot, insert) in slots.iter_mut().zip(chain) {
            *slot = Some(insert);
        }
        Self {
            slots,
            inputs: rack.inputs,
            outputs: rack.outputs,
            dry: rack.dry,
        }
    }

    /// Today's shape, for as long as both apps share an account; `None` when the chain doesn't fit it (two amps,
    /// or more than 6 effects on a side), which is then saved under Next's own key. Empty slots close up.
    #[must_use]
    pub fn to_legacy(&self) -> Option<LegacyRack> {
        let chain: Vec<&SavedInsert> = self.slots.iter().flatten().collect();
        let mut amps = chain
            .iter()
            .enumerate()
            .filter(|(_, s)| s.uid == AMP_UID)
            .map(|(i, _)| i);
        let (amp, split) = match (amps.next(), amps.next()) {
            (Some(i), None) => (Some(chain[i]), i),
            (None, _) => (None, chain.len().min(SIDE)), // no amp: amp None, the chain split where it fits
            (Some(_), Some(_)) => return None,
        };
        let pre = &chain[..split];
        let post = &chain[split + usize::from(amp.is_some())..];
        if pre.len() > SIDE || post.len() > SIDE {
            return None;
        }
        let owned = |side: &[&SavedInsert]| side.iter().map(|s| (*s).clone()).collect();
        Some(LegacyRack {
            amp: amp.and_then(|a| a.state.clone()),
            amp_on: amp.is_some_and(|a| !a.bypass),
            inputs: self.inputs.clone(),
            outputs: self.outputs.clone(),
            pre: owned(pre),
            post: owned(post),
            dry: self.dry,
        })
    }
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's skip_serializing_if passes a reference
fn is_false(b: &bool) -> bool {
    !b
}

fn on() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::{AMP_UID, LegacyRack, Rack, SavedInsert};

    const FIXTURES: &[(&str, &str)] = &[
        ("guitar-default", include_str!("../fixtures/racks/guitar-default.json")),
        ("guitar-fresh", include_str!("../fixtures/racks/guitar-fresh.json")),
        ("guitar-effects", include_str!("../fixtures/racks/guitar-effects.json")),
        ("guitar-full", include_str!("../fixtures/racks/guitar-full.json")),
        ("vocal", include_str!("../fixtures/racks/vocal.json")),
        (
            "amp-none-with-tone",
            include_str!("../fixtures/racks/amp-none-with-tone.json"),
        ),
        (
            "amp-none-both-sides",
            include_str!("../fixtures/racks/amp-none-both-sides.json"),
        ),
    ];

    #[allow(clippy::unnecessary_wraps)] // a slot holds an Option
    fn fx(uid: &str) -> Option<SavedInsert> {
        Some(SavedInsert {
            uid: uid.to_owned(),
            state: None,
            bypass: false,
        })
    }

    #[test]
    fn every_fixture_rack_round_trips() {
        for (name, json) in FIXTURES {
            let legacy: LegacyRack = serde_json::from_str(json).unwrap_or_else(|e| panic!("{name}: {e}"));
            let rack = Rack::from_legacy(legacy.clone());
            let back = rack.to_legacy().unwrap_or_else(|| panic!("{name} doesn't fit back"));
            assert_eq!(Rack::from_legacy(back.clone()), rack, "{name}: the slots");
            // amp None has no amp to split at, so only there may PRE and POST come back as one side
            if legacy.amp_on || legacy.amp.is_some() || legacy.post.is_empty() {
                assert_eq!(back, legacy, "{name}: today's shape");
            }
            let saved = serde_json::to_string(&rack).unwrap();
            assert_eq!(
                serde_json::from_str::<Rack>(&saved).unwrap(),
                rack,
                "{name}: Next's own file"
            );
        }
    }

    #[test]
    fn slots_are_pre_amp_post() {
        let legacy: LegacyRack = serde_json::from_str(FIXTURES[2].1).unwrap();
        let rack = Rack::from_legacy(legacy);
        let uids: Vec<&str> = rack.slots.iter().flatten().map(|s| s.uid.as_str()).collect();
        assert_eq!(
            uids,
            [
                "builtin:eq",
                "VST3-Example Fuzz-1a2b3c4d-5e6f7a8b",
                AMP_UID,
                "builtin:reverb"
            ]
        );
        assert!(rack.slots[1].as_ref().unwrap().bypass);
        let vocal: LegacyRack = serde_json::from_str(FIXTURES[4].1).unwrap();
        assert!(
            !Rack::from_legacy(vocal)
                .slots
                .iter()
                .flatten()
                .any(|s| s.uid == AMP_UID),
            "amp None: no amp slot"
        );
    }

    #[test]
    fn a_chain_that_does_not_fit_today_has_no_legacy_shape() {
        let mut rack = Rack::from_legacy(serde_json::from_str(FIXTURES[1].1).unwrap());
        rack.slots[5] = fx(AMP_UID);
        assert!(rack.to_legacy().is_none(), "two amps");
        let mut rack = Rack::from_legacy(serde_json::from_str(FIXTURES[1].1).unwrap()); // the amp in slot 0
        for slot in &mut rack.slots[1..8] {
            *slot = fx("builtin:delay");
        }
        assert!(rack.to_legacy().is_none(), "7 after the amp");
        rack.slots[7] = None;
        let legacy = rack.to_legacy().unwrap();
        assert_eq!((legacy.pre.len(), legacy.post.len()), (0, 6));
    }

    #[test]
    fn empty_slots_close_up() {
        let mut rack = Rack::from_legacy(serde_json::from_str(FIXTURES[4].1).unwrap());
        rack.slots[9] = rack.slots[0].take();
        let legacy = rack.to_legacy().unwrap();
        assert_eq!(legacy.pre.len(), 1);
        assert!(!legacy.amp_on);
    }
}
