// ---------- song notes (#708; shared/rules.ts 'comment', for everyone, phones too): a flag each on the ruler (its colour, its
// writer's avatar), a range as a translucent band over the lanes (or its track's), a popover with replies, ✓ Resolve,
// Edit and Delete, and the Notes panel beside the tracks: every note in song order, filtered; ↑ ↓ move, Enter jumps there.
// Add one: select a region, or drag the cycle on the ruler, then N or right-click → Add note; else N notes the playhead.
import './jam-export.js';
import { state, send, el, $, iconOf } from './app.js';
import { colorOf, paintAvatar } from './profiles.js';
import { phoneLayout } from './people.js';
import { amAdmin, ask } from './admin.js';
import { myName, formatText } from './chat.js';
import { uiSegments } from './ui.js';
import { jam, clips, owns, barOf, RATE, jview, loopRange, px, jamNotify } from './jam.js';
import { JAM_COLORS, targets, headW, zoomTo } from './jam-timeline.js';
import { jamClock, nowPos, seek } from './jam-play.js';

const NOTE_MAX = 500; // shared/rules.ts JAM.COMMENT_TEXT
// where a note starts: on a region, from its start (shared/rules.ts commentAt)
const noteAt = (n) => {
  const c = n.clip !== undefined && clips().find((x) => x.id === n.clip);
  return c ? c.start + n.at : n.at;
};
const noteMine = (n) => amAdmin() || owns(n);
const noteSend = (change) => send({ t: 'jam', do: 'comment', song: jam.song.id, ...change });
const noteColor = (n) => (n.color !== undefined ? JAM_COLORS[n.color] : colorOf(n.by));
const pingsMe = (text) => rules.mentionOf(['everyone', myName()]).test(text);
const notesOfSong = () => [...(jam.song?.comments ?? [])].sort((a, b) => noteAt(a) - noteAt(b) || a.id - b.id);
const trackName = (n) => jam.song.tracks.find((t) => t.id === n.track)?.name;
const placeText = (n) => {
  const at = noteAt(n),
    a = barOf(at),
    b = barOf(Math.max(at, at + (n.len ?? 0) - 1));
  return `${b > a ? `Bars ${a}–${b}` : `Bar ${a}`} · ${jamClock(at / RATE)}${trackName(n) ? ` · ${trackName(n)}` : ''}`;
};
const avatarOfName = (name) => paintAvatar(el('span', { className: 'avatar mini', ariaHidden: 'true' }), name, state.pics?.get(state.members.find((m) => m.name === name)?.id) ?? null);
const whenText = (ts) => new Date(ts).toLocaleString([], { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });

// ---------- the timeline: flags on the ruler, bands over the lanes (renderSong calls paintPins after the rows)
function paintPins() {
  const hide = !$('jam-pins-done').checked,
    all = notesOfSong().filter((n) => !(hide && n.done)),
    box = $('jam-flags');
  const key = JSON.stringify([all, clips().map((c) => [c.id, c.start, c.in])]);
  if (box.key !== key) {
    box.key = key;
    box.replaceChildren(
      ...all.map((n) => {
        const b = el('button', { type: 'button', className: `jam-flag${n.done ? ' done' : ''}`, title: `${n.by}: ${n.text}` }, avatarOfName(n.by)); // the hover shows it
        b.dataset.n = n.id;
        b.setAttribute('aria-label', `Note by ${n.by}, ${placeText(n)}${n.done ? ', resolved' : ''}: ${n.text}`);
        b.style.setProperty('--x', noteAt(n) / RATE);
        b.style.setProperty('--nc', noteColor(n));
        b.onpointerdown = (e) => e.stopPropagation(); // not the ruler's seek
        b.onclick = () => openNote(b, n);
        return b;
      })
    );
  }
  // a range: a band over every lane, or its track's; made again only where its notes or the row changed
  const bands = all.filter((n) => n.len);
  for (const [id, { row }] of jam.rows) {
    const lane = row.querySelector('.jam-lane'),
      here = bands.filter((n) => n.track === undefined || n.track === id),
      k = JSON.stringify(here.map((n) => [n.id, noteAt(n), n.len, n.color, !!n.done]));
    if (!lane || lane.bandKey === k) continue;
    lane.bandKey = k;
    lane.querySelectorAll(':scope > .jam-band').forEach((x) => x.remove());
    for (const n of here) {
      const band = el('div', { className: `jam-band${n.done ? ' done' : ''}` });
      band.style.setProperty('--x', noteAt(n) / RATE);
      band.style.setProperty('--w', n.len / RATE);
      band.style.setProperty('--nc', noteColor(n));
      lane.prepend(band); // under the regions
    }
  }
  paintPinsPanel();
  notePopSync();
}

