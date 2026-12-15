// ---------- scheduled jams (rules.js eventChange): a room's events with Going (by name), a reminder 10 minutes before for
// those going (a local timer, a notice and a toast: no server push, so the room server stays on the free plan), and an .ics
// to add one to a calendar. The room keeps them ({t:'event'} changes, {t:'events'} lists); the app only shows and asks.
// A classic script sharing app.js's globals.
import './shortcuts.js';
import { $, send, el, setPressed, state, roomId } from './app.js';
import { notice, amAdmin, ask } from './admin.js';
import { myName, toast } from './chat.js';
let scheduled = [],
  myEvents = null; // the room's (rules.js eventsFor), and the ids of those I made (null: an older server's, by name)
const myEvent = (e) => (myEvents ? myEvents.has(e.id) : e.by === myName());
const REMIND_MS = 10 * 60e3;
// id -> its timer; ids already said (a later list sets the timers again; kept for the tab, so a reload doesn't say it twice)
const reminders = new Map(),
  reminded = new Set(JSON.parse(sessionStorage.reminded ?? '[]'));
let eventAsked = 0; // when we last sent a change: a notice soon after is its refusal (admin.js shows it in the dialog)
function gotEvents(list, mine) {
  // after each welcome, and every change's (an older server sends none: no button)
  $('events-btn').hidden = false;
  const had = new Set(scheduled.map((e) => e.id));
  scheduled = Array.isArray(list) ? list : [];
  myEvents = Array.isArray(mine) ? new Set(mine) : null;
  if (scheduled.some((e) => !had.has(e.id) && myEvent(e))) $('event-title').value = ''; // ours landed (a refusal keeps the title)
  for (const t of reminders.values()) clearTimeout(t);
  reminders.clear();
  for (const e of scheduled) {
    const wait = e.when - REMIND_MS - Date.now();
    if (e.going?.includes(myName()) && e.when > Date.now() && wait < 2 ** 31 - 1)
      reminders.set(
        e.id,
        setTimeout(() => remind(e), Math.max(0, wait))
      );
  }
  if ($('events-dialog').open) {
    $('event-error').textContent = '';
    renderEvents();
  }
}
function remind(e) {
  if (reminded.has(e.id) || e.when <= Date.now()) return; // (a timer can fire late, after the computer slept)
  reminded.add(e.id);
  sessionStorage.reminded = JSON.stringify([...reminded]);
  const text = `${e.title} starts in ${Math.max(1, Math.round((e.when - Date.now()) / 60e3))} min${e.voice ? `, in ${e.voice}` : ''}.`;
  notice(text);
  toast('Scheduled jam', text, `event-${e.id}`, openEvents);
}
const eventSend = (msg) => {
  eventAsked = Date.now();
  send({ t: 'event', ...msg });
};
const eventTime = (ms) => new Date(ms).toLocaleString([], { weekday: 'short', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
function renderEvents() {
  const me = myName(),
    list = $('events-list'),
    focused = list.contains(document.activeElement) && document.activeElement.getAttribute('aria-label');
  $('events-empty').hidden = scheduled.length > 0;
  list.replaceChildren(
    ...scheduled.map((e) => {
      const going = e.going ?? [],
        mine = going.includes(me);
      const rsvp = el('button', { type: 'button', className: 'secondary', textContent: 'Going' });
      setPressed(rsvp, mine);
      rsvp.setAttribute('aria-label', `Going to ${e.title}`);
      rsvp.onclick = () => eventSend({ do: 'rsvp', id: e.id, going: !mine });
      const ics = el('button', { type: 'button', className: 'btn-ghost', textContent: 'Add to calendar' });
      ics.setAttribute('aria-label', `Add ${e.title} to calendar`);
      ics.onclick = () => saveIcs(e);
      const buttons = el('div', { className: 'event-buttons' }, rsvp, ics);
      if (myEvent(e) || amAdmin()) {
        const del = el('button', { type: 'button', className: 'danger', textContent: 'Delete' });
        del.setAttribute('aria-label', `Delete ${e.title}`);
        del.onclick = () => ask(`Delete “${e.title}”?`, 'Delete', () => eventSend({ do: 'delete', id: e.id }));
        buttons.append(del);
      }
      return el(
        'li',
        {},
        el('span', { className: 'event-when', textContent: `${eventTime(e.when)}${e.voice ? ` · ${e.voice}` : ''}` }),
        el('strong', { className: 'event-title', textContent: e.title }),
        el('span', { className: 'event-going', textContent: going.length ? `Going: ${going.join(', ')}` : 'Nobody going yet' }),
        buttons
      );
    })
  );
  if (focused) [...list.querySelectorAll('button')].find((b) => b.getAttribute('aria-label') === focused)?.focus(); // a re-render keeps your place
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
};
// iCalendar (RFC 5545): times in UTC, text escaped (the title is someone else's: no line of theirs can add a field)
function icsOf(e) {
  const t = (ms) => new Date(ms).toISOString().replace(/[-:]|\.\d+/g, '');
  const text = (s) =>
    String(s)
      .replace(/[\\;,]/g, (c) => `\\${c}`)
      .replace(/[\r\n]+/g, ' ');
  return [
    'BEGIN:VCALENDAR',
    'VERSION:2.0',
    'PRODID:-//Ping Floyd//Scheduled jams//EN',
    'BEGIN:VEVENT',
    `UID:${text(e.id)}@ping-floyd`,
    `DTSTAMP:${t(Date.now())}`,
    `DTSTART:${t(e.when)}`,
    `DTEND:${t(e.when + 2 * 3600e3)}`,
    `SUMMARY:${text(e.title)}`,
    `LOCATION:${text(`Ping Floyd: ${roomId(state.address)}${e.voice ? `, ${e.voice}` : ''}`)}`,
    'END:VEVENT',
    'END:VCALENDAR',
    ''
  ].join('\r\n');
}
function saveIcs(e) {
  const a = el('a', { href: URL.createObjectURL(new Blob([icsOf(e)], { type: 'text/calendar' })), download: `${e.title.replace(/[^\w -]+/g, '').trim() || 'jam'}.ics` });
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
}

// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({ remind: { get: () => remind }, scheduled: { get: () => scheduled, set: (v) => (scheduled = v) }, reminded: { get: () => reminded } }).forEach(
  ([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true })
);
export { gotEvents, eventAsked };
