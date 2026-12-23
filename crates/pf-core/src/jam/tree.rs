//! The sidebar's Jams as a tree (#631): each song with its chat and its jam voice under it.

use std::collections::{BTreeMap, BTreeSet};

use pf_proto::{MemberId, Voice};

use super::vm::SongRowVm;
use crate::vm::ChannelVm;

/// A song in the sidebar.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::struct_excessive_bools)] // four separate facts about a row
pub struct SongNode {
    pub id: String,
    pub name: String,
    /// Changed since you last closed it here.
    pub news: bool,
    /// Who is recording in it.
    pub recording: Vec<String>,
    pub expanded: bool,
    /// Its chat has messages you haven't read, and isn't muted.
    pub unread: bool,
    /// Of those, the ones that @mention you.
    pub mentions: u32,
    /// Who is in its jam voice.
    pub voice: Vec<MemberId>,
    /// We are in its jam voice.
    pub here: bool,
}

/// The songs as the sidebar shows them. A song starts expanded while it is the open one or someone is in its jam voice;
/// `fold` holds the ones you opened or closed yourself. `muted` names song chats (`jam:<id>`).
#[must_use]
#[allow(clippy::needless_pass_by_value)] // a cheap iterator, cloned for each song
pub fn song_tree<'a>(
    songs: &[SongRowVm],
    open: Option<&str>,
    members: impl Iterator<Item = (&'a MemberId, &'a Voice)> + Clone,
    me: Option<&MemberId>,
    chats: &[ChannelVm],
    muted: &BTreeSet<String>,
    fold: &BTreeMap<String, bool>,
) -> Vec<SongNode> {
    songs
        .iter()
        .map(|s| {
            let channel = format!("jam:{}", s.id);
            let voice: Vec<MemberId> = (members.clone())
                .filter(|(_, v)| matches!(v, Voice::In(c) if *c == channel))
                .map(|(id, _)| id.clone())
                .collect();
            let chat = chats.iter().find(|c| c.name == channel && !muted.contains(&channel));
            let busy = open == Some(s.id.as_str()) || !voice.is_empty();
            SongNode {
                id: s.id.clone(),
                name: s.name.clone(),
                news: s.news,
                recording: s.recording.clone(),
                expanded: fold.get(&s.id).copied().unwrap_or(busy),
                unread: chat.is_some_and(|c| c.unread > 0),
                mentions: chat.map_or(0, |c| c.mentions),
                here: me.is_some_and(|me| voice.contains(me)),
                voice,
            }
        })
        .collect()
}

/// One row of the tree, by its song's place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Song(usize),
    Chat(usize),
    Voice(usize),
}

/// Where the row `(song, kind)` is now (`kind`'s own number doesn't matter): its song's row when it has gone under a
/// closed song, else the top.
#[must_use]
pub fn find(tree: &[SongNode], song: &str, kind: Row) -> usize {
    let rows = rows(tree);
    let of = |r: &Row| {
        let (Row::Song(i) | Row::Chat(i) | Row::Voice(i)) = *r;
        tree.get(i).is_some_and(|s| s.id == song)
    };
    (rows.iter())
        .position(|r| of(r) && std::mem::discriminant(r) == std::mem::discriminant(&kind))
        .or_else(|| rows.iter().position(of))
        .unwrap_or(0)
}

/// The rows showing, top to bottom.
#[must_use]
pub fn rows(tree: &[SongNode]) -> Vec<Row> {
    (tree.iter().enumerate())
        .flat_map(|(i, s)| {
            let under = s.expanded.then_some([Row::Chat(i), Row::Voice(i)]);
            std::iter::once(Row::Song(i)).chain(under.into_iter().flatten())
        })
        .collect()
}

/// What an arrow key does in the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// The cursor goes to this row.
    To(usize),
    /// The song opens (`true`) or closes.
    Fold(String, bool),
}

