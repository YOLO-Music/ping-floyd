//! Each picture crosses to the page once (#1602): in a view model on its way there, every data URL is swapped for a
//! short key, and only the ones the page hasn't got go along with it. `apps/web/src/pictures.js` swaps them back.

use std::collections::HashMap;
use std::sync::Arc;

use pf_core::{ChatVm, MessageVm, PeopleVm, RoomVm};

/// The view models with pictures in them.
pub(crate) trait Pictured {
    fn each_picture(&mut self, pass: &mut Pass);
}

/// What the page holds for one view model: the pictures of the last one sent, by where each sits in memory.
#[derive(Default)]
pub(crate) struct Pictures {
    held: HashMap<*const u8, Held>,
    /// The last key given: none is given twice, so two pictures are never mixed up.
    last: u32,
}

/// The `Arc` is kept, so nothing else can come to sit at its address while we know it by that.
type Held = (Arc<str>, Arc<str>); // (picture, key)

/// One view model's pictures being swapped. What it doesn't come across is let go.
pub(crate) struct Pass {
    was: HashMap<*const u8, Held>,
    now: HashMap<*const u8, Held>,
    last: u32,
    /// `(key, picture)`: what the page doesn't have yet.
    new: Vec<(Arc<str>, Arc<str>)>,
}

impl Pictures {
    /// Swaps `vm`'s pictures for their keys and gives back the ones to send with it.
    pub(crate) fn swap(&mut self, vm: &mut impl Pictured) -> Vec<(Arc<str>, Arc<str>)> {
        let mut pass = Pass {
            was: std::mem::take(&mut self.held),
            now: HashMap::new(),
            last: self.last,
            new: Vec::new(),
        };
        vm.each_picture(&mut pass);
        self.held = pass.now;
        self.last = pass.last;
        pass.new
    }
}

impl Pass {
    fn arc(&mut self, pic: &mut Arc<str>) {
        let at = pic.as_ptr();
        if let Some(h) = self.now.get(&at) {
            *pic = h.1.clone();
            return;
        }
        let key = match self.was.remove(&at) {
            Some(h) => h.1,
            None => self.key_of(pic),
        };
        let was = std::mem::replace(pic, key.clone());
        self.now.insert(at, (was, key));
    }

    /// The key of a picture at a new address: pf-core rebuilds a message on each change to it, so the same words may be
    /// one the page has.
    fn key_of(&mut self, pic: &str) -> Arc<str> {
        // the ends first: pictures of one size start alike (the same headers), and comparing whole ones adds up
        let end = &pic.as_bytes()[pic.len().saturating_sub(64)..];
        let same = |h: &&Held| h.0.len() == pic.len() && h.0.as_bytes().ends_with(end) && *h.0 == *pic;
        if let Some(h) = self.now.values().find(same).or_else(|| self.was.values().find(same)) {
            return h.1.clone();
        }
        self.last += 1;
        let key: Arc<str> = self.last.to_string().into();
        self.new.push((key.clone(), pic.into()));
        key
    }

    /// A room emoji's picture is a `String`, copied with every view model: known by its words alone.
    fn string(&mut self, pic: &mut String) {
        let key = self.key_of(pic);
        let was: Arc<str> = std::mem::replace(pic, key.to_string()).into();
        self.now.insert(was.as_ptr(), (was, key));
    }

    fn messages(&mut self, messages: &mut [MessageVm]) {
        for image in messages.iter_mut().filter_map(|m| m.image.as_mut()) {
            self.arc(&mut image.src);
        }
    }
}

impl Pictured for ChatVm {
    fn each_picture(&mut self, pass: &mut Pass) {
        for c in self.channels.iter_mut().chain(&mut self.songs) {
            pass.messages(&mut c.messages);
            pass.messages(&mut c.pins);
        }
        for d in &mut self.dms {
            pass.messages(&mut d.messages);
        }
        for e in &mut self.emoji {
            pass.string(&mut e.pic);
        }
        for s in self.stickers.iter_mut().flatten() {
            if let Some(pic) = &mut s.pic {
                pass.arc(pic);
            }
        }
    }
}

impl Pictured for PeopleVm {
    fn each_picture(&mut self, pass: &mut Pass) {
        let members = self.members.iter_mut().map(|p| &mut p.pic);
        for pic in members.chain(self.offline.iter_mut().map(|p| &mut p.pic)).flatten() {
            pass.arc(pic);
        }
    }
}

