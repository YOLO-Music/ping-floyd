<script>
  // The Voice tab. Out of a call: a card per voice channel with who's in it and Join (the one picked in the drawer
  // focused). In a call: who's in it and the controls.
  // shortcut: voice is presence only (who's in which channel, mute and deafen as friends see them); the call's audio
  // needs pf-core's Calls trait on the web (#978), and the iPhone speaker path with it.
  import { tick } from 'svelte';
  import { core, send, myVoice } from './core.svelte.js';
  import { ui } from './page.svelte.js';
  import { longpress } from './longpress.js';
  import Sheet from './Sheet.svelte';

  const here = $derived(myVoice());
  const inChannel = (c) => core.people.members.filter((m) => m.voice === c);
  let menu = $state(null);

  // a channel previewed from the drawer: its Join takes the focus
  $effect(() => {
    if (!ui.preview || here) return;
    tick().then(() => document.querySelector(`.voice-card.picked .join-voice`)?.focus());
  });

  function joinVoice(c) {
    send('setVoice', c);
    ui.preview = '';
  }
</script>

{#if here}
  <section class="call" aria-label={`In ${here}`}>
    <ul class="grid">
      {#each inChannel(here) as m (m.id)}
        <li class="tile" class:ghost={m.ghost}>
          <span class="avatar" aria-hidden="true">{m.name.slice(0, 1).toUpperCase()}</span>
          <span class="who">{m.name}</span>
          {#if m.deafened}<span class="state">deafened</span>{:else if m.muted}<span class="state">muted</span>{/if}
        </li>
      {/each}
    </ul>
    <p class="hint">The browser shows who's in voice. Its audio isn't connected yet.</p>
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

{#if menu}
  <Sheet label={menu} onclose={() => (menu = null)}>
    <div class="rows">
      {#if here === menu}
        <button onclick={() => (send('setVoice', null), (menu = null))}>Leave voice</button>
      {:else}
        <button onclick={() => (joinVoice(menu), (menu = null))}>Join {menu}</button>
      {/if}
    </div>
  </Sheet>
{/if}
