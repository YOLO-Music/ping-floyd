// People: the member list, the person dialog (one person's card), ringing a friend into voice, the roster's renames and
// renaming yourself. A page module, loaded after status.ts (index.html's order; load-time code uses only earlier files).
// Split from people.js by job (S6): profiles.ts (pictures, profiles), dms.ts (direct messages), status.ts (User settings,
// status); this file re-exports their names for the files that import them from here.
import './status.js';
import { qualityText } from './sdp.js';
import { rtc } from './rtc.js';
import { muteOn } from './alerts.js';
import { el, iconOf, state, $, openDrawer, setIcon, send, nameOf } from './app.js';
import type { Member } from './app.js';
import { uiChip } from './ui.js';
import { jamTaking } from './native-strip.js';
import { amAdmin, notice, personMember, act } from './admin.js';
import { openMenu, copyText } from './menu.js';
import { uiFader, fromDb, gainDb } from './fader.js';
import { renderMessages, away, roomMuteKey, toast } from './chat.js';
import { renderVoiceChannels, voiceTitle, renderVoice, person, voiceTiles, setPerson, openEars, fullScreen, voiceThere, joinVoice, voiceRows, applyVolume, people } from './voice.js';
import { playCue, cueRest } from './soundboard.js';
import { NAME_COLORS, colorOf, openProfile, paintAvatar, paintOwnAvatar, profiles, restyleNames, showMyName, showProfileOf, styleName } from './profiles.js';
import { dms, openDm, paintDmStatus, renderDms } from './dms.js';
import { PRESENCE, presenceOf, shownLine } from './status.js';

