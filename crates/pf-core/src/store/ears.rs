//! Your own mix of each friend across launches: today's `people` (`{name: {volume, muted, shareVolume, shareMuted,
//! guitarVolume, guitarMuted}}`, `renderer/voice.ts`), so today's app and the account read the same value.
use serde_json::{Map, Value, json};

use super::{BTreeMap, Clock, Ears, Identity, ReadStore, Socket, Store};

impl<S: Socket, C: Clock, I: Identity, R: ReadStore> Store<S, C, I, R> {
    /// Read at every join: a sign-in may have brought the account's.
    pub(super) fn ears_load(&mut self) {
        if let Some(text) = self.saved_reads.people() {
            self.ears = (parse(&text).iter())
                .map(|(name, p)| (name.to_lowercase(), ears_of(p)))
                .collect::<BTreeMap<_, _>>();
        }
    }

    /// Our mix of whoever has this name: an account's devices share it.
    pub(super) fn ears_for(&self, name: &str) -> Ears {
        self.ears.get(&name.to_lowercase()).copied().unwrap_or_default()
    }

    pub(super) fn ears_set(&mut self, name: &str, ears: Ears) {
        self.ears.insert(name.to_lowercase(), ears);
        self.ears_change(|all| {
            all.retain(|n, _| n.to_lowercase() != name.to_lowercase());
            all.insert(name.to_owned(), json_of(ears));
        });
    }

    /// Someone here renamed themselves: they keep the mix set for them.
    pub(super) fn ears_renamed(&mut self, from: &str, to: &str) {
        let (old, new) = (from.to_lowercase(), to.to_lowercase());
        if self.ears.contains_key(&new) && new != old {
            return;
        }
        let Some(ears) = self.ears.remove(&old) else { return };
        self.ears.insert(new, ears);
        // a room kept live in the background may have another person of that name
        if self.req.as_ref().is_some_and(|r| r.lite.is_none()) {
            self.ears_change(|all| {
                all.retain(|n, _| n.to_lowercase() != old);
                all.insert(to.to_owned(), json_of(ears));
            });
        }
    }

    /// Changes one person in what is kept now, so what a sync brought for the others stays.
    fn ears_change(&self, change: impl FnOnce(&mut Map<String, Value>)) {
        let mut all = parse(&self.saved_reads.people().unwrap_or_default());
        change(&mut all);
        self.saved_reads.keep_people(&Value::Object(all).to_string());
    }
}

/// A bad saved value: everyone at 100%.
fn parse(text: &str) -> Map<String, Value> {
    serde_json::from_str(text).unwrap_or_default()
}

fn ears_of(p: &Value) -> Ears {
    #[allow(clippy::cast_possible_truncation)] // 0 to 1
    let level = |k: &str| p[k].as_f64().map_or(1.0, |v| v.clamp(0.0, 1.0) as f32);
    let on = |k: &str| p[k] == true;
    Ears {
        volume: level("volume"),
        muted: on("muted"),
        instrument_volume: level("guitarVolume"),
        instrument_muted: on("guitarMuted"),
        share_volume: level("shareVolume"),
        share_muted: on("shareMuted"),
    }
}

fn json_of(e: Ears) -> Value {
    // 0.7, not the f32's 0.699999988…; six places keep the quietest step of a dB fader
    let level = |v: f32| (f64::from(v.clamp(0.0, 1.0)) * 1e6).round() / 1e6;
    json!({
        "volume": level(e.volume), "muted": e.muted,
        "shareVolume": level(e.share_volume), "shareMuted": e.share_muted,
        "guitarVolume": level(e.instrument_volume), "guitarMuted": e.instrument_muted,
    })
}
