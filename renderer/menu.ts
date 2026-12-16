// One menu for every right-click and ⋯ (#659): openMenu draws it; contextMenu opens it from a right-click, Shift+F10 or the
// Menu key, and a long press on a touch screen; then the menus of a person, someone in voice, a voice channel, a room in
// the rail, a song and a track (chat.js has a text channel's and a message's). A page module loaded last (index.html):
// its menus use every other file's names.
import './account.js';
import { qualityText, qualityOf } from './sdp.js';
import { uiChip, uiInfo } from './ui.js';
import { uiFader } from './fader.js';
import { rtc } from './rtc.js';
import { inviteLink } from './invite.js';
import { el, iconOf, $, showTab, state, roomId, urlFor, parsed, peeked, renderRail, unsent, forgetRoom, leaveRoom, copied, SERVER, savedRoom } from './app.js';
import { notice, amAdmin, act, ask, admin } from './admin.js';
import { markRead, markRoomRead, unread, roomNotifyItems, channelItems } from './chat.js';
import { phoneLayout, openProfile, openPerson, openDm, whoIs, dms, renderDms, closeDm, openStatus, myStatus } from './people.js';
import { setView, person, setPerson, joinVoice, leaveJamVoice, voiceRows, voiceLis, voiceTiles } from './voice.js';
import { jam, closeSong, openSong, mine, askDeleteSong } from './jam.js';
import { rulerItems } from './jam-notes.js';

// The menu's keys (WAI-ARIA's menu): which of the labels to focus next from i (-1: none yet), or -1 for a key it leaves
// alone. typed: the letters typed within half a second, matched against the labels' starts (the same letter again moves on).
function menuNav(key: string, i: number, labels: string[], typed = '') {
  const n = labels.length;
  if (!n) return -1;
  if (typed) {
    const t = typed.toLowerCase(),
      same = [...t].every((c) => c === t[0]),
      q = same ? t[0] : t;
    for (let k = 0; k < n; k++) {
      const j = (Math.max(same ? i + 1 : i, 0) + k) % n;
      if (labels[j]!.toLowerCase().startsWith(q!)) return j;
    }
    return i;
  }
  return ({ ArrowDown: (i + 1) % n, ArrowUp: i < 1 ? n - 1 : i - 1, Home: 0, End: n - 1 } as Record<string, number>)[key] ?? -1;
}

// One item of a menu in the item model (#772): { text, act, icon, desc, hint, key, sub, check, toggle, danger, swatch, dot, tail },
// '-' a divider, { heading } a group's heading, a Node as it is (a volume slider, a line of text). The older forms still
// work: [text, act, swatch?, check?], checked for check, and act null for a heading. hint: on the right (a value); key:
// a shortcut, on the right and in aria-keyshortcuts; sub: a submenu's items (a chevron); check: a ✓ in the icon slot
// (true or false: a radio item; with an icon, the icon stays and the ✓ goes on the right); desc: a second line; toggle: a switch on the right (a checkbox item); dot: a color before the text (an
// input's); tail: a node after it (a live meter), unnamed. Swatches are a grid of colors, named by their label.
// an item as menuItem takes it (the menus' callers build them loosely: any)
type Item = any;
// a menu: its popover, with what it keeps on itself (the item that opened a submenu, its anchor, its open submenu …)
type Menu = HTMLElement & { from?: HTMLElement; anchor?: HTMLElement; sub?: Menu; subTimer?: number; back?: { destroy(): void; onclose: () => void }; openedAt?: number };
function menuItem(x: Item) {
  if (x === '-' || (typeof Node !== 'undefined' && x instanceof Node)) return x;
  const it = Array.isArray(x) ? { text: x[0], act: x[1], swatch: x[2], check: x[3] } : { ...x, check: x.check ?? x.checked };
  if (it.heading !== undefined) return { heading: it.heading };
  return it.act || it.sub ? it : { heading: it.text };
}
// What a key does to a submenu: 'open' (→ on an item with one), 'close' (← in a submenu), or '' for neither
const subKey = (key: string, inSub: boolean, hasSub: boolean) => (key === 'ArrowRight' && hasSub ? 'open' : key === 'ArrowLeft' && inSub ? 'close' : '');

