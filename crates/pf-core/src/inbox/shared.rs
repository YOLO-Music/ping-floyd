//! What a person's own devices share of the inbox through the account (#625), and how two copies become one: a union
//! that comes out the same in any order, with nothing lost, doubled or back after a delete. Only conversations with an
//! account (`a:<id>`); a guest's, the messages still waiting, pictures and the off switch stay on the device.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{Conv, Data, KEEP, Line, is_account};
use crate::Storage;

/// The most bytes of JSON one conversation may be: the server's 132,000 base64 characters, less the cipher's 16 bytes.
const PLAIN_MAX: usize = 132_000 / 4 * 3 - 16;
/// This app's format. A value with another one, or a field it doesn't know, isn't read and never written over.
const FORMAT: u32 = 1;

/// A message, known by its time in the room, whose it is and its words: rooms give direct messages no id.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SharedLine {
    pub t: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mine: bool,
    pub text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pictured: bool,
}

/// One conversation as the account holds it, inside the seal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Shared {
    format: u32,
    pub key: String,
    name: String,
    /// When the name was last seen (a message's time): the newest wins.
    named: u64,
    /// Deleted up to this message's time.
    gone: u64,
    /// The last block (true) or unblock, and when.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    block: Option<(u64, bool)>,
    /// Oldest first.
    pub lines: Vec<SharedLine>,
}

impl Shared {
    pub(crate) fn read(plain: &str) -> Option<Self> {
        serde_json::from_str(plain)
            .ok()
            .filter(|s: &Self| s.format == FORMAT && is_account(&s.key))
    }

