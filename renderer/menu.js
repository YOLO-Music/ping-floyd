// One menu for every right-click and ⋯ (#659): openMenu draws it; contextMenu opens it from a right-click, Shift+F10 or the
// Menu key, and a long press on a touch screen; then the menus of a person, someone in voice, a voice channel, a room in
// the rail, a song and a track (chat.js has a text channel's and a message's). A page module loaded last (index.html):
// its menus use every other file's names.
import './account.js';
import { qualityText } from './sdp.js';
import { rtc } from './rtc.js';
import { inviteLink } from './invite.js';
import { el, iconOf, $, showTab, state, roomId, urlFor, parsed, peeked, renderRail, unsent, forgetRoom, leaveRoom, copied, SERVER, savedRoom } from './app.js';
import { notice, amAdmin, act, ask, admin } from './admin.js';
import { markRead, markRoomRead, unread, paintNotify, paintUnread, renderChannels, BELLS, muteGroup, channelItems } from './chat.js';
import { phoneLayout, fillSlider, openProfile, openPerson, openDm, whoIs, dms, renderDms, closeDm, openStatus, myStatus } from './people.js';
import { setView, person, setPerson, joinVoice, leaveJamVoice, voiceRows, voiceLis, voiceTiles } from './voice.js';
import { jam, closeSong, openSong, mine, askDeleteSong } from './jam.js';
import { rulerItems } from './jam-notes.js';

// The menu's keys (WAI-ARIA's menu): which of the labels to focus next from i (-1: none yet), or -1 for a key it leaves
// alone. typed: the letters typed within half a second, matched against the labels' starts (the same letter again moves on).
function menuNav(key, i, labels, typed = '') {
  const n = labels.length;
  if (!n) return -1;
  if (typed) {
    const t = typed.toLowerCase(),
      same = [...t].every((c) => c === t[0]),
      q = same ? t[0] : t;
    for (let k = 0; k < n; k++) {
      const j = (Math.max(same ? i + 1 : i, 0) + k) % n;
      if (labels[j].toLowerCase().startsWith(q)) return j;
    }
    return i;
  }
  return { ArrowDown: (i + 1) % n, ArrowUp: i < 1 ? n - 1 : i - 1, Home: 0, End: n - 1 }[key] ?? -1;
}

// Items: [text, act, swatch?, checked?], or { text, act, icon, key, danger, checked, swatch, dot, tail }; act null: a group's heading;
// dot: a color before the text (an input's); tail: a node after it (a live meter), unnamed;
// '-' a divider; a Node as it is (a volume slider, a line of text). Swatches are a grid of colors, named by their label.
// The menu lives in the anchor's dialog (a modal makes the rest of the page inert), so the mixer's grips use it too, in
// its own window as well. at: the pointer ({ x, y }), else under the anchor; it stays on screen.
let menu = null,
  typed = '',
  typedAt = 0;
