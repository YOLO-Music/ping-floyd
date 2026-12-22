//! An admin renamed a channel (#667): what we keep under its old name moves to the new one, before the new list arrives.
use super::{BTreeMap, Clock, Identity, ReadStore, Socket, Store, Voice};

impl<S: Socket, C: Clock, I: Identity, R: ReadStore> Store<S, C, I, R> {
    pub(super) fn channel_renamed(&mut self, from: &str, to: &str, voice: bool) {
        if voice {
            // we stay in it: nothing is sent and our calls (by member) go on
            for v in [&mut self.voice, &mut self.voice_back] {
                if v.as_deref() == Some(from) {
                    *v = Some(to.to_owned());
                }
            }
            for m in self.raw.iter_mut().chain(&mut self.ghosts) {
                if matches!(&m.voice, Voice::In(c) if c == from) {
                    m.voice = Voice::In(to.to_owned());
                }
            }
            self.paint_people();
        } else {
            if let Some(c) = self.chat.channels.iter_mut().find(|c| c.name == from) {
                to.clone_into(&mut c.name);
                // every earlier name, oldest first, a line each (names have none): the app moves from whichever it last saw,
                // and two renames can land before it looks
                c.was = Some(match c.was.take() {
                    Some(earlier) => format!("{earlier}\n{from}"),
                    None => from.to_owned(),
                });
            }
            move_key(&mut self.reads, from, to);
            move_key(&mut self.read_out, from, to);
            for set in [&mut self.guessed, &mut self.pins_known] {
                set.remove(to);
                if set.remove(from) {
                    set.insert(to.to_owned());
                }
            }
            for ((_, c), _) in &mut self.typing {
                if c == from {
                    to.clone_into(c);
                }
            }
            self.save_reads();
        }
    }
}

/// `from`'s value under `to`; an earlier channel of that name's is dropped.
fn move_key<V>(map: &mut BTreeMap<String, V>, from: &str, to: &str) {
    map.remove(to);
    if let Some(v) = map.remove(from) {
        map.insert(to.to_owned(), v);
    }
}
