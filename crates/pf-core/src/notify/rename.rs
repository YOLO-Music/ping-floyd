//! A renamed channel (#667): its bell, mute and what we've already alerted for follow it.
use std::collections::BTreeMap;

use super::{Notifier, Storage};

impl<S: Storage> Notifier<S> {
    /// Moves the channel's level, mute and newest seen message from `from` to `to`. `from` keeps nothing, and `to` nothing
    /// left by an earlier channel of that name.
    pub fn rename(&mut self, url: &str, from: &str, to: &str) {
        if let Some(t) = self.newest.remove(from) {
            self.newest.insert(to.to_owned(), t);
        }
        let mut levels = self.levels(url);
        let (moved, stale) = (levels.remove(from), levels.remove(to));
        if moved.is_some() || stale.is_some() {
            levels.extend(moved.map(|l| (to.to_owned(), l)));
            let map: BTreeMap<&str, &str> = levels.iter().map(|(c, l)| (c.as_str(), l.key())).collect();
            if let Ok(v) = serde_json::to_string(&map) {
                self.st.set(&format!("notify:{url}"), &v);
            }
        }
        let (old, new) = (format!("mute:{url}:{from}"), format!("mute:{url}:{to}"));
        match self.st.get(&old) {
            Some(until) => self.st.set(&new, &until),
            None => self.st.remove(&new), // left by an earlier channel of that name
        }
        self.st.remove(&old);
    }
}
