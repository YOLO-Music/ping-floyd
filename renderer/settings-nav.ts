// Settings (#772 (i), #627): User settings and Room settings each get a section list (.set-nav), built from their sections'
// headings on every open and grouped by their data-group (Room settings' for an admin, its first under the room's name);
// a search box over it finds settings in both. At 900 px and wider (style.css) the dialog fills the window, the list a left
// pane, and an item shows its section alone; narrower the list comes first, an item opens its section as a page with Back.
// openSettings(id) opens either at a section (a deep link). Each <select> in them becomes a uiPicker that mirrors it: the
// select stays, hidden, for the code that reads and sets it. A page module, loaded after menu.js: every select is filled.
import './menu.js';
import { $, el, iconOf } from './app.js';
import { uiPicker } from './ui.js';
import { amAdmin } from './admin.js';

const NAV_DIALOGS: Record<string, string> = { 'user-settings': 'me-settings', 'settings-dialog': 'settings-btn' }; // each dialog, the button that opens it
let navPending: { id: string; row?: HTMLElement } | null = null; // where the dialog about to open shows: { id: a section's heading id, row: a setting in it }

// d shows the section headed id alone; page: as a page with Back (narrower than 900 px; wider the list is always beside it)
function navShow(d: HTMLElement, id: string, page = true) {
  d.dataset.at = id;
  d.classList.toggle('paged', page);
  for (const s of d.querySelectorAll('.set-section')) s.classList.toggle('shown', s.getAttribute('aria-labelledby') === id);
  navMark(d);
  d.querySelector('.set-pane')!.scrollTop = 0;
  d.style.setProperty('--head-h', `${d.querySelector<HTMLElement>('.settings-head')!.offsetHeight}px`); // a phone's page has Back in it
}
// the list's current item: the shown section's, the one stop in the Tab order (↑ ↓ move within the list); in search
// results none is current and the first is the stop
function navMark(d: HTMLElement) {
  const items = [...d.querySelectorAll<HTMLButtonElement>('.set-items button')],
    hits = !!d.querySelector<HTMLInputElement>('.set-search')!.value.trim();
  for (const b of items) {
    const on = !hits && b.dataset.for === d.dataset.at;
    if (on) b.setAttribute('aria-current', 'page');
    else b.removeAttribute('aria-current');
    b.tabIndex = on ? 0 : -1;
  }
  if (items[0] && !items.some((b) => b.tabIndex === 0)) items[0].tabIndex = 0;
}
const settingDialogs = () => ['user-settings', ...(amAdmin() ? ['settings-dialog'] : [])];
const headingOf = (s: Element) => s.getAttribute('aria-labelledby')!;
const labelOf = (row: Element) => (row.querySelector('.ui-row-label') ?? row.firstElementChild)!.childNodes[0]!.textContent!.trim();
// Search: each word of q in a section's heading, a setting row's text (its label, line and choices) or, for a section with
// no row that matches, anything in it (a channel's name finds Text channels). Rows hidden here (desktop only) are left out
function searchSettings(q: string): { id: string; label: string; row?: HTMLElement; where: string }[] {
  const words = q.toLowerCase().split(/\s+/).filter(Boolean),
    has = (t: string | null) => words.every((w) => (t ?? '').toLowerCase().includes(w));
  return settingDialogs().flatMap((dlg) =>
    [...($(dlg) as HTMLElement).querySelectorAll('.set-section:not([hidden])')].flatMap((s) => {
      const id = headingOf(s),
        title = $(id).textContent,
        rows = [...s.querySelectorAll<HTMLElement>('.us-row, .ui-row')].filter((r) => getComputedStyle(r).display !== 'none' && has(r.textContent));
      return [...(has(title) || (!rows.length && has(s.textContent)) ? [{ id, label: title, row: undefined, where: '' }] : []), ...rows.map((row) => ({ id, row, label: labelOf(row), where: title }))];
    })
  );
}
// the list: grouped items, or with a search the settings found (each with its section's name under it)
function navBuild(d: HTMLElement) {
  const q = d.querySelector<HTMLInputElement>('.set-search')!.value.trim(),
    status = d.querySelector('.set-found')!;
  const item = (id: string, label: string, row?: HTMLElement, where?: string) => {
    const b = el('button', { type: 'button', textContent: label }, ...(where ? [el('small', { textContent: where })] : []));
    b.dataset.for = id;
    b.onclick = () => {
      if (q) {
        d.querySelector<HTMLInputElement>('.set-search')!.value = ''; // a hit taken: the list again (Discord's)
        navBuild(d);
      }
      openSettings(id, row);
    };
    return b;
  };
  let items: Node[];
  if (q) {
    const hits = searchSettings(q);
    items = hits.map((h) => item(h.id, h.label, h.row, h.where));
    status.textContent = hits.length ? `${hits.length} found` : 'No setting matches';
    status.classList.toggle('sr-only', !!hits.length);
  } else {
    status.textContent = '';
    items = settingDialogs().flatMap((dlg) =>
      [...($(dlg) as HTMLElement).querySelectorAll('.set-section')].flatMap((s) => {
        const g = s.dataset.group,
          b = item(headingOf(s), $(headingOf(s)).textContent);
        b.hidden = s.hidden; // and while open (below)
        return [...(g ? [el('h3', { textContent: g === 'room' ? $('room-name').textContent : g })] : []), b];
      })
    );
  }
  d.querySelector('.set-items')!.replaceChildren(...items);
  navMark(d);
}
// a setting found: in view, lit for a moment, its control focused
function land(row: HTMLElement) {
  row.scrollIntoView({ block: 'center' });
  row.classList.remove('set-flash');
  void row.offsetWidth; // restarts the animation
  row.classList.add('set-flash');
  const ctl = [...(row.querySelector('.ui-row-ctl') ?? row).querySelectorAll<HTMLElement & { disabled?: boolean }>('button, input, [tabindex]')].find((c) => c.checkVisibility() && !c.disabled);
  if (!ctl) row.tabIndex = -1;
  (ctl ?? row).focus({ preventScroll: true });
}
// A deep link: User or Room settings open at the section headed id (and the setting row in it), from anywhere
function openSettings(id: string, row?: HTMLElement) {
  const d: HTMLDialogElement = $(id).closest('dialog');
  if (d.open) {
    navShow(d, id);
    return row ? land(row) : navFocus(d);
  }
  navPending = { id, row };
  for (const o of Object.keys(NAV_DIALOGS)) $(o).close();
  $(NAV_DIALOGS[d.id]!).click(); // its own opener: Room settings asks for its magic words, User settings paints its switches
}
// after a section shows: the list's item when the list is beside it, else (a phone's page) Back
const navFocus = (d: HTMLElement) => (d.querySelector('.set-nav')!.checkVisibility() ? d.querySelector('.set-items [tabindex="0"]') : d.querySelector('.set-back'))?.focus();
function navOpened(d: HTMLElement) {
  d.querySelector('.set-nav-foot span')!.textContent = $('user-settings').querySelector('.version').textContent;
  d.querySelector<HTMLInputElement>('.set-search')!.value = ''; // each open starts at the list
  navBuild(d);
  const p = navPending && d.contains($(navPending.id)) ? navPending : null;
  navPending = null;
  navShow(d, p?.id ?? headingOf(d.querySelector('.set-section:not([hidden])')!), !!p); // a phone opens at the list unless sent to a section
  if (p?.row) land(p.row);
  else navFocus(d);
}
// the account window's Server access row: User settings' page (#707)
$('acct-access-open').onclick = () => {
  $('account-dialog').close();
  openSettings('us-access-title');
};
for (const id of Object.keys(NAV_DIALOGS)) {
  const d: HTMLDialogElement = $(id),
    nav = d.querySelector('.set-nav')!,
    box = el('input', { type: 'search', className: 'set-search', placeholder: 'Search', ariaLabel: 'Search settings', autocomplete: 'off' }),
    back = el('button', { type: 'button', className: 'btn-ghost btn-icon set-back', title: 'Back', ariaLabel: 'Back to all settings' }, iconOf('chevron-left')),
    news = el('button', { type: 'button', className: 'link', textContent: "What's new" });
  nav.append(box, el('p', { className: 'set-found', role: 'status' }), el('div', { className: 'set-items' }), el('p', { className: 'set-nav-foot' }, 'Ping Floyd ', el('span'), ' · ', news));
  d.querySelector('.dialog-head')!.prepend(back);
  back.onclick = () => {
    navShow(d, d.dataset.at!, false);
    navFocus(d);
  };
  news.onclick = () => (d.close(), $('us-whats-new').click());
  box.oninput = () => navBuild(d);
  box.onkeydown = (e: KeyboardEvent) => {
    const first = d.querySelector('.set-items button:not([hidden])');
    if (e.key === 'ArrowDown') first?.focus();
    else if (e.key === 'Enter' && box.value.trim()) first?.click();
    else if (e.key === 'Escape' && box.value) {
      box.value = ''; // the search first; Escape again closes
      navBuild(d);
    } else return;
    e.preventDefault();
  };
  new MutationObserver(() => d.open && navOpened(d)).observe(d, { attributes: true, attributeFilter: ['open'] });
  // a section that shows or hides while open (Server access, once its list comes): its items follow
  new MutationObserver((recs) => {
    for (const { target: s } of recs)
      if (s instanceof HTMLElement && s.classList.contains('set-section')) for (const b of d.querySelectorAll(`.set-items [data-for="${headingOf(s)}"]`)) b.hidden = s.hidden;
  }).observe(d, { attributes: true, attributeFilter: ['hidden'], subtree: true });
  nav.addEventListener('keydown', (e) => {
    const items = [...d.querySelectorAll('.set-items button:not([hidden])')],
      at = items.indexOf(e.target as Element);
    const k = ({ ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: items.length - 1 } as Record<string, number>)[(e as KeyboardEvent).key];
    if (k === undefined || at < 0) return;
    e.preventDefault();
    if (k < 0) return box.focus(); // ↑ from the first: back to the search
    items[Math.min(k, items.length - 1)]!.focus();
  });
}