// ---------- members ----------
// A small icon with a name (members' tags, room settings): its tooltip, and what a screen reader says
function tagIcon(name: string, label: string, className = '') {
  const tag = el('span', { className: `tag-icon ${className}`, title: label }, iconOf(name));
  tag.setAttribute('role', 'img');
  tag.setAttribute('aria-label', label);
  return tag;
}
// One account is one person (#560): its devices (one who, a:…) are one row, as the device that's us, else the first to
// join; in voice, admin or active if any of them is, and its devices on hover. Guests: a row per device, as before.
function peopleOf(members: Member[], me = state.me) {
  const by = new Map<string, Member[]>();
  for (const m of members) {
    const k = m.who?.startsWith('a:') ? m.who : `#${m.id}`;
    by.set(k, [...(by.get(k) ?? []), m]);
  }
  return [...by.values()].map((ms): Member => {
    const m = ms.find((x) => x.id === me) ?? ms[0];
    const voice = ms.find((x) => x.voice)?.voice ?? m.voice;
    return {
      ...m,
      voice,
      admin: ms.some((x) => x.admin),
      presence: ms.some((x) => x.presence === 'invisible') ? 'invisible' : ms.some((x) => !x.presence) ? undefined : m.presence,
      devices: ms.map((x) => x.device).filter(Boolean)
    };
  });
}
// The member list (#610): Online (signed in), Guests (no signed identity) and Offline (Invisible ones here, #743, then
// signed-in accounts that joined before, last seen first, at most 100); each folds, and an empty one hides. A host checks
// no identities yet (#549), so there (no offline in its welcome: state.offline null) everyone else is Online, as before.
function renderMembers() {
  const focused = document.activeElement?.closest('.members li')?.dataset.id; // the roster redraws: the focus stays on that person
  const people = peopleOf(state.members);
  const signed = (m: Member) => !state.offline || m.who?.startsWith('a:');
  const shown = people.filter((m) => presenceOf(m) !== 'offline');
  const here = new Set(people.map((m) => m.who)); // a reconnecting friend still shown (ghosted) is never Offline too
  const groups = {
    members: shown.filter(signed).map(memberRow),
    guests: shown.filter((m) => !signed(m)).map(memberRow),
    offline: [
      ...people.filter((m) => !shown.includes(m)).map(memberRow),
      ...[...(state.offline?.values() ?? [])]
        .filter((r) => !here.has(r.who))
        .sort((a, b) => b.seen - a.seen)
        .slice(0, 100)
        .map(offlineRow)
    ]
  };
  for (const [id, rows] of Object.entries(groups)) {
    $(id).replaceChildren(...rows);
    $(id).parentElement.hidden = !rows.length;
  }
  if (focused) document.querySelector(`.members li[data-id="${CSS.escape(focused)}"] .row-btn`)?.focus();
  $('members-title').textContent = `Online — ${groups.members.length}`;
  $('guests-title').textContent = `Guests — ${groups.guests.length}`;
  $('offline-title').textContent = `Offline — ${groups.offline.length}`;
  $('add-channel').hidden = $('add-voice').hidden = !amAdmin();
  renderVoiceChannels(); // who's in which voice channel (pictures too)
  if ($('person-dialog').open) showPerson();
  paintDmStatus();
  restyleNames(); // older messages find their sender by name once the roster is here
}
function memberRow(m: Member) {
  const av = paintAvatar(el('span', { className: 'avatar mini', ariaHidden: 'true' }), m.name, state.pics.get(m.id)); // its letter isn't part of the name
  const p = presenceOf(m),
    on = p !== 'offline'; // Invisible: no voice channel or devices either
  av.dataset.presence = p; // the status dot (#743)
  const who = el(
    'button',
    { type: 'button', className: 'row-btn', onclick: () => (m.id === state.me ? openProfile() : openPerson(m.id)) },
    av,
    el(
      'span',
      { className: 'member-who' }, // volume; kick for admins
      styleName(el('span', { className: 'member-name', textContent: m.name }), m.id, m.name), // one line, cut with …: a wide name font wrapped it
      el('span', { className: 'member-status', textContent: shownLine(m), title: shownLine(m) }) // one line; all of it on hover
    )
  ); // textContent: their own words
  const li = el(
    'li',
    {},
    who,
    el(
      'span',
      { className: 'member-tags' },
      ...[m.id === state.me && 'you', m.admin && tagIcon('crown', 'Admin', 'admin'), on && m.voice && tagIcon('volume-2', `In ${voiceTitle(m.voice)}`)].filter(Boolean)
    )
  );
  li.title = [PRESENCE[p], on && m.voice && `In ${voiceTitle(m.voice)}`, on && m.devices.length && `On ${m.devices.join(', ')}`].filter(Boolean).join(' · ');
  who.setAttribute('aria-description', li.title); // the status and devices for screen readers too (hover only otherwise)
  li.className = p === 'offline' ? 'tappable offline' : 'tappable'; // Invisible: greyed, under Offline
  li.dataset.id = m.id;
  return li;
}
// an Offline row: greyed, not a button (they aren't here); the day they were last seen on hover and for screen readers,
// counted between local midnights (round: a DST day is 23 or 25 hours)
const lastSeen = (seen: number) =>
  `Last seen ${new Intl.RelativeTimeFormat('en', { numeric: 'auto' }).format(Math.round((new Date(seen).setHours(0, 0, 0, 0) - new Date().setHours(0, 0, 0, 0)) / 864e5), 'day')}`;
function offlineRow(r: { name: string; pic?: string; seen: number }) {
  const av = paintAvatar(el('span', { className: 'avatar mini', ariaHidden: 'true' }), r.name, r.pic);
  av.dataset.presence = 'offline';
  const li = el('li', { className: 'offline', title: lastSeen(r.seen) }, av, el('span', { className: 'member-name', textContent: r.name }));
  li.setAttribute('aria-description', li.title);
  return li;
}

const phoneLayout = matchMedia('(max-width: 700px), (pointer: coarse) and (max-height: 500px)'); // as in style.css
phoneLayout.addEventListener?.('change', () => {
  renderVoice();
  if (!phoneLayout.matches) openDrawer(false);
}); // a wider window has no drawer: nothing stays inert
const mutedBadge = () => setIcon(el('span', { className: 'muted-badge' }), 'volume-x', 'Muted for you');

