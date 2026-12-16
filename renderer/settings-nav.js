// Settings, two panes (#772 (i)): User settings and Room settings each get a section list (.set-nav), built from their
// sections' headings on every open and grouped "You" and the room's name (an admin's); at 900 px and wider (style.css) it
// is a left pane and an item shows its section alone; an item of the other dialog opens that one at its section. Narrower,
// the list is hidden: one scroll, its headings sticky under the header (--head-h). Each <select> in them becomes a
// uiPicker that mirrors it: the select stays, hidden, for the code that reads and sets it. A page module, loaded after
// menu.js: every select is filled by then.
import './menu.js';
import { $, el } from './app.js';
import { uiPicker } from './ui.js';
import { amAdmin } from './admin.js';

const NAV_DIALOGS = { 'user-settings': 'me-settings', 'settings-dialog': 'settings-btn' }; // each dialog, the button that opens it
let navPending = ''; // the section to show when the other dialog opens (its heading's id)

const navSection = (id) => $(id)?.closest('.set-section');
function navShow(d, id) {
  for (const s of d.querySelectorAll('.set-section')) s.classList.toggle('shown', s.getAttribute('aria-labelledby') === id);
  for (const b of d.querySelectorAll('.set-nav button')) {
    const on = b.dataset.for === id;
    if (on) b.setAttribute('aria-current', 'page');
    else b.removeAttribute('aria-current');
    b.tabIndex = on ? 0 : -1; // one stop in the Tab order; ↑ ↓ move within the list
  }
  d.querySelector('.set-pane').scrollTop = 0;
}
// shortcut: built on open, so a section that hides while open (Jam storage) keeps its item until the next open
function navBuild(d) {
  const groups = [['You', 'user-settings']];
  if (amAdmin()) groups.push([$('room-name').textContent, 'settings-dialog']);
  d.querySelector('.set-nav').replaceChildren(
    ...groups.flatMap(([title, id]) => [
      el('h3', { textContent: title }),
      ...[...$(id).querySelectorAll('.set-section')].map((s) => {
        const h = s.getAttribute('aria-labelledby'),
          b = el('button', { type: 'button', textContent: $(h).textContent, hidden: s.hidden });
        b.dataset.for = h;
        b.onclick = () => {
          if (d.contains(s)) return navShow(d, h);
          navPending = h;
          d.close();
          $(NAV_DIALOGS[id]).click(); // its own opener: Room settings asks for its magic words, User settings paints its switches
        };
        return b;
      })
    ])
  );
}
function navOpened(d) {
  navBuild(d);
  const id = d.contains(navSection(navPending)) ? navPending : d.querySelector('.set-section:not([hidden])').getAttribute('aria-labelledby');
  navPending = '';
  navShow(d, id);
  d.style.setProperty('--head-h', `${d.querySelector('.settings-head').offsetHeight}px`);
  if (d.querySelector('.set-nav').checkVisibility()) d.querySelector(`.set-nav [data-for="${id}"]`).focus();
}
for (const id of Object.keys(NAV_DIALOGS)) {
  const d = $(id);
  new MutationObserver(() => d.open && navOpened(d)).observe(d, { attributes: true, attributeFilter: ['open'] });
  d.querySelector('.set-nav').addEventListener('keydown', (e) => {
    const items = [...d.querySelectorAll('.set-nav button:not([hidden])')],
      at = items.indexOf(/** @type {HTMLButtonElement} */ (e.target));
    const k = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: items.length - 1 }[e.key];
    if (k === undefined || at < 0) return;
    e.preventDefault();
    items[Math.max(0, Math.min(k, items.length - 1))].focus();
  });
}

// A select as a picker: an option "Max: speech 128 kbps…" is Max with the rest on its second line
const SELECT_VALUE_OF = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value');
function asPicker(sel, icon) {
  const opts = [];
  const sync = () =>
    opts.splice(
      0,
      opts.length,
      ...[...sel.options].map((o) => {
        const [label, desc] = o.text.split(/: (.*)/s);
        return { value: o.value, label, desc, icon };
      })
    );
  sync();
  const lab = sel.labels[0];
  const p = uiPicker({ id: `${sel.id}-pick`, ariaLabel: lab.firstChild.textContent.trim() }, opts, sel.value);
  lab.htmlFor = p.id;
  sel.hidden = true;
  sel.after(p);
  p.onchange = () => {
    SELECT_VALUE_OF.set.call(sel, p.value);
    sel.dispatchEvent(new Event('change'));
  };
  // the code that sets the select (sel.value = …, new options) shows on the picker
  Object.defineProperty(sel, 'value', {
    configurable: true,
    get: () => SELECT_VALUE_OF.get.call(sel),
    set: (v) => {
      SELECT_VALUE_OF.set.call(sel, v);
      p.value = SELECT_VALUE_OF.get.call(sel);
    }
  });
  new MutationObserver(() => {
    sync();
    p.value = sel.value;
  }).observe(sel, { childList: true });
}
asPicker($('us-song'), 'bell');
asPicker($('us-snd-kind'), 'bell-ring');
asPicker($('us-quality'), 'audio-lines');
asPicker($('zoom'), 'search');
