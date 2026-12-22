<script>
  // The page: the join card until the room lets us in, then the room. A reload for an update rejoins by itself.
  import { core, session, signin, join, saved, saveRoom, setLook, titleOf, send, account, myVoice, closeMic } from './core.svelte.js';
  import { ui, keepAwake, reloadForUpdate, joinVoice } from './page.svelte.js';
  import Join from './Join.svelte';
  import Room from './Room.svelte';
  import Invited from './Invited.svelte';
  import Notify from './Notify.svelte';
  import Account from './Account.svelte';
  import { restoreMe } from './me.js';
  import { rec } from './record.svelte.js';
  import { invite, doneInvite } from './invite.svelte.js';

  const phase = $derived(core.room.phase.kind);
  const inRoom = $derived(phase === 'joined' || phase === 'reconnecting');

  // signed in: the account's name for someone who has none yet (a newcomer from Discord)
  const myName = () => localStorage.name || core.account.signedIn?.user || '';

  // sessionStorage.retry: a reload for an update keeps the room, voice, mute and deafen (today's saveRetry). It waits for
  // the account's launch sync, so a signed-in join reads the account's settings
  let retry = null;
  $effect(() => {
    if (!core.ready || !core.account.ready || retry !== null) return;
    try {
      retry = JSON.parse(sessionStorage.retry ?? 'false');
    } catch {
      retry = false;
    }
    delete sessionStorage.retry;
    try {
      if (retry) join(retry.address, myName(), retry.password, true);
    } catch {
      retry = false; // not joinable from here: the join card says nothing, the user picks again
    }
  });

  // a link opened in this tab joins its room at once, under a name we have; else it waits on the join card. In a room,
  // Room.svelte switches (it asks first during a call)
  $effect(() => {
    if (!core.ready || !core.account.ready || !invite.go || inRoom) return;
    invite.go = false;
    if (myName()) join(invite.now.room, myName(), invite.now.password || (saved.rooms.find((r) => r.address === invite.now.room)?.password ?? ''));
  });

  // signed in with Discord from the join card with a room filled in: that room (a settings reload goes by retry instead)
  $effect(() => {
    if (!core.account.signedIn || core.account.busy || signin.going || !sessionStorage.discordRejoin) return;
    const r = sessionStorage.discordRejoin;
    delete sessionStorage.discordRejoin;
    try {
      const { address, password } = JSON.parse(r);
      join(address, myName(), password);
    } catch {} // checked before Discord
  });

  let wasIn = false;
  let lookAt = ''; // the room the view is of: `session.address` is already the next one's while a switch is on its way
  $effect(() => {
    if (phase === 'joined' && !wasIn) {
      wasIn = true;
      lookAt = session.address;
      saveRoom(session.address, session.password);
      doneInvite(session.address);
      restoreMe();
      if (retry?.voice && retry.address === session.address) {
        send('setMic', { muted: retry.muted, deafened: retry.deafened });
        joinVoice(retry.voice);
        ui.tab = 'voice';
      }
      retry = false;
    }
    if (!inRoom) (wasIn = false), (lookAt = '');
  });
  // the room's name and picture, kept with the saved room (#621, #622)
  $effect(() => {
    const { name, pic } = core.room;
    if (phase === 'joined' && lookAt === session.address) setLook(lookAt, name, pic);
  });
  // the tab: the unread count, then the room by name, as the desktop app's window
  $effect(() => {
    const title = core.notifyVm.title;
    if (title) document.title = inRoom ? title.replace('Ping Floyd', () => `${titleOf(session.address)} - Ping Floyd`) : title;
  });

  // the screen stays on during a call and a take
  $effect(() => {
    keepAwake((inRoom && !!myVoice()) || !!rec.state);
  });

  // the mic, camera and share close once we're out: of voice (the core drops it at once; the roster follows), or of the
  // room (kicked, banned, deleted, a rejoin refused: the core keeps `voice` then). The one place for every way out.
  let hadVoice = false;
  $effect(() => {
    const v = inRoom && !!core.room.call?.voice;
    if (hadVoice && !v) closeMic();
    hadVoice = v;
  });

  $effect(() => {
    document.body.classList.toggle('phone', ui.phone);
    document.body.classList.toggle('typing-open', ui.phone && ui.typing);
    document.body.classList.toggle('in-voice', inRoom && !!myVoice());
    document.body.classList.toggle('babytalk', inRoom && !!core.room.babytalk);
    document.body.dataset.tab = ui.tab;
  });

  // the read times waiting out their 30 s throttle go now; leaving voice is said at once, so friends hang up
  document.addEventListener('visibilitychange', () => core.ready && (document.visibilityState === 'hidden' ? send('flushReads') : account('lookForInvites')));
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
  <Invited onaccept={(room) => join(room, myName(), '')} />
{/if}
{#if ui.update}
  <button class="web-update" onclick={reloadForUpdate}>New version. Tap to reload</button>
{/if}
<Notify />
<Account />