// The menu lives in the anchor's dialog (a modal makes the rest of the page inert), so the mixer's grips use it too, in
// its own window as well. at: the pointer ({ x, y }), else under the anchor; it stays on screen. keyboard: opened by a key,
// so its first item has the focus; opened by a pointer nothing is lit (the menu itself has the focus, for the keys).
let menu: Menu | null = null,
  typed = '',
  typedAt = 0,
  byKey = false, // the last input was a key, not a pointer: openMenu's default for keyboard
  touching = false, // a finger is down now: a long press opens the menu mid-gesture
  down: { on: EventTarget | null; at: number; open: HTMLElement | null | undefined } = { on: null, at: 0, open: null }; // the last pointerdown: where, when, and whose menu was open then
if (typeof document !== 'undefined') {
  addEventListener('keydown', () => (byKey = true), true);
  addEventListener(
    'pointerdown',
    (e: PointerEvent) => {
      byKey = false;
      touching = e.pointerType === 'touch';
      down = { on: e.target, at: performance.now(), open: menu?.matches(':popover-open') ? menu.anchor : null };
    },
    true
  );
  for (const t of ['pointerup', 'pointercancel']) addEventListener(t, () => (touching = false), true);
  // a long press's menu: a later tap outside closes it, and only that (a popover's backdrop lets the tap through to what's
  // under it, as a native menu doesn't)
  addEventListener(
    'click',
    (e) => {
      if (menu?.popover !== 'manual' || !menu.matches(':popover-open') || down.at < menu.openedAt! || menu.contains(e.target as Node)) return; // its submenus are inside it
      e.preventDefault();
      e.stopPropagation();
      menu.hidePopover();
    },
    true
  );
}
const newMenu = () => {
  const m: Menu = el('div', { className: 'jam-menu', role: 'menu', tabIndex: -1 });
  m.popover = 'auto';
  m.onkeydown = menuKeys;
  m.addEventListener('beforetoggle', (e: ToggleEvent) => {
    const a = m.from ?? m.anchor; // a submenu's item, the menu's anchor (a ⋯)
    if (e.target === m && a?.hasAttribute('aria-haspopup')) a.ariaExpanded = String(e.newState === 'open');
    if (e.target === m && e.newState === 'closed') m.back = void m.back?.destroy();
  });
  return m;
};
// A menu's own items, not its submenu's
const itemsOf = (m: Menu): HTMLElement[] => [...m.querySelectorAll<HTMLElement>('button:not(.ui-info), input')].filter((b) => b.closest('[role="menu"]') === m); // an ⓘ is the pointer's (its group's name says it)
// Fill m with the items; a click acts and closes the whole menu, back on the anchor
function fillMenu(m: Menu, items: Item[], anchor: HTMLElement) {
  const list = items.map(menuItem);
  m.classList.toggle('swatches', !!list[0]?.swatch);
  let heading = '';
  m.replaceChildren(
    ...list.map((it) => {
      if (it === '-') {
        heading = ''; // a divider ends a heading's group
        return el('div', { role: 'separator' });
      }
      if (it instanceof Node) return it;
      if (it.heading !== undefined) return el('div', { className: 'jam-menu-h', role: 'presentation', textContent: (heading = it.heading) });
      const { text, act, icon, desc, hint, key, sub, check, toggle, danger, swatch, dot, tail } = it;
      if (swatch) {
        const b = el('button', { type: 'button', role: 'menuitemradio', className: 'jam-swatch', title: text });
        b.style.background = swatch;
        b.setAttribute('aria-label', text);
        b.setAttribute('aria-checked', !!check);
        b.onclick = () => done(act);
        return b;
      }
      const role = check !== undefined ? 'menuitemradio' : toggle !== undefined ? 'menuitemcheckbox' : 'menuitem';
      const b = el(
        'button',
        { type: 'button', role },
        el('span', { className: 'jam-menu-ic' }, ...(icon ? [iconOf(icon)] : check ? [iconOf('check')] : [])), // always there: every label starts at one x
        ...(dot ? [el('span', { className: 'jam-menu-dot', ariaHidden: 'true', style: `background: ${dot}` })] : []),
        el('span', { className: 'jam-menu-txt' }, text, ...(desc ? [el('small', { textContent: desc })] : [])),
        ...(tail ? [Object.assign(tail, { ariaHidden: 'true' })] : []),
        ...(sub ? [el('span', { className: 'jam-menu-chev' }, iconOf('chevron-right'))] : toggle !== undefined ? [el('span', { className: 'jam-menu-switch' })] : [])
      );
      if (tail || desc) b.setAttribute('aria-label', text); // its name is the text, not the meter's words or the second line
      if (desc) b.classList.add('two');
      if (desc) b.setAttribute('aria-description', desc);
      if (check !== undefined || toggle !== undefined) b.setAttribute('aria-checked', !!(check ?? toggle));
      if (heading) b.setAttribute('aria-label', `${text}, ${heading}`); // a screen reader hears which group an item is in
      if (hint ?? key ?? (icon && check)) b.dataset.hint = hint ?? key ?? '✓'; // on the right (menu.css)
      if (key) b.setAttribute('aria-keyshortcuts', key === '+' ? 'Shift+Equal' : key);
      if (danger) b.classList.add('danger');
      if (sub) {
        b.setAttribute('aria-haspopup', 'menu');
        b.ariaExpanded = 'false';
        b.onclick = (e: MouseEvent) => openSub(m, b, sub, anchor, e.detail === 0);
      } else b.onclick = () => done(act);
      // hovering: a submenu opens after a moment (150 ms), and another item closes the open one
      b.onpointerenter = () => {
        clearTimeout(m.subTimer);
        m.subTimer = setTimeout(() => {
          if (!m.matches(':popover-open')) return; // closed meanwhile
          const open = m.sub?.matches(':popover-open');
          if (sub && !(open && m.sub!.from === b)) openSub(m, b, sub, anchor, false);
          else if (!sub && open) m.sub!.hidePopover();
        }, 150);
      };
      return b;
    })
  );
  function done(act: () => void) {
    menu!.hidePopover();
    anchor.focus();
    act();
  }
}
// A submenu: m's item b opens it beside itself (nested in m, so m stays open); by a key its first item has the focus
function openSub(m: Menu, b: HTMLElement, items: Item[] | (() => Item[]), anchor: HTMLElement, keyboard: boolean) {
  const s = (m.sub ??= newMenu());
  if (s.matches(':popover-open')) s.hidePopover();
  s.from = b;
  if (s.parentNode !== m) m.append(s);
  fillMenu(s, typeof items === 'function' ? items() : items, anchor);
  s.showPopover();
  const r = b.getBoundingClientRect(),
    win = m.ownerDocument.defaultView!,
    w = s.offsetWidth;
  place(s, r.right + w + 2 <= win.innerWidth - 8 ? r.right + 2 : r.left - w - 2, r.top - 6, r.top - 6);
  (keyboard ? itemsOf(s)[0] : s)?.focus();
}
// At x, y (left, top), kept on screen: no room below, it ends at up instead
function place(m: HTMLElement, x: number, y: number, up: number) {
  const win = m.ownerDocument.defaultView!,
    w = m.offsetWidth,
    h = m.offsetHeight;
  m.style.left = `${Math.max(8, Math.min(x, win.innerWidth - w - 8))}px`;
  m.style.top = `${Math.max(8, y + h <= win.innerHeight - 8 ? y : Math.min(up - h, win.innerHeight - h - 8))}px`;
}
function openMenu(anchor: HTMLElement, items: Item[], at: { x: number; y: number } | null = null, keyboard = byKey) {
  menu ??= newMenu();
  // a click on the ⋯ whose menu was open: it closes it (as a popovertarget does), never opens it again
  if (!keyboard && anchor.hasAttribute('aria-haspopup') && down.open === anchor && anchor.contains(down.on as Node) && performance.now() - down.at < 1000) {
    if (menu.matches(':popover-open')) menu.hidePopover();
    return;
  }
  const home = anchor.closest('dialog') ?? document.body;
  if (menu.parentNode !== home) home.append(menu);
  if (menu.matches(':popover-open')) menu.hidePopover(); // another's: its anchor's aria-expanded goes back first
  // a long press opens it with the finger still down: an auto popover's light dismiss would close it as the finger lifts
  // (#785), so it's manual then, closed by a tap outside (above), Escape (menuKeys), an item or Back (a CloseWatcher)
  menu.popover = touching ? 'manual' : 'auto';
  menu.anchor = anchor; // Escape puts focus back here
  menu.setAttribute('aria-label', anchor.getAttribute('aria-label') ?? anchor.textContent!.trim()); // whose menu it is
  fillMenu(menu, items, anchor);
  const win = menu.ownerDocument.defaultView! as Window & { CloseWatcher?: any };
  menu.classList.toggle('sheet', win.matchMedia(phoneLayout.media).matches && !menu.classList.contains('swatches')); // phones: a bottom sheet with finger-sized rows (menu.css)
  menu.showPopover({ source: anchor }); // its anchor's popover (a strip's settings) stays open under it, as with popovertarget
  menu.openedAt = performance.now();
  if (touching && win.CloseWatcher) (menu.back = new win.CloseWatcher()).onclose = () => menu!.hidePopover();
  (keyboard ? itemsOf(menu)[0] : menu)?.focus();
  if (menu.classList.contains('sheet')) return void (menu.style.left = menu.style.top = '');
  const r = anchor.getBoundingClientRect();
  place(menu, at ? at.x : r.left, at ? at.y : r.bottom + 4, at ? at.y : r.top - 4);
}
function menuKeys(e: KeyboardEvent) {
  const m = e.currentTarget as Menu;
  if ((e.target as Element).closest('[role="menu"]') !== m) return; // its submenu's own
  const inSub = m !== menu,
    all = itemsOf(m),
    at = all.indexOf(m.ownerDocument.activeElement as HTMLElement);
  if (e.key === 'Escape' || e.key === 'Tab') {
    e.preventDefault();
    if (inSub && e.key === 'Escape') {
      m.hidePopover();
      m.from!.focus();
      return;
    }
    menu!.hidePopover();
    menu!.anchor?.focus();
    return;
  }
  const sub = (e.target as HTMLInputElement).type !== 'range' && subKey(e.key, inSub, all[at]?.getAttribute('aria-haspopup') === 'menu'); // a slider's left and right stay its own
  if (sub) {
    e.preventDefault();
    if (sub === 'open') all[at]!.click();
    else {
      m.hidePopover();
      m.from!.focus();
    }
    return;
  }
  const letter = e.key.length === 1 && e.key !== ' ' && !e.ctrlKey && !e.metaKey && !e.altKey;
  if (letter) {
    typed = (Date.now() - typedAt < 500 ? typed : '') + e.key;
    typedAt = Date.now();
  }
  const i = menuNav(
    e.key,
    at,
    all.map((b) => b.getAttribute('aria-label') ?? b.textContent ?? ''),
    letter ? typed : ''
  );
  if (i < 0) return;
  e.preventDefault();
  all[i]!.focus();
}

