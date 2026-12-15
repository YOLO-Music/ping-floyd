// The theme (User settings > Appearance): Dark by default, Light only when picked (localStorage.theme 'light'; anything
// else is Dark), as data-theme on <html>. Loaded in <head>, so it is set before the first paint (no flash); the mixer's
// and the song's windows get it too.
function applyTheme() {
  const t = localStorage.theme === 'light' ? 'light' : 'dark';
  /* global mixWin, jamWin, restyleNames, jam, paintRuler */
  for (const w of [window, typeof mixWin !== 'undefined' && mixWin, typeof jamWin !== 'undefined' && jamWin]) if (w) w.document.documentElement.dataset.theme = t;
  document.querySelector('meta[name="theme-color"]')?.setAttribute('content', t === 'light' ? '#e3e5e8' : '#1e1f22'); // --bg-3
  if (typeof restyleNames === 'function') restyleNames(); // name colors are set from JS (people.js)
  if (typeof jam !== 'undefined' && jam.song) paintRuler(); // the jam ruler's canvas reads the theme's colors
}
applyTheme();
// A room switch reloads (app.js switchRoom): the first paint shows no join card, boot.js shows the app instead (#484)
if (/"switch":true/.test(sessionStorage.retry ?? '')) document.documentElement.classList.add('switching');