/// Up and Down move; Right expands a song, then goes into it; Left collapses it, or goes up to its song.
#[must_use]
pub fn key(tree: &[SongNode], cursor: usize, key: &str) -> Option<Step> {
    let rows = rows(tree);
    let last = rows.len().checked_sub(1)?;
    let cursor = cursor.min(last);
    let row = *rows.get(cursor)?;
    let (Row::Song(i) | Row::Chat(i) | Row::Voice(i)) = row;
    let song = tree.get(i)?;
    let head = rows.iter().position(|r| *r == Row::Song(i))?;
    match (key, row) {
        ("up", _) => Some(Step::To(cursor.saturating_sub(1))),
        ("down", _) => Some(Step::To((cursor + 1).min(last))),
        ("right", Row::Song(_)) if !song.expanded => Some(Step::Fold(song.id.clone(), true)),
        ("right", Row::Song(_)) => Some(Step::To(cursor + 1)),
        ("left", Row::Song(_)) if song.expanded => Some(Step::Fold(song.id.clone(), false)),
        ("left", Row::Chat(_) | Row::Voice(_)) => Some(Step::To(head)),
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use pf_proto::Ms;

    use super::*;

    fn song(id: &str) -> SongRowVm {
        SongRowVm {
            id: id.into(),
            name: id.to_uppercase(),
            by: "Ada".into(),
            changed: 0.0,
            tracks: 0,
            bpm: 120,
            news: false,
            recording: Vec::new(),
            kept: false,
        }
    }

    fn chat(name: &str, unread: u32, mentions: u32) -> ChannelVm {
        ChannelVm {
            was: None,
            name: name.into(),
            topic: String::new(),
            messages: Vec::new(),
            read: Ms(0),
            unread,
            mentions,
            typing: Vec::new(),
            pins: Vec::new(),
        }
    }

    fn tree(open: Option<&str>, fold: &[(&str, bool)], muted: &[&str]) -> Vec<SongNode> {
        let songs = [song("a"), song("b"), song("c")];
        let members = [
            (MemberId(1), Voice::In("jam:b".into())),
            (MemberId(2), Voice::In("lounge".into())),
            (MemberId(3), Voice::In("jam:b".into())),
        ];
        song_tree(
            &songs,
            open,
            members.iter().map(|(id, v)| (id, v)),
            Some(&MemberId(3)),
            &[chat("jam:c", 4, 2), chat("general", 9, 9)],
            &muted.iter().map(|&m| m.to_owned()).collect(),
            &fold.iter().map(|&(id, o)| (id.to_owned(), o)).collect(),
        )
    }

    #[test]
    fn the_open_song_and_a_busy_one_start_expanded() {
        let open = |t: &[SongNode]| t.iter().map(|s| s.expanded).collect::<Vec<_>>();
        assert_eq!(open(&tree(None, &[], &[])), [false, true, false]);
        assert_eq!(open(&tree(Some("a"), &[], &[])), [true, true, false]);
        // your own choice wins
        let chosen = tree(Some("a"), &[("a", false), ("c", true)], &[]);
        assert_eq!(open(&chosen), [false, true, true]);
    }

    #[test]
    fn counts_and_who_is_in_voice() {
        let t = tree(None, &[], &[]);
        assert_eq!(t[1].voice, [MemberId(1), MemberId(3)]);
        assert!(t[1].here && !t[0].here && t[0].voice.is_empty());
        assert!(t[2].unread && t[2].mentions == 2 && !t[1].unread);
        let muted = tree(None, &[], &["jam:c"]);
        assert!(!muted[2].unread && muted[2].mentions == 0);
    }

    #[test]
    fn arrows_move_and_left_and_right_fold() {
        let t = tree(None, &[], &[]); // a, b (chat, voice), c
        let shown = [Row::Song(0), Row::Song(1), Row::Chat(1), Row::Voice(1), Row::Song(2)];
        assert_eq!(rows(&t), shown);
        assert_eq!(key(&t, 0, "up"), Some(Step::To(0)));
        assert_eq!(key(&t, 4, "down"), Some(Step::To(4)));
        assert_eq!(key(&t, 0, "right"), Some(Step::Fold("a".into(), true)));
        assert_eq!(key(&t, 0, "left"), None);
        assert_eq!(key(&t, 1, "right"), Some(Step::To(2)));
        assert_eq!(key(&t, 1, "left"), Some(Step::Fold("b".into(), false)));
        assert_eq!(key(&t, 3, "left"), Some(Step::To(1)));
        // a cursor left past the end by a song that went
        assert_eq!(key(&t, 99, "up"), Some(Step::To(3)));
        assert_eq!(key(&[], 0, "down"), None);
    }
}
