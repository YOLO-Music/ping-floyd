// Keybinds' pure helpers (no DOM): a key press as an Electron accelerator ("CommandOrControl+Shift+M"), how to show one,
// the quick switcher's fuzzy ranking, and a MIDI pedal's message as a binding. Loaded by index.html (shortcuts.js uses
// them), required by main.js (it checks the page's accelerators) and host.test.js.

// KeyboardEvent.code (the key's place, so Shift+1 is still "1") -> the accelerator's key name
const KEY_NAMES: Record<string, string> = {
  Space: 'Space',
  Enter: 'Enter',
  Tab: 'Tab',
  Backspace: 'Backspace',
  Delete: 'Delete',
  Insert: 'Insert',
  Home: 'Home',
  End: 'End',
  PageUp: 'PageUp',
  PageDown: 'PageDown',
  ArrowUp: 'Up',
  ArrowDown: 'Down',
  ArrowLeft: 'Left',
  ArrowRight: 'Right',
  Minus: '-',
  Equal: '=',
  BracketLeft: '[',
  BracketRight: ']',
  Backslash: '\\',
  Semicolon: ';',
  Quote: "'",
  Comma: ',',
  Period: '.',
  Slash: '/',
  Backquote: '`',
  Pause: 'Pause',
  ScrollLock: 'Scrolllock',
  PrintScreen: 'PrintScreen'
};
const keyName = (code: string | undefined) =>
  (code && KEY_NAMES[code]) ??
  code?.match(/^Key([A-Z])$/)?.[1] ??
  code?.match(/^Digit(\d)$/)?.[1] ??
  code?.match(/^Numpad(\d)$/)?.[0].replace('Numpad', 'num') ??
  code?.match(/^F([1-9]|1\d|2[0-4])$/)?.[0];
// A keydown as an accelerator, or null (a modifier alone, Escape, a key with no name). mac: ⌘ is CommandOrControl, Ctrl is Control.
function comboOf(e: Pick<KeyboardEvent, 'code' | 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey'>, mac: boolean) {
  const key = keyName(e.code);
  if (!key) return null;
  const mods = [];
  if (mac ? e.metaKey : e.ctrlKey) mods.push('CommandOrControl');
  if (mac ? e.ctrlKey : e.metaKey) mods.push(mac ? 'Control' : 'Super');
  if (e.altKey) mods.push('Alt');
  if (e.shiftKey) mods.push('Shift');
  return [...mods, key].join('+');
}
const KEYS = new Set([
  ...Object.values(KEY_NAMES),
  ...'ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789',
  ...Array.from({ length: 10 }, (_, i) => `num${i}`),
  ...Array.from({ length: 24 }, (_, i) => `F${i + 1}`)
]);
const MODS = ['CommandOrControl', 'Control', 'Super', 'Alt', 'Shift'];
// Fit to take from every other app (main.js checks the page's with it): known names, each modifier once, and a modifier
// besides Shift, or F13–F24 alone (free on most keyboards; F1–F12 bare would take F5, F11… from every app)
function globalOk(acc: unknown) {
  if (typeof acc !== 'string') return false;
  const parts = acc.split('+'),
    key = parts.pop() ?? '';
  return KEYS.has(key) && parts.every((m, i) => MODS.includes(m) && parts.indexOf(m) === i) && (parts.some((m) => m !== 'Shift') || /^F(1[3-9]|2[0-4])$/.test(key));
}
// macOS's own combos (on by default) and every Mac app's: globalShortcut.register still returns true for them, but the key
// goes to Spotlight, the screenshot tool… or the press is taken from every app. In comboOf's order (⌘, ⌃, ⌥, ⇧). main.js
// answers these as taken on darwin.
// shortcut: a fixed list, not the owner's com.apple.symbolichotkeys (a combo they turned off still counts, one they added
// doesn't); read that plist if friends hit it.
const MAC_TAKEN = new Set([
  'CommandOrControl+Space',
  'CommandOrControl+Alt+Space',
  'CommandOrControl+Control+Space',
  'Control+Space',
  'Control+Alt+Space',
  'CommandOrControl+Tab',
  'CommandOrControl+Shift+Tab',
  'CommandOrControl+`',
  'CommandOrControl+Shift+3',
  'CommandOrControl+Shift+4',
  'CommandOrControl+Shift+5',
  'CommandOrControl+Control+Shift+3',
  'CommandOrControl+Control+Shift+4',
  'CommandOrControl+Q',
  'CommandOrControl+Shift+Q',
  'CommandOrControl+H',
  'CommandOrControl+Alt+H',
  'CommandOrControl+M',
  'CommandOrControl+Control+Q',
  'CommandOrControl+Control+F',
  'CommandOrControl+Alt+D',
  'CommandOrControl+Shift+/',
  'CommandOrControl+F5',
  'Control+Up',
  'Control+Down',
  'Control+Left',
  'Control+Right'
]);
// as people read it: "Ctrl+Shift+M", on a Mac "⌘⇧M"
function comboText(acc: string | null | undefined, mac: boolean) {
  if (!acc) return 'None';
  const parts = acc.split('+'),
    last = parts.at(-1) ?? '',
    key = ({ Up: '↑', Down: '↓', Left: '←', Right: '→' } as Record<string, string>)[last] ?? last;
  const names: Record<string, string> = mac ? { CommandOrControl: '⌘', Control: '⌃', Alt: '⌥', Shift: '⇧' } : { CommandOrControl: 'Ctrl', Super: 'Win', Alt: 'Alt', Shift: 'Shift' };
  const mods = parts.slice(0, -1).map((m) => names[m] ?? m);
  return mac ? [...mods, key].join('') : [...mods, key].join('+');
}

