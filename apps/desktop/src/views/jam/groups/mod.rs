//! Track groups (#672): a header over some tracks, folded per person; volume, mute, solo and arm for all of them.
//! The room keeps the group (`{do:'group'}`); the tracks of one sit together in the song.

mod head;
mod linked;
mod paint;
#[cfg(test)]
mod window_tests;

use std::collections::BTreeSet;

use gpui::{Context, Modifiers, Window};
use pf_core::SlotAt;
use pf_core::jam::state::JamCmd;
use serde_json::{Value, json};

use super::mix::rack_key;
use super::model::{Row, Song, Track, mute_op, rows, volume_db, volume_op};
use super::track::{COLOR_NAMES, Naming};
use super::{COLORS, JamView};
use crate::widgets::MenuItem;

pub(super) use head::group_mark;
pub(super) use linked::{linked, peer_drags};
pub(super) use paint::paint_groups;

/// A group header being dragged: `y` the pointer in the tracks, `grab` down the header.
pub(super) struct GroupLift {
    pub id: Value,
    pub y: f32,
    pub grab: f32,
    pub moved: bool,
}

/// A group's header: two lines (name, then M S R and the fader); folded, it is also the group's lane.
pub const HEAD_H: f32 = 52.0;
/// The room's most and least a fader goes (dB); the least stops short of silence, which would lose the balance.
const TOP_DB: f64 = 6.0;
const LOW_DB: f64 = -59.5;

#[derive(Debug, Clone, PartialEq)]
pub struct TrackGroup {
    pub id: Value,
    pub name: String,
    pub color: usize,
    pub tracks: Vec<Value>,
    /// Your own view: the view sets it after reading the song.
    pub folded: bool,
    /// Region edits on one member go to the others (yours, like the fold).
    pub linked: bool,
}

impl TrackGroup {
    pub fn hex(&self) -> u32 {
        COLORS[self.color % COLORS.len()]
    }
}

pub fn groups_of(song: &Value) -> Vec<TrackGroup> {
    let list = song.get("groups").and_then(Value::as_array);
    list.into_iter()
        .flatten()
        .map(|g| TrackGroup {
            id: g.get("id").cloned().unwrap_or(Value::Null),
            name: g.get("name").and_then(Value::as_str).unwrap_or("Group").to_owned(),
            color: g.get("color").and_then(Value::as_u64).map_or(0, |c| c as usize),
            tracks: g.get("tracks").and_then(Value::as_array).cloned().unwrap_or_default(),
            folded: false,
            linked: true,
        })
        .collect()
}

impl Song {
    /// The group of track `i`, by its place in `groups`.
    pub fn group_at(&self, i: usize) -> Option<usize> {
        let id = &self.tracks.get(i)?.id;
        self.groups.iter().position(|g| g.tracks.contains(id))
    }

    pub fn members(&self, g: &TrackGroup) -> Vec<&Track> {
        self.tracks.iter().filter(|t| g.tracks.contains(&t.id)).collect()
    }

    /// Where each group's header is: `(group, y, h)` in the tracks, above its first track's row.
    pub fn group_heads(&self, rows: &[Row]) -> Vec<(usize, f32, f32)> {
        (0..rows.len().min(self.tracks.len()))
            .filter_map(|i| {
                let k = self.group_at(i)?;
                if i > 0 && self.group_at(i - 1) == Some(k) {
                    return None;
                }
                Some((k, rows[i].y - HEAD_H, HEAD_H))
            })
            .collect()
    }

    /// The group whose header and rows hold height `y`.
    fn group_under(&self, rows: &[Row], y: f32) -> Option<usize> {
        self.group_heads(rows).into_iter().find_map(|(k, top, h)| {
            let bottom = (rows.iter().enumerate())
                .filter(|(i, _)| self.group_at(*i) == Some(k))
                .map(|(_, r)| r.y + r.h)
                .fold(top + h, f32::max);
            (y >= top && y < bottom).then_some(k)
        })
    }
}

