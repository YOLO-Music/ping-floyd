// Pictures and profiles: the letter avatars' colors, your profile picture, everyone's name color and font and about me, your
// chat font, and the byline a chat message's sender gets. A page module, loaded before people.ts (split from people.js, S6;
// load-time code uses only earlier files).
import './riff.js';
import { babyFace } from './beth.js';
import { el, state, $, send, showConnectError, storedJson } from './app.js';
import type { Member } from './app.js';
import { notice } from './admin.js';
import { jpegOf } from './files.js';
import { openPerson, showPerson } from './people.js';

// a name drawn anywhere, and a chat message's picture: whose (styleName, byline), found again as profiles change
type Named = HTMLElement & { who: { id: number; name: string } };
type Profile = { color?: string; font?: string; about?: string };

const COLORS = ['#5865f2', '#3ba55c', '#e67e22', '#ed4245', '#eb459e', '#9b59b6', '#1abc9c', '#f0b232'];
const colorOf = (name: string) => COLORS[[...name].reduce((h, c) => (h * 31 + c.codePointAt(0)!) >>> 0, 7) % COLORS.length];
const rgbOf = (hex: string) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
const lumOf = (hex: string) =>
  rgbOf(hex)
    .map((v) => v / 255)
    .map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4))
    .reduce((s, v, i) => s + v * [0.2126, 0.7152, 0.0722][i], 0);
const inkOn = (hex: string) => (1.05 / (lumOf(hex) + 0.05) >= (lumOf(hex) + 0.05) / 0.0563 ? '#fff' : '#111214'); // text on a color: whichever contrasts more
// a letter icon (avatars, rooms) in the name's color: ≥ 4.5:1 on every COLORS entry (white alone fell to 1.9:1)
const tint = (av: HTMLElement, name: string) => {
  av.style.setProperty('--color', colorOf(name));
  av.style.color = inkOn(colorOf(name));
};
// /babytalk (#683, #718): while it's on (body.babytalk, style.css), every picture is a baby (beth.js babyFace): by the room's
// seed (new each time it's turned on) and the name, so everyone sees the same ones, history included
const babyUrl = (name: string) => `url("data:image/svg+xml,${encodeURIComponent(babyFace(state.babySeed, name))}")`;
const paintBabyFace = (av: HTMLElement) => av.style.setProperty('--baby', babyUrl(av.dataset.baby!)); // CSSOM, not markup: the page's CSP allows it
// A colored initial, or their profile picture. Only redrawn when it changes: renderVoice runs often.
function paintAvatar(av: HTMLElement & { painted?: string }, name: string, pic: string | null = null) {
  const key = `${name}\n${pic}`;
  if (av.painted === key) return av;
  av.painted = key;
  av.dataset.baby = name;
  paintBabyFace(av);
  tint(av, name);
  av.replaceChildren(pic ? el('img', { src: pic, alt: '' }) : ([...name.trim()][0] ?? '?').toUpperCase());
  return av;
}