// Quick switcher: how well query matches text (-1: not at all). Every query letter in order; a prefix beats a word start
// beats a run beats scattered letters; shorter names win ties (the caller keeps the list order after that).
function fuzzy(query: string, text: string) {
  const q = query.toLowerCase().replace(/\s+/g, ''),
    t = text.toLowerCase();
  if (!q) return 0;
  if (t.startsWith(q)) return 1000 - t.length;
  let score = 0,
    at = -1;
  for (const ch of q) {
    const i = t.indexOf(ch, at + 1);
    if (i < 0) return -1;
    score += i === at + 1 ? 10 : /[\s\-_#@.]/.test(t[i - 1] ?? ' ') ? 8 : 1;
    at = i;
  }
  return score * 10 - t.length;
}
// items [{label, …}] best first; an empty query keeps the order
const rank = <T extends { label: string }>(query: string, items: T[]) =>
  items
    .map((it, i) => ({ it, i, s: fuzzy(query, it.label) }))
    .filter((x) => x.s >= 0)
    .sort((a, b) => b.s - a.s || a.i - b.i)
    .map((x) => x.it);

// A pedal's MIDI message: {id, down} or null. id is "n<channel>:<note>" or "c<channel>:<controller>"; a note on is down and
// a note off (or note on at velocity 0) up; a CC is down at 64 or more (a sustain pedal sends 127, then 0).
function midiEvent(data: ArrayLike<number> | null | undefined) {
  const [status = 0, a = 0, b = 0] = Array.from(data ?? []);
  const type = status & 0xf0,
    ch = status & 0x0f;
  if (type === 0x90 || type === 0x80) return { id: `n${ch}:${a}`, down: type === 0x90 && b > 0 };
  if (type === 0xb0) return { id: `c${ch}:${a}`, down: b >= 64 };
  return null;
}
// binds {action: id} -> {action, down} for the action this message is bound to, or null
function midiAction(data: ArrayLike<number> | null | undefined, binds: Record<string, string> | null | undefined) {
  const ev = midiEvent(data);
  const action = ev && Object.keys(binds ?? {}).find((k) => binds?.[k] === ev.id);
  return action ? { action, down: ev.down } : null;
}
function midiText(id: string | null | undefined) {
  if (!id) return 'None';
  const [ch, n] = id.slice(1).split(':');
  return `${id[0] === 'n' ? 'Note' : 'CC'} ${n}${ch === '0' ? '' : ` (channel ${Number(ch) + 1})`}`;
}

export { comboText, globalOk, comboOf, rank, midiEvent, midiAction, midiText, MAC_TAKEN, fuzzy };
