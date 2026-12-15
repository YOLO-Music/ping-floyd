// What a chat message or DM does to get your attention (pure; tested in host.test.js), like Discord.
// level: the channel's bell, 'all' | 'mentions' | 'none' (a DM has no level: it always counts as for you).
// away: the window isn't focused (or is hidden in the tray); here: the message's channel is on screen in a focused window.
// notify: a desktop notification; sound: the message ping; attention: flash the taskbar button / bounce the Dock.
// The User settings switches: toast (desktop notifications), flash (the taskbar), sound (the message ping). muted: the
// channel or its room is muted for now (acts like Nothing, but a DM still counts). Do Not Disturb silences all three;
// the badge (badgeOf) stays.
const LEVELS = ['all', 'mentions', 'none'];
function alertOf({ level = 'mentions', mention = false, dm = false, away = false, here = false, dnd = false, deafened = false, sound = true, toast = true, flash = true, muted = false }) {
  if (muted && !dm) level = 'none';
  const forYou = dm || (level !== 'none' && (mention || level === 'all'));
  const urgent = dm || (mention && level !== 'none');
  return {
    notify: forYou && away && !dnd && toast,
    sound: forYou && !here && !dnd && !deafened && sound,
    attention: urgent && away && !dnd && flash,
  };
}
// A mute is stored as a time in ms (0: until turned back on); it counts only while that time is ahead, so an expired one is no mute.
function muteOn(v, now = Date.now()) {
  if (v === undefined || v === null || v === '' || !Number.isFinite(+v)) return false;
  return +v === 0 || +v > now;
}
// The taskbar/Dock badge: a number for mentions and DMs, else a dot for other unread. Channels set to Nothing don't count;
// a muted one gives only a dot, never a number. unread: [[channel, { n, mentions }]]; levelOf(channel); dmUnread: unread DMs;
// muted(channel); show: the User settings' Unread badge switch (off: none).
/** @param {(channel: string) => boolean} [muted] */
function badgeOf(unread, levelOf, dmUnread = 0, muted = () => false, show = true) {
  if (!show) return { count: 0, dot: false };
  let count = dmUnread, dot = false;
  for (const [c, u] of unread) {
    if (levelOf(c) === 'none') continue;
    if (!muted(c)) count += u.mentions;
    dot ||= u.n > 0;
  }
  return { count, dot: dot && !count };
}
// Another saved room's rail dot: its newest message time per channel (the room server's peek) against what this device saw
// there (seen: channel -> ts; none: a room new here, so nothing is new); channels set to Nothing don't count, as in the badge
function roomUnread(latest, seen, levelOf) {
  if (!latest || typeof latest !== 'object' || !seen || typeof seen !== 'object') return false;
  return badgeOf(Object.keys(latest).filter((c) => Number(latest[c]) > (Number(seen[c]) || 0)).map((c) => [c, { n: 1, mentions: 0 }]), levelOf).dot;
}

if (typeof module !== 'undefined') module.exports = { LEVELS, alertOf, badgeOf, muteOn, roomUnread };
