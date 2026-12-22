// Theme and accent for the browser (the desktop's palette.rs values, kept by today's localStorage.theme and .accent).
// shortcut: a table copied from the desktop's palette; move it into pf-core if a third app needs the themes.
export const THEMES = {
  dark: ['Ping Floyd Dark', '#313338', '#2b2d31', '#dbdee1', '#5865f2', '#ffffff', '#fa777c'],
  slate: ['Slate', '#1f2933', '#2b3a47', '#e4e7eb', '#7cc4fa', '#1f2933', '#f68e8e'],
  midnight: ['Midnight', '#0b0d17', '#151a2c', '#d5dbf5', '#7b9cff', '#0b0d17', '#ff8fa3'],
  aubergine: ['Aubergine', '#f6f0f8', '#e8dbee', '#2d1b33', '#7b3f8f', '#ffffff', '#b3261e'],
  light: ['Light', '#ffffff', '#f0f1f4', '#1f2328', '#0b5cb5', '#ffffff', '#b3261e'],
  contrast: ['High contrast', '#000000', '#0a0a0a', '#ffffff', '#ffff66', '#000000', '#ff8a8a'],
  blurple: ['Blurple', '#2b2d5b', '#3a3d7a', '#eef0ff', '#8f9bff', '#1a1c3d', '#ffb3c1'],
  system: ['Follow system']
};
export const ACCENTS = [
  ['Blue', '#5865f2'],
  ['Green', '#23a55a'],
  ['Amber', '#f0b232'],
  ['Pink', '#eb459e'],
  ['Red', '#f23f43'],
  ['Cyan', '#00a8fc']
];
const dark = matchMedia('(prefers-color-scheme: dark)');
const LIGHT = ['aubergine', 'light'];

// black or white text on a colour, whichever has the higher WCAG contrast (always 4.5:1 or more)
export const onColor = (hex) => {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255).map((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.179 ? '#000000' : '#ffffff';
};

export const theme = () => (THEMES[localStorage.theme] ? localStorage.theme : 'dark');
export const accent = () => (/^#[0-9a-f]{6}$/i.test(localStorage.accent ?? '') ? localStorage.accent : null);

/** Paints the page with the saved theme and accent (and again when "Follow system" changes). */
export function apply() {
  const key = theme() === 'system' ? (dark.matches ? 'dark' : 'light') : theme();
  const [, bg, panel, text, own, on, error] = THEMES[key];
  const a = accent() ?? own;
  const s = document.documentElement.style;
  if (key === 'dark' && !accent()) {
    for (const v of ['bg', 'bg-2', 'bg-3', 'fg', 'muted', 'accent', 'on-accent', 'red']) s.removeProperty(`--${v}`); // the stylesheet's own
  } else {
    const set = { bg, 'bg-2': panel, 'bg-3': `color-mix(in srgb, ${panel} ${LIGHT.includes(key) ? 93 : 70}%, black)`, fg: text, muted: `color-mix(in srgb, ${text} 65%, ${bg})`, accent: a, 'on-accent': accent() ? onColor(a) : on, red: error };
    for (const [k, v] of Object.entries(set)) s.setProperty(`--${k}`, v);
  }
  s.colorScheme = LIGHT.includes(key) ? 'light' : 'dark';
  document.documentElement.dataset.scheme = s.colorScheme; // effects.css
  document.querySelector('meta[name="theme-color"]')?.setAttribute('content', key === 'dark' && !accent() ? '#1e1f22' : panel);
}
dark.addEventListener('change', () => theme() === 'system' && apply());
apply();

export function setTheme(key) {
  localStorage.theme = key;
  apply();
}
export function setAccent(hex) {
  if (hex) localStorage.accent = hex;
  else delete localStorage.accent;
  apply();
}
