//! The jam room's strips and the racks its tracks play through.

use crate::platform::Storage;

use super::{
    EngineChange, EngineInput, EngineMix, EngineStrip, JamRack, JamRoute, MAX_STRIPS, Mixer, RackFile, Saved, Slot,
    Strip, from_db, new_input, to_db,
};

impl Mixer {
    /// The jam racks that fit beside the mixer's strips.
    pub(super) fn jam_shown(&self) -> &[Strip] {
        &self.jam[..self.jam.len().min(MAX_STRIPS.saturating_sub(self.strips.len()))]
    }

    fn jam_input(&self, k: usize) -> EngineInput {
        let stem = |k: usize| k as u16;
        match self.jam_routes.get(k) {
            Some(JamRoute::Bus) => EngineInput::Bus(stem(k)),
            // a group rack past the last strip leaves its members as they are
            Some(JamRoute::Into(group)) => (self.jam_shown().iter())
                .position(|s| s.input.id == *group)
                .map_or(EngineInput::Jam(stem(k)), |b| EngineInput::JamInto(stem(k), stem(b))),
            _ => EngineInput::Jam(stem(k)),
        }
    }

    /// Jam rack `k`: stem `k` through its slots, heard and never sent (the engine makes sure of both).
    pub(super) fn jam_strip(&self, k: usize, s: &Strip) -> EngineStrip {
        EngineStrip {
            id: s.id.0,
            input: self.jam_input(k),
            mix: EngineMix {
                trim_db: 0.0,
                fader_db: to_db(s.input.gain),
                pan: s.input.pan.unwrap_or(0.0),
                send: false,
                listen: true,
                solo: false,
                mute: false,
            },
            instrument: false,
            gate: None,
            strong: false,
            auto_level: false,
            slots: (s.slots.iter())
                .map(|x| x.as_ref().map(|x| self.engine_slot(&x.saved)))
                .collect(),
        }
    }

    /// The racks for `tracks` of `song`: a kept track keeps its strip (its plug-ins run on), a new one loads its
    /// saved rack.
    pub(super) fn jam_racks(&mut self, song: &str, mut tracks: Vec<JamRack>, st: &impl Storage) -> Vec<EngineChange> {
        // Jam runs only the tracks that have inserts: a strip is one of 16
        tracks.retain(|t| {
            t.keep
                || t.instrument.is_some()
                || (st.get(&format!("rack:jam-{song}-{}", t.track)))
                    .and_then(|f| serde_json::from_str::<RackFile>(&f).ok())
                    .is_some_and(|f| f.slots.iter().any(Option::is_some))
        });
        // a Bus goes first, so a full mixer leaves out a track's rack before a group's
        tracks.sort_by_key(|t| t.route != JamRoute::Bus);
        let routes: Vec<JamRoute> = tracks.iter().map(|t| t.route.clone()).collect();
        let same = self.jam_routes == routes
            && self.jam.len() == tracks.len()
            && (self.jam.iter().zip(&tracks))
                .all(|(s, t)| s.input.key.as_deref() == Some(&format!("jam-{song}-{}", t.track)));
        self.jam_routes = routes;
        let mut old = std::mem::take(&mut self.jam);
        let mut moved = Vec::new();
        for t in tracks {
            let key = format!("jam-{song}-{}", t.track);
            let kept = old.iter().position(|s| s.input.key.as_deref() == Some(&key));
            let mut strip = if let Some(i) = kept {
                old.swap_remove(i)
            } else {
                let mut input = new_input(t.track, String::new(), false);
                input.key = Some(key);
                self.strip_of(input, st)
            };
            strip.input.name = Some(t.name);
            strip.input.gain = from_db(t.gain_db);
            strip.input.pan = Some(t.pan.clamp(-1.0, 1.0));
            if !t.unplaced && self.seat(&mut strip, t.instrument) {
                moved.push(self.strips.len() + self.jam.len());
            }
            self.jam.push(strip);
        }
        for i in &moved {
            self.save_rack(*i, st);
        }
        if !same || !moved.is_empty() {
            return vec![self.layout()];
        }
        // the same racks: only their volumes and pans
        let n = self.strips.len();
        (self.jam_shown().iter().enumerate())
            .map(|(k, s)| EngineChange::Mix {
                strip: n + k,
                mix: self.jam_strip(k, s).mix,
            })
            .collect()
    }

    /// Whether engine place `i`'s slot `slot` is a jam track's instrument: it stays there while the track plays it.
    pub(super) fn is_instrument(&self, i: usize, slot: usize) -> bool {
        slot == 0 && i >= self.strips.len() && self.place(i).is_some_and(|s| self.has_instrument(s))
    }

    fn has_instrument(&self, s: &Strip) -> bool {
        let uid = s.slots[0].as_ref().map(|x| &x.saved.uid);
        self.plugins.iter().any(|p| p.instrument && Some(&p.uid) == uid)
    }

    /// Puts the track's instrument in `s`'s first slot, its effects after it, and takes out one the track no longer
    /// plays; true when that changed something. One that isn't scanned here stays saved.
    fn seat(&self, s: &mut Strip, uid: Option<String>) -> bool {
        let had = self.has_instrument(s);
        let Some(uid) = uid else {
            if had {
                s.slots[0] = None;
            }
            return had;
        };
        if s.slots[0].as_ref().is_some_and(|x| x.saved.uid == uid) {
            return false;
        }
        if !had {
            let Some(free) = s.slots.iter().position(Option::is_none) else {
                return false; // 15 effects: the track plays its bounce
            };
            s.slots[..=free].rotate_right(1);
        }
        s.slots[0] = Some(Slot {
            saved: Saved {
                uid,
                state: None,
                bypass: false,
            },
            failed: None,
            turns: 0,
        });
        true
    }
}