/// Where a group's fader at `to` dB takes each member (`dbs`: theirs now; a silent one stays silent): every one by the
/// same amount, stopped for all when one reaches an end.
pub(super) fn group_gains(dbs: &[f64], to: f64) -> Vec<Option<f64>> {
    let heard = || dbs.iter().copied().filter(|d| *d > -60.0);
    let (hi, lo) = (heard().fold(f64::MIN, f64::max), heard().fold(f64::MAX, f64::min));
    if hi < lo {
        return vec![None; dbs.len()];
    }
    let by = (to - hi).min(TOP_DB - hi).max((LOW_DB - lo).min(0.0));
    dbs.iter()
        .map(|d| (*d > -60.0 && by != 0.0).then_some(d + by))
        .collect()
}

/// The ids in `ids` with the block `block` moved before what was `rest[at]`.
fn moved_block(ids: &[Value], block: &[Value], at: usize) -> Vec<Value> {
    let mut rest: Vec<Value> = ids.iter().filter(|i| !block.contains(i)).cloned().collect();
    let at = at.min(rest.len());
    rest.splice(at..at, block.iter().cloned());
    rest
}

impl JamView {
    fn group_key(&self, id: &Value) -> String {
        format!("{}:{id}", self.song_id.as_deref().unwrap_or_default())
    }

    /// The song as the view shows it.
    pub(super) fn parsed(&self, v: &Value) -> std::rc::Rc<Song> {
        let mut song = Song::from_json(v);
        self.fold_groups(&mut song);
        std::rc::Rc::new(song)
    }

    fn fold_groups(&self, song: &mut Song) {
        for g in &mut song.groups {
            g.linked = !self.unlinked_groups.contains(&self.group_key(&g.id));
            g.folded = self.folded_groups.contains(&self.group_key(&g.id));
        }
    }

    pub(super) fn toggle_fold(&mut self, id: &Value, cx: &mut Context<Self>) {
        let key = self.group_key(id);
        if !self.folded_groups.remove(&key) {
            self.folded_groups.insert(key);
        }
        if let Some(s) = self.song.clone() {
            let mut s = (*s).clone();
            self.fold_groups(&mut s);
            self.song = Some(std::rc::Rc::new(s));
        }
        cx.notify();
    }

    fn group_send(&self, op: Value) {
        if !self.read_only() {
            self.send(JamCmd::Op(op));
        }
    }

    /// A press on a track's head picks it: ⌘/Ctrl adds or drops one, Shift takes the run from the last one pressed.
    pub(super) fn select_head(&mut self, id: &str, mods: Modifiers, cx: &gpui::App) {
        let Some(s) = self.song.clone() else { return };
        let ids: Vec<String> = s.tracks.iter().map(|t| t.id.to_string()).collect();
        let last = self
            .track
            .clone()
            .unwrap_or_else(|| ids.first().cloned().unwrap_or_default());
        if mods.secondary(cx) {
            if self.heads.is_empty() {
                self.heads.insert(last);
            }
            if !self.heads.remove(id) {
                self.heads.insert(id.to_owned());
            }
        } else if mods.shift {
            let at = |x: &str| ids.iter().position(|i| i == x).unwrap_or(0);
            let (a, b) = (at(&last), at(id));
            self.heads = ids[a.min(b)..=a.max(b)].iter().cloned().collect();
        } else if !self.heads.contains(id) {
            self.heads.clear();
        }
    }

    /// The tracks ⌘/Ctrl+G and "Group tracks" take: the headers picked, else the one picked.
    fn picked_heads(&self) -> Vec<Value> {
        let Some(s) = self.song.as_deref() else {
            return Vec::new();
        };
        let one = self.picked_track(s);
        (s.tracks.iter().enumerate())
            .filter(|(i, t)| {
                let id = t.id.to_string();
                if self.heads.is_empty() {
                    *i == one
                } else {
                    self.heads.contains(&id)
                }
            })
            .map(|(_, t)| t.id.clone())
            .collect()
    }

