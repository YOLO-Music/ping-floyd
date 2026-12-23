<script>
  // A person's card: who they are, their connection, your mix of them while they're in voice, their camera (Full screen),
  // Message and Ring.
  import { core, send, me, myVoice, notice, camera, cameraOf, alsoIn, titleOf } from './core.svelte.js';
  import Avatar from './Avatar.svelte';
  import { badgeOf, nameOf } from './me.js';
  import { colorOf } from './pkg/pf_wasm.js';
  import { ui, message, channelName } from './page.svelte.js';
  import { lite } from './lite.svelte.js';
  import Sheet from './ui/Sheet.svelte';
  import Icon from './Icon.svelte';
  import Delay from './Delay.svelte';
  import DelayGraph from './DelayGraph.svelte';
  import Faders from './Faders.svelte';
  import { isBlocked, roomsFor, inviteTo, setBlocked } from './inviting.svelte.js';

  let { onroom } = $props();
  const card = $derived(ui.card);
  // asked again as either roster changes, so the line goes when they leave with the card open
  const rooms = $derived((lite.rev, core.people, card ? alsoIn(card.id) : []));
  const live = $derived(core.people.members.find((m) => m.id === card.id) ?? card); // the roster is replaced on every update
  const inVoice = $derived(!live.isMe && !!live.voice);
  const hasCamera = $derived(!live.isMe && core.room.call.cameras.includes(live.callId));
  // iPhone Safari can put only a video itself in full screen
  const full = (v) => (v.requestFullscreen?.() ?? v.webkitEnterFullscreen?.())?.catch?.(() => {});
  let video = $state();

  // Ring: while you are in voice and they aren't in your channel. The room limits it (1 per 30 s to the same friend, 5 a
  // minute); the button waits those 30 s as well, and what the room refuses comes back as a notice.
  const RING_WAIT = 30000;
  let clock = $state(Date.now());
  $effect(() => {
    const t = setInterval(() => (clock = Date.now()), 1000);
    return () => clearInterval(t);
  });
  const canRing = $derived(!!myVoice() && !live.isMe && !live.ghost && live.voice !== myVoice());
  const waiting = $derived(!!ui.rung[card.id] && clock - ui.rung[card.id] < RING_WAIT);
  function ring() {
    if (waiting) return;
    clock = ui.rung[card.id] = Date.now();
    send('ring', { to: card.id });
    notice(`Ringing ${card.name}…`, true);
  }
  const close = () => (ui.card = null);
  const inviteRooms = $derived(card ? roomsFor(live) : []); // Invite to… (#547): where you may invite and they aren't
</script>

{#if card}
  <Sheet label={card.name} onclose={close}>
    <div class="person-card" style:--band={colorOf(card.name, card.profile?.color)}>
      <Avatar class="big" name={card.name} pic={card.pic} presence={badgeOf(card.presence)} />
      <button type="button" class="icon card-x" title="Close" aria-label="Close" onclick={close}><Icon name="x" /></button>
      <h3 {...nameOf(card.profile)}>{card.name}</h3>
      {#if card.status}<p>{card.emoji ?? ''} {card.status}</p>{/if}
      <!-- today's chips: what's true of them now -->
      <div class="tags">
        {#if live.presence === 'idle'}<span class="amber">Idle</span>{:else if live.presence === 'dnd'}<span class="red">Do Not Disturb</span>{/if}
        {#if live.voice}<span class="green">In {channelName(live.voice)}</span>{/if}
        {#if live.admin}<span class="low">Admin</span>{/if}
        {#if live.guest}<span>Guest</span>{/if}
      </div>
      {#if card.profile?.about}<p class="about">{card.profile.about}</p>{/if}
      {#if rooms.length}
        <div class="chips-row also-in">
          <span class="hint">Also in:</span>
          {#each rooms as { room, voice } (room.address)}
            <button onclick={() => onroom(room)}>{titleOf(room.address)}{voice ? ' (in voice)' : ''}</button>
          {/each}
        </div>
      {/if}
      {#if inVoice}
        <div class="chips-row"><Delay id={live.callId} /></div>
        <DelayGraph id={live.callId} />
        <Faders friend={live} />
      {/if}
      {#if hasCamera}
        <video class="cam-video" autoplay muted playsinline aria-label={`${card.name}'s camera`} bind:this={video} {@attach (v) => { camera.rev; v.srcObject = cameraOf(live.callId) ?? null; }}></video>
        <button class="full" onclick={() => full(video)}><Icon name="maximize" /> Full screen</button>
      {/if}
      <div class="card-buttons">
        {#if !card.isMe}<button class="primary" onclick={() => message(card)}>Message</button>{/if}
        {#if canRing}<button class="ring-btn" disabled={waiting} onclick={ring}><Icon name="bell" /> {waiting ? 'Ringing…' : 'Ring'}</button>{/if}
        {#if me()?.admin && inVoice}<button onclick={() => (send('admin', { do: 'disconnect', id: live.callId }), close())}>Disconnect from voice</button>{/if}
        {#if isBlocked(live.who)}<button onclick={() => setBlocked(live.who, live.name, false)}>Unblock</button>{/if}
      </div>
      {#if inviteRooms.length}
        <div class="chips-row invite-to" role="group" aria-label="Invite to">
          <span class="hint">Invite to</span>
          {#each inviteRooms as [room, title] (room)}<button class="chip" title={room} onclick={() => (inviteTo(live, room), close())}>{title}</button>{/each}
        </div>
      {/if}
    </div>
  </Sheet>
{/if}

<style>
  .also-in, .invite-to { align-items: center; justify-content: center; }
  .invite-to .hint { padding: 0; }
  .person-card { position: relative; }
  .card-x { position: absolute; top: var(--s-2); right: var(--s-2); }
  .tags { display: flex; flex-wrap: wrap; justify-content: center; gap: var(--s-1); }
  .tags:empty { display: none; }
  .tags span { --lc: var(--text-2); --lt: var(--text); display: inline-flex; align-items: center; height: 20px; padding: 0 7px; border-radius: var(--r-pill); background: color-mix(in srgb, var(--lc) 20%, var(--surface)); color: var(--lt); font-size: var(--fs-xs); font-weight: 700; letter-spacing: .04em; white-space: nowrap; }
  .tags .green { --lc: var(--led-green); --lt: var(--led-green-text); }
  .tags .amber { --lc: var(--led-amber); --lt: var(--led-amber-text); }
  .tags .red { --lc: var(--led-red); --lt: var(--led-red-text); }
  .tags .low { --lc: var(--led-low); --lt: var(--led-low-text); }
</style>