// Right-click, Shift+F10, the Menu key and (press) a long press on a touch screen, anywhere in box: find(target) says what
// was hit, [anchor, items], or null. The browser's own menu stays in text fields, on links and on selected text (copy, paste).
// find: what a target hit, [anchor, items] or null
type Find = (t: Element) => any;
function contextMenu(box: HTMLElement, find: Find, press = true) {
  const hit = (t: Element) => {
    if (t.closest('input:not([type="range"]), textarea, [contenteditable="true"], a[href]')) return null;
    const got = find(t);
    return got && got[1].length ? got : null;
  };
  let timer = 0,
    from: { x: number; y: number } | null = null,
    fired = false;
  box.addEventListener('contextmenu', (e: MouseEvent & { pointerType?: string }) => {
    if (e.defaultPrevented) return; // a touch's own handler had it (chat.js longPress)
    const touch = e.pointerType === 'touch';
    if (touch && fired) return e.preventDefault(); // the long press already opened it
    const sel = box.ownerDocument.getSelection();
    if (!touch && sel && !sel.isCollapsed && sel.toString().trim() && box.contains(sel.anchorNode)) return;
    const got = hit(e.target as Element);
    if (!got) return;
    e.preventDefault();
    fired = touch;
    const point = e.clientX || e.clientY; // a key's has no point
    openMenu(got[0], got[1], point ? { x: e.clientX, y: e.clientY } : null, !point);
  });
  box.addEventListener('keydown', (e: KeyboardEvent) => {
    if (e.defaultPrevented || (e.key !== 'ContextMenu' && !(e.shiftKey && e.key === 'F10'))) return;
    const got = hit(e.target as Element);
    if (!got) return;
    e.preventDefault();
    openMenu(got[0], got[1], null, true);
  });
  if (!press) return;
  box.addEventListener('pointerdown', (e: PointerEvent) => {
    clearTimeout(timer);
    fired = false;
    if (e.pointerType !== 'touch') return;
    from = { x: e.clientX, y: e.clientY };
    timer = setTimeout(() => {
      const got = hit(e.target as Element);
      if (!got) return;
      fired = true;
      openMenu(got[0], got[1], from, false);
    }, 500);
  });
  box.addEventListener('pointermove', (e: PointerEvent) => from && Math.hypot(e.clientX - from.x, e.clientY - from.y) > 10 && clearTimeout(timer)); // a scroll
  for (const t of ['pointerup', 'pointercancel']) box.addEventListener(t, () => clearTimeout(timer));
  box.addEventListener(
    'click',
    (e: MouseEvent) => {
      if (!fired) return;
      fired = false; // the press's own click does nothing more
      e.preventDefault();
      e.stopPropagation();
    },
    true
  );
}

