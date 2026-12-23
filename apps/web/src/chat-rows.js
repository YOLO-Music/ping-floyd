// What today's list puts between and on messages (renderer/chat.ts breaksBefore, profiles.ts byline): a line with the
// date before each day's first, "New" before the first unseen one, and `cont` for one under the same sender's.
const dayOf = (ts) => new Date(ts).toDateString();

export function chatRows(messages, newKey = null) {
  const rows = [];
  let prev = null; // the message above, unless a line is in between
  let day = '';
  for (const m of messages) {
    if (day !== dayOf(m.ts)) {
      rows.push({ key: `day:${m.key}`, line: new Date(m.ts).toLocaleDateString([], { dateStyle: 'long' }) });
      day = dayOf(m.ts);
      prev = null;
    }
    if (m.key === newKey) {
      rows.push({ key: 'new', line: 'New', isNew: true });
      prev = null;
    }
    const cont = !!prev && !m.system && !prev.system && prev.from === m.from && prev.name === m.name && m.ts - prev.ts < 5 * 60000;
    rows.push({ key: m.key, m, cont });
    prev = m;
  }
  return rows;
}

/** The first of the `unread` newest messages from others. */
export function firstUnread(messages, unread) {
  let left = unread;
  for (let i = messages.length - 1; i >= 0 && left > 0; i--) if (!messages[i].mine && !messages[i].system && --left === 0) return messages[i].key;
  return null;
}
