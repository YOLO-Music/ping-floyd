//! What a message does to get your attention, and the unread badge: ports of `renderer/alerts.ts` (`alertOf`,
//! `badgeOf`, `muteOn`) and of the `@mention` match (`mentionOf` in shared/rules.ts). Pure, so every UI shares them.

/// A channel's bell: All, Only @mentions or Nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Level {
    All,
    #[default]
    Mentions,
    Nothing,
}

/// What a message is and where we are, as `alertOf` takes it. [`AlertIn::default`] has the app's defaults
/// (the switches on, nothing else).
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(clippy::struct_excessive_bools)] // the inputs are separate facts
pub struct AlertIn {
    pub level: Level,
    pub mention: bool,
    pub dm: bool,
    /// The window isn't focused (or is hidden in the tray).
    pub away: bool,
    /// The message's channel is on screen in a focused window.
    pub here: bool,
    pub dnd: bool,
    pub deafened: bool,
    /// The User settings switches: the message ping, desktop notifications, the taskbar flash.
    pub sound: bool,
    pub toast: bool,
    pub flash: bool,
    /// The channel or its room is muted for now (acts like Nothing; a DM still counts).
    pub muted: bool,
}

impl Default for AlertIn {
    fn default() -> Self {
        Self {
            level: Level::Mentions,
            mention: false,
            dm: false,
            away: false,
            here: false,
            dnd: false,
            deafened: false,
            sound: true,
            toast: true,
            flash: true,
            muted: false,
        }
    }
}

/// A desktop notification, the message ping, and a flash of the taskbar button or a Dock bounce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct Alert {
    pub notify: bool,
    pub sound: bool,
    pub attention: bool,
}

/// `alertOf`.
pub fn alert_of(a: AlertIn) -> Alert {
    let level = if a.muted && !a.dm { Level::Nothing } else { a.level };
    let for_you = a.dm || (level != Level::Nothing && (a.mention || level == Level::All));
    let urgent = a.dm || (a.mention && level != Level::Nothing);
    Alert {
        notify: for_you && a.away && !a.dnd && a.toast,
        sound: for_you && !a.here && !a.dnd && !a.deafened && a.sound,
        attention: urgent && a.away && !a.dnd && a.flash,
    }
}

/// The taskbar or Dock badge: a number, or a dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Badge {
    pub count: u32,
    pub dot: bool,
}

/// `badgeOf`: a number for unread mentions and DMs, else a dot for other unread. Channels set to Nothing don't count;
/// a muted one gives only a dot. `unread` is (channel, unread messages, unread mentions); `show` is the switch.
pub fn badge_of<'a>(
    unread: impl IntoIterator<Item = (&'a str, u32, u32)>,
    level_of: impl Fn(&str) -> Level,
    dm_unread: u32,
    muted: impl Fn(&str) -> bool,
    show: bool,
) -> Badge {
    if !show {
        return Badge { count: 0, dot: false };
    }
    let (mut count, mut dot) = (dm_unread, false);
    for (c, n, mentions) in unread {
        if level_of(c) == Level::Nothing {
            continue;
        }
        if !muted(c) {
            count += mentions;
        }
        dot |= n > 0;
    }
    Badge {
        count,
        dot: dot && count == 0,
    }
}

/// `muteOn`: a mute is a time in ms (0: until turned back on); it counts only while that time is ahead.
pub fn mute_on(v: Option<u64>, now: u64) -> bool {
    v.is_some_and(|t| t == 0 || t > now)
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Does `text` say `@name` (or any of `names`) as a word, in any case: `mentionOf`.
pub fn mentions(text: &str, names: &[&str]) -> bool {
    let text = text.to_lowercase();
    names.iter().filter(|n| !n.is_empty()).any(|n| {
        let at = format!("@{}", n.to_lowercase());
        text.match_indices(&at).any(|(i, _)| {
            let before = text[..i].chars().next_back();
            let after = text[i + at.len()..].chars().next();
            !before.is_some_and(word) && !after.is_some_and(word)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mention_is_a_whole_word_in_any_case() {
        assert!(mentions("hey @Alice!", &["alice"]));
        assert!(mentions("@everyone look", &["alice", "everyone"]));
        assert!(!mentions("mail@alice.com", &["alice"]));
        assert!(!mentions("@alicexyz", &["alice"]));
        assert!(!mentions("hi alice", &["alice"]));
    }

    #[test]
    fn alert_of_follows_the_levels_dms_dnd_and_mutes() {
        let a = |f: fn(&mut AlertIn)| {
            let mut i = AlertIn::default();
            f(&mut i);
            alert_of(i)
        };
        // Only @mentions: a plain message is nothing, a mention while away notifies, sounds and flashes
        assert_eq!(
            a(|_| {}),
            Alert {
                notify: false,
                sound: false,
                attention: false
            }
        );
        assert_eq!(
            a(|i| {
                i.mention = true;
                i.away = true;
            }),
            Alert {
                notify: true,
                sound: true,
                attention: true
            }
        );
        // All: it notifies and pings but never flashes (not a mention); on screen, no ping
        let all = AlertIn {
            level: Level::All,
            away: true,
            ..AlertIn::default()
        };
        assert_eq!(
            alert_of(all),
            Alert {
                notify: true,
                sound: true,
                attention: false
            }
        );
        assert!(!alert_of(AlertIn { here: true, ..all }).sound);
        // a muted channel is Nothing, a DM still counts, DND silences everything
        assert_eq!(
            a(|i| {
                i.level = Level::All;
                i.muted = true;
            }),
            Alert {
                notify: false,
                sound: false,
                attention: false
            }
        );
        assert!(
            a(|i| {
                i.dm = true;
                i.muted = true;
                i.away = true;
            })
            .attention
        );
        assert_eq!(
            a(|i| {
                i.dm = true;
                i.dnd = true;
                i.away = true;
            }),
            Alert {
                notify: false,
                sound: false,
                attention: false
            }
        );
    }

    #[test]
    fn the_badge_counts_mentions_and_dms_else_a_dot() {
        let rows = [("a", 3, 0), ("b", 1, 2), ("c", 9, 9)];
        let lv = |c: &str| if c == "c" { Level::Nothing } else { Level::All };
        assert_eq!(badge_of(rows, lv, 1, |_| false, true), Badge { count: 3, dot: false });
        assert_eq!(
            badge_of(rows, lv, 0, |c| c == "b", true),
            Badge { count: 0, dot: true },
            "muted: a dot only"
        );
        assert_eq!(badge_of(rows, lv, 5, |_| false, false), Badge { count: 0, dot: false });
        assert!(mute_on(Some(0), 5) && mute_on(Some(9), 5) && !mute_on(Some(4), 5) && !mute_on(None, 5));
    }
}