const copyText = (text: string) => navigator.clipboard.writeText(text).catch(() => notice("Couldn't copy."));
// @name into the chat box, where the caret is
function mention(name: string) {
  const t = $('chat-input');
  if (phoneLayout.matches) showTab('chat');
  setView('chat');
  t.setRangeText(`@${name} `, t.selectionStart, t.selectionEnd, 'end');
  t.focus();
  t.dispatchEvent(new Event('input')); // the draft, the box's height
}
// Their voice volume for you (voice.js person, as their card's): the row fader in %, as people's volumes are (#772)
function volumeRow(name: string) {
  const f = uiFader({
    label: `Volume of ${name}`,
    value: Math.round(person(name).volume * 100),
    min: 0,
    max: 100,
    step: 5,
    reset: 100,
    text: (v: number) => `${v}%`,
    oninput: (v: number) => setPerson(name, { volume: v / 100 })
  });
  return el('div', { className: 'menu-fader', role: 'group', ariaLabel: 'Volume' }, el('span', { className: 'jam-menu-ic' }, iconOf('volume-2')), f.node); // a menu holds only items and groups
}
// Someone in voice's connection at a glance (#772 (e)): the path, the delay and the loss as chips, the breakdown in an ⓘ
function connectionRow(ms: number, q: { loss: number; jitter: number; path?: string | null; half?: number; buffer?: number }) {
  const tone = ['', 'red', 'amber', 'green'][qualityOf({ ms, ...q })];
  const chips = [q.path?.replace(/ \(.*\)$/, ''), `${ms} ms`, `${Math.round(q.loss * 100)}% loss`].filter((t) => t !== undefined && t !== '').map((t, i) => uiChip(t!, i ? '' : tone));
  const text = qualityText({ ms, ...q });
  return el('div', { className: 'menu-chips', role: 'group', ariaLabel: `Connection: ${text}` }, ...chips, uiInfo(text, 'the connection'));
}
// A person's: the member list, a chat name or picture, someone in voice (voice: their connection on top, no Mention)
function personItems(id: unknown, voice = false): Item[] {
  const m = state.members.find((x) => String(x.id) === String(id));
  if (!m) return [];
  const me = m.id === state.me,
    muted = person(m.name).muted;
  const ms = state.latency.get(m.id),
    q = voice && !me && ms != null && rtc.peers.get(m.id)?.quality;
  return [
    ...(q ? [connectionRow(ms, q)] : []),
    ...(me ? [{ text: 'Set status', icon: `st-${myStatus().presence ?? 'online'}`, act: openStatus }] : []),
    { text: me ? 'Edit profile' : 'Profile', icon: 'user', act: () => (me ? openProfile() : openPerson(m.id)) },
    ...(me ? [] : [{ text: 'Message', icon: 'message-circle', act: () => openDm(m.id) }]),
    ...(voice
      ? []
      : [
          { text: 'Mention', icon: 'at-sign', act: () => mention(m.name) },
          { text: 'Copy name', icon: 'copy', act: () => copyText(m.name) }
        ]),
    ...(me ? [] : ['-', volumeRow(m.name), { text: 'Mute for me', icon: 'volume-x', toggle: muted, act: () => setPerson(m.name, { muted: !muted }) }]),
    // shortcut: no Disconnect for someone in voice: the room server has no op to move a person out of voice; add one with it (#667)
    ...(!me && !voice && amAdmin() && !m.admin
      ? ['-', { text: 'Kick', icon: 'user-x', danger: true, act: () => act('kick', m) }, { text: 'Ban', icon: 'ban', danger: true, act: () => act('ban', m) }]
      : [])
  ];
}
// A voice channel's (voice.js renderVoiceChannels); pf:voice:<name> links to it (chat.js msgLink)
function voiceChannelItems(c: string): Item[] {
  return [
    state.voice === c ? { text: 'Leave voice', icon: 'phone-off', act: () => $('leave-btn').click() } : { text: 'Join voice', icon: 'volume-2', act: () => joinVoice(c) },
    { text: 'Copy link', icon: 'link', act: () => copyText(`pf:voice:${c}`) },
    // shortcut: no Rename: the room server has no op to rename a channel (its people and links go by name); add one with it (#667)
    ...(amAdmin() ? ['-', { text: 'Delete channel', icon: 'trash-2', danger: true, act: () => ask(`Delete the voice channel ${c}?`, 'Delete', () => admin('deletevoice', { name: c })) }] : [])
  ];
}
// A room's in the rail: this one or another saved one (its unread from its peek, app.js)
function roomItems(address: string): Item[] {
  const here = address === roomId(state.address!),
    u = urlFor(address);
  const read = () => {
    if (here) return markRoomRead();
    localStorage[`seen:${u}`] = JSON.stringify({ ...parsed(`seen:${u}`), ...peeked.get(address)?.latest });
    renderRail();
  };
  const forget = () =>
    ask(
      `Forget ${address}? ${localStorage.account ? 'Your signed-in devices drop' : 'This device drops'} it and its saved password${here ? `, and you leave it.${state.inVoice ? " You'll leave the call too." : ''}${unsent()}` : '.'}`,
      'Forget',
      () => {
        forgetRoom(address);
        if (here) leaveRoom();
        else renderRail();
      }
    );
  return [
    { text: 'Mark as read', icon: 'check-check', act: read },
    ...roomNotifyItems(address),
    '-',
    ...(here && amAdmin() ? [{ text: 'Room settings', icon: 'settings', act: () => $('settings-btn').click() }] : []),
    {
      text: 'Copy invite',
      icon: 'user-plus',
      act: () =>
        copied(
          inviteLink(SERVER.replace(/^ws/, 'http'), address, savedRoom(address)?.password ?? ''),
          () => notice('Invite link copied. It carries the room password: share it only with friends.'),
          () => notice("Couldn't copy the invite link.")
        )
    },
    '-',
    ...(here ? [{ text: 'Leave room', icon: 'log-out', danger: true, act: () => $('leave-room').click() }] : []),
    { text: 'Forget room', icon: 'trash-2', danger: true, act: () => (here && jam.rec ? closeSong() : forget()) }
  ];
}
// A song's in the Jams list (jam.js renderJams)
function songItems(id: unknown): Item[] {
  const s = jam.list.find((x: { id: unknown }) => x.id === id);
  if (!s) return [];
  const jv = `jam:${id}`;
  return [
    ...(unread.has(jv) ? [{ text: 'Mark as read', icon: 'check-check', act: () => markRead(jv) }] : []),
    { text: 'Open', icon: 'music', act: () => openSong(id) },
    state.voice === jv ? { text: 'Leave jam voice', icon: 'phone-off', act: leaveJamVoice } : { text: 'Join jam voice', icon: 'volume-2', act: () => joinVoice(jv) },
    { text: 'Copy link', icon: 'link', act: () => copyText(`jam:${id}@1`) },
    // shortcut: no Song settings yet: add it here when the song settings menu (#629) lands
    ...(mine(s) ? ['-', { text: 'Delete song', icon: 'trash-2', danger: true, act: () => askDeleteSong(s) }] : [])
  ];
}
// A DM's in the list (people.js renderDms)
function dmItems(id: number): Item[] {
  const c = dms.get(id);
  if (!c) return [];
  const read = () => {
    c.unread = false;
    renderDms();
  };
  return [...(c.unread ? [{ text: 'Mark as read', icon: 'check-check', act: read }] : []), { text: 'Close conversation', icon: 'x', act: () => closeDm(id) }];
}
// A track's in the song (jam-timeline.js trackRow; its ⋯ too): rename (its name box), its color (the chip's swatches),
// delete; then the row's own (row.more: what its height hides, the heights)
function trackItems(row: HTMLElement & { more?: () => Item[] }): Item[] {
  const t = jam.song?.tracks.find((x: { id: number }) => String(x.id) === row.dataset.id),
    del = row.querySelector('.jam-del');
  if (!t) return [];
  const more = row.more?.() ?? [];
  if (row.classList.contains('held')) return more;
  return [
    {
      text: 'Rename',
      icon: 'pencil',
      act: () => {
        row.querySelector<HTMLInputElement>('.jam-label')!.focus();
        row.querySelector<HTMLInputElement>('.jam-label')!.select();
      }
    },
    { text: 'Color…', icon: 'palette', act: () => row.querySelector('button.jam-chip')?.click() },
    // shortcut: no Duplicate: the room server has no op that copies a track with its takes; add one with it (#667)
    ...(del ? ['-', { text: 'Delete track', icon: 'trash-2', danger: true, act: () => del.click() }] : []),
    ...(more.length ? ['-', ...more] : [])
  ];
}

