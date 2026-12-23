// Theme and accent: today's renderer/theme.ts (dist/theme.js, build.mjs), which paints <html> at load from
// localStorage.theme and .accent; its THEMES, ACCENTS and applyTheme are globals.
/* global THEMES, ACCENTS, applyTheme */
export const themes = () => Object.entries(THEMES);
export const accents = () => Object.entries(ACCENTS);
export const theme = () => (Object.hasOwn(THEMES, localStorage.theme ?? '') ? localStorage.theme : 'dark');
export const accent = () => (/^#[0-9a-f]{6}$/i.test(localStorage.accent ?? '') ? localStorage.accent.toLowerCase() : null);

export function setTheme(key) {
  localStorage.theme = key;
  applyTheme();
}
export function setAccent(hex) {
  if (hex) localStorage.accent = hex;
  else delete localStorage.accent;
  applyTheme();
}

// black or white text on a colour, whichever has the higher WCAG contrast (today's profiles.ts inkOn)
export const onColor = (hex) => {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255).map((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
  const l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  return 1.05 / (l + 0.05) >= (l + 0.05) / 0.0563 ? '#fff' : '#111214';
};
