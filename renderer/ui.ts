// The component set (#641): toggle, segments, picker, setting row with an ⓘ, card, chip, slider with a value pill and a
// ⋯ menu, built with app.js's el() and styled by style.css's `ui components` section on the shared tokens. The rules for
// using them are in .claude/notes/architecture.md (UI components). A page module (index.html: after app.js, before
// native-strip.js; load-time code uses nothing else), and dual-format: test/ui.test.js tests the picker's keyboard logic.
// shortcut: the picker, the ⓘ and the menu need the Popover API (Safari 17+, every Electron); none opens on older Safari.

// ---------- the picker's keyboard (pure)
// The active option after a key in a list of opts ({ disabled }), from at (-1: none): ↑ ↓ step over disabled ones and stop
// at the ends, Home and End go to the first and last that can be picked. undefined: not a moving key.
// a picker's option
type Opt = { value: string; label: string; desc?: string; icon?: string; group?: string; disabled?: boolean };
function pickerMove(key: string, at: number, opts: { disabled?: boolean }[]) {
  const scan = (from: number, step: number) => {
    for (let k = from; k >= 0 && k < opts.length; k += step) if (!opts[k]!.disabled) return k;
    return at;
  };
  if (key === 'ArrowDown') return scan(at + 1, 1);
  if (key === 'ArrowUp') return at < 0 ? scan(opts.length - 1, -1) : scan(at - 1, -1);
  if (key === 'Home') return scan(0, 1);
  if (key === 'End') return scan(opts.length - 1, -1);
  return undefined;
}
// Type-ahead: the first option from `from` on (wrapping) whose label starts with text; at when none does
function pickerType(opts: Opt[], from: number, text: string, at: number) {
  const t = text.toLowerCase();
  for (let i = 0; i < opts.length; i++) {
    const k = (from + i) % opts.length;
    if (!opts[k]!.disabled && opts[k]!.label.toLowerCase().startsWith(t)) return k;
  }
  return at;
}
// The options whose label or description has q in it (any case)
const pickerFilter = (opts: Opt[], q: string) => opts.filter((o) => `${o.label} ${o.desc ?? ''}`.toLowerCase().includes(q.trim().toLowerCase()));
const PICKER_SEARCH = 8; // more options than this: a search box above the list

// ---------- popovers
let uiIds = 0;
const uiId = (p: string) => `ui-${p}-${++uiIds}`;
// A popover opened by its button (popovertarget: a click on the button while it's open closes it, not reopens it). It goes
// after the button on the first click, before the button's own action, so it nests in the popover the button is in (a
// strip's settings stay open). opened(): fill it; then it's placed under the button, or above when there's no room below.
function uiPopover(btn: HTMLButtonElement, pop: HTMLElement, opened: () => void) {
  btn.popoverTargetElement = pop;
  btn.addEventListener('click', () => pop.previousElementSibling !== btn && btn.after(pop));
  pop.addEventListener('beforetoggle', (e: ToggleEvent) => e.newState === 'open' && opened());
  pop.addEventListener('toggle', (e: ToggleEvent) => {
    btn.ariaExpanded = String(e.newState === 'open');
    const doc = btn.ownerDocument,
      a = doc.activeElement;
    if (e.newState === 'closed') {
      if (!a || a === doc.body || pop.contains(a)) btn.focus(); // light dismiss, Escape: back on the button
      return;
    }
    const w = doc.defaultView!,
      r = btn.getBoundingClientRect(),
      h = pop.offsetHeight,
      below = r.bottom + 4 + h <= w.innerHeight - 8;
    pop.style.setProperty('--from', below ? '-4px' : '4px'); // it rises from where it opens
    Object.assign(pop.style, {
      minWidth: `${Math.min(r.width, w.innerWidth - 16)}px`,
      left: `${Math.max(8, Math.min(r.left, w.innerWidth - pop.offsetWidth - 8))}px`,
      top: `${Math.max(8, below ? r.bottom + 4 : r.top - 4 - h)}px`
    });
    pop.dispatchEvent(new Event('placed'));
  });
  btn.ariaExpanded = 'false';
}
// Escape and Tab close it back on its button: only it, not the strip's settings or the dialog under it
const uiEscape = (e: KeyboardEvent, pop: HTMLElement) => {
  if (e.key !== 'Escape' && e.key !== 'Tab') return false;
  e.preventDefault();
  e.stopPropagation();
  pop.hidePopover();
  return true;
};