// One person's card (click their name), like Discord's profile popout: picture and status, chips, their delay; Message,
// Call and their Volume (a row fader) in one row, the rest in its ⋯ (cardItems): Mute for me, Mention, and an admin's Moderation.
let personId: number | null = null;
// a .slider's filled part (style.css input.slider): set wherever its value changes
const fillSlider = (s: HTMLInputElement) => s.style.setProperty('--fill', `${((s.value - s.min) / (s.max - s.min)) * 100}%`);
function openPerson(id: number) {
  if (id === state.me || !state.members.some((m) => m.id === id)) return;
  personId = id;
  graphX = null;
  showPerson();
  $('person-dialog').showModal();
}
function showPerson() {
  const m = personMember();
  if (!m) return $('person-dialog').close();
  $('person-voice').hidden = !m.voice;
  const p = presenceOf(m);
  $('person-name').textContent = m.name;
  $('person-more').ariaLabel = `More for ${m.name}`;
  $('person-status').textContent = shownLine(m);
  showProfileOf(m);
  paintAvatar($('person-avatar'), m.name, state.pics.get(m.id)).dataset.presence = p;
  $('person-dialog').style.setProperty('--band', NAME_COLORS[profiles.get(m.id)?.color!] ?? colorOf(m.name)); // the card's band
  const ms = state.latency.get(m.id);
  const q = rtc.peers.get(m.id)?.quality; // the connection bars' numbers (sdp.js)
  // the chips: what's true of them now; the delay's breakdown on hover
  $('person-chips').replaceChildren(
    ...[
      p !== 'online' && uiChip(PRESENCE[p], ({ idle: 'amber', dnd: 'red' } as Record<string, string>)[p]),
      p !== 'offline' && m.voice && uiChip(`In ${voiceTitle(m.voice)}`, 'green'),
      ms != null && uiChip(`${ms} ms`, '', { title: q ? qualityText({ ms, ...q }) : `${ms} ms away` }),
      m.admin && uiChip('Admin', 'low'),
      state.offline && !m.who?.startsWith('a:') && uiChip('Guest'), // as the member list's Guests (renderMembers)
      person(m.name).muted && uiChip('Muted for you', 'red')
    ].filter(Boolean)
  );
  // ~40 ms is the floor between two copies on one computer (npm run latency): past 50 the network adds enough to matter.
  // The graph's 2-min average, not the last sample: a LAN reads ~40-55, and a tip blinking every 2 s moved the buttons under it.
  const log = state.latencyLog.get(m.id) ?? [];
  $('person-tip').hidden = !(log.reduce((a, s) => a + s.ms, 0) / log.length > 50);
  drawGraph();
  $('person-ring').hidden = !state.inVoice || m.voice === state.voice; // ring them into your channel
  $('person-vol').hidden = !m.voice;
  personVol.input.ariaLabel = `${m.name}'s volume`;
  if (document.activeElement !== personVol.input) personVol.set(gainDb(person(m.name).volume));
}
// The card's ⋯ (the shared menu, in the card): what isn't in its row; for an admin a Moderation group (Kick and Ban close the card)
function cardItems(m: Member) {
  const muted = person(m.name).muted,
    video = voiceTiles.get(m.id)?.video,
    shut = () => $('person-dialog').close();
  return [
    ...(phoneLayout.matches ? [{ heading: m.name }] : []), // a phone's sheet covers the card: whom it acts on
    ...(m.voice
      ? [
          { text: 'Mute for me', icon: 'volume-x', toggle: muted, act: () => setPerson(m.name, { muted: !muted }) },
          { text: 'Voice and instrument', icon: 'sliders-vertical', act: () => (shut(), openEars(m.id)) } // the quick popover (voice.js openEars)
        ]
      : []),
    ...(m.voice && video?.srcObject ? [{ text: 'Full screen', icon: 'screen-share', act: () => (shut(), fullScreen(video)) }] : []),
    // menu.js's mention, through its bridge (menu.js doesn't export it)
    { text: 'Mention', icon: 'at-sign', act: () => (shut(), (globalThis as any).mention(m.name)) },
    { text: 'Copy name', icon: 'copy', act: () => copyText(m.name) },
    ...(amAdmin()
      ? [
          '-',
          { heading: 'Moderation' },
          { text: m.admin ? 'Remove admin' : 'Make admin', icon: 'crown', act: () => act(m.admin ? 'unadmin' : 'admin', m) },
          ...(m.admin
            ? []
            : [
                { text: 'Kick', icon: 'user-x', danger: true, act: () => act('kick', m, shut) },
                { text: 'Ban…', icon: 'ban', danger: true, act: () => act('ban', m, shut) }
              ])
        ]
      : [])
  ];
}
// Their delay over the last 2 minutes: a line, and the value under the pointer (or finger) while it's on the graph.
const LOG_MS = 120000,
  GW = 296,
  GH = 72;