    pub(super) fn group_picked(&mut self, cx: &mut Context<Self>) {
        let ids = self.picked_heads();
        let Some(s) = self.song.as_deref() else { return };
        if ids.is_empty() {
            return;
        }
        let color = s.groups.len() % COLORS.len();
        self.group_send(json!({ "do": "group", "tracks": ids, "color": color }));
        self.heads.clear();
        cx.notify();
    }

    pub(super) fn ungroup(&self, id: &Value) {
        self.group_send(json!({ "do": "group", "group": id, "tracks": [] }));
    }

    /// The group's fader: every member by the same dB (one undo step, and one more move of the same drag joins it).
    pub(super) fn group_volume(&mut self, id: &Value, to: f64) {
        let Some(s) = self.song.as_deref() else { return };
        let Some(g) = s.groups.iter().find(|g| g.id == *id) else {
            return;
        };
        let members = s.members(g);
        let dbs: Vec<f64> = members.iter().map(|t| volume_db(t)).collect();
        let ops: Vec<Value> = (members.iter().zip(group_gains(&dbs, to)))
            .filter_map(|(t, db)| {
                let mut op = volume_op(t, db?);
                op["group"] = id.clone();
                Some(op)
            })
            .collect();
        if !self.read_only() {
            self.ops(ops);
        }
    }

    /// M: everyone's, on every member; off again when all are muted.
    pub(super) fn group_mute(&mut self, id: &Value) {
        let Some(s) = self.song.as_deref() else { return };
        let Some(g) = s.groups.iter().find(|g| g.id == *id) else {
            return;
        };
        let members = s.members(g);
        let all = members.iter().all(|t| t.mute);
        if !self.read_only() {
            self.ops(members.iter().filter(|t| t.mute == all).map(|t| mute_op(t)).collect());
        }
    }

    pub(super) fn group_solo(&mut self, id: &Value, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        let Some(g) = s.groups.iter().find(|g| g.id == *id) else {
            return;
        };
        let keys: BTreeSet<String> = g.tracks.iter().map(Value::to_string).collect();
        if keys.is_subset(&self.solo) {
            self.solo.retain(|k| !keys.contains(k));
        } else {
            self.solo.extend(keys);
        }
        let ids = self.solo_ids();
        self.player.solo(ids);
        cx.notify();
    }

    /// The selection with the linked members' regions of the same span.
    pub(super) fn link_sel(&mut self) {
        if let Some(s) = &self.song {
            self.sel = linked(s, &self.sel);
        }
    }

    pub(super) fn toggle_linked(&mut self, id: &Value, cx: &mut Context<Self>) {
        let key = self.group_key(id);
        if !self.unlinked_groups.remove(&key) {
            self.unlinked_groups.insert(key);
        }
        if let Some(mut s) = self.song.take() {
            self.fold_groups(std::rc::Rc::make_mut(&mut s));
            self.song = Some(s);
        }
        self.link_sel();
        cx.notify();
    }

    pub(super) fn lift_group(&mut self, id: Value, y: f32, grab: f32, cx: &mut Context<Self>) {
        self.group_lift = Some(GroupLift {
            id,
            y,
            grab,
            moved: false,
        });
        cx.notify();
    }

    /// The mouse up after a press on a group's grip.
    pub(super) fn let_go_group(&mut self, cx: &mut Context<Self>) {
        if let Some(l) = self.group_lift.take()
            && l.moved
            && let Some(s) = self.song.clone()
        {
            let rows = rows(&s, self.size(), self.own_heights(), &self.folders);
            self.drop_group(&l.id, &rows, l.y);
        }
        cx.notify();
    }