// A select as a picker: an option "Max: speech 128 kbps…" is Max with the rest on its second line
const SELECT_VALUE_OF = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value')!;
function asPicker(sel: HTMLSelectElement, icon: string) {
  const opts: { value: string; label: string; desc?: string; icon: string }[] = [];
  const sync = () =>
    opts.splice(
      0,
      opts.length,
      ...[...sel.options].map((o) => {
        const [label, desc] = o.text.split(/: (.*)/s);
        return { value: o.value, label: label!, desc, icon };
      })
    );
  sync();
  const lab = sel.labels[0]!;
  const p = uiPicker({ id: `${sel.id}-pick`, ariaLabel: lab.firstChild!.textContent!.trim() }, opts, sel.value);
  lab.htmlFor = p.id;
  sel.hidden = true;
  sel.after(p);
  p.onchange = () => {
    SELECT_VALUE_OF.set!.call(sel, p.value);
    sel.dispatchEvent(new Event('change'));
  };
  // the code that sets the select (sel.value = …, new options) shows on the picker
  Object.defineProperty(sel, 'value', {
    configurable: true,
    get: () => SELECT_VALUE_OF.get!.call(sel),
    set: (v: string) => {
      SELECT_VALUE_OF.set!.call(sel, v);
      p.value = SELECT_VALUE_OF.get!.call(sel);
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

export { openSettings };
