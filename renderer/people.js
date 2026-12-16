// Members, profile pictures, profiles, the person dialog, direct messages, rename.
// A page module importing app.js's names (index.html's order; load-time code uses only earlier files).
// ---------- members ----------
// A small icon with a name (members' tags, room settings): its tooltip, and what a screen reader says
import './riff.js';
import { qualityText } from './sdp.js';
import { rtc } from './rtc.js';
import { babyFace } from './beth.js';
import { muteOn } from './alerts.js';
import { el, iconOf, state, $, openDrawer, setIcon, send, showConnectError, storedJson, setPressed, nameOf, showTab, openWhatsNew, desktop } from './app.js';
import { uiRow, uiPicker, uiChip } from './ui.js';
import { jamTaking } from './native-strip.js';
import { amAdmin, notice, personMember, act } from './admin.js';
import { openMenu, copyText } from './menu.js';
import { uiFader, fromDb, gainDb } from './fader.js';
import {
  cancelReply,
  renderMessages,
  renderChannels,
  sayChat,
  raise,
  away,
  paintUnread,
  channelStart,
  set$below,
  set$stuck,
  atBottom,
  paintJump,
  timeOf,
  fwdLine,
  formatText,
  viewImage,
  roomMuteKey,
  toast,
  paintSwitches,
  openEmoji
} from './chat.js';
import { jpegOf } from './files.js';
import { renderVoiceChannels, voiceTitle, renderVoice, person, voiceTiles, setPerson, openEars, fullScreen, setView, voiceThere, joinVoice, voiceRows, applyVolume, people, paintMe } from './voice.js';
import { playCue, cueRest } from './soundboard.js';
function tagIcon(name, label, className = '') {
  const tag = el('span', { className: `tag-icon ${className}`, title: label }, iconOf(name));
  tag.setAttribute('role', 'img');
  tag.setAttribute('aria-label', label);
  return tag;
}
// One account is one person (#560): its devices (one who, a:…) are one row, as the device that's us, else the first to
// join; in voice, admin or active if any of them is, and its devices on hover. Guests: a row per device, as before.
function peopleOf(members, me = state.me) {
  const by = new Map();
  for (const m of members) {
    const k = m.who?.startsWith('a:') ? m.who : `#${m.id}`;
    by.set(k, [...(by.get(k) ?? []), m]);
  }
  return [...by.values()].map((ms) => {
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
  const signed = (m) => !state.offline || m.who?.startsWith('a:');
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
function memberRow(m) {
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
const lastSeen = (seen) =>
  `Last seen ${new Intl.RelativeTimeFormat('en', { numeric: 'auto' }).format(Math.round((new Date(seen).setHours(0, 0, 0, 0) - new Date().setHours(0, 0, 0, 0)) / 864e5), 'day')}`;
function offlineRow(r) {
  const av = paintAvatar(el('span', { className: 'avatar mini', ariaHidden: 'true' }), r.name, r.pic);
  av.dataset.presence = 'offline';
  const li = el('li', { className: 'offline', title: lastSeen(r.seen) }, av, el('span', { className: 'member-name', textContent: r.name }));
  li.setAttribute('aria-description', li.title);
  return li;
}

const COLORS = ['#5865f2', '#3ba55c', '#e67e22', '#ed4245', '#eb459e', '#9b59b6', '#1abc9c', '#f0b232'];
const colorOf = (name) => COLORS[[...name].reduce((h, c) => (h * 31 + c.codePointAt(0)) >>> 0, 7) % COLORS.length];
const rgbOf = (hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
const lumOf = (hex) =>
  rgbOf(hex)
    .map((v) => v / 255)
    .map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4))
    .reduce((s, v, i) => s + v * [0.2126, 0.7152, 0.0722][i], 0);
const inkOn = (hex) => (1.05 / (lumOf(hex) + 0.05) >= (lumOf(hex) + 0.05) / 0.0563 ? '#fff' : '#111214'); // text on a color: whichever contrasts more
// a letter icon (avatars, rooms) in the name's color: ≥ 4.5:1 on every COLORS entry (white alone fell to 1.9:1)
const tint = (av, name) => {
  av.style.setProperty('--color', colorOf(name));
  av.style.color = inkOn(colorOf(name));
};
// /babytalk (#683, #718): while it's on (body.babytalk, style.css), every picture is a baby (beth.js babyFace): by the room's
// seed (new each time it's turned on) and the name, so everyone sees the same ones, history included
const babyUrl = (name) => `url("data:image/svg+xml,${encodeURIComponent(babyFace(state.babySeed, name))}")`;
const paintBabyFace = (av) => av.style.setProperty('--baby', babyUrl(av.dataset.baby)); // CSSOM, not markup: the page's CSP allows it
// A colored initial, or their profile picture. Only redrawn when it changes: renderVoice runs often.
function paintAvatar(av, name, pic = null) {
  const key = `${name}\n${pic}`;
  if (av.painted === key) return av;
  av.painted = key;
  av.dataset.baby = name;
  paintBabyFace(av);
  tint(av, name);
  av.replaceChildren(pic ? el('img', { src: pic, alt: '' }) : ([...name.trim()][0] ?? '?').toUpperCase());
  return av;
}
const phoneLayout = matchMedia('(max-width: 700px), (pointer: coarse) and (max-height: 500px)'); // as in style.css
phoneLayout.addEventListener?.('change', () => {
  renderVoice();
  if (!phoneLayout.matches) openDrawer(false);
}); // a wider window has no drawer: nothing stays inert
const mutedBadge = () => setIcon(el('span', { className: 'muted-badge' }), 'volume-x', 'Muted for you');

// ---------- profile picture
// Picked on the join screen (or by clicking your own in the sidebar), kept on this device, sent on every join.
async function avatarFrom(file) {
  // a 128 px square JPEG from the middle of the picture
  const bmp = await createImageBitmap(file);
  try {
    const s = Math.min(bmp.width, bmp.height);
    return jpegOf(bmp, 128, 128, 0.85, [(bmp.width - s) / 2, (bmp.height - s) / 2, s, s]); // ~10 KB; the rooms take up to 40,000 characters
  } finally {
    bmp.close();
  }
}
function paintOwnAvatar() {
  const name = $('name').value.trim() || '?';
  paintAvatar($('pic-btn'), name, localStorage.pic);
  paintAvatar($('me-pic'), name, localStorage.pic);
  paintAvatar($('profile-pic'), name, localStorage.pic);
  $('pic-remove').hidden = $('profile-pic-remove').hidden = !localStorage.pic;
}
function setAvatar(pic) {
  if (pic) localStorage.pic = pic;
  else delete localStorage.pic;
  paintOwnAvatar();
  if (state.joined) send({ t: 'avatar', pic: pic ?? null });
}
$('pic-btn').onclick = $('profile-pic').onclick = () => $('pic-file').click();
$('pic-remove').onclick = $('profile-pic-remove').onclick = () => setAvatar(null);
$('pic-file').onchange = async () => {
  const file = $('pic-file').files[0];
  $('pic-file').value = ''; // the same file again still fires
  if (!file) return;
  try {
    setAvatar(await avatarFrom(file));
  } catch {
    (state.joined ? notice : showConnectError)("Couldn't read that picture. Try a JPEG or PNG.");
  }
};
$('name').addEventListener('input', paintOwnAvatar);
paintOwnAvatar();

// ---------- profiles: name color and font, about me (everyone sees them); your chat font (only you)
// Each name color has contrast >= 4.5:1 (WCAG AA) on both --bg #313338 and --bg-2 #2b2d31; host.test.js checks that,
// and that these are the keys the room servers take (rules.js).
const NAME_COLORS = {
  red: '#ff7b7b',
  orange: '#ff9f43',
  gold: '#f5c542',
  lime: '#a3e635',
  green: '#4ade80',
  teal: '#2dd4bf',
  sky: '#38bdf8',
  blue: '#7fa7ff',
  violet: '#b69bff',
  purple: '#d68cff',
  pink: '#ff7eb6',
  silver: '#c7ccd4'
};
// the same keys darker for the light theme (4.5:1 on its --bg #ffffff and --bg-2 #f2f3f5; host.test.js checks that too)
const NAME_COLORS_LIGHT = {
  red: '#c62828',
  orange: '#a84b00',
  gold: '#806400',
  lime: '#467010',
  green: '#137a3a',
  teal: '#0f766e',
  sky: '#0369a1',
  blue: '#3451d1',
  violet: '#6d4ad6',
  purple: '#9333ea',
  pink: '#be185d',
  silver: '#5f6670'
};
const nameColors = () => (document.documentElement.dataset.scheme === 'light' ? NAME_COLORS_LIGHT : NAME_COLORS);
// Installed fonts only (the CSP allows no font downloads): Windows, macOS/iOS, Linux and Android each find one, and
// the last is a generic every system has.
const NAME_FONTS = {
  serif: 'Georgia, Cambria, "Times New Roman", "Noto Serif", "DejaVu Serif", serif',
  mono: 'ui-monospace, "SF Mono", Menlo, Consolas, "DejaVu Sans Mono", "Roboto Mono", monospace',
  rounded: 'ui-rounded, "SF Pro Rounded", "Arial Rounded MT Bold", "Varela Round", Nunito, system-ui, sans-serif',
  hand: '"Segoe Print", "Bradley Hand", "Comic Sans MS", "Comic Neue", cursive',
  narrow: '"Arial Narrow", "Avenir Next Condensed", "Roboto Condensed", "sans-serif-condensed", "Liberation Sans Narrow", "DejaVu Sans Condensed", sans-serif'
};
const CHAT_FONTS = { serif: NAME_FONTS.serif, mono: NAME_FONTS.mono, readable: '"Atkinson Hyperlegible", OpenDyslexic, Verdana, "DejaVu Sans", "Noto Sans", sans-serif' };
const profiles = new Map(); // member id -> { color, font, about }
const myProfile = () => storedJson('profile', {});
// ids change every join (and host.js counts from 1 again after a restart, keeping the chat): an older message's sender
// is the member with that id and name, else someone with that name, else nobody (never whoever has that id now)
const whoIs = (id, name) => (state.members.find((m) => m.id === id && m.name === name) ?? state.members.find((m) => m.name === name))?.id;
function paintName(node, p) {
  node.style.setProperty('color', nameColors()[p.color] ?? '');
  node.style.setProperty('font-family', NAME_FONTS[p.font] ?? '');
  node.style.setProperty('font-size-adjust', NAME_FONTS[p.font] ? '0.5' : ''); // the default font's x-height: no font looks bigger or smaller
}
const restyleName = (n) => paintName(n, profiles.get(whoIs(n.who.id, n.who.name)) ?? {});
const restyleAvatar = (av) => paintAvatar(av, av.who.name, state.pics.get(whoIs(av.who.id, av.who.name)));
// A name drawn anywhere (chat, members, voice, the person card), kept in its owner's color and font as profiles change.
function styleName(node, id, name) {
  node.classList.add('styled-name');
  node.who = { id, name };
  restyleName(node);
  return node;
}
function restyleNames() {
  document.querySelectorAll('.styled-name').forEach(restyleName);
  document.querySelectorAll('.msg-avatar').forEach(restyleAvatar);
}
// A chat message's sender, like Discord: their picture and name (click either for their card, or your own profile).
// A message from the same person within 5 minutes of the last one goes under it without them (.cont).
function byline(li, who, m, prev) {
  const av = el('span', { className: 'avatar msg-avatar' });
  av.who = { id: m.from, name: m.name };
  av.setAttribute('aria-hidden', 'true'); // the name says who
  restyleAvatar(av);
  styleName(who, m.from, m.name);
  who.tabIndex = 0;
  who.setAttribute('role', 'button');
  const open = () => {
    const id = whoIs(m.from, m.name);
    if (id === state.me) openProfile();
    else openPerson(id);
  };
  av.onclick = who.onclick = open;
  who.onkeydown = (e) => {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      open();
    }
  };
  const p = prev?.sender;
  li.sender = { from: m.from, name: m.name, ts: m.ts };
  li.classList.toggle('cont', !!p && p.from === m.from && p.name === m.name && m.ts - p.ts < 5 * 60000);
  li.append(av);
}
function showProfileOf(m) {
  // in the person card, under their name
  styleName($('person-name'), m.id, m.name);
  $('person-about').textContent = profiles.get(m.id)?.about ?? '';
  $('person-about').hidden = !$('person-about').textContent;
}
// your name by the me-panel; its label starts with the name it shows (WCAG's label in name)
function showMyName(name) {
  $('me-name').textContent = name;
  $('me-name').setAttribute('aria-label', `${name}, change your name`);
}
function gotProfiles(all) {
  // welcome
  profiles.clear();
  for (const [id, p] of Object.entries(all ?? {})) profiles.set(Number(id), p);
  styleName($('me-name'), state.me, $('me-name').textContent);
  restyleNames(); // the chat was drawn before the pictures and profiles came
  sentProfile = '{}'; // a new connection: the room has nothing of ours yet
  sendProfile();
}
function gotProfile(msg) {
  profiles.set(msg.id, msg.profile);
  restyleNames();
  if ($('person-dialog').open) showPerson();
}
let sentProfile = '{}',
  profileAt = 0,
  profileTimer = null;
function sendProfile() {
  clearTimeout(profileTimer);
  const p = localStorage.profile ?? '{}';
  if (!state.joined || p === sentProfile) return;
  // the room server takes one change per 2 s
  profileTimer = setTimeout(
    () => {
      sentProfile = p;
      profileAt = Date.now();
      send({ t: 'profile', profile: JSON.parse(p) });
    },
    Math.max(0, profileAt + 2100 - Date.now())
  );
}
function applyChatFont() {
  const f = CHAT_FONTS[localStorage.chatFont];
  if (f) document.documentElement.style.setProperty('--chat-font', f);
  else document.documentElement.style.removeProperty('--chat-font');
}
applyChatFont();
const capital = (s) => s[0].toUpperCase() + s.slice(1);
$('profile-colors').append(
  ...['', ...Object.keys(NAME_COLORS)].map((key) => {
    const radio = el('input', { type: 'radio', name: 'name-color', value: key });
    radio.setAttribute('aria-label', key ? capital(key) : 'Default');
    const swatch = el('label', { className: 'swatch', title: key ? capital(key) : 'Default' }, radio);
    return swatch;
  })
);
function previewProfile() {
  $('profile-preview').textContent = $('me-name').textContent || $('name').value.trim() || 'You';
  paintName($('profile-preview'), myProfile());
}
function openProfile() {
  const p = myProfile();
  for (const r of /** @type {NodeListOf<HTMLInputElement>} */ (document.getElementsByName('name-color'))) {
    r.checked = r.value === (p.color ?? '');
    /** @type {HTMLElement} */ (r.parentNode).style.setProperty('--swatch', nameColors()[r.value] ?? 'var(--text)'); // the theme's
  }
  $('profile-font').value = p.font ?? '';
  $('profile-about').value = p.about ?? '';
  $('chat-font').value = localStorage.chatFont ?? '';
  previewProfile();
  $('profile-dialog').showModal();
}
$('profile-dialog').oninput = () => {
  // kept as you go; sent when the dialog closes
  const color = /** @type {HTMLInputElement} */ (document.querySelector('input[name="name-color"]:checked'))?.value;
  const p = Object.fromEntries(Object.entries({ color, font: $('profile-font').value, about: $('profile-about').value.trim() }).filter(([, v]) => v));
  localStorage.profile = JSON.stringify(p);
  if ($('chat-font').value) localStorage.chatFont = $('chat-font').value;
  else delete localStorage.chatFont;
  applyChatFont();
  previewProfile();
  if (state.joined) {
    profiles.set(state.me, p);
    restyleNames();
  }
};
$('profile-dialog').addEventListener('close', sendProfile);

// One person's card (click their name), like Discord's profile popout: picture and status, chips, their delay; Message,
// Call and their Volume (a row fader) in one row, the rest in its ⋯ (cardItems): Mute for me, Mention, and an admin's Moderation.
let personId = null;
// a .slider's filled part (style.css input.slider): set wherever its value changes
const fillSlider = (s) => s.style.setProperty('--fill', `${((s.value - s.min) / (s.max - s.min)) * 100}%`);
function openPerson(id) {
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
  $('person-dialog').style.setProperty('--band', NAME_COLORS[profiles.get(m.id)?.color] ?? colorOf(m.name)); // the card's band
  const ms = state.latency.get(m.id);
  const q = rtc.peers.get(m.id)?.quality; // the connection bars' numbers (sdp.js)
  // the chips: what's true of them now; the delay's breakdown on hover
  $('person-chips').replaceChildren(
    ...[
      p !== 'online' && uiChip(PRESENCE[p], { idle: 'amber', dnd: 'red' }[p]),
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
function cardItems(m) {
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
    { text: 'Mention', icon: 'at-sign', act: () => (shut(), globalThis.mention(m.name)) },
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
let graphX = null; // pointer position in graph units, null when off the graph
function drawGraph() {
  const log = state.latencyLog.get(personId) ?? [];
  $('person-graph').hidden = log.length < 2;
  if (log.length < 2) return;
  const now = Date.now(),
    all = log.map((s) => s.ms);
  const top = Math.max(50, ...all) * 1.2; // room above the highest point; a 50 ms floor keeps small wobbles small
  const x = (t) => GW - ((now - t) / LOG_MS) * GW,
    y = (ms) => GH - 2 - (ms / top) * (GH - 4);
  $('person-line').setAttribute('points', log.map((s) => `${x(s.t).toFixed(1)},${y(s.ms).toFixed(1)}`).join(' '));
  const summary = `Last 2 min: low ${Math.min(...all)}, avg ${Math.round(all.reduce((a, b) => a + b) / all.length)}, high ${Math.max(...all)} ms`;
  $('person-graph').querySelector('svg').setAttribute('aria-label', summary);
  const pick = graphX == null ? null : log.reduce((a, b) => (Math.abs(x(b.t) - graphX) < Math.abs(x(a.t) - graphX) ? b : a));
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
  const at = (e) => {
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
const personVol = uiFader({ label: 'Volume', oninput: (db) => personMember() && setPerson(personMember().name, { volume: fromDb(db), muted: false }) });
$('person-vol').append(iconOf('volume-2'), personVol.node);
$('person-more').onclick = (/** @type {MouseEvent} */ e) => personMember() && openMenu($('person-more'), cardItems(personMember()), null, e.detail === 0);

// ---------- direct messages: live only (the owner's choice). The room passes them on and stores nothing; each app keeps
// them in memory per friend's member id, so they're gone when either side leaves or reloads (ids change every join).
// Shown in the main column like a channel (state.dm = their id; null for channels), as plain text.
const dms = new Map(); // member id -> { name, msgs, unread, left }
state.dm = null;
const dmOf = (id) => {
  if (!dms.has(id)) dms.set(id, { name: nameOf(id), msgs: [], unread: false, left: false });
  return dms.get(id);
};
// on screen now: the open conversation, in the chat view (computers) or on the Chat tab (phones)
const dmVisible = (id) => state.dm === id && document.visibilityState === 'visible' && (phoneLayout.matches ? document.body.dataset.tab === 'chat' : document.body.dataset.view !== 'call');
document.addEventListener('visibilitychange', () => state.dm && renderDms()); // back from the tray: the open DM counts as read
function openDm(id) {
  dmOf(id);
  state.dm = id;
  cancelReply(); // a reply is to a channel message
  if (phoneLayout.matches) showTab('chat');
  setView('chat'); // also draws the list (renderChannels)
  renderMessages();
  $('chat-input').focus();
}
function closeDm(id) {
  dms.delete(id);
  if (state.dm !== id) return renderDms();
  state.dm = null;
  renderChannels();
  renderMessages();
}
function gotDm(m) {
  const peer = m.from === state.me ? m.to : m.from;
  const c = dmOf(peer);
  if (m.from === peer) c.name = m.name;
  c.msgs.push(m);
  if (m.fwd && m.from === state.me) notice(`Forwarded to @${c.name}.`);
  if (state.dm === peer) appendDm(m);
  if (m.from === peer) sayChat({ ...m, name: `DM from ${m.name}` }); // #messages isn't a live region: said once, open or not
  if (!dmVisible(peer) && m.from === peer) c.unread = (c.unread || 0) + 1; // how many: the badge's number
  renderDms();
  if (m.from === peer) raise(m, { dm: true, here: dmVisible(peer) && !away(), title: `${m.name} (direct message)`, tag: `dm-${peer}`, open: () => openDm(peer) });
}
// The list (sidebar; the drawer on phones), and the title and message box while one is open.
let shownDm = null;
function renderDms() {
  if (shownDm !== state.dm && shownDm !== null) $('chat-input').value = ''; // a half-typed DM must not go to a channel or someone else
  shownDm = state.dm;
  const open = dms.get(state.dm);
  if (open && dmVisible(state.dm)) open.unread = false;
  $('dm-head').hidden = $('dms').hidden = !dms.size;
  $('dms').replaceChildren(
    ...[...dms].map(([id, c]) => {
      const b = el(
        'button',
        { type: 'button', className: c.unread ? 'channel dm unread' : 'channel dm' },
        paintAvatar(el('span', { className: 'avatar mini' }), c.name, state.pics.get(id)),
        el('span', { className: 'dm-name', textContent: c.name }),
        ...(c.unread ? [el('span', { className: 'badge', textContent: c.unread })] : []) // a DM counts like a mention (#744)
      );
      b.setAttribute('aria-label', `Direct messages with ${c.name}${c.unread ? ', new message' : ''}`);
      b.setAttribute('aria-current', id === state.dm && (phoneLayout.matches || document.body.dataset.view !== 'call'));
      b.onclick = () => openDm(id);
      const x = setIcon(el('button', { type: 'button', className: 'btn-ghost dm-x' }), 'x', `Close the conversation with ${c.name}`);
      x.onclick = () => closeDm(id);
      return el('li', { className: 'dm-row' }, b, x);
    })
  );
  paintDmStatus(); // their dots; an open DM's topic line is their custom status
  paintUnread(); // the Chat tab's dot: channels and DMs in one place (each used to clear the other's)
  $('chat-input').disabled = !!open?.left;
  $('gif-btn').hidden = !!open; // no GIF search in a DM; the paperclip sends only a small GIF there (files.js)
  $('file-input').accept = open ? 'image/gif' : '';
  $('notify-btn').hidden = !!open; // a DM always notifies: the bell is a channel's
  if (!open) return;
  $('channel-title').textContent = `@${open.name}`;
  $('babytalk-chip').hidden = true; // DMs stay as typed
  $('chat-input').placeholder = open.left ? `${open.name} left` : `Message @${open.name}`;
  $('channels')
    .querySelectorAll('.channel')
    .forEach((b) => b.setAttribute('aria-current', false));
}
function renderDm() {
  const c = dms.get(state.dm);
  $('messages').replaceChildren(
    channelStart(
      paintAvatar(el('span', { className: 'avatar start-disc' }), c.name, state.pics.get(state.dm)),
      c.name,
      `This is the beginning of your direct message history with ${c.name}.`,
      "Direct messages aren't saved: they're gone when either of you leaves or reloads."
    )
  );
  c.msgs.forEach(appendDm);
  if (c.left) notice(`${c.name} left.`);
  set$below(0);
  set$stuck(atBottom());
  paintJump();
}
function appendDm(m) {
  const box = $('messages');
  const nearBottom = atBottom(box);
  const li = el('li'),
    who = el('strong', { textContent: m.name });
  byline(li, who, m, box.lastElementChild); // their picture; their name in their color and font
  li.append(who, timeOf(m.ts), ...(m.fwd ? [fwdLine(m.fwd)] : []), el('p', {}, formatText(m.text))); // like a channel message: links, formatting; DOM nodes, never innerHTML
  if (m.image) {
    // a GIF sent from the paperclip (files.js): the server passes only a small JPEG or GIF data: URL
    const pic = { src: m.image, w: m.w, h: m.h, link: '', host: '', gif: m.image.startsWith('data:image/gif') };
    const img = el('img', { src: pic.src, alt: pic.gif ? 'GIF' : 'Image', width: pic.w, height: pic.h, onclick: () => viewImage(pic) });
    img.onload = () => nearBottom && (box.scrollTop = box.scrollHeight);
    li.append(el('div', { className: 'pics' }, el('figure', { className: pic.gif ? 'pic gif' : 'pic' }, img)));
  }
  box.append(li);
  if (nearBottom || m.from === state.me) box.scrollTop = box.scrollHeight;
  return li;
}
document.querySelector('.tabs [data-tab="chat"]').addEventListener('click', () => renderDms()); // phones: the Chat tab shows the open one, so it's read
$('person-dm').onclick = () => {
  const id = personId;
  $('person-dialog').close();
  openDm(id);
};

// ---------- ring a friend into voice (rules.js ringOf) ----------
// The card's Ring (while you're in voice and they aren't in your channel). A ring rings for RING_MS (soundboard.js
// ringtone), flashes the taskbar and notifies while you're away, with Join and Decline. DND, a muted room or caller:
// shown, silently; Deafen or a jam take: no sound. It stops on Join, Decline, the time, or the caller leaving their channel (ringSync).
const RING_MS = 20000;
let ringing = null; // { from, channel, timer, tone: the ringtone's gain, or null }
$('person-ring').onclick = () => {
  const id = personId;
  $('person-dialog').close();
  if (send({ t: 'ring', to: id })) notice(`Ringing ${nameOf(id)}…`);
};
function gotRing({ from, channel }) {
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
  if (ringing && (state.members.find((m) => m.id === ringing.from)?.voice !== ringing.channel || state.voice === ringing.channel)) stopRing();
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
function rosterChanged(members) {
  const now = new Map(members.map((m) => [m.id, m]));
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
    } else if (people[old.name] && !people[m.name]) {
      people[m.name] = people[old.name];
      delete people[old.name];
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
function endRename(save) {
  if ($('rename-input').hidden) return;
  const name = $('rename-input').value.trim();
  $('rename-input').hidden = true;
  $('me-name').hidden = false;
  // the room answers with the roster (rosterChanged saves it for reconnects) or a notice why not
  if (save && name && name !== $('me-name').textContent) send({ t: 'rename', name });
}
$('rename-input').onkeydown = (e) => {
  if (e.key === 'Enter') {
    e.preventDefault();
    endRename(true);
  } else if (e.key === 'Escape') endRename(false);
};
$('rename-input').onblur = () => endRename(true);

// ---------- user settings: your own settings in one place (the gear by your name), like Discord's; the profile and keyboard
// shortcuts dialogs stay their own and open from it
// User settings > App, mac: the menu bar item and the Dock icon (main.js placeApp; the Dock icon hides only with the item on)
const paintMenuBar = (m) => {
  setPressed($('us-menubar'), !m.noMenuBar);
  setPressed($('us-dock'), !m.noDock);
  $('us-dock').disabled = m.noMenuBar; // the Dock icon stays while there's no menu bar item
  $('us-dock-note').firstElementChild.textContent = m.dockNote ?? ''; // #628: macOS's recent apps can still show it (main's dockNote, only as it's turned off). A live region kept in the page, so it's read out
  $('us-dock-open').hidden = !m.dockNote;
};
const menuBar = (changes) => window.pingFloyd?.menuBar?.(changes).then(paintMenuBar);
$('us-menubar').onclick = () => menuBar({ noMenuBar: $('us-menubar').getAttribute('aria-pressed') === 'true', noDock: false });
$('us-dock').onclick = () => menuBar({ noMenuBar: false, noDock: $('us-dock').getAttribute('aria-pressed') === 'true' });
$('us-dock-open').onclick = () => window.pingFloyd?.openDockSettings?.();
$('me-settings').onclick = () => {
  paintSwitches();
  menuBar();
  $('user-settings').showModal();
};
const fromSettings = (id, go) =>
  $(id).addEventListener('click', () => {
    $('user-settings').close();
    go?.();
  });
fromSettings('us-profile', openProfile);
fromSettings('us-rename', () => $('me-name').click());
fromSettings('us-mixer', () => $('mixer-open').click());
fromSettings('us-whats-new', openWhatsNew);
fromSettings('keys-open'); // shortcuts.js opens #keys-dialog
// Appearance (theme.js): a gallery of THEMES, each card a mini app in that theme's own tokens (data-theme on it; Follow
// system: Dark and Light, split), and the accent: Default (the theme's own), ACCENTS, or any color from the picker
const themeMini = (t) => {
  const m = el(
    'span',
    { className: 'theme-mini' },
    el('span', { className: 'theme-side' }, el('i'), el('i'), el('i')),
    el('span', { className: 'theme-chat' }, el('b', { className: 'theme-av' }), el('i', { className: 'theme-bubble' }), el('i', { className: 'theme-btn' }))
  );
  Object.assign(m.dataset, { theme: t, scheme: schemeOf(t) });
  return m;
};
$('us-themes').append(
  ...Object.entries(THEMES).map(([key, name]) => {
    const radio = el('input', { type: 'radio', name: 'theme', value: key });
    return el(
      'label',
      { className: 'theme-card' },
      radio,
      el('span', { className: 'theme-minis' }, ...(key === 'system' ? ['dark', 'light'] : [key]).map(themeMini)),
      el('span', { textContent: name })
    );
  })
);
$('us-accents').append(
  ...['', ...Object.keys(ACCENTS)].map((key) => {
    const radio = el('input', { type: 'radio', name: 'accent', value: ACCENTS[key] ?? '' });
    radio.setAttribute('aria-label', key ? capital(key) : 'Theme default');
    const swatch = el('label', { className: 'swatch', title: key ? capital(key) : 'Theme default' }, radio);
    if (key) swatch.style.setProperty('--swatch', ACCENTS[key]);
    return swatch;
  }),
  el('label', { className: 'swatch accent-custom', title: 'Custom colour' }, el('input', { id: 'us-accent-custom', type: 'color', ariaLabel: 'Custom accent colour' }))
);
// each in a uiRow (ui.js), where it was: the label and one line, the rest in the ⓘ
for (const [id, label, line, info] of [
  ['us-themes', 'Theme', 'Applies at once, on every device you sign in on', 'Follow system switches between Dark and Light with your computer.'],
  ['us-accents', 'Accent colour', 'Buttons, links and focus rings', 'A colour too light or too dark for the theme is adjusted, so text on it and links stay readable.']
]) {
  const at = $(id).nextSibling;
  at.before(uiRow(label, line, $(id), info));
}
function paintAppearance() {
  const a = localStorage.accent ?? '';
  for (const r of /** @type {NodeListOf<HTMLInputElement>} */ (document.getElementsByName('theme'))) r.checked = r.value === themeKey();
  for (const r of /** @type {NodeListOf<HTMLInputElement>} */ (document.getElementsByName('accent'))) r.checked = r.value === a;
  const custom = !!a && !Object.values(ACCENTS).includes(a);
  $('us-accent-custom').parentElement.classList.toggle('on', custom);
  $('us-accent-custom').parentElement.style.setProperty('--swatch', custom ? a : null);
  if (custom) /** @type {HTMLInputElement} */ ($('us-accent-custom')).value = a;
  const root = document.documentElement.dataset;
  Object.assign(document.querySelector('#us-accents .swatch').dataset, { theme: root.theme, scheme: root.scheme }); // shows the theme's own accent
}
$('us-themes').onchange = (e) => {
  const t = /** @type {HTMLInputElement} */ (e.target).value;
  if (t === 'dark') delete localStorage.theme;
  else localStorage.theme = t;
  applyTheme();
  paintAppearance();
};
$('us-accents').oninput = (e) => {
  const a = /** @type {HTMLInputElement} */ (e.target).value;
  if (a) localStorage.accent = a;
  else delete localStorage.accent;
  applyTheme();
  paintAppearance();
};
paintAppearance();

// The DM list's dots, and an open DM's line under its title: their custom status (the roster changed)
function paintDmStatus() {
  const rows = $('dms').children;
  [...dms.keys()].forEach((id, i) => {
    const av = rows[i]?.querySelector('.avatar');
    if (av) av.dataset.presence = presenceOf(state.members.find((m) => m.id === id));
  });
  if (dms.has(state.dm)) $('channel-topic').textContent = $('channel-topic').title = shownLine(state.members.find((m) => m.id === state.dm));
}
// ---------- status (#743; rules.js statusOf): the one you choose (Online, Idle, Do Not Disturb, Invisible) and a custom
// status (an emoji and a line), each with a Clear after; idle on its own after 10 minutes without input (the page's, and on
// desktop the whole computer's); and (desktop, opt-in) the DAW that's open: main's `daws` runs a child process, so it's
// asked once a minute, only while the window shows or you're in voice. Sent only on a change. Signed in, they're kept in
// localStorage (sync.js: every device); a guest's last for the session. Do Not Disturb is the existing one (chat.js
// dnd-btn, localStorage.dnd: no sounds or pop-ups). Invisible: others list you under Offline.
const IDLE_MS = 10 * 60000;
const PRESENCE = { online: 'Online', idle: 'Idle', dnd: 'Do Not Disturb', offline: 'Offline' }; // presenceOf's, in words
const STATUS_OPTS = [
  { value: 'online', label: 'Online', icon: 'st-online' },
  { value: 'idle', label: 'Idle', desc: 'Shown as away', icon: 'st-idle' },
  { value: 'dnd', label: 'Do Not Disturb', desc: 'No sounds or pop-ups', icon: 'st-dnd' },
  { value: 'invisible', label: 'Invisible', desc: 'Shown as offline', icon: 'st-invisible' }
];
const CLEAR_OPTS = [
  ['never', 'Never'],
  ['30m', '30 minutes'],
  ['1h', '1 hour'],
  ['4h', '4 hours'],
  ['today', 'Today']
].map(([value, label]) => ({ value, label, icon: 'timer' }));
let lastInput = Date.now(),
  idle = false,
  daw,
  sentStatus = '';
// presenceUntil stays in localStorage beside dnd: a guest's Do Not Disturb with a Clear after still clears in a later session
const statusStore = () => (localStorage.account ? localStorage : sessionStorage);
const chosen = () => (localStorage.dnd === '1' ? 'dnd' : (statusStore().presence ?? 'online'));
// what others see: an invisible member is offline, as is someone not here
const presenceOf = (m) => (!m || m.presence === 'invisible' ? 'offline' : (m.presence ?? 'online'));
const statusLine = (m) => [[m.emoji, m.status].filter(Boolean).join(' '), m.activity && `In ${m.activity}`].filter(Boolean).join(' · ');
const shownLine = (m) => (presenceOf(m) === 'offline' ? '' : statusLine(m)); // an invisible one says nothing
// Clear after: a status or custom status past its time goes back to Online, or to none
function expire(now = Date.now()) {
  if (+localStorage.presenceUntil <= now) {
    localStorage.removeItem('presenceUntil');
    statusStore().removeItem('presence');
    if (localStorage.dnd === '1') $('dnd-btn').click();
  }
  if (+statusStore().statusUntil <= now) for (const k of ['statusText', 'statusEmoji', 'statusUntil']) statusStore().removeItem(k);
}
function myStatus() {
  expire();
  const c = chosen();
  return { status: statusStore().statusText, emoji: statusStore().statusEmoji, presence: c !== 'online' ? c : idle ? 'idle' : undefined, activity: daw };
}
function sendStatus(again) {
  if (again) sentStatus = ''; // a welcome: a new socket has none
  const st = myStatus();
  paintMe();
  if (!state.joined || JSON.stringify(st) === sentStatus) return;
  sentStatus = JSON.stringify(st);
  send({ t: 'status', ...st });
}
async function statusTick() {
  const away = Math.min(Date.now() - lastInput, desktop ? (await window.pingFloyd.idleTime()) * 1000 : Infinity);
  idle = away >= IDLE_MS;
  // hidden (the tray) and out of voice: not asked, so not claimed (a stale "In Reaper" would mislead)
  if (!desktop || localStorage.activity !== 'on' || (document.hidden && !state.inVoice)) daw = undefined;
  else daw = (await window.pingFloyd.daws().catch(() => []))[0];
  sendStatus();
}
setInterval(statusTick, 60000);
for (const e of ['pointerdown', 'pointermove', 'keydown', 'wheel']) {
  addEventListener(
    e,
    () => {
      lastInput = Date.now();
      if (idle) {
        idle = false;
        sendStatus();
      }
    },
    { capture: true, passive: true }
  );
}
// after chat.js's own handler (it set localStorage.dnd): Do Not Disturb switched in User settings is your status
$('dnd-btn').addEventListener('click', () => {
  statusStore().removeItem('presence');
  localStorage.removeItem('presenceUntil');
  sendStatus();
});
// after: a Clear after choice, or 'keep' (the time it has)
function setPresence(p, after) {
  const until = p === 'online' ? null : after === 'keep' ? localStorage.presenceUntil : rules.clearAt(after);
  if ((localStorage.dnd === '1') !== (p === 'dnd')) $('dnd-btn').click(); // chat.js's Do Not Disturb
  if (p === 'idle' || p === 'invisible') statusStore().presence = p;
  else statusStore().removeItem('presence');
  if (until) localStorage.presenceUntil = String(until);
  else localStorage.removeItem('presenceUntil');
  sendStatus();
}
function setCustom(text, emoji, after) {
  const until = after === 'keep' ? statusStore().statusUntil : rules.clearAt(after);
  for (const [k, v] of [
    ['statusText', rules.statusOf({ status: text }).status],
    ['statusEmoji', rules.statusOf({ emoji }).emoji],
    ['statusUntil', (text || emoji) && until && String(until)]
  ])
    if (v) statusStore()[k] = v;
    else statusStore().removeItem(k);
  sendStatus();
}
// a Clear after picker: 'keep' (until <time>) while one is set
const clearPicker = (label, until) =>
  uiPicker(
    { ariaLabel: label },
    [...(until ? [{ value: 'keep', label: `Until ${new Date(+until).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })}`, icon: 'timer' }] : []), ...CLEAR_OPTS],
    until ? 'keep' : 'never'
  );
let customClear = null,
  statusTyped = false; // the line was edited since the last save: closing saves it (Escape fires no change)
function paintStatusEmoji(e) {
  $('status-emoji').dataset.emoji = e ?? '';
  $('status-emoji').replaceChildren(e ? el('span', { className: 'status-emoji', textContent: e }) : iconOf('smile'));
}
// Your status: from your picture (the user panel), your own right-click menu and User settings
function openStatus() {
  expire();
  const pick = uiPicker({ ariaLabel: 'Status', className: 'status-pick' }, STATUS_OPTS, chosen());
  const clear = clearPicker('Clear the status after', localStorage.presenceUntil);
  const clearRow = uiRow('Clear after', '', clear);
  const paint = () => (clearRow.hidden = pick.value === 'online');
  pick.onchange = () => {
    setPresence(pick.value, clear.value);
    if (!localStorage.presenceUntil) clear.value = 'never'; // Online dropped the time 'keep' showed
    paint();
  };
  clear.onchange = () => setPresence(pick.value, clear.value);
  paint();
  $('status-presence').replaceChildren(uiRow('Status', '', pick), clearRow);
  customClear?.parentElement.parentElement.remove(); // its row
  customClear = clearPicker('Clear the custom status after', statusStore().statusUntil);
  customClear.onchange = saveCustom;
  $('status-custom').append(uiRow('Clear after', '', customClear));
  $('status-text').value = statusStore().statusText ?? '';
  statusTyped = false;
  paintStatusEmoji(statusStore().statusEmoji);
  if (!$('status-dialog').open) $('status-dialog').showModal();
}
const saveCustom = () => {
  statusTyped = false;
  setCustom($('status-text').value, $('status-emoji').dataset.emoji, customClear.value);
};
$('status-text').onchange = saveCustom;
$('status-text').oninput = () => (statusTyped = true);
$('status-dialog').addEventListener('close', () => statusTyped && saveCustom());
$('status-emoji').onclick = () =>
  openEmoji((e) => {
    if (!rules.statusOf({ emoji: e }).emoji) return; // a room's own emoji is a picture: not a status
    paintStatusEmoji(e);
    saveCustom();
  });
$('status-clear').onclick = () => {
  setCustom('', '', 'never');
  openStatus();
};
$('status-profile').onclick = () => {
  $('status-dialog').close();
  openProfile();
};
$('me-pic').onclick = openStatus;
fromSettings('us-status', openStatus);
$('me-settings').addEventListener('click', () => setPressed($('us-activity'), localStorage.activity === 'on'));
$('us-activity').onclick = () => {
  if (localStorage.activity === 'on') delete localStorage.activity;
  else localStorage.activity = 'on';
  setPressed($('us-activity'), localStorage.activity === 'on');
  statusTick();
};
// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({
  fillSlider: { get: () => fillSlider },
  daw: { get: () => daw, set: (v) => (daw = v) },
  idle: { get: () => idle, set: (v) => (idle = v) },
  tint: { get: () => tint },
  statusTick: { get: () => statusTick },
  setPresence: { get: () => setPresence },
  setCustom: { get: () => setCustom },
  openStatus: { get: () => openStatus },
  phoneLayout: { get: () => phoneLayout },
  openPerson: { get: () => openPerson },
  personId: { get: () => personId, set: (v) => (personId = v) },
  showPerson: { get: () => showPerson },
  renderMembers: { get: () => renderMembers },
  renderDms: { get: () => renderDms },
  dmOf: { get: () => dmOf },
  dms: { get: () => dms },
  lastInput: { get: () => lastInput, set: (v) => (lastInput = v) },
  sendStatus: { get: () => sendStatus },
  paintName: { get: () => paintName },
  rgbOf: { get: () => rgbOf },
  ringing: { get: () => ringing, set: (v) => (ringing = v) },
  openProfile: { get: () => openProfile },
  myProfile: { get: () => myProfile },
  fromSettings: { get: () => fromSettings },
  restyleNames: { get: () => restyleNames }
}).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
export {
  closeDm,
  showMyName,
  paintOwnAvatar,
  phoneLayout,
  sendStatus,
  gotProfiles,
  profiles,
  rosterChanged,
  renderMembers,
  ringSync,
  renderDms,
  gotProfile,
  gotDm,
  gotRing,
  tint,
  fillSlider,
  personId,
  tagIcon,
  paintBabyFace,
  renderDm,
  byline,
  appendDm,
  dms,
  whoIs,
  openDm,
  mutedBadge,
  styleName,
  paintAvatar,
  showPerson,
  statusLine,
  shownLine,
  presenceOf,
  myStatus,
  openStatus,
  NAME_COLORS,
  colorOf,
  openPerson,
  LOG_MS,
  ringing,
  RING_MS,
  rgbOf,
  inkOn,
  openProfile
};
