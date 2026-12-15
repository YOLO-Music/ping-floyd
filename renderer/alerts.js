// What a chat message or DM does to get your attention (pure; tested in host.test.js), like Discord.
// level: the channel's bell, 'all' | 'mentions' | 'none' (a DM has no level: it always counts as for you).
// away: the window isn't focused (or is hidden in the tray); here: the message's channel is on screen in a focused window.
// notify: a desktop notification; sound: the message ping; attention: flash the taskbar button / bounce the Dock.
// The User settings switches: toast (desktop notifications), flash (the taskbar), sound (the message ping). muted: the
// channel or its room is muted for now (acts like Nothing, but a DM still counts). paused: Pause notifications is on (Nothing
// for everything, DMs too, like Slack's). Do Not Disturb silences all three; the badge (badgeOf) stays.
const LEVELS = ['all', 'mentions', 'none'];
// does message m @mention you: a forward never does (it would ping whoever the original @mentioned again)
const pingsOf = (m, mentioned) => mentioned && !m.fwd;
function alertOf({
  level = 'mentions',
  mention = false,
  dm = false,
  away = false,
  here = false,
  dnd = false,
  deafened = false,
  sound = true,
  toast = true,
  flash = true,
  muted = false,
  paused = false
}) {
  if (paused) return { notify: false, sound: false, attention: false };
  if (muted && !dm) level = 'none';
  const forYou = dm || (level !== 'none' && (mention || level === 'all'));
  const urgent = dm || (mention && level !== 'none');
  return {
    notify: forYou && away && !dnd && toast,
    sound: forYou && !here && !dnd && !deafened && sound,
    attention: urgent && away && !dnd && flash
  };
}
// A mute is stored as a time in ms (0: until turned back on); it counts only while that time is ahead, so an expired one is no mute.
function muteOn(v, now = Date.now()) {
  if (v === undefined || v === null || v === '' || !Number.isFinite(+v)) return false;
  return +v === 0 || +v > now;
}
// Pause notifications and Do Not Disturb for…: an end time (ms) that counts while it is ahead, so it ends on its own
const pauseOn = (v, now = Date.now()) => Number(v) > now;
// The end of a pause chosen at now: minutes (30), 'tomorrow' (8:00 the next morning; before 5:00 that is today's) or a clock time 'HH:MM' (its next
// one: today, or tomorrow once it has passed); NaN for anything else
function pauseEnd(choice, now = Date.now()) {
  const d = new Date(now);
  if (typeof choice === 'number') return choice > 0 ? now + choice * 60000 : NaN;
  if (choice === 'tomorrow') return new Date(d.getFullYear(), d.getMonth(), d.getDate() + (d.getHours() < 5 ? 0 : 1), 8).getTime();
  const t = /^(\d{1,2}):(\d{2})$/.exec(String(choice));
  if (!t || +t[1] > 23 || +t[2] > 59) return NaN;
  const at = new Date(d.getFullYear(), d.getMonth(), d.getDate(), +t[1], +t[2]).getTime();
  return at > now ? at : new Date(d.getFullYear(), d.getMonth(), d.getDate() + 1, +t[1], +t[2]).getTime();
}
// The taskbar/Dock badge: a number for mentions and DMs, else a dot for other unread. Channels set to Nothing don't count;
// a muted one gives only a dot, never a number. unread: [[channel, { n, mentions }]]; levelOf(channel); dmUnread: unread DMs;
// muted(channel); show: the User settings' Unread badge switch (off: none).
/** @param {(channel: string) => boolean} [muted] */
function badgeOf(unread, levelOf, dmUnread = 0, muted = () => false, show = true) {
  if (!show) return { count: 0, dot: false };
  let count = dmUnread,
    dot = false;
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
  return badgeOf(
    Object.keys(latest)
      .filter((c) => Number(latest[c]) > (Number(seen[c]) || 0))
      .map((c) => [c, { n: 1, mentions: 0 }]),
    levelOf
  ).dot;
}

// The search box: "from:alex in:gear has:link after:2026-12-01 take" -> { q: 'take', from, in, has, before, after }. A filter is
// word:value ("quoted value" for spaces); before/after are local-day timestamps (before: the day's start, after: its end).
// has: link, file, image or riff. A word with a bad value (has:cat, before:soon) stays in the text. rules.js checks them again.
function searchFilters(raw) {
  const HAS = ['link', 'file', 'image', 'riff'];
  const f = {};
  const q = String(raw ?? '')
    .replace(/\b(from|in|has|before|after):("[^"]*"|\S+)/gi, (all, k, v) => {
      k = k.toLowerCase();
      v = v.replace(/^"|"$/g, '');
      if (!v || k in f) return all;
      if (k === 'has') {
        if (!HAS.includes(v.toLowerCase())) return all;
        f.has = v.toLowerCase();
      } else if (k === 'from' || k === 'in') f[k] = k === 'in' ? v.replace(/^#/, '') : v;
      else {
        const d = /^(\d{4})-(\d{2})-(\d{2})$/.exec(v);
        const day = d && new Date(+d[1], d[2] - 1, +d[3]);
        const t = day && day.getMonth() === d[2] - 1 && day.getDate() === +d[3] && new Date(+d[1], d[2] - 1, +d[3] + (k === 'after' ? 1 : 0)).getTime(); // 2026-13-99 or 02-30: plain text
        if (!(t > 0)) return all;
        f[k] = t;
      }
      return '';
    })
    .replace(/\s+/g, ' ')
    .trim();
  return { q, ...f };
}

if (typeof module !== 'undefined') module.exports = { LEVELS, pingsOf, alertOf, badgeOf, muteOn, pauseOn, pauseEnd, searchFilters, roomUnread };