// ---------- components
// A toggle switch for an on/off: a checkbox (role switch) as callers know it: .checked, onchange, Space
function uiToggle(props: object) {
  const t = el('input', { type: 'checkbox', className: 'ui-switch', ...props });
  t.setAttribute('role', 'switch');
  return t;
}

// Segments: 2 to 4 choices on one line, all shown. choices: [value, text, title?]. Radios in a radiogroup (← → move and
// pick); like a select to its callers: .value, onchange
function uiSegments(props: object, choices: [value: string, text: string, title?: string][], value: string) {
  const name = uiId('seg');
  const box = el(
    'div',
    { className: 'ui-seg', role: 'radiogroup', ...props },
    ...choices.map(([v, text, title]) =>
      el('label', { className: 'ui-seg-opt', ...(title && { title }) }, el('input', { type: 'radio', name, value: v, checked: v === value }), el('span', { textContent: text }))
    )
  );
  Object.defineProperty(box, 'value', {
    get: () => box.querySelector('input:checked')?.value ?? '',
    set: (v: string) => box.querySelectorAll('input').forEach((r: HTMLInputElement) => (r.checked = r.value === v))
  });
  return box;
}

// The picker: a button showing the choice (its icon, its name and a second line) that opens a listbox popover (WAI-ARIA:
// ↑ ↓ Home End move, Enter or Space picks, Escape and Tab close back on the button, type-ahead; a search box over more
// than PICKER_SEARCH options). opts: [{ value, label, desc?, icon?, group?, disabled? }]; props go on the button (its
// ariaLabel is its name). Like a select to its callers: .value (a string), .options, onchange after a pick.
function uiPicker(props: { className?: string; ariaLabel?: string; [k: string]: unknown }, opts: Opt[], value: unknown) {
  const btn = el('button', { type: 'button', ...props, className: `ui-picker${props.className ? ` ${props.className}` : ''}` });
  btn.setAttribute('role', 'combobox'); // its text is its value: "Input 1 amp, TONE3000"
  btn.setAttribute('aria-haspopup', 'listbox');
  const list = el('div', { className: 'ui-list', role: 'listbox', id: uiId('list'), tabIndex: -1, ariaLabel: props.ariaLabel ?? '' });
  btn.setAttribute('aria-controls', list.id);
  const search =
    opts.length > PICKER_SEARCH &&
    el('input', { type: 'search', className: 'ui-search', placeholder: 'Search', autocomplete: 'off', spellcheck: false, ariaLabel: `Search ${props.ariaLabel ?? ''}`.trim() });
  if (search) {
    search.setAttribute('role', 'combobox');
    search.setAttribute('aria-controls', list.id);
    search.setAttribute('aria-expanded', 'true');
    search.setAttribute('aria-autocomplete', 'list');
  }
  const pop = el('div', { className: 'ui-pop ui-picker-pop', popover: 'auto' }, ...(search ? [el('label', { className: 'ui-search-row' }, iconOf('search'), search)] : []), list);
  const keys = search || list; // what has the focus while it's open
  let shown = opts,
    at = -1,
    typed = '',
    typedAt = 0;
  const face = (o: Partial<Opt>) => [
    ...(o.icon ? [el('span', { className: 'ui-ic' }, iconOf(o.icon))] : []),
    el('span', { className: 'ui-txt' }, el('b', { textContent: o.label }), ...(o.desc ? [el('small', { textContent: o.desc })] : []))
  ];
  const paint = () => {
    const o = opts.find((x) => x.value === value);
    btn.replaceChildren(...face(o ?? { label: 'None' }), el('span', { className: 'ui-chev' }, iconOf('chevrons-up-down')));
  };
  const rows = (): HTMLElement[] => [...list.querySelectorAll('[role="option"]')];
  const activate = (k: number) => {
    at = k;
    rows().forEach((x, i) => x.classList.toggle('active', i === k));
    const a = rows()[k];
    keys.setAttribute('aria-activedescendant', a?.id ?? '');
    a?.scrollIntoView({ block: 'nearest' });
  };
  const pick = (o: Opt) => {
    if (o.disabled) return;
    const was = value;
    value = o.value;
    paint();
    pop.hidePopover();
    btn.focus();
    if (value !== was) btn.dispatchEvent(new Event('change'));
  };
  const fill = () => {
    list.ariaLabel = props.ariaLabel ?? btn.labels[0]?.textContent ?? null; // a uiRow's label when it has none of its own
    const groups = [...Map.groupBy(search ? pickerFilter(opts, search.value) : opts, (o) => o.group ?? '')];
    shown = groups.flatMap(([, os]) => os); // in the order drawn
    const option = (o: Opt) => {
      const x = el('div', { className: 'ui-opt', role: 'option', id: uiId('opt') }, ...face(o), el('span', { className: 'ui-check' }, iconOf('check')));
      x.setAttribute('aria-selected', o.value === value);
      if (o.disabled) x.setAttribute('aria-disabled', 'true');
      x.onclick = () => pick(o);
      x.onpointermove = () => shown[at] !== o && activate(shown.indexOf(o));
      return x;
    };
    list.replaceChildren(
      ...groups.map(([g, os]) => {
        if (!g) return el('div', { role: 'presentation' }, ...os.map(option));
        const h = el('div', { className: 'ui-group-h', id: uiId('g'), textContent: g });
        const grp = el('div', { role: 'group' }, h, ...os.map(option));
        grp.setAttribute('aria-labelledby', h.id);
        return grp;
      }),
      ...(shown.length ? [] : [el('p', { className: 'ui-empty', textContent: 'Nothing matches' })])
    );
    const cur = shown.findIndex((o) => o.value === value);
    activate(cur >= 0 && !search?.value ? cur : pickerMove('Home', -1, shown)!);
  };
  uiPopover(btn, pop, () => {
    if (search) search.value = '';
    fill();
  });
  pop.addEventListener('placed', () => {
    keys.focus();
    rows()[at]?.scrollIntoView({ block: 'nearest' });
  });
  btn.addEventListener('keydown', (e: KeyboardEvent) => {
    if ((e.key !== 'ArrowDown' && e.key !== 'ArrowUp') || pop.matches(':popover-open')) return;
    e.preventDefault();
    btn.click(); // opens it as a click does
  });
  if (search) search.oninput = fill;
  pop.onkeydown = (e: KeyboardEvent) => {
    const k = e.target === search && (e.key === 'Home' || e.key === 'End') ? undefined : pickerMove(e.key, at, shown); // in the search box they move its caret
    if (k !== undefined) {
      e.preventDefault();
      activate(k);
    } else if (e.key === 'Enter' || (e.key === ' ' && e.target !== search)) {
      e.preventDefault(); // a form's submit, a page scroll
      if (shown[at]) pick(shown[at]);
    } else if (!uiEscape(e, pop) && !search && e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) {
      typed = performance.now() - typedAt > 600 ? e.key : typed + e.key;
      typedAt = performance.now();
      activate(pickerType(shown, typed.length > 1 ? Math.max(at, 0) : at + 1, typed, at));
    }
  };
  Object.defineProperty(btn, 'value', {
    get: () => value,
    set: (v: unknown) => {
      value = String(v);
      paint();
    }
  });
  btn.options = opts;
  value = String(value);
  paint();
  return btn;
}