if (typeof document !== 'undefined') {
  // ids are numbers in state, strings in data-id
  contextMenu(document.querySelector<HTMLElement>('aside.members')!, (t) => {
    // Online, Guests (people.js renderMembers); an Offline row has no id: no menu
    const li = t.closest('li[data-id]');
    return li && [li.querySelector('.row-btn'), personItems(li.dataset.id!)];
  });
  const msgMenu = (t: Element) => {
    const li: (Element & { sender?: { from: number; name: string }; menu?: () => Item[] }) | null = t.closest('li[data-id]'); // sender, menu: chat.ts's
    if (!li) return null;
    if (t.closest('.msg-avatar, li > strong[role="button"]') && li.sender) return [li.querySelector('strong[role="button"]') ?? li, personItems(whoIs(li.sender.from, li.sender.name))];
    return li.menu ? [li.querySelector(':scope > .tools-toggle') ?? li, li.menu()] : null;
  };
  contextMenu($('messages'), msgMenu, false); // chat.js longPress: a long press opens a message's tools on a phone
  contextMenu($('jam-chat-list'), msgMenu, false);
  contextMenu($('channels'), (t) => {
    const b = t.closest('.channel'),
      c = state.channels[[...$('channels').querySelectorAll('.channel')].indexOf(b)];
    return b && c !== undefined ? [b, channelItems(c)] : null;
  });
  contextMenu($('voice-channels'), (t) => {
    const li = t.closest('.voice-members li');
    if (li) {
      const id = [...voiceRows].find(([, r]) => r.li === li)?.[0] ?? state.members.find((m) => m.voice && m.name === li.lastChild?.textContent)?.id;
      return id === undefined ? null : [li.querySelector('button') ?? li, personItems(id, true)];
    }
    const b = t.closest('.voice-channel'),
      c = [...voiceLis].find(([, v]) => v.btn === b)?.[0];
    return c ? [b, voiceChannelItems(c)] : null;
  });
  contextMenu($('call-grid'), (t) => {
    const hit = [...voiceTiles].find(([, v]) => v.tile.contains(t));
    return hit ? [hit[1].tile, personItems(hit[0], true)] : null;
  });
  contextMenu($('rail-rooms'), (t) => {
    const b = t.closest('.rail-room');
    return b && [b, roomItems(b.dataset.address!)];
  });
  contextMenu($('dms'), (t) => {
    const b = t.closest('.dm'),
      id = [...dms.keys()][[...$('dms').querySelectorAll('.dm')].indexOf(b)];
    return b && id !== undefined ? [b, dmItems(id)] : null;
  });
  contextMenu($('jams'), (t) => {
    const b = t.closest('.jam-song');
    return b && [b, songItems(b.dataset.id)];
  });
  contextMenu($('jam-rows'), (t) => {
    const cell = t.closest('.jam-head-cell');
    return cell && [cell.querySelector('.jam-label'), trackItems(cell.closest('.jam-row')!)];
  });
  contextMenu($('jam-ruler'), rulerItems); // Add note (jam-notes.js)
}
// S4's global bridge: theme.js and the leaf modules Node requires (ui.ts's uiMenu) reach openMenu as a global
Object.hasOwn(globalThis, 'openMenu') || Object.defineProperty(globalThis, 'openMenu', { get: () => openMenu, configurable: true });
export { openMenu, copyText, menu, contextMenu, menuNav, menuItem, subKey, trackItems, personItems, voiceChannelItems, roomItems, songItems };
