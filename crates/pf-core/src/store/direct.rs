//! Direct messages.

use pf_proto::{ClientMsg, DirectMessage, Dm, MemberId, Src};

use super::{SEND_DEADLINE, Store, blank, pic_ok};
use crate::platform::{Clock, Identity, ReadStore, Socket};
use crate::vm::{Delivery, DmVm, Event, ImageVm};

impl<S: Socket, C: Clock, I: Identity, R: ReadStore> Store<S, C, I, R> {
    /// The conversation's ×: it and what it was still waiting to resend are gone.
    pub(super) fn close_dm(&mut self, with: &MemberId) {
        let Some(i) = self.chat.dms.iter().position(|d| &d.with == with) else {
            return;
        };
        let d = self.chat.dms.remove(i);
        let gone: Vec<String> = self
            .dm_outgoing
            .iter()
            .filter(|(_, (k, _))| d.messages.iter().any(|m| m.key == *k))
            .map(|(n, _)| n.clone())
            .collect();
        for n in gone {
            self.dm_outgoing.remove(&n);
            self.deadlines.retain(|(d, _)| *d != n);
        }
    }

    pub(super) fn forward_dm(&mut self, to: MemberId, src: Src) {
        let dm = Dm {
            to,
            text: None,
            image: None,
            w: None,
            h: None,
            src: Some(src),
            nonce: None,
        };
        self.change(&ClientMsg::Dm(dm));
    }

    // ---- direct messages ----

    /// The conversation with `with`, made if it isn't open yet.
    pub(super) fn dm_at(&mut self, with: &MemberId) -> usize {
        if let Some(i) = self.chat.dms.iter().position(|d| &d.with == with) {
            return i;
        }
        let name = self
            .raw
            .iter()
            .find(|m| &m.id == with)
            .map_or_default(|m| m.name.clone());
        self.chat.dms.push(DmVm {
            with: with.clone(),
            name,
            messages: Vec::new(),
            unread: 0,
            gone: false,
        });
        self.chat.dms.len() - 1
    }

    pub(super) fn send_dm(
        &mut self,
        to: MemberId,
        text: String,
        image: Option<String>,
        w: Option<u32>,
        h: Option<u32>,
    ) {
        if (text.trim().is_empty() && image.is_none()) || image.as_deref().is_some_and(|i| !pic_ok(i)) {
            return;
        }
        let i = self.dm_at(&to);
        if self.chat.dms[i].gone {
            self.event(Event::Notice("They left the room.".into()));
            return;
        }
        let online = self.is_joined();
        if !online {
            self.event(Event::Notice("Not connected to the room.".into()));
        }
        self.nonce += 1;
        let nonce = format!("n{}", self.nonce);
        self.dm_seq += 1;
        let (name, me, ts) = (self.my_name(), self.room.me.clone(), self.clock.now_ms());
        let key = format!("d{}", self.dm_seq);
        let mut row = blank(key.clone(), me, name, text.clone(), ts);
        row.delivery = if online { Delivery::Pending } else { Delivery::Failed };
        row.image = image.clone().map(|src| ImageVm { src: src.into(), w, h });
        self.chat.dms[i].messages.push(row);
        let dm = Dm {
            to,
            text: Some(text),
            image,
            w,
            h,
            src: None,
            nonce: Some(nonce.clone()),
        };
        if online {
            self.deadlines
                .push((nonce.clone(), Box::pin(self.clock.sleep(SEND_DEADLINE))));
            self.send(&ClientMsg::Dm(dm.clone()));
        }
        self.dm_outgoing.insert(nonce, (key, dm));
    }

    pub(super) fn retry_dm(&mut self, to: &MemberId, key: &str) {
        if !self.is_joined() {
            self.event(Event::Notice("Not connected to the room.".into()));
            return;
        }
        let Some(d) = self.chat.dms.iter_mut().find(|d| &d.with == to) else {
            return;
        };
        // checked before anything is taken out: the row and its text stay Not sent
        if d.gone {
            self.event(Event::Notice("They left the room.".into()));
            return;
        }
        let Some(i) = d
            .messages
            .iter()
            .position(|m| m.key == key && m.delivery == Delivery::Failed)
        else {
            return;
        };
        let old = d.messages.remove(i);
        let nonce = self
            .dm_outgoing
            .iter()
            .find(|(_, (k, _))| *k == old.key)
            .map(|(n, _)| n.clone());
        let dm = nonce.and_then(|n| self.dm_outgoing.remove(&n)).map(|(_, d)| d);
        let (text, image, w, h) = dm.map_or((old.text, None, None, None), |d| {
            (d.text.unwrap_or_default(), d.image, d.w, d.h)
        });
        self.send_dm(to.clone(), text, image, w, h);
    }

    /// A direct message from the room: ours (echoed, or sent from another device) or theirs.
    pub(super) fn dm(&mut self, msg: &DirectMessage, nonce: Option<&str>) {
        let mine = Some(&msg.from) == self.room.me.as_ref();
        let with = if mine { msg.to.clone() } else { msg.from.clone() };
        let i = self.dm_at(&with);
        let pending = nonce.and_then(|n| self.dm_outgoing.remove(n)).map(|(k, _)| k);
        if let Some(n) = nonce {
            self.deadlines.retain(|(d, _)| d != n);
        }
        let d = &mut self.chat.dms[i];
        let mut row = blank(
            String::new(),
            Some(msg.from.clone()),
            msg.name.clone(),
            msg.text.clone(),
            msg.ts.0,
        );
        row.mine = mine;
        row.image = msg.image.clone().map(|src| ImageVm {
            src: src.into(),
            w: msg.w,
            h: msg.h,
        });
        let slot = pending.and_then(|k| d.messages.iter().position(|m| m.key == k));
        if let Some(s) = slot {
            row.key.clone_from(&d.messages[s].key);
            d.messages[s] = row;
        } else {
            self.dm_seq += 1;
            row.key = format!("d{}", self.dm_seq);
            d.messages.push(row);
            if !mine {
                d.unread += 1;
            }
        }
    }

    /// A conversation left from before the ids started over goes on with the same friend once they're here, by who they
    /// are: a name can be someone else's by now. Without that (an older server) it stays readable, but can't be sent.
    pub(super) fn find_dms(&mut self) {
        for (stand_in, who) in self.lost_dms.clone() {
            let Some(id) = (who.as_ref())
                .and_then(|who| self.raw.iter().find(|m| m.who.as_ref() == Some(who)))
                .map(|m| m.id.clone())
            else {
                continue;
            };
            self.lost_dms.remove(&stand_in);
            let Some(i) = self.chat.dms.iter().position(|d| d.with == stand_in) else {
                continue; // closed meanwhile
            };
            let old = self.chat.dms.remove(i);
            for (_, dm) in self.dm_outgoing.values_mut().filter(|(_, dm)| dm.to == stand_in) {
                dm.to = id.clone();
            }
            let i = self.dm_at(&id);
            self.chat.dms[i].messages.extend(old.messages);
        }
    }

    /// A conversation's name follows the roster; one with someone who left is over.
    pub(super) fn paint_dms(&mut self) {
        for d in &mut self.chat.dms {
            match self.raw.iter().find(|m| m.id == d.with) {
                Some(m) => {
                    d.name.clone_from(&m.name);
                    d.gone = false;
                }
                None => d.gone = !self.ghosts.iter().any(|g| g.id == d.with),
            }
        }
    }
}