// A ⓘ: longer help in a popover beside a label (about: what it's about, for its name)
function uiInfo(text: string | Node, about: string) {
  const tip = el('div', { className: 'ui-pop ui-tip', popover: 'auto', role: 'note', id: uiId('tip') }, text);
  const b = el('button', { type: 'button', className: 'ui-info', ariaLabel: `About ${about}` }, iconOf('info'));
  b.setAttribute('aria-describedby', tip.id); // read on focus: the tip takes no focus (it goes after the button on its first click)
  b.addEventListener('focus', () => b.nextElementSibling !== tip && b.after(tip), { once: true });
  uiPopover(b, tip, () => {});
  return b;
}

// A setting row: its label (and an ⓘ with the longer help) and one line under it on the left, the control on the right.
// The label names the control when it has no aria-label of its own; the line describes it.
function uiRow(label: string, desc: string, control: HTMLElement & { input?: HTMLElement }, info: string | Node = '') {
  const named = control.input ?? control; // a uiSlider's range, not its row
  named.id ||= uiId('ctl');
  const lab = el('label', { className: 'ui-row-label', htmlFor: named.id, id: uiId('lbl'), textContent: label });
  if (!named.getAttribute('aria-label')) named.setAttribute('aria-labelledby', lab.id);
  const line = desc && el('p', { className: 'ui-row-desc', id: uiId('desc'), textContent: desc });
  if (line) named.setAttribute('aria-describedby', line.id);
  return el(
    'div',
    { className: 'ui-row' },
    el('div', { className: 'ui-row-text' }, el('div', { className: 'ui-row-head' }, lab, ...(info ? [uiInfo(info, label)] : [])), ...(line ? [line] : [])),
    el('div', { className: 'ui-row-ctl' }, control)
  );
}