function openMenu(anchor, items, at = null) {
  if (!menu) {
    menu = el('div', { className: 'jam-menu', role: 'menu' });
    menu.popover = 'auto';
    menu.onkeydown = menuKeys;
  }
  const home = anchor.closest('dialog') ?? document.body;
  if (menu.parentNode !== home) home.append(menu);
  const list = items.map((x) => (Array.isArray(x) ? { text: x[0], act: x[1], swatch: x[2], checked: x[3] } : x));
  menu.classList.toggle('swatches', !!list[0]?.swatch);
  menu.anchor = anchor; // Escape puts focus back here
  menu.setAttribute('aria-label', anchor.getAttribute('aria-label') ?? anchor.textContent.trim()); // whose menu it is
  let heading = '';
  menu.replaceChildren(
    ...list.map((it) => {
      if (it === '-') {
        heading = ''; // a divider ends a heading's group
        return el('div', { role: 'separator' });
      }
      if (it instanceof Node) return it;
      const { text, act, icon, key, danger, swatch, checked, dot, tail } = it;
      if (!act) return el('div', { className: 'jam-menu-h', role: 'presentation', textContent: (heading = text) });
      const b = el(
        'button',
        { type: 'button', role: swatch || checked !== undefined ? 'menuitemradio' : 'menuitem' },
        ...(icon ? [iconOf(icon)] : []),
        ...(dot ? [el('span', { className: 'jam-menu-dot', ariaHidden: 'true', style: `background: ${dot}` })] : []),
        swatch ? '' : text,
        ...(tail ? [Object.assign(tail, { ariaHidden: 'true' })] : [])
      );
      if (tail) b.setAttribute('aria-label', text); // its name is the text, not the meter's words
      if (checked !== undefined && !swatch) b.setAttribute('aria-checked', !!checked);
      if (heading && !swatch) b.setAttribute('aria-label', `${text}, ${heading}`); // a screen reader hears which group an item is in
      if (key) {
        b.dataset.key = key; // shown on the right (style.css)
        b.setAttribute('aria-keyshortcuts', key === '+' ? 'Shift+Equal' : key);
      }
      if (danger) b.classList.add('danger');
      if (swatch) {
        Object.assign(b, { className: 'jam-swatch', title: text });
        b.style.background = swatch;
        b.setAttribute('aria-label', text);
        b.setAttribute('aria-checked', !!checked);
      }
      b.onclick = () => {
        menu.hidePopover();
        anchor.focus();
        act();
      };
      return b;
    })
  );
  const win = menu.ownerDocument.defaultView;
  menu.classList.toggle('sheet', win.matchMedia(phoneLayout.media).matches && !list[0]?.swatch); // phones: a bottom sheet with finger-sized rows (style.css)
  menu.showPopover();
  menu.querySelector('button, input')?.focus();
  if (menu.classList.contains('sheet')) return void (menu.style.left = menu.style.top = '');
  const r = anchor.getBoundingClientRect(),
    w = menu.offsetWidth,
    h = menu.offsetHeight;
  const x = at ? at.x : r.left,
    y = at ? at.y : r.bottom + 4;
  menu.style.left = `${Math.max(8, Math.min(x, win.innerWidth - w - 8))}px`;
  menu.style.top = `${y + h <= win.innerHeight - 8 ? y : Math.max(8, (at ? at.y : r.top - 4) - h)}px`; // no room below: above
}
function menuKeys(e) {
  if (e.key === 'Escape' || e.key === 'Tab') {
    e.preventDefault();
    menu.hidePopover();
    menu.anchor?.focus();
    return;
  }
  const all = [...menu.querySelectorAll('button, input')],
    letter = e.key.length === 1 && e.key !== ' ' && !e.ctrlKey && !e.metaKey && !e.altKey;
  if (letter) {
    typed = (Date.now() - typedAt < 500 ? typed : '') + e.key;
    typedAt = Date.now();
  }
  const i = menuNav(
    e.key,
    all.indexOf(menu.ownerDocument.activeElement),
    all.map((b) => b.getAttribute('aria-label') ?? b.textContent),
    letter ? typed : ''
  );
  if (i < 0) return; // a slider's left and right stay its own
  e.preventDefault();
  all[i].focus();
}

// Right-click, Shift+F10, the Menu key and (press) a long press on a touch screen, anywhere in box: find(target) says what
// was hit, [anchor, items], or null. The browser's own menu stays in text fields, on links and on selected text (copy, paste).
function contextMenu(box, find, press = true) {
  const hit = (t) => {
    if (t.closest('input:not([type="range"]), textarea, [contenteditable="true"], a[href]')) return null;
    const got = find(t);
    return got?.[1].length ? got : null;
  };
  let timer = 0,
    from = null,
    fired = false;
  box.addEventListener('contextmenu', (e) => {
    if (e.defaultPrevented) return; // a touch's own handler had it (chat.js longPress)
    const touch = e.pointerType === 'touch';
    if (touch && fired) return e.preventDefault(); // the long press already opened it
    const sel = box.ownerDocument.getSelection();
    if (!touch && sel && !sel.isCollapsed && sel.toString().trim() && box.contains(sel.anchorNode)) return;
    const got = hit(e.target);
    if (!got) return;
    e.preventDefault();
    fired = touch;
    openMenu(got[0], got[1], e.clientX || e.clientY ? { x: e.clientX, y: e.clientY } : null); // a key's has no point
  });
  box.addEventListener('keydown', (e) => {
    if (e.defaultPrevented || (e.key !== 'ContextMenu' && !(e.shiftKey && e.key === 'F10'))) return;
    const got = hit(e.target);
    if (!got) return;
    e.preventDefault();
    openMenu(got[0], got[1]);
  });
  if (!press) return;
  box.addEventListener('pointerdown', (e) => {
    clearTimeout(timer);
    fired = false;
    if (e.pointerType !== 'touch') return;
    from = { x: e.clientX, y: e.clientY };
    timer = setTimeout(() => {
      const got = hit(e.target);
      if (!got) return;
      fired = true;
      openMenu(got[0], got[1], from);
    }, 500);
  });
  box.addEventListener('pointermove', (e) => from && Math.hypot(e.clientX - from.x, e.clientY - from.y) > 10 && clearTimeout(timer)); // a scroll
  for (const t of ['pointerup', 'pointercancel']) box.addEventListener(t, () => clearTimeout(timer));
  box.addEventListener(
    'click',
    (e) => {
      if (!fired) return;
      fired = false; // the press's own click does nothing more
      e.preventDefault();
      e.stopPropagation();
    },
    true
  );
}

