<script>
  // The Voice tab. Out of a call: a card per voice channel with who's in it and Join (the one picked in the drawer
  // focused). In a call: who's in it and the controls.
  // A friend's tile opens their volume sheet (My ears): your own mix of them, kept by their name.
  import { tick } from 'svelte';
  import { fade } from 'svelte/transition';
  import { core, send, myVoice, camera, myCamera, cameraOf, switchCamera, phoneCamera, lossHint, linkStats } from './core.svelte.js';
  import { colorOf } from './tint.js';
  import Delay from './Delay.svelte';
  import LiveTag from './LiveTag.svelte';
  import ShareStage from './ShareStage.svelte';
  import Icon from './Icon.svelte';
  import { ui, joinVoice } from './page.svelte.js';
  import { longpress } from './longpress.js';
  import { copyLink } from './clip.js';
  import Sheet from './Sheet.svelte';

  const here = $derived(myVoice());
  const inChannel = (c) => core.people.members.filter((m) => m.voice === c);
  let menu = $state(null);
  let ears = $state(null); // the friend whose volume sheet is open (their id)
  const friend = $derived(ears === null ? null : core.people.members.find((m) => m.id === ears));
  const setEars = (m, change) => send('setEars', { name: m.name, ears: { ...m.ears, ...change } });

  // a friend whose call isn't up yet (pf-wasm's calls say who is: CallVm.up)
  const connecting = (m) => !m.isMe && !m.ghost && !core.room.call.up.includes(m.id);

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
  <video class="cam-video" class:mine={m.isMe} autoplay muted playsinline aria-label={`${m.name}'s camera`} {@attach (v) => { camera.rev; v.srcObject = (m.isMe ? myCamera() : cameraOf(m.id)) ?? null; }}></video>
{/snippet}

{#snippet face(m)}
  {#if m.isMe ? camera.on : core.room.call.cameras.includes(m.id)}{@render video(m)}{:else}
  <span class="avatar" class:speaking={core.room.call.speaking.includes(m.id)} aria-hidden="true">{m.name.slice(0, 1).toUpperCase()}</span>
  {/if}
  <span class="who">{m.name}{#if m.isMe}<span class="you"> (you)</span>{/if}</span>
  {#if !m.isMe}<Delay id={m.id} />{/if}
  <LiveTag member={m} />
  {#if connecting(m)}<span class="state">Connecting…</span>{/if}
  {#if m.deafened}<span class="state">deafened</span>{:else if m.muted}<span class="state">muted</span>{/if}
  {#if !m.isMe && m.ears.muted}<span class="state">muted for you</span>{/if}
{/snippet}

{#if here}
  <section class="call" class:sharing={core.room.call.shares.length > 0} class:alone={!inChannel(here).some((m) => !m.isMe)} aria-label={`In ${here}`}>
    <ShareStage />
    {#if !inChannel(here).some((m) => !m.isMe)}<p class="empty waiting" role="status">Waiting for friends to join…</p>{/if}
    <ul class="grid">
      {#each inChannel(here) as m (m.id)}
        <li class="tile" class:ghost={m.ghost || connecting(m)} style:--tc={colorOf(m)} transition:fade={{ duration: 200 }}>
          {#if m.isMe}
            <div class="tile-body">{@render face(m)}</div>
            {#if camera.on && phoneCamera}
              <button class="icon flip" aria-label="Flip camera" onclick={() => switchCamera({ facing: camera.facing === 'user' ? 'environment' : 'user', device: '' })}><Icon name="switch-camera" /></button>
            {/if}
          {:else}
            <button class="tile-body" aria-haspopup="dialog" onclick={() => (ears = m.id)}>{@render face(m)}</button>
          {/if}
        </li>
      {/each}
    </ul>
    {#if hint}<p class="chip loss-hint" role="status" title={rtt ? `Round trip to friends: ${rtt} ms` : undefined}><Icon name="triangle-alert" /> {hint}</p>{/if}
  </section>
{:else}
  <ul class="voice-cards">
    {#each core.room.voiceChannels as c (c)}
      <li
        class="voice-card"
        class:picked={ui.preview === c}
        use:longpress={() => (menu = c)}
      >
        <h3>🔊 {c}</h3>
        <p class="who-in">{inChannel(c).map((m) => m.name).join(', ') || 'Nobody yet'}</p>
        <button class="primary join-voice" onclick={() => joinVoice(c)}>Join</button>
      </li>
    {:else}
      <li class="empty">This room has no voice channels.</li>
    {/each}
  </ul>
{/if}

{#if friend}
  <!-- shortcut: their voice only, linear; today's sheet also has their instrument while they send one, in dB -->
  <Sheet label={`${friend.name}'s volume`} onclose={() => (ears = null)}>
    <div class="ears">
      <label>
        Volume <output>{Math.round(friend.ears.volume * 100)}%</output>
        <input type="range" min="0" max="100" value={Math.round(friend.ears.volume * 100)} oninput={(e) => setEars(friend, { volume: e.currentTarget.value / 100, muted: false })} />
      </label>
      <button aria-pressed={friend.ears.muted} onclick={() => setEars(friend, { muted: !friend.ears.muted })}>{friend.ears.muted ? 'Unmute for me' : 'Mute for me'}</button>
    </div>
  </Sheet>
{/if}

{#if menu}
  <Sheet label={menu} onclose={() => (menu = null)}>
    <div class="rows">
      {#if here === menu}
        <button onclick={() => (send('setVoice', null), (menu = null))}>Leave voice</button>
      {:else}
        <button onclick={() => (joinVoice(menu), (menu = null))}>Join {menu}</button>
      {/if}
      <button onclick={() => copyLink(menu)}><Icon name="link" /> Copy link</button>
    </div>
  </Sheet>
{/if}

<style>
  .loss-hint { display: flex; align-items: center; gap: 6px; width: fit-content; margin: 8px auto; font-size: 0.85em; opacity: 0.8; }
</style>