let graphX: number | null = null; // pointer position in graph units, null when off the graph
function drawGraph() {
  const log = state.latencyLog.get(personId!) ?? [];
  $('person-graph').hidden = log.length < 2;
  if (log.length < 2) return;
  const now = Date.now(),
    all = log.map((s) => s.ms);
  const top = Math.max(50, ...all) * 1.2; // room above the highest point; a 50 ms floor keeps small wobbles small
  const x = (t: number) => GW - ((now - t) / LOG_MS) * GW,
    y = (ms: number) => GH - 2 - (ms / top) * (GH - 4);
  $('person-line').setAttribute('points', log.map((s) => `${x(s.t).toFixed(1)},${y(s.ms).toFixed(1)}`).join(' '));
  const summary = `Last 2 min: low ${Math.min(...all)}, avg ${Math.round(all.reduce((a, b) => a + b) / all.length)}, high ${Math.max(...all)} ms`;
  $('person-graph').querySelector('svg').setAttribute('aria-label', summary);
  const gx = graphX,
    pick = gx == null ? null : log.reduce((a, b) => (Math.abs(x(b.t) - gx) < Math.abs(x(a.t) - gx) ? b : a));
  $('person-dot').style.display = $('person-cursor').style.display = pick ? '' : 'none';
  if (pick) {
    $('person-dot').setAttribute('cx', x(pick.t));
    $('person-dot').setAttribute('cy', y(pick.ms));
    $('person-cursor').setAttribute('x1', x(pick.t));
    $('person-cursor').setAttribute('x2', x(pick.t));
  }
  $('person-graph-text').textContent = pick ? `${pick.ms} ms, ${Math.round((now - pick.t) / 1000)} s ago` : summary;
}
{
  const svg = $('person-graph').querySelector('svg');
  const at = (e: PointerEvent) => {
    const r = svg.getBoundingClientRect();
    graphX = ((e.clientX - r.left) / r.width) * GW;
    drawGraph();
  };
  svg.onpointermove = svg.onpointerdown = at;
  svg.onpointerleave = () => {
    graphX = null;
    drawGraph();
  };
}
// their voice's volume, only for you: in dB up to 0, as in their quick popover (voice.js earChannel); moving it unmutes
const personVol = uiFader({ label: 'Volume', oninput: (db: number) => personMember() && setPerson(personMember()!.name, { volume: fromDb(db), muted: false }) });
$('person-vol').append(iconOf('volume-2'), personVol.node);
$('person-more').onclick = (e: MouseEvent) => personMember() && openMenu($('person-more'), cardItems(personMember()!), null, e.detail === 0);

// ---------- ring a friend into voice (rules.js ringOf) ----------
// The card's Ring (while you're in voice and they aren't in your channel). A ring rings for RING_MS (soundboard.js
// ringtone), flashes the taskbar and notifies while you're away, with Join and Decline. DND, a muted room or caller:
// shown, silently; Deafen or a jam take: no sound. It stops on Join, Decline, the time, or the caller leaving their channel (ringSync).
const RING_MS = 20000;
let ringing: { from: number; channel: string; timer: ReturnType<typeof setTimeout>; tone: GainNode | null | undefined } | null = null; // tone: the ringtone's gain
$('person-ring').onclick = () => {
  const id = personId!;
  $('person-dialog').close();
  if (send({ t: 'ring', to: id })) notice(`Ringing ${nameOf(id)}…`);
};
function gotRing({ from, channel }: { from: number; channel: string }) {
  const m = state.members.find((x) => x.id === from);
  if (!m || m.voice !== channel || state.voice === channel) return;
  stopRing();
  const quiet = localStorage.dnd === '1' || muteOn(localStorage[roomMuteKey()]) || person(m.name).muted; // Mute for me too
  ringing = { from, channel, timer: setTimeout(stopRing, RING_MS), tone: quiet || state.deafened || jamTaking() ? null : playCue('ring') }; // never into a take
  $('ring-text').textContent = `${m.name} is ringing you: join them in ${voiceTitle(channel)}?`;
  $('ring-dialog').showModal();
  if (quiet || !away()) return;
  if (localStorage.notifyFlash !== 'off') window.pingFloyd?.attention();
  toast(`${m.name} is ringing you`, `Join them in ${voiceTitle(channel)}`, 'ring', () => {}, true); // its click shows the window, the ring on it
}
function stopRing() {
  if (!ringing) return;
  clearTimeout(ringing.timer);
  ringing.tone?.disconnect();
  ringing = null;
  cueRest();
  if ($('ring-dialog').open) $('ring-dialog').close();
}
// each roster: the caller left or moved, or you joined them yourself
function ringSync() {
  if (ringing && (state.members.find((m) => m.id === ringing!.from)?.voice !== ringing.channel || state.voice === ringing.channel)) stopRing();
}
$('ring-decline').onclick = stopRing;
$('ring-dialog').addEventListener('cancel', stopRing); // Escape
$('ring-join').onclick = () => {
  const c = ringing?.channel;
  stopRing();
  if (c && voiceThere(c)) joinVoice(c); // in the click: the audio engine resumes in it
};

