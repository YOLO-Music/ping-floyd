// What a chat message or DM does to get your attention (pure; tested in host.test.js), like Discord.
// level: the channel's bell, 'all' | 'mentions' | 'none' (a DM has no level: it always counts as for you).
// away: the window isn't focused (or is hidden in the tray); here: the message's channel is on screen in a focused window.
// notify: a desktop notification; sound: the message ping; attention: flash the taskbar button / bounce the Dock.
// The User settings switches: toast (desktop notifications), flash (the taskbar), sound (the message ping). muted: the
// channel or its room is muted for now (acts like Nothing, but a DM still counts). Do Not Disturb silences all three;
// the badge (badgeOf) stays.
const LEVELS = ['all', 'mentions', 'none'];
// does message m @mention you: a forward never does (it would ping whoever the original @mentioned again)
const pingsOf = (m: Record<string, unknown>, mentioned: boolean) => mentioned && !m.fwd;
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
  muted = false
}: Partial<Record<'mention' | 'dm' | 'away' | 'here' | 'dnd' | 'deafened' | 'sound' | 'toast' | 'flash' | 'muted', boolean>> & { level?: string }) {
  if (muted && !dm) level = 'none';
  const forYou = dm || (level !== 'none' && (mention || level === 'all'));
  const urgent = dm || (mention && level !== 'none');
  return {
    notify: forYou && away && !dnd && toast,
    sound: forYou && !here && !dnd && !deafened && sound,
    attention: urgent && away && !dnd && flash
  };
}
// A jam event's desktop notification (#630): someone joined a song's jam voice, added a take, made a song. on: its User
// settings switch; mine: your own action (never); away as in alertOf; last: when this song's last one of the kind showed
// (one per song per 10 minutes, for the jam voice; 0 for the others).
const JAM_ALERT_GAP = 10 * 60e3;
function jamAlertOf({ on = true, mine = false, away = false, dnd = false, last = 0, now = Date.now() }: { on?: boolean; mine?: boolean; away?: boolean; dnd?: boolean; last?: number; now?: number }) {
  return on && !mine && away && !dnd && now - last >= JAM_ALERT_GAP;
}
// A mute is stored as a time in ms (0: until turned back on); it counts only while that time is ahead, so an expired one is no mute.
function muteOn(v: unknown, now = Date.now()) {
  if (v === undefined || v === null || v === '' || !Number.isFinite(Number(v))) return false;
  return Number(v) === 0 || Number(v) > now;
}
// The taskbar/Dock badge: a number for mentions and DMs, else a dot for other unread. Channels set to Nothing don't count;
// a muted one gives only a dot, never a number. unread: [[channel, { n, mentions }]]; levelOf(channel); dmUnread: unread DMs;
// muted(channel); show: the User settings' Unread badge switch (off: none).
type Unread = Iterable<[string, { n: number; mentions: number }]>;
type LevelOf = (channel: string) => string;
function badgeOf(unread: Unread, levelOf: LevelOf, dmUnread = 0, muted: (channel: string) => boolean = () => false, show = true) {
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
function roomUnread(latest: unknown, seen: unknown, levelOf: LevelOf) {
  if (!latest || typeof latest !== 'object' || !seen || typeof seen !== 'object') return false;
  const l = latest as Record<string, unknown>,
    s = seen as Record<string, unknown>;
  return badgeOf(
    Object.keys(l)
      .filter((c) => Number(l[c]) > (Number(s[c]) || 0))
      .map((c): [string, { n: number; mentions: number }] => [c, { n: 1, mentions: 0 }]),
    levelOf
  ).dot;
}

// Another saved room's red count (#744): the room server's mentions per channel (signed in: its peek's summary), only in
// channels still unread here and not set to Nothing
function roomMentions(mentions: Record<string, unknown> | null | undefined, latest: Record<string, unknown> | null | undefined, seen: Record<string, unknown> | null | undefined, levelOf: LevelOf) {
  if (!mentions || typeof mentions !== 'object' || !latest || !seen) return 0;
  return Object.keys(mentions)
    .filter((c) => Number(latest[c]) > (Number(seen[c]) || 0) && levelOf(c) !== 'none')
    .reduce((n, c) => n + (Number(mentions[c]) || 0), 0);
}

// The search box: "from:alex in:gear has:link after:2026-12-01 take" -> { q: 'take', from, in, has, before, after }. A filter is
// word:value ("quoted value" for spaces); before/after are local-day timestamps (before: the day's start, after: its end).
// has: link, file, image or riff. A word with a bad value (has:cat, before:soon) stays in the text. rules.js checks them again.
function searchFilters(raw: unknown) {
  const HAS = ['link', 'file', 'image', 'riff'];
  const f: { from?: string; in?: string; has?: string; before?: number; after?: number } = {};
  const q = String(raw ?? '')
    .replace(/\b(from|in|has|before|after):("[^"]*"|\S+)/gi, (all, k: string, v: string) => {
      k = k.toLowerCase();
      v = v.replace(/^"|"$/g, '');
      if (!v || k in f) return all;
      if (k === 'has') {
        if (!HAS.includes(v.toLowerCase())) return all;
        f.has = v.toLowerCase();
      } else if (k === 'from' || k === 'in') f[k] = k === 'in' ? v.replace(/^#/, '') : v;
      else {
        const d = /^(\d{4})-(\d{2})-(\d{2})$/.exec(v);
        const day = d && new Date(+d[1]!, +d[2]! - 1, +d[3]!);
        const t = day && day.getMonth() === +d[2]! - 1 && day.getDate() === +d[3]! && new Date(+d[1]!, +d[2]! - 1, +d[3]! + (k === 'after' ? 1 : 0)).getTime(); // 2026-13-99 or 02-30: plain text
        if (!t || !(t > 0)) return all;
        f[k as 'before' | 'after'] = t;
      }
      return '';
    })
    .replace(/\s+/g, ' ')
    .trim();
  return { q, ...f };
}

export { muteOn, roomUnread, roomMentions, pingsOf, badgeOf, LEVELS, alertOf, searchFilters, jamAlertOf };