    /// R: arms every member that has had an input, each on its own; all off when they all are.
    pub(super) fn group_arm(&mut self, id: &Value, cx: &mut Context<Self>) {
        if self.rec.busy() {
            self.status = Some("The arms wait for the take.".into());
            return cx.notify();
        }
        let Some(s) = self.song.clone() else { return };
        let Some(g) = s.groups.iter().find(|g| g.id == *id) else {
            return;
        };
        let strips = self.player.strips();
        let routed: Vec<(String, Value)> = (g.tracks.iter())
            .filter_map(|t| {
                let key = self.rec.inputs.get(&t.to_string())?;
                strips.iter().any(|x| &x.0 == key).then(|| (key.clone(), t.clone()))
            })
            .collect();
        if routed.is_empty() {
            self.status = Some("Pick an input with a track's R first: the group's R then arms them all.".into());
            return cx.notify();
        }
        self.drop_dead_arms();
        let all = routed.iter().all(|(_, t)| self.armed_here(t).is_some());
        for (key, t) in routed {
            // one strip records onto one place
            self.rec.arms.retain(|a| a.0 != key && a.1.as_ref() != Some(&t));
            if !all {
                self.rec.arms.push((key, Some(t)));
            }
        }
        self.rec_save();
        cx.notify();
    }

    /// Rename, colour and Ungroup for a group's header.
    pub(super) fn group_menu(
        &mut self,
        id: &Value,
        at: gpui::Point<gpui::Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only() {
            return;
        }
        let Some(g) = (self.song.as_deref()).and_then(|s| s.groups.iter().find(|g| g.id == *id)) else {
            return;
        };
        let (g, me) = (g.clone(), cx.weak_entity());
        let rename = {
            let (me, id, name) = (me.clone(), g.id.clone(), g.name.clone());
            MenuItem::new("Rename…", move |w, cx| {
                me.update(cx, |s, cx| s.rename(Naming::Group(id.clone()), &name, w, cx))
                    .ok();
            })
        };
        let colors = (COLOR_NAMES.iter().zip(COLORS).enumerate())
            .map(|(k, (n, c))| {
                let (me, id) = (me.clone(), g.id.clone());
                MenuItem::new(*n, move |_, cx| {
                    let op = json!({ "do": "group", "group": id, "color": k });
                    me.update(cx, |s, _| s.group_send(op)).ok();
                })
                .checked(g.color == k)
                .swatch(c)
            })
            .collect();
        let ungroup = {
            let id = g.id.clone();
            MenuItem::new("Ungroup (the tracks stay)", move |_, cx| {
                me.update(cx, |s, _| s.ungroup(&id)).ok();
            })
        };
        let items = vec![rename, MenuItem::sub("Color", colors), ungroup];
        self.open_menu(format!("Group {}", g.name), at, items, w, cx);
    }

    /// Group `id`'s effects (its rack, yours alone): each insert's own menu, and adding one.
    pub(super) fn group_fx(
        &mut self,
        id: &Value,
        at: gpui::Point<gpui::Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(s) = self.song.clone() else { return };
        let Some(g) = s.groups.iter().find(|g| g.id == *id) else {
            return;
        };
        let key = rack_key(&g.id);
        let rack = self.mix.racks.iter().find(|r| r.track == key);
        let slots = (rack.into_iter()).flat_map(|r| r.slots.iter().map(move |s| (r.id, s)));
        let mut items: Vec<MenuItem> = slots
            .filter_map(|(strip, slot)| {
                let name = slot.name.clone()?;
                let at = SlotAt {
                    strip,
                    slot: slot.index,
                };
                Some(MenuItem::sub(name, self.slot_items(at, cx)))
            })
            .collect();
        let regions = s.members(g).iter().any(|t| !t.clips.is_empty());
        if regions && rack.is_none_or(|r| r.slots.iter().any(|s| s.name.is_none())) {
            let (me, key) = (cx.weak_entity(), key.clone());
            items.push(MenuItem::new("Add effect…", move |w, cx| {
                me.update(cx, |s, cx| s.pick_plugin(&key, None, at, w, cx)).ok();
            }));
        }
        let note = if self.mix.over.contains(&key) {
            "No free strip for the group's rack (16 in use)"
        } else if regions {
            "Volume and mute act before these effects"
        } else {
            "Effects go on once a track of the group has a region"
        };
        self.open_menu(format!("Effects on group {}", g.name), at, items, w, cx);
        if let Some(m) = &self.menu {
            m.menu.update(cx, |m, _| m.notes = vec![note.into()]);
        }
    }