// ---------- profile picture
// Picked on the join screen (or by clicking your own in the sidebar), kept on this device, sent on every join.
async function avatarFrom(file: File) {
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
function setAvatar(pic: string | null) {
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
const NAME_COLORS: Record<string, string> = {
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
const NAME_COLORS_LIGHT: Record<string, string> = {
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
const NAME_FONTS: Record<string, string> = {
  serif: 'Georgia, Cambria, "Times New Roman", "Noto Serif", "DejaVu Serif", serif',
  mono: 'ui-monospace, "SF Mono", Menlo, Consolas, "DejaVu Sans Mono", "Roboto Mono", monospace',
  rounded: 'ui-rounded, "SF Pro Rounded", "Arial Rounded MT Bold", "Varela Round", Nunito, system-ui, sans-serif',
  hand: '"Segoe Print", "Bradley Hand", "Comic Sans MS", "Comic Neue", cursive',
  narrow: '"Arial Narrow", "Avenir Next Condensed", "Roboto Condensed", "sans-serif-condensed", "Liberation Sans Narrow", "DejaVu Sans Condensed", sans-serif'
};
const CHAT_FONTS: Record<string, string> = { serif: NAME_FONTS.serif, mono: NAME_FONTS.mono, readable: '"Atkinson Hyperlegible", OpenDyslexic, Verdana, "DejaVu Sans", "Noto Sans", sans-serif' };
const profiles = new Map<number, Profile>(); // member id -> { color, font, about }
const myProfile = (): Profile => storedJson('profile', {});
// ids change every join (and host.js counts from 1 again after a restart, keeping the chat): an older message's sender
// is the member with that id and name, else someone with that name, else nobody (never whoever has that id now)
const whoIs = (id: number, name: string) => (state.members.find((m) => m.id === id && m.name === name) ?? state.members.find((m) => m.name === name))?.id;
function paintName(node: HTMLElement, p: Profile) {
  node.style.setProperty('color', nameColors()[p.color!] ?? '');
  node.style.setProperty('font-family', NAME_FONTS[p.font!] ?? '');
  node.style.setProperty('font-size-adjust', NAME_FONTS[p.font!] ? '0.5' : ''); // the default font's x-height: no font looks bigger or smaller
}
const restyleName = (n: Named) => paintName(n, profiles.get(whoIs(n.who.id, n.who.name)!) ?? {});
const restyleAvatar = (av: Named) => paintAvatar(av, av.who.name, state.pics.get(whoIs(av.who.id, av.who.name)!));
// A name drawn anywhere (chat, members, voice, the person card), kept in its owner's color and font as profiles change.
function styleName<T extends HTMLElement>(node: T, id: number, name: string): T {
  node.classList.add('styled-name');
  (node as T & Named).who = { id, name };
  restyleName(node as T & Named);
  return node;
}
function restyleNames() {
  document.querySelectorAll<Named>('.styled-name').forEach(restyleName);
  document.querySelectorAll<Named>('.msg-avatar').forEach(restyleAvatar);
}
// A chat message's sender, like Discord: their picture and name (click either for their card, or your own profile).
// A message from the same person within 5 minutes of the last one goes under it without them (.cont).
function byline(li: any, who: HTMLElement, m: any, prev: any) {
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
    else openPerson(id!);
  };
  av.onclick = who.onclick = open;
  who.onkeydown = (e: KeyboardEvent) => {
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
function showProfileOf(m: Member) {
  // in the person card, under their name
  styleName($('person-name'), m.id, m.name);
  $('person-about').textContent = profiles.get(m.id)?.about ?? '';
  $('person-about').hidden = !$('person-about').textContent;
}
// your name by the me-panel; its label starts with the name it shows (WCAG's label in name)
function showMyName(name: string) {
  $('me-name').textContent = name;
  $('me-name').setAttribute('aria-label', `${name}, change your name`);
}
function gotProfiles(all: Record<string, Profile> | undefined) {
  // welcome
  profiles.clear();
  for (const [id, p] of Object.entries(all ?? {})) profiles.set(Number(id), p);
  styleName($('me-name'), state.me!, $('me-name').textContent);
  restyleNames(); // the chat was drawn before the pictures and profiles came
  sentProfile = '{}'; // a new connection: the room has nothing of ours yet
  sendProfile();
}
function gotProfile(msg: { id: number; profile: Profile }) {
  profiles.set(msg.id, msg.profile);
  restyleNames();
  if ($('person-dialog').open) showPerson();
}
let sentProfile = '{}',
  profileAt = 0,
  profileTimer: ReturnType<typeof setTimeout> | undefined;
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
const capital = (s: string) => s[0].toUpperCase() + s.slice(1);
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
  for (const r of document.getElementsByName('name-color') as NodeListOf<HTMLInputElement>) {
    r.checked = r.value === (p.color ?? '');
    (r.parentNode as HTMLElement).style.setProperty('--swatch', nameColors()[r.value] ?? 'var(--text)'); // the theme's
  }
  $('profile-font').value = p.font ?? '';
  $('profile-about').value = p.about ?? '';
  $('chat-font').value = localStorage.chatFont ?? '';
  previewProfile();
  $('profile-dialog').showModal();
}
$('profile-dialog').oninput = () => {
  // kept as you go; sent when the dialog closes
  const color = document.querySelector<HTMLInputElement>('input[name="name-color"]:checked')?.value;
  const p = Object.fromEntries(Object.entries({ color, font: $('profile-font').value, about: $('profile-about').value.trim() }).filter(([, v]) => v));
  localStorage.profile = JSON.stringify(p);
  if ($('chat-font').value) localStorage.chatFont = $('chat-font').value;
  else delete localStorage.chatFont;
  applyChatFont();
  previewProfile();
  if (state.joined) {
    profiles.set(state.me!, p);
    restyleNames();
  }
};
$('profile-dialog').addEventListener('close', sendProfile);
// S4's global bridge, what's left of it (S6): theme.js (a classic script) redraws the names with it
Object.entries({
  restyleNames: { get: () => restyleNames }
}).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
export type { Profile };
export {
  NAME_COLORS,
  byline,
  capital,
  colorOf,
  gotProfile,
  gotProfiles,
  inkOn,
  myProfile,
  openProfile,
  paintAvatar,
  paintBabyFace,
  paintName,
  paintOwnAvatar,
  profiles,
  restyleNames,
  rgbOf,
  showMyName,
  showProfileOf,
  styleName,
  tint,
  whoIs
};
