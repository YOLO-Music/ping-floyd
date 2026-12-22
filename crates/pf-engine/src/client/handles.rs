//! The handles other threads hold: the jam room's, the call's audio and friends' voices.

use super::{CallReader, DeviceState, FriendWriter, Friends, JamHandle, lock, send};
use crate::shm::{DEVICE_OPENING, DEVICE_RUNNING};
use crate::wire::Request;
use pf_audio::Level;
use std::sync::atomic::Ordering::{Acquire, Relaxed};
use std::sync::{Arc, PoisonError};

impl JamHandle {
    /// Sends a request the way `Client::send` does (kept for a restart: the last `JamSong` and `JamLoop`).
    pub fn send(&self, request: &Request) {
        send(&self.inner, &self.shared, &self.notices, request);
    }

    /// The jam song's playhead (samples at 48 kHz, after the last block the engine played) and whether it plays.
    pub fn position(&self) -> (f64, bool) {
        let pos = self.shared.jam_pos.load(Relaxed) as f64;
        (pos, self.shared.jam_playing.load(Relaxed) != 0)
    }

    /// An engine is up to take requests: none between a crash and the restart, nor once the client gave up.
    pub fn running(&self) -> bool {
        lock(&self.inner).stdin.is_some()
    }

    /// Whether the engine's device runs: only then is a take recorded. `None`: no engine is up ([`Self::running`]).
    pub fn device(&self) -> Option<DeviceState> {
        let g = lock(&self.inner);
        g.stdin.as_ref()?;
        Some(match self.shared.device.load(Acquire) {
            DEVICE_RUNNING => DeviceState::Running,
            DEVICE_OPENING => DeviceState::Opening,
            _ => DeviceState::Closed,
        })
    }

    /// How many engines ended by themselves (a crash, a hang) so far. One that did took the transport with it: the
    /// next starts stopped. Counted before its takes' `.done` are written.
    pub fn ended(&self) -> u32 {
        lock(&self.inner).ended
    }

    /// The song's files the engine couldn't read since the last ask: it plays silence for them.
    pub fn unread(&self) -> Vec<std::path::PathBuf> {
        std::mem::take(&mut lock(&self.inner).unread)
    }

    /// Strip `strip`'s inserts as they are now, to run a file through ([`crate::Rack::render`]); `None` with none on.
    /// shortcut: a knob turned in a plug-in's own window counts from the engine's next look, up to 2 s later.
    pub fn rack(&self, strip: usize) -> Option<crate::Rack> {
        let slots: Vec<_> = (lock(&self.inner).state.strips.get(strip)?.slots.iter().flatten())
            .filter(|s| !s.bypass)
            .cloned()
            .collect();
        (!slots.is_empty()).then(|| crate::Rack::new(Arc::clone(&self.program), slots))
    }

    /// A strip's levels, as `Client::strip_level`, for the jam Console's meters: from peaks of their own, so the
    /// Console and the mixer don't take each other's.
    pub fn strip_level(&self, strip: usize) -> Option<Level> {
        self.shared.meters.jam_strip(strip)
    }

    /// The jam song's peak after its own level ([`Request::SongOut`]) since the last read, linear (for one meter).
    pub fn song_peak(&self) -> f32 {
        self.shared.meters.song_peak()
    }

    /// A strip's RMS after its fader, its peaks left to the meters (the jam room's No signal).
    pub fn strip_rms(&self, strip: usize) -> Option<f32> {
        self.shared.meters.strip_rms(strip)
    }
}

impl CallReader {
    pub(super) fn ring(&self) -> &crate::shm::Ring {
        (self.ring)(&self.shared)
    }

    /// Reads up to `out.len()` samples; returns how many.
    pub fn read(&mut self, out: &mut [f32]) -> usize {
        self.ring().pop(out)
    }

    /// Samples waiting: never more than the ring holds, whatever the engine wrote.
    pub fn available(&self) -> usize {
        self.ring().available()
    }
}

impl Friends {
    /// Claims a free slot for a received track; `None` when all `FRIENDS` are taken. It plays silent until
    /// [`Friends::set_gain`] says otherwise.
    pub fn claim(&self) -> Option<FriendWriter> {
        let mut used = self.used.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = used.iter().position(|u| !u)?;
        used[slot] = true;
        Some(FriendWriter {
            friends: self.clone(),
            slot,
        })
    }

    /// Sets a slot's gain (linear; 0 silences it).
    pub fn set_gain(&self, slot: usize, gain: f32) {
        if let Some(f) = self.shared.friends.get(slot) {
            f.gain.store(gain.max(0.0).to_bits(), Relaxed);
        }
    }

    /// A slot's peak before its gain since the last read, for the speaking ring; reading starts it over.
    pub fn take_peak(&self, slot: usize) -> f32 {
        self.shared
            .friends
            .get(slot)
            .map_or(0.0, |f| f32::from_bits(f.peak.swap(0, Relaxed)))
    }
}

impl FriendWriter {
    /// Its slot, for [`Friends::set_gain`] and [`Friends::take_peak`].
    pub fn slot(&self) -> usize {
        self.slot
    }

    /// Queues all of `samples` (whole frames), or none when there isn't room (the engine fell behind).
    pub fn write(&mut self, samples: &[f32]) -> bool {
        self.friends.shared.friends[self.slot].ring.push(samples)
    }

    /// Samples queued and not yet played.
    pub fn queued(&self) -> usize {
        self.friends.shared.friends[self.slot].ring.available()
    }
}

impl Drop for FriendWriter {
    fn drop(&mut self) {
        self.friends.set_gain(self.slot, 0.0);
        let mut used = self.friends.used.lock().unwrap_or_else(PoisonError::into_inner);
        used[self.slot] = false;
    }
}