    /// The group entries of track `i`'s menu.
    pub(super) fn group_items(&self, i: usize, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let Some(s) = self.song.as_deref() else {
            return Vec::new();
        };
        let Some(t) = s.tracks.get(i) else { return Vec::new() };
        let me = cx.weak_entity();
        let n = self.picked_heads().len().max(1);
        let label = if n > 1 {
            format!("Group {n} tracks")
        } else {
            "Group track".to_owned()
        };
        let make = me.clone();
        let mut out = vec![MenuItem::new(label, move |_, cx| {
            make.update(cx, JamView::group_picked).ok();
        })];
        let mine = s.group_at(i);
        let join: Vec<MenuItem> = (s.groups.iter().enumerate())
            .filter(|(k, _)| Some(*k) != mine)
            .map(|(_, g)| {
                let (me, gid, mut ids) = (me.clone(), g.id.clone(), g.tracks.clone());
                ids.push(t.id.clone());
                MenuItem::new(g.name.clone(), move |_, cx| {
                    let op = json!({ "do": "group", "group": gid, "tracks": ids });
                    me.update(cx, |s, _| s.group_send(op)).ok();
                })
                .swatch(g.hex())
            })
            .collect();
        if !join.is_empty() {
            out.push(MenuItem::sub("Add to group", join));
        }
        if let Some(k) = mine {
            let g = &s.groups[k];
            let ids: Vec<Value> = g.tracks.iter().filter(|x| **x != t.id).cloned().collect();
            let (me, gid) = (me.clone(), g.id.clone());
            out.push(MenuItem::new(format!("Remove from {}", g.name), move |_, cx| {
                let op = json!({ "do": "group", "group": gid, "tracks": ids });
                me.update(cx, |s, _| s.group_send(op)).ok();
            }));
        }
        out
    }

    /// Up or Down on a grip at a group's edge leaves or joins the group; true when it did.
    pub(super) fn step_group(&mut self, from: usize, down: bool) -> bool {
        let Some(s) = self.song.clone() else { return false };
        let to = if down { from.checked_add(1) } else { from.checked_sub(1) };
        let near = to.filter(|k| *k < s.tracks.len()).and_then(|k| s.group_at(k));
        let id = &s.tracks[from].id;
        match (s.group_at(from), near) {
            (mine, near) if mine == near && mine.is_some() => false,
            (Some(k), _) => {
                let g = &s.groups[k];
                let ids: Vec<&Value> = g.tracks.iter().filter(|x| *x != id).collect();
                self.group_send(json!({ "do": "group", "group": g.id, "tracks": ids }));
                self.status = Some(format!("{} left {}.", s.tracks[from].name, g.name));
                true
            }
            (None, Some(k)) if !s.groups[k].folded => {
                let g = &s.groups[k];
                let mut ids = g.tracks.clone();
                ids.push(id.clone());
                self.group_send(json!({ "do": "group", "group": g.id, "tracks": ids }));
                self.status = Some(format!("{} joined {}.", s.tracks[from].name, g.name));
                true
            }
            // past a folded group in one step
            (None, Some(k)) => {
                let block = s.members(&s.groups[k]).len();
                self.move_track(from, if down { from + block } else { from.saturating_sub(block) });
                true
            }
            _ => false,
        }
    }

    /// A lifted header let go at `y`: moved to place `to`, into the group it was let go over, or out of the one it left.
    pub(super) fn drop_track(&mut self, rows: &[Row], from: usize, to: usize, y: f32) {
        let Some(s) = self.song.clone() else { return };
        let (was, now) = (s.group_at(from), s.group_under(rows, y));
        if was == now {
            return self.move_track(from, to);
        }
        let mut order: Vec<Value> = s.tracks.iter().map(|t| t.id.clone()).collect();
        let id = order.remove(from);
        order.insert(to.min(order.len()), id.clone());
        let (g, ids) = if let Some(k) = now {
            let mut ids = s.groups[k].tracks.clone();
            ids.push(id);
            (&s.groups[k], ids)
        } else {
            let Some(k) = was else { return };
            let ids = s.groups[k].tracks.iter().filter(|x| **x != id).cloned().collect();
            (&s.groups[k], ids)
        };
        self.group_send(json!({ "do": "group", "group": g.id, "tracks": ids, "order": order }));
    }

