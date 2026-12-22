<script>
  import Notice from './ui/Notice.svelte';
  // The page's side of notifications: tells the core where we look (it decides what is worth a notification), shows the
  // in-app toasts, opens what one points at, and fires Saved reminders (every 30 s, and 5 s after launch for ones missed).
  import { core, session, me, deafened, notifyView, dueSaved, inbox } from './core.svelte.js';
  import { ui, showInbox } from './page.svelte.js';
  import { toasts, pick, onOpen, show, go } from './notify.svelte.js';

  let focused = $state(document.hasFocus());
  $effect(() => {
    const f = () => (focused = document.hasFocus());
    addEventListener('focus', f);
    addEventListener('blur', f);
    return () => (removeEventListener('focus', f), removeEventListener('blur', f));
  });

  $effect(() => {
    const self = me();
    const chat = !ui.phone || ui.tab === 'chat';
    notifyView({
      url: session.url,
      away: !ui.visible || !focused,
      channel: chat && ui.view.kind === 'channel' ? ui.view.name : null,
      dm: chat && ui.view.kind === 'dm' ? (core.inbox.thread?.member ?? null) : null,
      dnd: self?.presence === 'dnd',
      deafened: deafened()
    });
  });

  onOpen((t) => {
    if (!t) return;
    if (t.kind === 'dm') return showInbox(inbox('open', Number(t.to)) ?? null); // t.to: their member id
    ui.view = { kind: 'channel', name: t.to };
    ui.tab = 'chat';
  });

  // a click on a system notification with no tab open starts the app at /?open=channel&to=general
  $effect(() => {
    const q = new URLSearchParams(location.search);
    if (!core.ready || !q.has('open')) return;
    history.replaceState(null, '', location.pathname + location.hash);
    if (q.get('to') && ['channel', 'dm'].includes(q.get('open'))) go({ kind: q.get('open'), to: q.get('to') });
  });

  function remind() {
    if (!core.ready) return;
    for (const s of dueSaved()) {
      // a reminder shows even with the notifications switch off (it was asked for); its click opens the channel when it's here
      show({ title: `Reminder: ${s.name}`, body: s.snippet, target: s.room === session.url ? { kind: 'channel', to: s.channel } : null });
    }
  }
  $effect(() => {
    const t = setInterval(remind, 30000);
    const first = setTimeout(remind, 5000);
    return () => (clearInterval(t), clearTimeout(first));
  });
</script>

<div class="toasts" aria-live="polite">
  <Notice />
  {#each toasts as t (t.id)}
    <button class="toast-card" onclick={() => pick(t)}><b>{t.title}</b>{#if t.body}<span>{t.body}</span>{/if}</button>
  {/each}
</div>
