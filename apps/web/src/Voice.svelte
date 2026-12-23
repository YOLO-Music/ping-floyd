<script>
  // The Voice tab. Out of a call: a card per voice channel with who's in it and Join (the one picked in the drawer
  // focused). In a call: who's in it and the controls.
  // A friend's tile opens the quick popover: your own mix of them.
  import { tick } from 'svelte';
  import Avatar from './Avatar.svelte';
  import { badgeOf } from './me.js';
  import { fade } from 'svelte/transition';
  import { core, send, myVoice, camera, myCamera, cameraOf, switchCamera, phoneCamera, lossHint, linkStats } from './core.svelte.js';
  import { colorOf } from './pkg/pf_wasm.js';
  import Delay from './Delay.svelte';
  import LiveTag from './LiveTag.svelte';
  import ShareStage from './ShareStage.svelte';
  import Icon from './Icon.svelte';
  import { ui, joinVoice, openEars, channelName } from './page.svelte.js';
  import { longpress } from './longpress.js';
  import { copyLink } from './clip.js';
  import Sheet from './ui/Sheet.svelte';

  const here = $derived(myVoice());
  const inChannel = (c) => core.people.members.filter((m) => m.voice === c);
  let menu = $state(null);

  // The columns that give the biggest tiles that all fit (today's fitGrid): 16:9 on a computer, square on a phone (wider
  // for one or two, so no side gutters). While someone shares, the tiles are a strip instead.
  const fit = (g) => {
    const n = inChannel(here).length;
    const measure = () => {
      const ar = !ui.phone ? 16 / 9 : n <= 2 ? 1.15 : 1;
      let best = 0,
        cols = 1;
      for (let c = 1; c <= n; c++) {
        const rows = Math.ceil(n / c);
        const w = Math.min((g.clientWidth - 8 * (c - 1)) / c, ((g.clientHeight - 8 * (rows - 1)) / rows) * ar);
        if (w > best) (best = w), (cols = c);
      }
      g.style.setProperty('--cols', cols);
      g.style.setProperty('--tile-w', `${Math.floor(Math.max(best, 120))}px`);
      g.style.setProperty('--ar', ar);
    };
    const seen = new ResizeObserver(measure);
    seen.observe(g);
    return () => seen.disconnect();
  };

  // a friend whose call isn't up yet (pf-wasm's calls say who is: CallVm.up)
  const connecting = (m) => !m.isMe && !m.ghost && !core.room.call.up.includes(m.callId);

  // the packet-loss hint (pf-core's rule on getStats), polled while in a call; a quiet chip, never a switch
  let hint = $state('');
  let rtt = $state(0);
  $effect(() => {
    if (!here) return (hint = '');
    const read = () => ((hint = lossHint()), (rtt = Math.max(0, ...linkStats().map((l) => l[1]))));
    const t = setInterval(read, 2000);
    return () => clearInterval(t);
  });

  // a channel previewed from the drawer: its Join takes the focus
  $effect(() => {
    if (!ui.preview || here) return;
    tick().then(() => document.querySelector(`.voice-card.picked .join-voice`)?.focus());
  });

</script>

