// ---------- scheduled jams (rules.js eventChange): a room's events with Going (by name), a reminder 10 minutes before for
// those going (a local timer, a notice and a toast: no server push, so the room server stays on the free plan), and an .ics
// to add one to a calendar. The room keeps them ({t:'event'} changes, {t:'events'} lists); the app only shows and asks.
// A classic script sharing app.js's globals.
let scheduled = []; // the room's (rules.js eventsNow)
const REMIND_MS = 10 * 60e3;
const reminders = new Map(), reminded = new Set(); // id -> its timer; ids already said (a later list sets the timers again)
function gotEvents(list) { // a welcome's, and every change's
  scheduled = Array.isArray(list) ? list : [];
  for (const t of reminders.values()) clearTimeout(t);
  reminders.clear();
  for (const e of scheduled) {
    const wait = e.when - REMIND_MS - Date.now();
    if (e.going?.includes(myName()) && e.when > Date.now() && wait < 2 ** 31 - 1) reminders.set(e.id, setTimeout(() => remind(e), Math.max(0, wait)));
  }
  if ($('events-dialog').open) { $('event-error').textContent = ''; renderEvents(); }
}
function remind(e) {
  if (reminded.has(e.id)) return;
  reminded.add(e.id);
  const text = `${e.title} starts in ${Math.max(1, Math.round((e.when - Date.now()) / 60e3))} min${e.voice ? `, in ${e.voice}` : ''}.`;
  notice(text);
  toast('Scheduled jam', text, `event-${e.id}`, openEvents);
}
const eventSend = (msg) => send({ t: 'event', ...msg });
const eventTime = (ms) => new Date(ms).toLocaleString([], { weekday: 'short', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
function renderEvents() {
  const me = myName();
  $('events-empty').hidden = scheduled.length > 0;
  $('events-list').replaceChildren(...scheduled.map((e) => {
    const going = e.going ?? [], mine = going.includes(me);
    const rsvp = el('button', { type: 'button', className: 'secondary', textContent: 'Going' });
    setPressed(rsvp, mine);
    rsvp.setAttribute('aria-label', `Going to ${e.title}`);
    rsvp.onclick = () => eventSend({ do: 'rsvp', id: e.id, going: !mine });
    const ics = el('button', { type: 'button', className: 'btn-ghost', textContent: 'Add to calendar' });
    ics.onclick = () => saveIcs(e);
    const buttons = el('div', { className: 'event-buttons' }, rsvp, ics);
    if (e.by === me || amAdmin()) {
      const del = el('button', { type: 'button', className: 'danger', textContent: 'Delete' });
      del.setAttribute('aria-label', `Delete ${e.title}`);
      del.onclick = () => ask(`Delete “${e.title}”?`, 'Delete', () => eventSend({ do: 'delete', id: e.id }));
      buttons.append(del);
    }
    return el('li', {}, el('span', { className: 'event-when', textContent: `${eventTime(e.when)}${e.voice ? ` · ${e.voice}` : ''}` }),
      el('strong', { className: 'event-title', textContent: e.title }),
      el('span', { className: 'event-going', textContent: going.length ? `Going: ${going.join(', ')}` : 'Nobody going yet' }), buttons);
  }));
}
function openEvents() {
  $('event-voice').replaceChildren(el('option', { value: '', textContent: 'No voice channel' }), ...state.voiceChannels.map((c) => el('option', { value: c, textContent: c })));
  const next = new Date(Math.ceil(Date.now() / 3600e3) * 3600e3); // the next whole hour, in local time for the picker
  $('event-when').value = new Date(next - next.getTimezoneOffset() * 60e3).toISOString().slice(0, 16);
  $('event-error').textContent = '';
  renderEvents();
  if (!$('events-dialog').open) $('events-dialog').showModal();
}
$('events-btn').onclick = openEvents;
$('event-form').onsubmit = (e) => {
  e.preventDefault();
  const at = new Date($('event-when').value).getTime(); // datetime-local: local time
  if (!at) return ($('event-error').textContent = 'Pick a time.');
  eventSend({ do: 'add', title: $('event-title').value, when: at, voice: $('event-voice').value || undefined });
  $('event-title').value = '';
};
// iCalendar (RFC 5545): times in UTC, text escaped (the title is someone else's: no line of theirs can add a field)
function icsOf(e) {
  const t = (ms) => new Date(ms).toISOString().replace(/[-:]|\.\d+/g, '');
  const text = (s) => String(s).replace(/[\\;,]/g, (c) => `\\${c}`).replace(/[\r\n]+/g, ' ');
  return ['BEGIN:VCALENDAR', 'VERSION:2.0', 'PRODID:-//Ping Floyd//Scheduled jams//EN', 'BEGIN:VEVENT', `UID:${text(e.id)}@ping-floyd`, `DTSTAMP:${t(Date.now())}`,
    `DTSTART:${t(e.when)}`, `DTEND:${t(e.when + 2 * 3600e3)}`, `SUMMARY:${text(e.title)}`, `LOCATION:${text(`Ping Floyd: ${roomId(state.address)}${e.voice ? `, ${e.voice}` : ''}`)}`,
    'END:VEVENT', 'END:VCALENDAR', ''].join('\r\n');
}
function saveIcs(e) {
  const a = el('a', { href: URL.createObjectURL(new Blob([icsOf(e)], { type: 'text/calendar' })), download: `${e.title.replace(/[^\w -]+/g, '').trim() || 'jam'}.ics` });
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
}
