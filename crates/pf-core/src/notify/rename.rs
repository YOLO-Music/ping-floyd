//! A renamed channel (#667): its bell, mute and what we've already alerted for follow it.
use super::{Notifier, Storage};

impl<S: Storage> Notifier<S> {
    /// Moves the channel's level, mute and newest seen message from `from` to `to`.
    pub fn rename(&mut self, url: &str, from: &str, to: &str) {
        if let Some(t) = self.newest.remove(from) {
            self.newest.insert(to.to_owned(), t);
        }
        if let Some(level) = self.levels(url).get(from).copied() {
            self.set_level(url, to, level);
        }
        let (old, new) = (format!("mute:{url}:{from}"), format!("mute:{url}:{to}"));
        match self.st.get(&old) {
            Some(until) => self.st.set(&new, &until),
            None => self.st.remove(&new), // left by an earlier channel of that name
        }
        self.st.remove(&old);
    }
}