// The roster changed: follow renames (your own name; the volume you saved for them by name; open conversations)
// and mark conversations with people who left.
function rosterChanged(members: Member[]) {
  const now = new Map(members.map((m) => [m.id, m])),
    saved: Record<string, unknown> = people; // voice.js's volumes by name
  for (const old of state.members) {
    const m = now.get(old.id);
    if (!m || m.name === old.name) continue;
    voiceRows.delete(m.id); // their name is drawn once per row and tile
    voiceTiles.delete(m.id);
    queueMicrotask(() => state.media.forEach(applyVolume)); // once state.members has the new name (handle stores it next)
    if (m.id === state.me) {
      localStorage.name = $('name').value = m.name;
      showMyName(m.name);
      paintOwnAvatar();
    } else if (saved[old.name] && !saved[m.name]) {
      saved[m.name] = saved[old.name];
      delete saved[old.name];
      localStorage.people = JSON.stringify(people);
    }
  }
  let redraw = false;
  for (const [id, c] of dms) {
    const name = now.get(id)?.name ?? c.name;
    if (name === c.name && c.left === !now.has(id)) continue;
    Object.assign(c, { name, left: !now.has(id) }); // back under the same id after a reconnect: open again
    redraw ||= id === state.dm;
  }
  renderDms();
  if (redraw) renderMessages();
}

// ---------- rename: click your own name (sidebar; the People tab on phones) to change it in the room
$('me-name').onclick = () => {
  $('rename-input').value = $('me-name').textContent;
  $('me-name').hidden = true;
  $('rename-input').hidden = false;
  $('rename-input').focus();
  $('rename-input').select();
};
function endRename(save: boolean) {
  if ($('rename-input').hidden) return;
  const name = $('rename-input').value.trim();
  $('rename-input').hidden = true;
  $('me-name').hidden = false;
  // the room answers with the roster (rosterChanged saves it for reconnects) or a notice why not
  if (save && name && name !== $('me-name').textContent) send({ t: 'rename', name });
}
$('rename-input').onkeydown = (e: KeyboardEvent) => {
  if (e.key === 'Enter') {
    e.preventDefault();
    endRename(true);
  } else if (e.key === 'Escape') endRename(false);
};
$('rename-input').onblur = () => endRename(true);
// S4's global bridge, what's left of it (S6): ui.js (a leaf module Node requires) fills its sliders with it
Object.entries({
  fillSlider: { get: () => fillSlider }
}).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
export { LOG_MS, RING_MS, fillSlider, gotRing, mutedBadge, openPerson, personId, phoneLayout, renderMembers, ringSync, ringing, rosterChanged, showPerson, tagIcon };
// moved to profiles.ts, dms.ts and status.ts (S6): for the files that still import them from here (chat.js, voice.js,
// menu.js, jam-timeline.js)
export { NAME_COLORS, byline, colorOf, inkOn, openProfile, paintAvatar, paintBabyFace, profiles, rgbOf, styleName, whoIs } from './profiles.js';
export { appendDm, closeDm, dms, openDm, renderDm, renderDms } from './dms.js';
export { myStatus, openStatus, presenceOf, statusLine } from './status.js';
