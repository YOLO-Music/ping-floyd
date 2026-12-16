// The theme (User settings > Appearance): one of THEMES (localStorage.theme: its key; none or an unknown one is Dark;
// 'system' is Dark or Light from the OS, followed live) and an accent over it (localStorage.accent, '#rrggbb'). On
// <html>: data-theme (style.css: the theme's tokens) and data-scheme (light or dark: the components' light fixes), and
// with an accent, the accent tokens inline, moved toward black or white until they pass 4.5:1 (7:1 in High contrast).
// Loaded in <head> after style.css, so it is set before the first paint (no flash); the mixer's and the song's windows
// get it too.
const THEMES: Record<string, string> = {
  dark: 'Ping Floyd Dark',
  slate: 'Slate',
  blurple: 'Blurple',
  midnight: 'Midnight',
  aubergine: 'Aubergine',
  light: 'Light',
  contrast: 'High contrast',
  system: 'Follow system'
};
const LIGHT_THEMES = ['light', 'aubergine'];
const ACCENTS: Record<string, string> = { blue: '#1d8cf8', teal: '#14b8a6', green: '#22c55e', amber: '#f59e0b', orange: '#f97316', rose: '#f43f5e', pink: '#ec4899', purple: '#a855f7' };
const ACCENT_TOKENS = ['--accent', '--accent-hover', '--link', '--accent-text', '--focus'];
const osDark = globalThis.matchMedia?.('(prefers-color-scheme: dark)'); // none in node (theme.test.js): only the page reads it
const themeKey = () => (Object.hasOwn(THEMES, localStorage.theme ?? '') ? localStorage.theme : 'dark');
const schemeOf = (t: string) => (LIGHT_THEMES.includes(t) ? 'light' : 'dark');
const themeNow = () => (themeKey() === 'system' ? (osDark!.matches ? 'dark' : 'light') : themeKey());

// WCAG contrast of two '#rrggbb' colors
const rgbHex = (c: string) => [1, 3, 5].map((i) => parseInt(c.slice(i, i + 2), 16));
const lumHex = (c: string) =>
  rgbHex(c)
    .map((v) => v / 255)
    .map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4))
    .reduce((s, v, i) => s + v * [0.2126, 0.7152, 0.0722][i], 0);
function contrastOf(a: string, b: string) {
  const [x, y] = [lumHex(a), lumHex(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}
// c mixed toward `to` (0 black, 255 white) in 5% steps until it has `min` contrast on `on`
function reachContrast(c: string, on: string, min: number, to: number) {
  for (let i = 0; i <= 20; i++) {
    const m =
      '#' +
      rgbHex(c)
        .map((v) =>
          Math.round(v + (to - v) * (i / 20))
            .toString(16)
            .padStart(2, '0')
        )
        .join('');
    if (contrastOf(m, on) >= min) return m;
  }
  return to ? '#ffffff' : '#000000';
}
// the accent tokens for accent a on a theme: buttons carry white text, links and focus rings sit on bg
function accentTokens(a: string, bg: string, light: boolean, min: number) {
  const btn = reachContrast(a, '#ffffff', min, 0),
    text = reachContrast(a, bg, min, light ? 0 : 255);
  return { '--accent': btn, '--accent-hover': `color-mix(in srgb, ${btn} 82%, #000)`, '--link': text, '--accent-text': text, '--focus': text };
}

function applyTheme() {
  const t = themeNow(),
    scheme = schemeOf(t),
    accent = /^#[0-9a-f]{6}$/i.test(localStorage.accent ?? '') ? localStorage.accent.toLowerCase() : null;
  const roots = [window, typeof mixWin !== 'undefined' && mixWin, typeof jamWin !== 'undefined' && jamWin].filter(Boolean).map((w) => w.document.documentElement);
  for (const r of roots) {
    Object.assign(r.dataset, { theme: t, scheme });
    for (const k of ACCENT_TOKENS) r.style.removeProperty(k);
  }
  const css = getComputedStyle(document.documentElement); // the theme's own tokens now
  if (accent) {
    const tokens = accentTokens(accent, css.getPropertyValue('--bg').trim(), scheme === 'light', t === 'contrast' ? 7 : 4.5);
    for (const r of roots) for (const [k, v] of Object.entries(tokens)) r.style.setProperty(k, v);
  }
  document.querySelector('meta[name="theme-color"]')?.setAttribute('content', css.getPropertyValue('--bg-3').trim());
  if (typeof restyleNames === 'function') restyleNames(); // name colors are set from JS (profiles.ts)
  if (typeof jam !== 'undefined' && jam.song) paintRuler(); // the jam ruler's canvas reads the theme's colors
}
if (typeof document !== 'undefined') {
  applyTheme();
  osDark!.addEventListener('change', () => themeKey() === 'system' && applyTheme());
  // A room switch reloads (app.js switchRoom): the first paint shows no join card, boot.js shows the app instead (#484)
  if (/"switch":true/.test(sessionStorage.retry ?? '')) document.documentElement.classList.add('switching');
}
if (typeof module !== 'undefined') module.exports = { THEMES, LIGHT_THEMES, ACCENTS, contrastOf, reachContrast, accentTokens };
