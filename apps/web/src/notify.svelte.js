// The browser's end of notifications (pf-core's Notifier decides what is worth one: Do Not Disturb, room mute, room and
// channel level; pf-wasm's host says so): a browser notification while the tab is away, else an in-app toast, plus the
// title's unread count and the app icon's badge. Asking for the browser's permission happens only in a user's click.
export const toasts = $state([]); // { id, title, body, target }
export const permission = $state({ v: 'Notification' in window ? Notification.permission : 'unsupported' });

let open = () => {}; // what a click on one does: the Notify component sets it
export const onOpen = (f) => (open = f);
let seq = 0;

const away = () => document.hidden || !document.hasFocus();

/** Shows one: `target` is {kind: 'channel'|'dm', to} (or null). */
export function show({ title, body, target, silent = false }) {
  if (away() && permission.v === 'granted') {
    try {
      const n = new Notification(title, { body, tag: target ? `${target.kind}-${target.to}` : undefined, silent });
      n.onclick = () => (focus(), n.close(), open(target));
      return;
    } catch {} // Android Chrome only shows them from a service worker: the in-app toast then
  }
  const t = { id: ++seq, title, body, target };
  toasts.push(t);
  setTimeout(() => dismiss(t.id), 6000);
}
export const dismiss = (id) => toasts.splice(0, toasts.length, ...toasts.filter((t) => t.id !== id));
export const pick = (t) => (dismiss(t.id), open(t.target));

export function showAlerts(a) {
  for (const t of a.toasts) show({ ...t, silent: false }); // the web plays no message sound of its own
}

/** The title's count and the icon's badge (where the browser has one). */
export function applyVm(vm) {
  if (document.title !== vm.title) document.title = vm.title;
  if (!navigator.setAppBadge) return;
  const { count, dot } = vm.badge;
  (count || dot ? navigator.setAppBadge(count || undefined) : navigator.clearAppBadge()).catch(() => {});
}

/** In a click: asks the browser once; the answer shows in `permission`. */
export async function askPermission() {
  if (permission.v === 'default') permission.v = await Notification.requestPermission();
  return permission.v;
}