<!-- plays a camera's MediaStream (ours muted and mirrored) -->
{#snippet video(m)}
  <video class="cam-video" class:mine={m.isMe} autoplay muted playsinline aria-label={`${m.name}'s camera`} {@attach (v) => { camera.rev; v.srcObject = (m.isMe ? myCamera() : cameraOf(m.callId)) ?? null; }}></video>
{/snippet}

{#snippet face(m)}
  {#if m.isMe ? camera.on : core.room.call.cameras.includes(m.callId)}{@render video(m)}{:else}
  <Avatar class={core.room.call.speaking.includes(m.callId) ? 'speaking' : ''} name={m.name} pic={m.pic} presence={badgeOf(m.presence)} />
  {/if}
  <span class="who">{m.name}{#if m.isMe}<span class="you">{' (you)'}</span>{/if}</span>
  {#if !m.isMe}<Delay id={m.callId} />{/if}
  <LiveTag member={m} />
  {#if connecting(m)}<span class="state">Connecting…</span>{/if}
  {#if m.deafened}<span class="state">deafened</span>{:else if m.muted}<span class="state">muted</span>{/if}
  {#if !m.isMe && m.ears.muted}<span class="state">muted for you</span>{/if}
{/snippet}

{#if here}
  <section class="call" class:sharing={core.room.call.shares.length > 0} class:alone={!inChannel(here).some((m) => !m.isMe)} aria-label={`In ${channelName(here)}`}>
    <ShareStage />
    {#if !inChannel(here).some((m) => !m.isMe)}<p class="empty waiting" role="status">Waiting for friends to join…</p>{/if}
    <ul class="grid" {@attach fit}>
      {#each inChannel(here) as m (m.id)}
        <li class="tile" class:ghost={m.ghost || connecting(m)} style:--tc={colorOf(m.name, m.profile?.color)} transition:fade={{ duration: 200 }}>
          {#if m.isMe}
            <div class="tile-body">{@render face(m)}</div>
            {#if camera.on && phoneCamera}
              <button class="icon flip" aria-label="Flip camera" onclick={() => switchCamera({ facing: camera.facing === 'user' ? 'environment' : 'user', device: '' })}><Icon name="switch-camera" /></button>
            {/if}
          {:else}
            <button class="tile-body" aria-haspopup="dialog" onclick={(e) => openEars(m, e.currentTarget)}>{@render face(m)}</button>
          {/if}
        </li>
      {/each}
    </ul>
    {#if hint}<p class="chip loss-hint" role="status" title={rtt ? `Round trip to friends: ${rtt} ms` : undefined}><Icon name="triangle-alert" /> {hint}</p>{/if}
  </section>
{:else}
  {#if ui.phone && core.room.voiceChannels.length && !core.room.voiceChannels.some((c) => inChannel(c).length)}
    <div class="voice-empty">
      <span class="start-disc" aria-hidden="true"><Icon name="volume-2" /></span>
      <h2>No one's talking yet</h2>
      <p>Join a voice channel to talk.</p>
    </div>
  {/if}
  <ul class="voice-cards">
    {#each core.room.voiceChannels as c (c)}
      <li
        class="voice-card"
        class:picked={ui.preview === c}
        use:longpress={() => (menu = c)}
      >
        <h3><Icon name="volume-2" /> {c}</h3>
        <p class="who-in">{inChannel(c).map((m) => (m.isMe && core.people.elsewhere === c ? `${m.name} (on another device)` : m.name)).join(', ') || 'Nobody yet'}</p>
        <button class="primary join-voice" onclick={() => joinVoice(c)}>{core.people.elsewhere === c ? 'Join here' : 'Join'}</button>
      </li>
    {:else}
      <li class="empty">This room has no voice channels.</li>
    {/each}
  </ul>
{/if}

{#if menu}
  <Sheet label={menu} onclose={() => (menu = null)}>
    <div class="rows">
      {#if here === menu}
        <button onclick={() => (send('setVoice', null), (menu = null))}>Leave voice</button>
      {:else}
        <button onclick={() => (joinVoice(menu), (menu = null))}>{core.people.elsewhere === menu ? 'Join here' : `Join ${menu}`}</button>
      {/if}
      <button onclick={() => copyLink(menu)}><Icon name="link" /> Copy link</button>
    </div>
  </Sheet>
{/if}

<style>
  .loss-hint { display: flex; align-items: center; gap: 6px; width: fit-content; margin: var(--s-2) auto; font-size: var(--fs-sm); color: var(--muted); }
  .voice-empty { display: grid; justify-items: center; gap: var(--s-1); margin-top: auto; padding: var(--s-4); text-align: center; animation: pf-fade var(--t-2) var(--ease); }
  .voice-empty h2 { font-size: var(--fs-lg); }
  .voice-empty p { margin: 0; color: var(--muted); }
  .voice-empty + .voice-cards { margin-bottom: auto; }
</style>