    pub(crate) fn text(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Without its messages: what was deleted and blocked still has to reach the other devices.
    pub(crate) fn bare(mut self) -> Self {
        self.lines.clear();
        self
    }

    /// The newest messages the account has room for; true if some stay on this device only.
    fn fit(&mut self) -> bool {
        let mut left = PLAIN_MAX.saturating_sub(self.clone().bare().text().len());
        let fits = (self.lines.iter().rev())
            .take_while(|l| {
                let size = serde_json::to_string(l).map_or(usize::MAX, |t| t.len() + 1);
                let fits = size <= left;
                left = left.saturating_sub(size);
                fits
            })
            .count();
        let cut = self.lines.len() - fits;
        self.lines.drain(..cut);
        cut > 0
    }
}

/// `inboxIn:<owner> <n>`: what the account brought, until the inbox takes it in. The inbox alone writes `inbox:<owner>`.
fn arrived(owner: &str) -> String {
    format!("inboxIn:{owner} ")
}

/// Leaves `news` for the inbox, under a key of its own (`n`), so nothing the inbox is taking in meanwhile is lost.
pub(crate) fn leave<S: Storage>(st: &S, owner: &str, n: &str, news: &[Shared]) {
    if let Ok(v) = serde_json::to_string(news) {
        st.set(&format!("{}{n}", arrived(owner)), &v);
    }
}

/// `owner`'s history with what arrived, and the keys that was in: the inbox removes them once it has saved.
pub(super) fn with_arrived<S: Storage>(st: &S, owner: &str) -> (Data, Vec<String>) {
    let mut keys = st.keys();
    keys.retain(|k| k.starts_with(&arrived(owner)));
    // read before the history: the inbox saves that first, then removes these
    let news: Vec<Vec<Shared>> = (keys.iter())
        .filter_map(|k| serde_json::from_str(&st.get(k)?).ok())
        .collect();
    let mut data = super::load(st, owner);
    for s in news.iter().flatten() {
        data.unite(s);
    }
    (data, keys)
}

/// Everything of `owner`'s on this device, what just arrived too.
pub(crate) fn on_device<S: Storage>(st: &S, owner: &str) -> Data {
    with_arrived(st, owner).0
}

/// Deletes `owner`'s history from this device. The off switch stays: DMs you turned off don't come back on.
pub(crate) fn wipe<S: Storage>(st: &S, owner: &str) {
    let off = super::load(st, owner).off;
    for k in st.keys() {
        if k.starts_with(&arrived(owner)) {
            st.remove(&k);
        }
    }
    let key = format!("inbox:{owner}");
    if off {
        st.set(&key, r#"{"off":true}"#);
    } else {
        st.remove(&key);
    }
}

impl Data {
    /// Every conversation the account may hold, as much of it as fits; and whether some of it didn't.
    pub(crate) fn shared(&self) -> Vec<(Shared, bool)> {
        let mut keys: Vec<&String> = self
            .convs
            .keys()
            .chain(self.marks.keys())
            .chain(self.blocked.keys())
            .collect();
        keys.sort();
        keys.dedup();
        let none = Conv::default();
        (keys.into_iter().filter(|k| is_account(k)))
            .filter_map(|k| {
                let c = self.convs.get(k).unwrap_or(&none);
                let on = self.blocked.contains_key(k);
                let lines = c.lines.iter().filter(|l| !l.waiting).map(|l| SharedLine {
                    t: l.ts,
                    mine: l.mine,
                    text: l.text.clone(),
                    pictured: l.pictured,
                });
                let mut s = Shared {
                    format: FORMAT,
                    key: k.clone(),
                    name: (self.blocked.get(k).filter(|_| c.name.is_empty()).unwrap_or(&c.name)).clone(),
                    named: c.named,
                    gone: c.gone,
                    block: (on || self.marks.contains_key(k)).then(|| (self.marks.get(k).copied().unwrap_or(0), on)),
                    lines: lines.collect(),
                };
                s.lines.sort();
                let cut = s.fit();
                (s.gone > 0 || s.block.is_some() || !s.lines.is_empty()).then_some((s, cut))
            })
            .collect()
    }

    /// Takes in another device's copy of a conversation. True if it changed anything here.
    pub(crate) fn unite(&mut self, s: &Shared) -> bool {
        let mut changed = false;
        let c = self.convs.entry(s.key.clone()).or_default();
        if (s.named, &s.name) > (c.named, &c.name) {
            (c.named, c.name) = (s.named, s.name.clone());
            changed = true;
        }
        if s.gone > c.gone {
            c.gone = s.gone;
            c.floor = c.floor.max(s.gone);
            changed = true;
        }
        let gone = c.gone;
        c.lines.retain(|l| l.waiting || l.ts > gone);
        for l in s.lines.iter().filter(|l| l.t > gone) {
            let known =
                (c.lines.iter_mut()).find(|h| !h.waiting && h.ts == l.t && h.mine == l.mine && h.text == l.text);
            if let Some(h) = known {
                changed |= l.pictured && !h.pictured;
                h.pictured |= l.pictured;
                continue;
            }
            changed = true;
            self.next += 1;
            c.lines.push(Line {
                id: self.next,
                mine: l.mine,
                text: l.text.clone(),
                ts: l.t,
                waiting: false,
                pictured: l.pictured,
                image: None,
            });
        }
        // by time, what still waits last; two in one millisecond by their words, the same on every device
        c.lines.sort_by(|a, b| {
            let of = |l: &Line| (l.waiting, l.ts, if l.waiting { l.id } else { 0 }, l.mine);
            of(a).cmp(&of(b)).then_with(|| {
                if a.waiting {
                    std::cmp::Ordering::Equal
                } else {
                    a.text.cmp(&b.text)
                }
            })
        });
        c.trim();
        c.unread = c
            .unread
            .min(u32::try_from(c.lines.iter().filter(|l| !l.mine).count()).unwrap_or(u32::MAX));
        if let Some(b) = s.block
            && (self.marks.get(&s.key).copied(), self.blocked.contains_key(&s.key)) < (Some(b.0), b.1)
        {
            self.marks.insert(s.key.clone(), b.0);
            if b.1 {
                self.blocked.insert(s.key.clone(), s.name.clone());
            } else {
                self.blocked.remove(&s.key);
            }
            changed = true;
        }
        changed
    }

    /// The messages only this device has, given how many the account holds of each conversation; `None`: there's
    /// nothing of anyone's here at all.
    pub(crate) fn only_here(&self, held: &BTreeMap<String, usize>) -> Option<usize> {
        let lost = (self.convs.iter())
            .map(|(k, c)| c.lines.len().saturating_sub(held.get(k).copied().unwrap_or(0)))
            .sum();
        (!self.blocked.is_empty() || self.convs.values().any(|c| !c.lines.is_empty())).then_some(lost)
    }
}

impl Conv {
    /// Keeps the newest [`KEEP`] messages; what waits doesn't count.
    pub(super) fn trim(&mut self) {
        let sent = self.lines.iter().filter(|l| !l.waiting).count();
        for l in self.lines.drain(..sent.saturating_sub(KEEP)) {
            self.floor = self.floor.max(l.ts);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::{BTreeMap, BTreeSet};

    use super::*;
    use crate::inbox::Inbox;
    use crate::testing::MemStorage;
    use crate::{Delivery, MessageVm};

    /// The same numbers every run.
    struct Dice(u64);
    impl Dice {
        fn roll(&mut self, n: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) % n
        }
    }

    fn msg(mine: bool, text: &str, ts: u64) -> MessageVm {
        let mut m = crate::store::blank(String::new(), None, "x".into(), text.into(), ts);
        m.mine = mine;
        m.delivery = Delivery::Sent;
        m
    }

    /// The account: a conversation's text and its rev.
    type Rows = BTreeMap<String, (u64, String)>;

    struct Device {
        st: MemStorage,
        inbox: Inbox<MemStorage>,
        /// Off by this much from the room's clock.
        skew: i64,
        /// What it last fetched: another device may write between that and its own write.
        seen: Rows,
        got: BTreeSet<(String, u64, bool, String)>,
    }

    impl Device {
        fn new(skew: i64) -> Self {
            let st = MemStorage::default();
            let mut inbox = Inbox::new(st.clone());
            inbox.set_owner("sam");
            Self {
                st,
                inbox,
                skew,
                seen: Rows::new(),
                got: BTreeSet::new(),
            }
        }

        fn fetch(&mut self, account: &Rows) {
            let news: Vec<Shared> = account.values().map(|(_, t)| Shared::read(t).unwrap()).collect();
            leave(&self.st, "sam", "1", &news);
            self.seen.clone_from(account);
            self.inbox.take_in();
        }

        /// Writes over the rev it saw; refused if another device wrote since. True if it had anything to say.
        fn send(&mut self, account: &mut Rows) -> bool {
            let mut said = false;
            for (s, _) in on_device(&self.st, "sam").shared() {
                let seen = self.seen.get(&s.key).cloned().unwrap_or_default();
                if seen.1 == s.text() {
                    continue;
                }
                said = true;
                if account.get(&s.key).map_or(0, |r| r.0) == seen.0 {
                    let row = (seen.0 + 1, s.text());
                    self.seen.insert(s.key.clone(), row.clone());
                    account.insert(s.key.clone(), row);
                }
            }
            said
        }

        fn lines(&self) -> BTreeSet<(String, u64, bool, String)> {
            (self.inbox.data.convs.iter())
                .flat_map(|(k, c)| c.lines.iter().map(move |l| (k.clone(), l.ts, l.mine, l.text.clone())))
                .collect()
        }

        fn state(&self) -> (Vec<String>, BTreeSet<String>) {
            let d = &self.inbox.data;
            // the whole of it, whatever fits the account
            let mut convs: Vec<String> = (d.convs.iter())
                .map(|(k, c)| {
                    let lines: Vec<_> = c.lines.iter().map(|l| (l.ts, l.mine, &l.text)).collect();
                    format!("{k} {} {} {lines:?}", c.name, c.gone)
                })
                .collect();
            convs.sort();
            (convs, d.blocked.keys().cloned().collect())
        }
    }

    fn settle(devices: &mut [Device], account: &mut Rows) {
        for round in 0.. {
            assert!(round < 10, "they never agree");
            let mut said = false;
            for d in devices.iter_mut() {
                d.fetch(account);
                said |= d.send(account);
            }
            if !said {
                return;
            }
        }
    }

    #[test]
    fn devices_end_the_same_in_any_order_with_nothing_lost_doubled_or_back() {
        for seed in 0..200 {
            let mut dice = Dice(seed);
            let skews = [0, -90_000_000, 90_000_000];
            let mut devices: Vec<_> = (0..2 + dice.roll(2) as usize).map(|i| Device::new(skews[i])).collect();
            let (mut account, mut now) = (Rows::new(), 1_000_000_000_u64);
            // what each delete reached, by the messages' own times
            let mut gone: BTreeMap<String, u64> = BTreeMap::new();
            // some runs pass 500 messages in a conversation
            let burst = if seed % 40 == 0 { 200 } else { 1 };
            for _ in 0..60 {
                now += dice.roll(3); // often the same millisecond
                let key = format!("a:{}", dice.roll(3));
                let n = devices.len() as u64;
                let d = &mut devices[dice.roll(n) as usize];
                let here = now.saturating_add_signed(d.skew);
                match dice.roll(12) {
                    0..=4 => {
                        let hidden = d.inbox.hidden(&key);
                        let floor = d.inbox.conv(&key).map_or(0, |c| c.floor);
                        let mut came = Vec::new();
                        for _ in 0..burst {
                            now += u64::from(burst > 1);
                            let (mine, text) = (dice.roll(2) == 0, ["ok", "yes", "la"][dice.roll(3) as usize]);
                            came.push(msg(mine, text, now));
                            if !hidden && now > floor {
                                d.got.insert((key.clone(), now, mine, text.to_owned()));
                            }
                        }
                        d.inbox.take(&key, "x", &came);
                    }
                    5 => {
                        let last = d.inbox.conv(&key).and_then(|c| c.lines.last().map(|l| l.ts));
                        d.inbox.close(&key);
                        if let Some(last) = last {
                            let g = gone.entry(key).or_default();
                            *g = last.max(*g);
                        }
                    }
                    6 => d.inbox.block(&key, "x", here),
                    7 => d.inbox.unblock(&key, here),
                    8 | 9 => d.fetch(&account),
                    _ => drop(d.send(&mut account)),
                }
            }
            settle(&mut devices, &mut account);
            for d in &devices {
                assert_eq!(d.state(), devices[0].state(), "seed {seed}");
            }
            // every message any device got, but the deleted ones; past 500, the newest
            let mut want: BTreeMap<String, Vec<_>> = BTreeMap::new();
            for l in devices
                .iter()
                .flat_map(|d| d.got.iter().cloned())
                .collect::<BTreeSet<_>>()
            {
                if l.1 > gone.get(&l.0).copied().unwrap_or(0) {
                    want.entry(l.0.clone()).or_default().push(l);
                }
            }
            let want: BTreeSet<_> = (want.into_values())
                .flat_map(|v| v[v.len().saturating_sub(KEEP)..].to_vec())
                .collect();
            assert_eq!(devices[0].lines(), want, "seed {seed}");
            let count: usize = devices[0].inbox.data.convs.values().map(|c| c.lines.len()).sum();
            assert_eq!(count, want.len(), "seed {seed}: none twice");
        }
    }

    #[test]
    fn the_accounts_copy_is_cut_oldest_first_and_no_devices_is() {
        let long = "ж".repeat(1500);
        let (mut a, mut b, mut account) = (Device::new(0), Device::new(0), Rows::new());
        for t in 0..100 {
            let d = if t % 2 == 0 { &mut a } else { &mut b };
            d.inbox.take("a:7", "ann", &[msg(false, &long, 1000 + t)]);
        }
        let both = &mut [a, b];
        settle(both, &mut account);
        let held = Shared::read(&account["a:7"].1).unwrap();
        assert!(account["a:7"].1.len() <= PLAIN_MAX && held.lines.len() > 25);
        assert_eq!(held.lines.last().unwrap().t, 1099);
        assert_eq!(
            held.lines[0].t,
            1100 - held.lines.len() as u64,
            "the newest, with no gaps"
        );
        for d in both {
            let lines = &d.inbox.conv("a:7").unwrap().lines;
            assert!(lines.len() >= 50, "its own all stay");
            assert!(
                (1000..1100)
                    .rev()
                    .take(held.lines.len())
                    .all(|t| lines.iter().any(|l| l.ts == t))
            );
        }
    }

    #[test]
    fn a_later_unblock_wins_from_a_device_whose_clock_is_behind() {
        let (mut a, mut b, mut account) = (Device::new(0), Device::new(0), Rows::new());
        a.inbox.block("a:7", "ann", 9_000_000);
        a.send(&mut account);
        b.fetch(&account);
        assert!(b.inbox.hidden("a:7") && b.inbox.blocked()["a:7"] == "ann");
        b.inbox.unblock("a:7", 5);
        b.send(&mut account);
        a.fetch(&account);
        assert!(!a.inbox.hidden("a:7"));
        assert_eq!(a.state(), b.state());
    }

    #[test]
    fn what_waits_a_guests_and_a_picture_stay_on_the_device() {
        let (mut a, mut account) = (Device::new(0), Rows::new());
        a.inbox.take("one g:1", "guest", &[msg(false, "from a guest", 5)]);
        let mut m = msg(false, "look", 6);
        m.image = Some(crate::ImageVm {
            src: "data:image/gif;base64,AAAA".into(),
            w: None,
            h: None,
        });
        a.inbox.take("a:7", "ann", &[m]);
        a.inbox.queue("a:7", "not sent yet", u64::MAX);
        a.send(&mut account);
        assert_eq!(account.len(), 1);
        let text = &account["a:7"].1;
        assert!(text.contains("look") && !text.contains("not sent yet") && !text.contains("base64"));
        // another device's news keeps the picture on screen, and what waits last
        let mut b = Device::new(0);
        b.fetch(&account);
        assert!(b.inbox.conv("a:7").unwrap().lines[0].pictured);
        assert_eq!(b.inbox.unread(), 0, "counted where it came");
        b.inbox.take("a:7", "ann", &[msg(true, "nice", 7)]);
        b.send(&mut account);
        a.fetch(&account);
        let lines = &a.inbox.conv("a:7").unwrap().lines;
        assert!(lines[0].image.is_some());
        assert_eq!(
            lines.iter().map(|l| &l.text[..]).collect::<Vec<_>>(),
            ["look", "nice", "not sent yet"]
        );
        // a delete reaches what was sent only, by the room's times
        a.inbox.close("a:7");
        assert_eq!(a.inbox.conv("a:7").unwrap().gone, 7);
    }

    #[test]
    fn a_newer_format_or_an_unknown_field_is_not_read() {
        let s = r#"{"format":1,"key":"a:7","name":"ann","named":1,"gone":0,"lines":[]}"#;
        assert!(Shared::read(s).is_some());
        assert!(Shared::read(&s.replace("\"format\":1", "\"format\":2")).is_none());
        assert!(Shared::read(&s.replace("\"gone\"", "\"pinned\":1,\"gone\"")).is_none());
        assert!(Shared::read(&s.replace("a:7", "one g:7")).is_none());
    }

    #[test]
    fn removing_it_keeps_the_off_switch() {
        let mut a = Device::new(0);
        a.inbox.take("a:7", "ann", &[msg(false, "hi", 5)]);
        a.inbox.set_off(true);
        leave(&a.st, "sam", "9", &[]);
        wipe(&a.st, "sam");
        let mut again = Inbox::new(a.st.clone());
        again.set_owner("sam");
        assert!(again.off() && again.conv("a:7").is_none());
        assert!(!a.st.keys().iter().any(|k| k.starts_with("inboxIn:")));
    }

    #[test]
    fn only_an_accounts_conversation_leaves_the_device_and_one_under_an_old_key_still_opens() {
        let st = MemStorage::default();
        // as saved before someone with no `who` was only their connection (#1565)
        let old = r#"{"convs":{"den bo":{"name":"bo","unread":1,"lines":[{"id":1,"mine":false,"text":"from before","ts":5}]}},"blocked":{"den max":"max"},"next":1}"#;
        st.set("inbox:sam", old);
        let mut i = Inbox::new(st.clone());
        i.set_owner("sam");
        i.take("den #4 bo", "bo", &[msg(false, "by connection", 6)]);
        i.take("a:80 g:1", "guest", &[msg(false, "in a room at a host called a", 7)]);
        i.take("a:7", "ann", &[msg(false, "hi", 8)]);
        let i = Inbox::new(st.clone());
        assert!(i.list().is_empty(), "not the signed-out inbox's");
        let mut i = i;
        i.set_owner("sam");
        assert_eq!(i.list().len(), 4);
        i.open("den bo", "bo");
        assert_eq!(i.conv("den bo").unwrap().lines[0].text, "from before");
        assert!(i.blocked().contains_key("den max"), "still listed, to let back");
        let sent = on_device(&st, "sam").shared();
        assert_eq!(sent.iter().map(|(s, _)| s.key.as_str()).collect::<Vec<_>>(), ["a:7"]);
    }
}
