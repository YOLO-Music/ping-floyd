// ---------- dragging an item along its list by its grip (#634): the mixer's strips across (x), the jam room's tracks down.
// Any flex row or column of items can use it (a console view of strips too). Once the pointer moves, the item lifts: a
// copy follows the pointer (shadowed, 2% larger, style.css .drag-ghost), the item itself stays a faint outline and slides,
// the others making room, to where it would land; near the list's edges it scrolls. Let go: the copy settles into that
// gap and drop(to) moves it (the caller saves and says it, as its keys and menu do); Esc or a cancel puts it back.
// Reduced motion: no slide or settle (style.css), the gap still shows. Listened for on the document, and the items found
// again each frame: a render mid-drag (a friend's edit) remakes them.
// A drag held near a scroller's edge (within 48 px; from `inset` past its start: the jam's sticky track heads) scrolls it,
// faster nearer the edge; called each frame, so it keeps going while the pointer rests there or past the window's edge.
// Returns whether it scrolled. dragOrder's lists use it, and a jam region's move, trim and fades (edgeHold).
/** @param {any} scroller @param {{ clientX: number, clientY: number }} p the pointer @param {boolean | undefined} x @param {number} [inset] */
import './native-strip.js';
import './presets.js';
function edgeScroll(scroller, p, x, inset = 0) {
  const r = scroller.getBoundingClientRect(),
    at = x ? p.clientX : p.clientY,
    lo = (x ? r.left : r.top) + inset + 48,
    hi = (x ? r.right : r.bottom) - 48,
    v = at < lo ? at - lo : at > hi ? at - hi : 0,
    k = x ? 'scrollLeft' : 'scrollTop',
    was = scroller[k];
  if (v) scroller[k] += Math.max(-24, Math.min(24, v / 2));
  return scroller[k] !== was;
}
// A drag along a scroller (a jam region's move or trim): from the first move (at) each frame scrolls it near an edge and
// calls moved(the last pointer) so the dragged thing follows the view; stop() at the end
/** @param {any} scroller @param {boolean} x @param {number} inset @param {(p: any) => void} moved */
function edgeHold(scroller, x, inset, moved) {
  const win = scroller.ownerDocument.defaultView;
  let last = null,
    frame = 0;
  const tick = () => {
    frame = win.requestAnimationFrame(tick);
    if (edgeScroll(scroller, last, x, inset)) moved(last);
  };
  return {
    at(/** @type {any} */ ev) {
      const first = !last;
      last = ev;
      if (first) tick();
    },
    stop: () => win.cancelAnimationFrame(frame)
  };
}
const LONG_PRESS = 400; // ms
/** @param {any} e @param {any} grip @param {{ items: () => any[], isIt: (x: any) => boolean, scroller: any, x?: boolean, lift?: (item: any) => any, drop: (to: number) => void }} opts */
function dragOrder(e, grip, { items, isIt, scroller, x, lift = (s) => s, drop }) {
  if (e.button) return;
  e.preventDefault();
  grip.setPointerCapture(e.pointerId); // moves outside the window too
  const doc = grip.ownerDocument,
    win = doc.defaultView,
    still = win.matchMedia('(prefers-reduced-motion: reduce)').matches,
    [a, b] = x ? ['left', 'width'] : ['top', 'height'],
    ends = ['pointerup', 'pointercancel'];
  let last = e,
    ghost,
    r0,
    list,
    to = -1,
    mine = 0, // the dragged item's slide: to the gap
    frame = 0;
  const cur = (s) =>
    win
      .getComputedStyle(s)
      .translate.split(' ')
      .map((v) => parseFloat(v) || 0)[x ? 0 : 1] ?? 0; // its slide in flight
  // where it would land (by the items' own places, their slides left out), and everyone's slide to open that gap
  const lay = () => {
    const all = items(),
      from = all.findIndex(isIt),
      h = all.map((s) => {
        const r = s.getBoundingClientRect();
        return { at: r[a] - cur(s), size: r[b] };
      }),
      p = last[x ? 'clientX' : 'clientY'];
    if (from < 0) return -1;
    let k = h.findIndex((q) => p < q.at + q.size / 2);
    if (k < 0) k = all.length;
    to = k > from ? k - 1 : k;
    const d = h[from].size + (all.length > 1 ? h[1].at - h[0].at - h[0].size : 0); // its size and the gap after it
    mine = to > from ? h[to].at + h[to].size - h[from].at - h[from].size : to < from ? h[to].at - h[from].at : 0;
    all.forEach((s, i) => {
      const v = i === from ? mine : i > from && i <= to ? -d : i < from && i >= to ? d : 0;
      s.style.translate = v ? (x ? `${v}px 0` : `0 ${v}px`) : '';
      s.classList.toggle('dragging', i === from);
    });
    return from;
  };
  const keep = () => {
    if (ghost.isConnected) return;
    scroller.parentNode.append(ghost); // a popover: in the top layer, over the dialog, unclipped by its scroller
    ghost.showPopover();
  }; // a render took it out
  const up = () => {
    const me = items().find(isIt);
    if (!me) return;
    const src = lift(me);
    r0 = src.getBoundingClientRect();
    list = me.parentNode;
    ghost = src.cloneNode(true);
    const was = src.querySelectorAll('input, select, textarea, canvas');
    ghost.querySelectorAll('input, select, textarea, canvas').forEach((n, i) => {
      if (n.localName !== 'canvas')
        n.value = was[i].value; // a fader's place, a picked option
      else if (was[i].width && was[i].height) n.getContext('2d')?.drawImage(was[i], 0, 0); // a meter, a waveform
    });
    [ghost, ...ghost.querySelectorAll('[id], [data-f], [aria-label]')].forEach((n) => ['id', 'data-f', 'aria-label'].forEach((k) => n.removeAttribute(k))); // nothing finds the copy
    for (const p of me.style) if (p.startsWith('--')) ghost.style.setProperty(p, me.style.getPropertyValue(p)); // its color (a jam row's --c)
    ghost.classList.remove('new', 'dragging');
    ghost.classList.add('drag-ghost');
    ghost.inert = true;
    ghost.popover = 'manual';
    ghost.setAttribute('aria-hidden', 'true');
    Object.assign(ghost.style, { left: `${r0.left}px`, top: `${r0.top}px`, width: `${r0.width}px`, height: `${r0.height}px` });
    list.classList.add('drag-list');
    keep();
    tick();
  };
  const tick = () => {
    frame = win.requestAnimationFrame(tick);
    edgeScroll(scroller, last, x);
    keep();
    ghost.style.translate = `${last.clientX - e.clientX}px ${last.clientY - e.clientY}px`;
    lay();
  };
  // the others back in place: slid (a cancel), or at once (a drop: the list is in its new order by then)
  const settle = (slide) => {
    if (!slide) list.classList.remove('drag-list');
    items().forEach((s) => {
      s.style.translate = '';
      s.classList.remove('dragging');
    });
    setTimeout(() => list.querySelector('.dragging') || list.classList.remove('drag-list'), 200);
  };
  const end = (m) => {
    clearTimeout(press);
    doc.removeEventListener('pointermove', move);
    ends.forEach((t) => doc.removeEventListener(t, end));
    doc.removeEventListener('keydown', esc, true);
    win.cancelAnimationFrame(frame);
    if (!ghost) return; // a click: the grip's menu
    grip.moved = true; // the click that follows is no menu
    if (m.type === 'pointerup') setTimeout(() => (grip.moved = false));
    else doc.addEventListener('pointerup', () => setTimeout(() => (grip.moved = false)), { once: true });
    last = m;
    const from = m.type === 'pointerup' ? lay() : -1,
      me = items().find(isIt),
      moved = from >= 0 && to !== from;
    if (!moved) mine = 0;
    if (me) {
      // the copy settles where the item lands (its slide may still be on the way)
      const r = lift(me).getBoundingClientRect(),
        off = mine - cur(me);
      ghost.style.translate = x ? `${r.left + off - r0.left}px ${r.top - r0.top}px` : `${r.left - r0.left}px ${r.top + off - r0.top}px`;
    }
    ghost.classList.add('landing');
    const g = ghost;
    setTimeout(() => g.remove(), still ? 0 : 160);
    if (!moved) return settle(true);
    drop(to);
    if (items().findIndex(isIt) === to) return settle(false); // moved here (the mixer)
    // moved by the room (a jam track): the gap holds until the new order arrives, or 2 s (refused: its notice says why)
    const done = (late) => {
      if (!late && items().findIndex(isIt) !== to) return; // another render (a friend's edit), still the old order
      mo.disconnect();
      clearTimeout(t);
      settle(false);
    };
    const mo = new win.MutationObserver(() => done(false)),
      t = setTimeout(() => done(true), 2000);
    mo.observe(list, { childList: true });
  };
  // a touch picks it up by a long press (#697), with a small buzz where there's one: a swipe before that scrolls, a tap is a click
  const touch = e.pointerType === 'touch';
  let held = !touch;
  const press = touch
    ? setTimeout(() => {
        held = true;
        win.navigator.vibrate?.(10);
        up();
      }, LONG_PRESS)
    : 0;
  const move = (m) => {
    last = m;
    const far = Math.hypot(m.clientX - e.clientX, m.clientY - e.clientY) > (touch ? 8 : 4);
    if (!held && far) return end({ type: 'cancel', clientX: m.clientX, clientY: m.clientY });
    if (!ghost && held && far) up();
  };
  const esc = (k) => {
    if (k.key !== 'Escape' || !ghost) return;
    k.preventDefault();
    k.stopPropagation(); // not the dialog's close
    end({ type: 'cancel', clientX: last.clientX, clientY: last.clientY });
  };
  doc.addEventListener('pointermove', move);
  ends.forEach((t) => doc.addEventListener(t, end));
  doc.addEventListener('keydown', esc, true);
}

export { dragOrder, edgeHold, edgeScroll };