const copyText = (text) => navigator.clipboard.writeText(text).catch(() => notice("Couldn't copy."));
// @name into the chat box, where the caret is
function mention(name) {
  const t = $('chat-input');
  if (phoneLayout.matches) showTab('chat');
  setView('chat');
  t.setRangeText(`@${name} `, t.selectionStart, t.selectionEnd, 'end');
  t.focus();
  t.dispatchEvent(new Event('input')); // the draft, the box's height
}
// Their voice volume for you (voice.js person, as their card's Volume): a slider in the menu
function volumeRow(name) {
  const s = el('input', { type: 'range', className: 'slider', min: 0, max: 100, step: 5, value: Math.round(person(name).volume * 100) });
  const out = el('span', { className: 'jam-menu-val' });
  const show = () => {
    fillSlider(s);
    out.textContent = s.ariaValueText = `${s.value}%`;
  };
  s.setAttribute('aria-label', `Volume of ${name}`);
  s.oninput = () => {
    setPerson(name, { volume: s.value / 100 });
    show();
  };
  show();
  const row = el('div', { className: 'jam-menu-vol' }, el('span', {}, 'Volume', out), s);
  row.setAttribute('role', 'group'); // a menu holds only items and groups
  row.setAttribute('aria-label', 'Volume');
  return row;
}
// A person's: the member list, a chat name or picture, someone in voice (voice: their connection on top, no Mention)
function personItems(id, voice = false) {
  const m = state.members.find((x) => String(x.id) === String(id));
  if (!m) return [];
  const me = m.id === state.me,
    muted = person(m.name).muted;
  const ms = state.latency.get(m.id),
    q = voice && !me && ms != null && rtc.peers.get(m.id)?.quality;
  return [
    ...(q ? [el('div', { className: 'jam-menu-note', role: 'none', textContent: `Connection: ${qualityText({ ms, ...q })}` }), '-'] : []),
    ...(me ? [{ text: 'Set status', icon: `st-${myStatus().presence ?? 'online'}`, act: openStatus }] : []),
    { text: me ? 'Edit profile' : 'Profile', icon: 'user', act: () => (me ? openProfile() : openPerson(m.id)) },
    ...(me ? [] : [{ text: 'Message', icon: 'message-circle', act: () => openDm(m.id) }]),
    ...(voice
      ? []
      : [
          { text: 'Mention', icon: 'at-sign', act: () => mention(m.name) },
          { text: 'Copy name', icon: 'copy', act: () => copyText(m.name) }
        ]),
    ...(me ? [] : ['-', volumeRow(m.name), { text: muted ? 'Unmute' : 'Mute for me', icon: muted ? 'volume-2' : 'volume-x', act: () => setPerson(m.name, { muted: !muted }) }]),
    // shortcut: no Disconnect for someone in voice: the room server has no op to move a person out of voice; add one with it (#667)
    ...(!me && !voice && amAdmin() && !m.admin
      ? ['-', { text: 'Kick', icon: 'user-x', danger: true, act: () => act('kick', m) }, { text: 'Ban', icon: 'ban', danger: true, act: () => act('ban', m) }]
      : [])
  ];
}
// A voice channel's (voice.js renderVoiceChannels); pf:voice:<name> links to it (chat.js msgLink)
function voiceChannelItems(c) {
  return [
    state.voice === c ? { text: 'Leave voice', icon: 'phone-off', act: () => $('leave-btn').click() } : { text: 'Join voice', icon: 'volume-2', act: () => joinVoice(c) },
    { text: 'Copy link', icon: 'link', act: () => copyText(`pf:voice:${c}`) },
    // shortcut: no Rename: the room server has no op to rename a channel (its people and links go by name); add one with it (#667)
    ...(amAdmin() ? ['-', { text: 'Delete channel', icon: 'trash-2', danger: true, act: () => ask(`Delete the voice channel ${c}?`, 'Delete', () => admin('deletevoice', { name: c })) }] : [])
  ];
}
// A room's in the rail: this one or another saved one (its unread from its peek, app.js)
function roomItems(address) {
  const here = address === roomId(state.address),
    u = urlFor(address),
    rk = `notifyRoom:${u}`;
  const read = () => {
    if (here) return markRoomRead();
    localStorage[`seen:${u}`] = JSON.stringify({ ...parsed(`seen:${u}`), ...peeked.get(address)?.latest });
    renderRail();
  };
  const forget = () =>
    ask(`Forget ${address}? This device drops it and its saved password${here ? `, and you leave it.${state.inVoice ? " You'll leave the call too." : ''}${unsent()}` : '.'}`, 'Forget', () => {
      forgetRoom(address);
      if (here) leaveRoom();
      else renderRail();
    });
  const level = (v) => () => {
    localStorage[rk] = v;
    paintNotify();
    paintUnread();
    renderChannels();
    renderRail();
  };
  return [
    { text: 'Mark as read', icon: 'check', act: read },
    ['Notifications', null],
    ...Object.entries(BELLS).map(([v, [, t]]) => [t, level(v), undefined, localStorage[rk] === v]),
    ...muteGroup(`Room ${address}`, `mute:${u}`),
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
function songItems(id) {
  const s = jam.list.find((x) => x.id === id);
  if (!s) return [];
  const jv = `jam:${id}`;
  return [
    ...(unread.has(jv) ? [{ text: 'Mark as read', icon: 'check', act: () => markRead(jv) }] : []),
    { text: 'Open', icon: 'music', act: () => openSong(id) },
    state.voice === jv ? { text: 'Leave jam voice', icon: 'phone-off', act: leaveJamVoice } : { text: 'Join jam voice', icon: 'volume-2', act: () => joinVoice(jv) },
    { text: 'Copy link', icon: 'link', act: () => copyText(`jam:${id}@1`) },
    // shortcut: no Song settings yet: add it here when the song settings menu (#629) lands
    ...(mine(s) ? ['-', { text: 'Delete song', icon: 'trash-2', danger: true, act: () => askDeleteSong(s) }] : [])
  ];
}
// A DM's in the list (people.js renderDms)
function dmItems(id) {
  const c = dms.get(id);
  if (!c) return [];
  const read = () => {
    c.unread = false;
    renderDms();
  };
  return [...(c.unread ? [{ text: 'Mark as read', icon: 'check', act: read }] : []), { text: 'Close conversation', icon: 'x', act: () => closeDm(id) }];
}
// A track's in the song (jam-timeline.js trackRow; its ⋯ too): rename (its name box), its color (the chip's swatches),
// delete; then the row's own (row.more: what its height hides, the heights)
function trackItems(row) {
  const t = jam.song?.tracks.find((x) => String(x.id) === row.dataset.id),
    del = row.querySelector('.jam-del');
  if (!t) return [];
  const more = row.more?.() ?? [];
  if (row.classList.contains('held')) return more;
  return [
    {
      text: 'Rename',
      icon: 'pencil',
      act: () => {
        row.querySelector('.jam-label').focus();
        row.querySelector('.jam-label').select();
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
  contextMenu(document.querySelector('aside.members'), (t) => {
    // Online, Guests (people.js renderMembers); an Offline row has no id: no menu
    const li = t.closest('li[data-id]');
    return li && [li.querySelector('.row-btn'), personItems(li.dataset.id)];
  });
  const msgMenu = (t) => {
    const li = t.closest('li[data-id]');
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
    return b && [b, roomItems(b.dataset.address)];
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
    return cell && [cell.querySelector('.jam-label'), trackItems(cell.closest('.jam-row'))];
  });
  contextMenu($('jam-ruler'), rulerItems); // Add note (jam-notes.js)
}
// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({
  typed: { get: () => typed, set: (v) => (typed = v) },
  menu: { get: () => menu, set: (v) => (menu = v) },
  mention: {
    get: () => mention,
    // @ts-expect-error: the e2e stubs this function
    set: (v) => (mention = v)
  },
  trackItems: { get: () => trackItems },
  personItems: { get: () => personItems },
  voiceChannelItems: { get: () => voiceChannelItems },
  roomItems: { get: () => roomItems },
  songItems: { get: () => songItems },
  openMenu: { get: () => openMenu }
}).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
export { openMenu, copyText, menu, contextMenu, menuNav, trackItems };
