//! Cutting a strip's sound at once, ahead of the rebuild that removes it.

use super::{Cut, Mutes};
use crate::wire::{MixSpec, Request};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, mpsc};

impl Mutes {
    pub(super) fn new(layouts: mpsc::Sender<Vec<Cut>>) -> Self {
        Self {
            strips: Vec::new(),
            layouts,
        }
    }

    pub(super) fn read(&mut self, request: &Request) {
        let off = |mix: &MixSpec| mix.mute || !mix.send;
        match request {
            Request::Mix { strip, mix } => {
                if let Some((_, cut)) = self.strips.get(*strip) {
                    cut.store(off(mix), Relaxed);
                }
            }
            Request::Strips { strips } => {
                let mut old = std::mem::take(&mut self.strips);
                for new in strips {
                    let was = old.iter().position(|(id, _)| *id == new.id);
                    let cut = was.map_or_default(|j| old.remove(j).1);
                    cut.store(off(&new.mix), Relaxed);
                    self.strips.push((new.id, cut));
                }
                for (_, cut) in old {
                    cut.store(true, Relaxed);
                }
                let _ = (self.layouts).send(self.strips.iter().map(|(_, c)| Arc::clone(c)).collect());
            }
            _ => {}
        }
    }
}
