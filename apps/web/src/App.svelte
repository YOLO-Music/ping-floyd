<script>
  // The page: the join card until the room lets us in, then the room. A reload for an update rejoins by itself.
  import { core, session, join, saveRoom, send, myVoice, closeMic } from './core.svelte.js';
  import { ui, keepAwake, reloadForUpdate, joinVoice } from './page.svelte.js';
  import Join from './Join.svelte';
  import Room from './Room.svelte';

  const phase = $derived(core.room.phase.kind);
  const inRoom = $derived(phase === 'joined' || phase === 'reconnecting');

  // sessionStorage.retry: a reload for an update keeps the room, voice, mute and deafen (today's saveRetry)
  let retry = null;
  $effect(() => {
    if (!core.ready || retry !== null) return;
    try {
      retry = JSON.parse(sessionStorage.retry ?? 'false');
    } catch {
      retry = false;
    }
    delete sessionStorage.retry;
    try {
      if (retry) join(retry.address, localStorage.name ?? '', retry.password, true);
    } catch {
      retry = false; // not joinable from here: the join card says nothing, the user picks again
    }
  });

  let wasIn = false;
  $effect(() => {
    if (phase === 'joined' && !wasIn) {
      wasIn = true;
      saveRoom(session.address, session.password);
      if (retry?.voice && retry.address === session.address) {
        send('setMic', { muted: retry.muted, deafened: retry.deafened });
        joinVoice(retry.voice);
        ui.tab = 'voice';
      }
      retry = false;
    }
    if (!inRoom) wasIn = false;
  });

  // the screen stays on during a call
  $effect(() => {
    keepAwake(inRoom && !!myVoice());
  });

  // the mic closes once we leave voice (the core drops our voice at once; the roster follows)
  let hadVoice = false;
  $effect(() => {
    const v = !!core.room.call?.voice;
    if (hadVoice && !v) closeMic();
    hadVoice = v;
  });

  $effect(() => {
    document.body.classList.toggle('phone', ui.phone);
    document.body.classList.toggle('typing-open', ui.phone && ui.typing);
    document.body.classList.toggle('in-voice', inRoom && !!myVoice());
    document.body.dataset.tab = ui.tab;
  });

  // the read times waiting out their 30 s throttle go now; leaving voice is said at once, so friends hang up
  document.addEventListener('visibilitychange', () => document.visibilityState === 'hidden' && core.ready && send('flushReads'));
  addEventListener('pagehide', () => {
    if (!core.ready) return;
    send('flushReads');
    if (myVoice()) send('setVoice', null);
  });
</script>

{#if inRoom}
  <Room />
{:else}
  <Join />
{/if}
{#if ui.update}
  <button class="web-update" onclick={reloadForUpdate}>New version. Tap to reload</button>
{/if}
{#if core.notice}
  <div class="toast" role="status">{core.notice}</div>
{/if}
