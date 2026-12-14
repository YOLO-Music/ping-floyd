// What a chat message or DM does to get your attention (pure; tested in host.test.js), like Discord.
// level: the channel's bell, 'all' | 'mentions' | 'none' (a DM has no level: it always counts as for you).
// away: the window isn't focused (or is hidden in the tray); here: the message's channel is on screen in a focused window.
// notify: a desktop notification; sound: the message ping; attention: flash the taskbar button / bounce the Dock.
// Do Not Disturb silences all three; the badge (badgeOf) stays.
const LEVELS = ['all', 'mentions', 'none'];
function alertOf({ level = 'mentions', mention = false, dm = false, away = false, here = false, dnd = false, deafened = false, sound = true }) {
  const forYou = dm || (level !== 'none' && (mention || level === 'all'));
  const urgent = dm || (mention && level !== 'none');
  return {
    notify: forYou && away && !dnd,
    sound: forYou && !here && !dnd && !deafened && sound,
    attention: urgent && away && !dnd,
  };
}
// The taskbar/Dock badge: a number for mentions and DMs, else a dot for other unread. Channels set to Nothing don't count.
// unread: [[channel, { n, mentions }]]; levelOf(channel); dmUnread: unread DMs.
function badgeOf(unread, levelOf, dmUnread = 0) {
  let count = dmUnread, dot = false;
  for (const [c, u] of unread) {
    if (levelOf(c) === 'none') continue;
    count += u.mentions;
    dot ||= u.n > 0;
  }
  return { count, dot: dot && !count };
}

if (typeof module !== 'undefined') module.exports = { LEVELS, alertOf, badgeOf };
