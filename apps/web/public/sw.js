// Android Chrome shows a notification only from a service worker, so this one exists for that and nothing else:
// it shows what the page hands to registration.showNotification, and a click focuses or opens the tab on the room
// or channel. No fetch handler and no cache: the app's code always comes from the network.
self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', (e) => e.waitUntil(clients.claim()));

self.addEventListener('notificationclick', (e) => {
  e.notification.close();
  const t = e.notification.data;
  const target = t && (t.kind === 'channel' || t.kind === 'dm') && typeof t.to === 'string' ? { kind: t.kind, to: t.to } : null;
  e.waitUntil(
    (async () => {
      const tabs = await clients.matchAll({ type: 'window', includeUncontrolled: true });
      const tab = tabs.find((c) => c.url.startsWith(self.location.origin + '/'));
      if (tab) {
        await tab.focus();
        if (target) tab.postMessage({ type: 'open', target });
      } else {
        await clients.openWindow(target ? `/?${new URLSearchParams({ open: target.kind, to: target.to })}` : '/');
      }
    })()
  );
});