// ---------- the note's popover: the note, its replies and a reply box; ✓ Resolve; Edit and Delete (its writer or an admin)
const notePop = el('div', { className: 'jam-menu jam-note-pop', role: 'dialog', tabIndex: -1 });
notePop.popover = 'auto';
notePop.setAttribute('aria-label', 'Note');
$('jam-dialog').append(notePop);
function popNear(anchor) {
  if (!notePop.matches(':popover-open')) notePop.showPopover();
  const at = anchor.getBoundingClientRect(),
    w = jview();
  notePop.style.left = `${Math.max(8, Math.min(at.left, w.innerWidth - notePop.offsetWidth - 8))}px`;
  notePop.style.top = `${Math.max(8, Math.min(at.bottom + 4, w.innerHeight - notePop.offsetHeight - 8))}px`;
}
const noteBox = (value, label) => {
  const t = el('textarea', { value, maxLength: NOTE_MAX, rows: 2, placeholder: label, autocomplete: 'off' });
  t.setAttribute('aria-label', label);
  return t;
};
// Enter sends, Shift+Enter a new line
const onEnter = (t, go) =>
  (t.onkeydown = (e) => {
    if (e.key !== 'Enter' || e.shiftKey || e.isComposing) return;
    e.preventDefault();
    if (t.value.trim()) go(t.value);
  });