    /// A lifted group let go at `y`: its tracks move together, before the first row whose middle is below it.
    pub(super) fn drop_group(&mut self, id: &Value, rows: &[Row], y: f32) {
        let Some(s) = self.song.clone() else { return };
        let Some(k) = s.groups.iter().position(|g| g.id == *id) else {
            return;
        };
        let heads = s.group_heads(rows);
        let middle = |i: usize| match s.group_at(i).and_then(|g| heads.iter().find(|h| h.0 == g)) {
            // a folded group's rows are its header
            Some(&(_, top, h)) if rows[i].h <= 0.0 => top + h / 2.0,
            _ => rows[i].y + rows[i].h / 2.0,
        };
        let at = (0..rows.len().min(s.tracks.len()))
            .filter(|i| s.group_at(*i) != Some(k) && middle(*i) < y)
            .count();
        let ids: Vec<Value> = s.tracks.iter().map(|t| t.id.clone()).collect();
        let block: Vec<Value> = s.members(&s.groups[k]).iter().map(|t| t.id.clone()).collect();
        let order = moved_block(&ids, &block, at);
        if order != ids {
            self.group_send(json!({ "do": "group", "group": id, "order": order }));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use serde_json::json;

    use super::*;
    use pf_core::jam::vm::TrackSize;

    #[test]
    fn a_groups_volume_keeps_the_balance_and_stops_when_one_hits_an_end() {
        assert_eq!(group_gains(&[0.0, -6.0], 3.0), [Some(3.0), Some(-3.0)]);
        assert_eq!(group_gains(&[0.0, -6.0], 20.0), [Some(6.0), Some(0.0)]);
        assert_eq!(group_gains(&[0.0, -50.0], -40.0), [Some(-9.5), Some(-59.5)]);
        assert_eq!(
            group_gains(&[-60.0, -6.0], 0.0),
            [None, Some(0.0)],
            "silent stays silent"
        );
        assert_eq!(group_gains(&[-60.0], 0.0), [None]);
        assert_eq!(group_gains(&[6.0], 9.0), [None]);
    }

    #[test]
    fn a_group_moves_as_one_block() {
        let ids: Vec<Value> = (1..=4).map(|i| json!(i)).collect();
        let block = [json!(2), json!(3)];
        assert_eq!(moved_block(&ids, &block, 0), [2, 3, 1, 4].map(|i| json!(i)));
        assert_eq!(moved_block(&ids, &block, 9), [1, 4, 2, 3].map(|i| json!(i)));
    }

    #[test]
    fn rows_leave_room_for_headers_and_hide_folded_tracks() {
        let t = |i: u32| json!({ "id": i, "name": "t", "clips": [] });
        let mut s = Song::from_json(&json!({ "id": "s", "tracks": [t(1), t(2), t(3)],
            "groups": [{ "id": 9, "name": "Drums", "color": 1, "tracks": [2, 3] }] }));
        let rows_of = |s: &Song| rows(s, TrackSize::M, &BTreeMap::new(), &BTreeSet::new());
        let open = rows_of(&s);
        assert_eq!(open[1].y, open[0].h + HEAD_H);
        assert_eq!(s.group_heads(&open), [(0, open[0].h, HEAD_H)]);
        assert_eq!(s.group_under(&open, open[0].h + 1.0), Some(0));
        assert_eq!(s.group_under(&open, 1.0), None);
        s.groups[0].folded = true;
        let shut = rows_of(&s);
        assert_eq!((shut[1].h, shut[2].h), (0.0, 0.0));
        assert_eq!(shut[2].y, shut[0].h + HEAD_H);
    }
}
