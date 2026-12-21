// The browser's end of notifications (pf-core's Notifier decides what is worth one: Do Not Disturb, room mute, room and
// channel level; pf-wasm's host says so): a browser notification while the tab is away, else an in-app toast, plus the
// title's unread count and the app icon's badge. Asking for the browser's permission happens only in a user's click.
export const toasts = $state([]); // { id, title, body, target }
export const permission = $state({ v: 'Notification' in window ? Notification.permission : 'unsupported' });

let open = () => {}; // what a click on one does: the Notify component sets it
export const onOpen = (f) => (open = f);
export const go = (t) => open(t);
let seq = 0;

// Android Chrome shows notifications only through a service worker's registration (new Notification throws there).
// A message from the worker (a click on one) opens its target in this tab.
let reg = null;
if ('serviceWorker' in navigator && isSecureContext) {
  navigator.serviceWorker.register('/sw.js', { scope: '/' }).then(() => navigator.serviceWorker.ready).then((r) => (reg = r), () => {}); // ready: the worker is active
  navigator.serviceWorker.addEventListener('message', (e) => e.data?.type === 'open' && open(e.data.target));
}

const away = () => document.hidden || !document.hasFocus();

/** Shows one: `target` is {kind: 'channel'|'dm', to} (or null). */
export function show({ title, body, target, silent = false }) {
  if (away() && permission.v === 'granted') {
    const tag = target ? `${target.kind}-${target.to}` : undefined;
    if (reg?.showNotification) {
      reg.showNotification(title, { body, tag, silent, renotify: !!tag && !silent, data: target }).catch(() => toast({ title, body, target }));
      return;
    }
    try {
      const n = new Notification(title, { body, tag: target ? `${target.kind}-${target.to}` : undefined, silent });
      n.onclick = () => (focus(), n.close(), open(target));
      return;
    } catch {} // Android Chrome only shows them from a service worker: the in-app toast then
  }
  toast({ title, body, target });
}
function toast({ title, body, target }) {
  const t = { id: ++seq, title, body, target };
  toasts.push(t);
  setTimeout(() => dismiss(t.id), 6000);
}
export const dismiss = (id) => toasts.splice(0, toasts.length, ...toasts.filter((t) => t.id !== id));
export const pick = (t) => (dismiss(t.id), open(t.target));

// The message cue (Classic: two soft sine blips). Web Audio only: the context is made in a user's tap or key and plays
// only while running, so a page nobody touched stays silent. pf-core's rules (the switch, Do Not Disturb, deafened,
// muted channels, one a second) already decided `sound`; `cue.scheduled` counts the cues handed to the audio clock.
export const cue = { scheduled: 0 };
let actx;
for (const e of ['pointerup', 'touchend', 'click', 'keydown'])
  addEventListener(e, () => ((actx ??= new AudioContext()), actx.state !== 'running' && actx.resume().catch(() => {})), { capture: true });
function ping() {
  if (actx?.state !== 'running') return;
  const t = actx.currentTime;
  [660, 880].forEach((hz, i) => {
    const o = actx.createOscillator(),
      g = actx.createGain(),
      at = t + i * 0.11;
    o.frequency.value = hz;
    g.gain.setValueAtTime(0.0001, at);
    g.gain.exponentialRampToValueAtTime(0.04, at + 0.01); // about -28 dBFS: a nudge, not a bell
    g.gain.exponentialRampToValueAtTime(0.0001, at + 0.16);
    o.connect(g).connect(actx.destination);
    o.start(at);
    o.stop(at + 0.18);
  });
  cue.scheduled++;
}

export function showAlerts(a) {
  for (const t of a.toasts) show({ ...t, silent: a.sound }); // our own cue plays beside it
  if (a.sound) ping();
}

/** The title's count and the icon's badge (where the browser has one). */
export function applyVm(vm) {
  if (document.title !== vm.title) document.title = vm.title;
  if (!navigator.setAppBadge) return;
  const { count, dot } = vm.badge;
  (count || dot ? navigator.setAppBadge(count || undefined) : navigator.clearAppBadge()).catch(() => {});
}

/** A browser notification now, to see that they get through. */
export function testNotification() {
  const o = { body: 'Notifications work.', tag: 'test' };
  if (reg?.showNotification) return reg.showNotification('Ping Floyd', o).catch(() => toast({ title: 'Ping Floyd', body: "The browser couldn't show it." }));
  try {
    new Notification('Ping Floyd', o);
  } catch {
    toast({ title: 'Ping Floyd', body: "The browser couldn't show it." });
  }
}

/** In a click: asks the browser once; the answer shows in `permission`. */
export async function askPermission() {
  if (permission.v === 'default') permission.v = await Notification.requestPermission();
  return permission.v;
}