function openNote(anchor, n, focus = 'reply') {
  notePop.note = n.id;
  notePop.shown = JSON.stringify(n);
  notePop.anchor = anchor;
  const reply = notePop.reply?.note === n.id ? notePop.reply : Object.assign(noteBox('', 'Reply…'), { note: n.id }); // a reply being typed stays when the note changes
  notePop.reply = reply;
  onEnter(reply, (text) => {
    noteSend({ comment: n.id, reply: text });
    reply.value = '';
  });
  const line = (who, ts, text, edited) =>
    el(
      'div',
      { className: 'jam-note-line' },
      avatarOfName(who),
      el(
        'div',
        {},
        el('div', { className: 'jam-note-by' }, el('strong', { textContent: who }), el('span', { textContent: ` ${whenText(ts)}${edited ? ' (edited)' : ''}` })),
        el('div', { className: 'jam-note-text' }, formatText(text))
      )
    );
  const act = (text, icon, go, cls = '') => el('button', { type: 'button', className: `jam-pill ${cls}`, onclick: go }, iconOf(icon), text);
  notePop.style.setProperty('--nc', noteColor(n));
  notePop.replaceChildren(
    el('div', { className: 'jam-note-place' }, el('span', { textContent: placeText(n) }), ...(n.done ? [el('span', { className: 'ui-chip green', textContent: `Resolved by ${n.done.by}` })] : [])),
    line(n.by, n.ts, n.text, n.edited),
    ...(n.replies ?? []).map((r) => line(r.by, r.ts, r.text)),
    reply,
    el(
      'div',
      { className: 'jam-note-acts' },
      act(n.done ? 'Reopen' : 'Resolve', n.done ? 'pin' : 'check', () => noteSend({ comment: n.id, done: !n.done })),
      ...(noteMine(n)
        ? [
            act('Edit', 'pencil', () => composeNote(anchor, null, n)),
            act('Delete', 'trash-2', () => ask('Delete this note and its replies for everyone?', 'Delete', () => noteSend({ comment: n.id, del: true })), 'danger')
          ]
        : [])
    )
  );
  popNear(anchor);
  if (focus === 'reply') reply.focus();
  else if (focus) notePop.focus(); // a jump: Space then plays from there (jam.js)
}
// A new note at spot ({ at, len?, track?, clip? }), or editing note n: its text and colour
function composeNote(anchor, spot, n = null) {
  notePop.note = null;
  notePop.reply = null;
  let color = n?.color;
  const text = noteBox(n?.text ?? '', 'A note for everyone: @name to ping them');
  const swatches = el(
    'div',
    { className: 'jam-note-colors', role: 'radiogroup', ariaLabel: 'Note colour' },
    ...[undefined, ...JAM_COLORS.keys()].map((k) => {
      const b = el('button', { type: 'button', className: 'jam-swatch', role: 'radio', title: k === undefined ? 'Their name colour' : `Colour ${k + 1}` });
      b.style.background = k === undefined ? colorOf(n?.by ?? myName()) : JAM_COLORS[k];
      b.setAttribute('aria-label', b.title);
      b.setAttribute('aria-checked', String(k === color));
      b.onclick = () => {
        color = k;
        swatches.querySelectorAll('button').forEach((x) => x.setAttribute('aria-checked', String(x === b)));
      };
      return b;
    })
  );
  const save = () => {
    if (!text.value.trim()) return text.focus();
    if (n) noteSend({ comment: n.id, text: text.value, color: color ?? null });
    else noteSend({ ...spot, text: text.value, ...(color !== undefined && { color }) });
    notePop.hidePopover();
  };
  onEnter(text, save);
  const where = n ? placeText(n) : placeText({ ...spot, at: spot.at, clip: undefined });
  notePop.style.setProperty('--nc', n ? noteColor(n) : colorOf(myName()));
  notePop.replaceChildren(
    el('div', { className: 'jam-note-place' }, el('span', { textContent: n ? `Edit note · ${where}` : `New note · ${where}` })),
    text,
    swatches,
    el(
      'div',
      { className: 'jam-note-acts' },
      el('button', { type: 'button', className: 'jam-pill', textContent: 'Cancel', onclick: () => notePop.hidePopover() }),
      el('button', { type: 'button', className: 'jam-pill primary', textContent: n ? 'Save' : 'Add note', onclick: save })
    )
  );
  popNear(anchor);
  text.focus();
}
// the popover follows the song: a reply or resolve from anyone shows at once; a note that went closes it
function notePopSync() {
  if (!notePop.matches(':popover-open') || notePop.note == null) return;
  const n = jam.song?.comments?.find((x) => x.id === notePop.note),
    flag = n && $('jam-flags').querySelector(`[data-n="${n.id}"]`);
  if (!n) return notePop.hidePopover();
  if (notePop.shown === JSON.stringify(n)) return; // a roster: nothing new
  const typing = jview().document.activeElement === notePop.reply;
  openNote(flag ?? notePop.anchor, n, typing ? 'reply' : null);
}
// a new note's place: a selected (or focused) region, else the cycle while Loop is on, else the playhead
function noteSpot(at = null) {
  const [hit] = targets();
  if (hit && at === null) return { at: hit[1].start, len: hit[1].length, track: hit[0].id, clip: hit[1].id };
  if (jam.loop.on && at === null) {
    const r = loopRange();
    return { at: r.start, len: r.end - r.start };
  }
  return { at: Math.max(0, Math.round(at ?? nowPos())) };
}
// the popover under the spot on the ruler
function spotAnchor(spot) {
  const r = $('jam-ruler').getBoundingClientRect(),
    v = $('jam-tracks').getBoundingClientRect(),
    x = Math.min(Math.max(r.left + px(spot.at), v.left + headW()), v.right - 40); // in view
  return { getBoundingClientRect: () => ({ left: x, bottom: r.bottom }), focus: () => {} };
}
const addNote = (spot) => composeNote(spotAnchor(spot), spot);
// N adds one (anyone, outside text fields)
$('jam-dialog').addEventListener('keydown', (e) => {
  if (
    e.defaultPrevented ||
    e.key.toLowerCase() !== 'n' ||
    e.ctrlKey ||
    e.metaKey ||
    e.altKey ||
    !jam.song ||
    e.target.closest('input, select, textarea, [contenteditable], #fx-dialog, .jam-rack-pop, .jam-note-pop')
  )
    return;
  e.preventDefault();
  if (!e.repeat) addNote(noteSpot());
});
// right-click on the ruler (a long press on a phone; menu.js): Add note there, or over the cycle
let rulerX = null; // where the menu was asked for; null: from the keyboard (the Menu key, Shift+F10), at the playhead
for (const t of ['pointerdown', 'contextmenu', 'keydown']) $('jam-ruler').addEventListener(t, (e) => (rulerX = t === 'keydown' ? null : e.clientX));
function rulerItems(t) {
  if (!jam.song || t.closest('.jam-flag, .jam-marker')) return null;
  const at = rulerX === null ? Math.round(nowPos()) : Math.round(((rulerX - $('jam-ruler').getBoundingClientRect().left) / jam.pps) * RATE),
    cycle = jam.loop.on && loopRange();
  return [
    $('jam-ruler-canvas'),
    [
      { text: 'Add note here', key: 'N', icon: 'pin', act: () => addNote({ at: Math.max(0, at) }) },
      ...(cycle
        ? [
            {
              text: `Add note on ${jam.loop.to - 1 > jam.loop.from ? `bars ${jam.loop.from}–${jam.loop.to - 1}` : `bar ${jam.loop.from}`}`,
              icon: 'pin',
              act: () => addNote({ at: cycle.start, len: cycle.end - cycle.start })
            }
          ]
        : [])
    ]
  ];
}