impl Pictured for RoomVm {
    fn each_picture(&mut self, pass: &mut Pass) {
        if let Some(pic) = &mut self.pic {
            pass.arc(pic);
        }
    }
}

#[cfg(test)]
mod tests {
    use pf_core::{ChannelVm, ChatVm, Delivery, ImageVm, MessageVm};
    use pf_proto::{Emoji, Ms};

    use super::*;

    fn message(pic: &str) -> MessageVm {
        MessageVm {
            key: "k".into(),
            id: None,
            from: None,
            name: "bob".into(),
            text: "hi".into(),
            ts: Ms(1),
            mine: false,
            edited: false,
            delivery: Delivery::Sent,
            pinned: false,
            reply: None,
            image: Some(ImageVm {
                src: pic.into(),
                w: None,
                h: None,
            }),
            poll: None,
            reactions: Vec::new(),
            fwd: None,
            mentions_me: false,
            file: None,
            riff: None,
            system: false,
        }
    }

    fn chat(pics: &[&str]) -> ChatVm {
        ChatVm {
            channels: vec![ChannelVm {
                name: "g".into(),
                messages: pics.iter().map(|p| message(p)).collect(),
                ..channel()
            }],
            emoji: vec![Emoji {
                name: "pf".into(),
                pic: "data:e".into(),
            }],
            ..ChatVm::default()
        }
    }

    fn channel() -> ChannelVm {
        ChannelVm {
            name: String::new(),
            topic: String::new(),
            was: None,
            messages: Vec::new(),
            read: Ms(0),
            unread: 0,
            mentions: 0,
            typing: Vec::new(),
            pins: Vec::new(),
        }
    }

    /// What `vm` carries to the page after the swap, and the pictures sent along.
    fn sent(table: &mut Pictures, vm: &ChatVm) -> (Vec<String>, Vec<(String, String)>) {
        let mut v = vm.clone();
        let new = table.swap(&mut v);
        let keys = (v.channels.iter().flat_map(|c| &c.messages))
            .filter_map(|m| m.image.as_ref().map(|i| i.src.to_string()))
            .chain(v.emoji.iter().map(|e| e.pic.clone()))
            .collect();
        (keys, new.iter().map(|(k, p)| (k.to_string(), p.to_string())).collect())
    }

    #[test]
    fn a_chat_change_does_not_carry_the_pictures_again() {
        let mut t = Pictures::default();
        let mut vm = chat(&["data:a", "data:b"]);
        let (keys, new) = sent(&mut t, &vm);
        assert_eq!(keys, ["1", "2", "3"]);
        assert_eq!(new.len(), 3);
        vm.channels[0].messages[0].text = "edited".into();
        assert_eq!(sent(&mut t, &vm), (keys.clone(), vec![]));
        // a message pf-core rebuilt has its picture at a new address
        vm.channels[0].messages[1] = message("data:b");
        assert_eq!(sent(&mut t, &vm), (keys, vec![]));
    }

    #[test]
    fn a_dropped_picture_is_let_go_and_another_never_takes_its_key() {
        let mut t = Pictures::default();
        let vm = chat(&["data:a", "data:b"]);
        sent(&mut t, &vm);
        let a = vm.channels[0].messages[0]
            .image
            .as_ref()
            .map(|i| Arc::downgrade(&i.src));
        drop(vm);
        let (keys, new) = sent(&mut t, &chat(&["data:b", "data:c"]));
        assert_eq!(keys, ["2", "4", "3"]);
        assert_eq!(new, [("4".to_owned(), "data:c".to_owned())]);
        assert!(a.is_some_and(|w| w.upgrade().is_none()), "still held");
    }

    #[test]
    fn a_picture_that_comes_back_is_sent_again() {
        let mut t = Pictures::default();
        let vm = chat(&["data:a"]);
        sent(&mut t, &vm);
        // another room, or a reconnect that emptied the chat for a moment: the page let it go too
        sent(&mut t, &ChatVm::default());
        let (keys, new) = sent(&mut t, &vm);
        assert_eq!(new.len(), 2);
        assert_eq!(keys, [new[0].0.clone(), new[1].0.clone()]);
        assert_eq!(new[0].1, "data:a");
    }

    #[test]
    fn two_messages_with_one_picture_share_its_key() {
        let mut t = Pictures::default();
        let vm = chat(&["data:a", "data:a"]);
        let (keys, new) = sent(&mut t, &vm);
        assert_eq!((&keys[0], new.len()), (&keys[1], 2)); // the picture and the emoji
        assert_eq!(sent(&mut t, &vm).1, []);
    }
}