// A card: rows grouped on one surface under a heading (none: no heading)
const uiCard = (title: string, ...rows: Node[]) => el('section', { className: 'ui-card' }, ...(title ? [el('h3', { className: 'ui-card-title', textContent: title })] : []), ...rows);

// A chip: status at a glance. tone: green, amber, red or low (purple); none: neutral. pressed (true or false)
// makes it a toggle button, lit while on.
function uiChip(text: string, tone?: string, props: object = {}, pressed: unknown = undefined) {
  const c = el(pressed === undefined ? 'span' : 'button', { className: `ui-chip${tone ? ` ${tone}` : ''}`, textContent: text, ...props });
  if (pressed !== undefined) {
    c.type = 'button';
    c.setAttribute('aria-pressed', !!pressed);
  }
  return c;
}

// A slider with its value in a pill: text(v) says the value (the pill and aria-valuetext); a double-click puts it back at
// reset. oninput(v) as it moves, onchange(v) once let go. The range is the returned row's .input.
function uiSlider(
  props: object,
  {
    min,
    max,
    step,
    value,
    text,
    reset = null,
    oninput = null,
    onchange = null
  }: { min: number; max: number; step: number; value: number; text: (v: number) => string; reset?: number | null; oninput?: ((v: number) => void) | null; onchange?: ((v: number) => void) | null }
) {
  const r = el('input', { type: 'range', className: 'slider', min, max, step, value, ...props });
  const pill = el('output', { className: 'ui-pill', ariaHidden: 'true' });
  const paint = () => {
    pill.value = r.ariaValueText = text(+r.value);
    fillSlider(r);
  };
  r.oninput = () => {
    paint();
    oninput?.(+r.value);
  };
  r.onchange = () => onchange?.(+r.value);
  if (reset !== null) {
    r.title ||= `Double-click: ${text(reset)}`;
    r.ondblclick = () => {
      r.value = String(reset);
      r.oninput();
      r.onchange();
    };
  }
  paint();
  return Object.assign(el('div', { className: 'ui-slider' }, r, pill), { input: r });
}

// A ⋯ menu: the one menu (menu.js openMenu, the bridge's global: ui.js is a leaf module). items [text, action, props?] (a
// text alone: a heading that groups what follows; [] ends the group); props: the item's { icon, hint, danger … } (menu.js
// menuItem). btnProps go on the ⋯ button (its ariaLabel). A click opens it with nothing lit, a key with its first item.
function uiMenu(btnProps: object, items: ([text?: string, act?: () => void, props?: object] | [])[]) {
  const btn = el('button', { type: 'button', className: 'ui-more', ...btnProps }, iconOf('ellipsis'));
  btn.setAttribute('aria-haspopup', 'menu');
  btn.ariaExpanded = 'false';
  btn.onclick = (e: MouseEvent) =>
    openMenu(
      btn,
      items.map(([text, act, p]) => (!text ? '-' : act ? { text, act, ...p } : { heading: text })),
      null,
      e.detail === 0
    );
  return btn;
}

export { uiToggle, uiRow, uiSegments, uiSlider, uiInfo, uiMenu, uiPicker, uiChip, uiId, uiPopover, pickerMove, pickerType, pickerFilter, PICKER_SEARCH };