// ---------- the Notes panel: song order, Open / Resolved / Mine / @me, ↑ ↓ and Enter
const pinsFilter = uiSegments(
  { ariaLabel: 'Show notes' },
  [
    ['open', 'Open'],
    ['done', 'Resolved'],
    ['mine', 'Mine'],
    ['me', '@me', 'Notes that mention you']
  ],
  'open'
);
$('jam-pins-filter').append(pinsFilter);
pinsFilter.onchange = () => paintPinsPanel();
const FILTERS = {
  open: (n) => !n.done,
  done: (n) => !!n.done,
  mine: (n) => owns(n),
  me: (n) => [n.text, ...(n.replies ?? []).map((r) => r.text)].some(pingsMe)
};
function paintPinsPanel() {
  if (!jam.song) return;
  const open = (jam.song.comments ?? []).filter((n) => !n.done).length;
  $('jam-pins-count').textContent = open > 99 ? '99+' : String(open);
  $('jam-pins-count').hidden = !open;
  $('jam-pins-btn').setAttribute('aria-pressed', String(!$('jam-pins').hidden));
  $('jam-pins-btn').setAttribute('aria-label', `Notes, ${open} open`);
  if ($('jam-pins').hidden) return;
  const shown = notesOfSong().filter(FILTERS[pinsFilter.value] ?? FILTERS.open),
    list = $('jam-pins-list'),
    focus = jview().document.activeElement?.closest?.('#jam-pins-list [data-n]')?.dataset.n;
  list.replaceChildren(
    ...shown.map((n) => {
      const b = el(
        'button',
        { type: 'button', className: `jam-pin${n.done ? ' done' : ''}` },
        el('span', { className: 'jam-pin-place', textContent: placeText(n) }),
        el('span', { className: 'jam-pin-text', textContent: n.text }),
        el('span', { className: 'jam-pin-by' }, avatarOfName(n.by), `${n.by}${n.replies?.length ? ` · ${n.replies.length} repl${n.replies.length > 1 ? 'ies' : 'y'}` : ''}`)
      );
      b.dataset.n = n.id;
      b.style.setProperty('--nc', noteColor(n));
      b.onclick = () => jumpTo(n);
      return el('li', {}, b);
    })
  );
  if (focus) list.querySelector(`[data-n="${focus}"]`)?.focus();
  $('jam-pins-empty').hidden = !!shown.length;
  $('jam-pins-empty').textContent = jam.song.comments?.length ? 'None here.' : 'No notes yet. Select a region or drag the cycle, then press N.';
}
$('jam-pins-list').onkeydown = (e) => {
  if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
  e.preventDefault();
  const all = [...$('jam-pins-list').querySelectorAll('button')],
    i = all.indexOf(jview().document.activeElement);
  all[Math.max(0, Math.min(all.length - 1, i + (e.key === 'ArrowDown' ? 1 : -1)))]?.focus();
};
// the playhead jumps there, the view scrolls (and a range zooms) to fit it, and the note opens
function jumpTo(n) {
  const at = noteAt(n),
    box = $('jam-tracks'),
    view = box.clientWidth - headW();
  if (n.len) zoomTo((view * 0.8) / (n.len / RATE));
  box.scrollLeft = Math.max(0, px(at) - (n.len ? view * 0.1 : view / 3));
  if (!jam.rec) seek(at);
  paintPins();
  if (phoneLayout.matches) openPins(false); // the panel covers the song there
  openNote($('jam-flags').querySelector(`[data-n="${n.id}"]`) ?? spotAnchor({ at }), n, 'pop'); // a hidden resolved one: under its spot
}
function openPins(on = $('jam-pins').hidden) {
  $('jam-pins').hidden = !on;
  if (on && !$('jam-chat').hidden) $('jam-chat-btn').click(); // one panel at a time
  $('jam-dialog').style.setProperty('--chat-top', `${$('jam-dialog').querySelector('.jam-head').offsetHeight}px`);
  paintPinsPanel();
  if (on) ($('jam-pins-list').querySelector('button') ?? pinsFilter.querySelector('input:checked'))?.focus();
  else $('jam-pins-btn').focus();
}
// Escape in the panel closes it, not the song (jam.js's cancel asks this first)
function pinsEscape() {
  if ($('jam-pins').hidden || !$('jam-pins').contains(jview().document.activeElement)) return false;
  openPins(false);
  return true;
}
$('jam-pins-btn').onclick = () => openPins();
$('jam-pins-back').onclick = () => openPins(false);
$('jam-chat-btn').addEventListener('click', () => !$('jam-pins').hidden && !$('jam-chat').hidden && (($('jam-pins').hidden = true), paintPinsPanel()));
$('jam-pins-done').checked = localStorage.jamNotesDone !== 'off';
$('jam-pins-done').onchange = () => {
  localStorage.jamNotesDone = $('jam-pins-done').checked ? 'on' : 'off';
  paintPins();
};

// ---------- notifications (jam.js gotJamSong): a new note that @mentions you, or a reply to yours or mentioning you. What a
// change added carries its time (the song's changed). shortcut: no bell yet (#654): a desktop notification only; add the
// bell's entry when it lands.
function notesArrived(song, from) {
  const was = jam.list.find((s) => s.id === song.id); // as it was (the room's 'jams' comes after its jamSong)
  if (!from || from === state.me || song.deleted || !was || song.changed <= was.changed) return; // an open's reply, a move to the Drive (keeps the time)
  for (const n of song.comments ?? []) {
    const r = n.replies?.at(-1);
    const title =
      n.ts === song.changed
        ? pingsMe(n.text) && `${n.by} mentioned you in a note on ${song.name}`
        : r?.ts === song.changed && (song.mine?.has(n.id) || pingsMe(r.text)) && `${r.by} replied to a note on ${song.name}`;
    if (title) jamNotify('note', true, from, song, title);
  }
}
export { paintPins, addNote, notePop, notesArrived, rulerItems, pinsEscape };
