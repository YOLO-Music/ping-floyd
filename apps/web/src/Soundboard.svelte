<script>
  import Question from './ui/Question.svelte';
  // The soundboard (#1060): the room's sounds as chips (a tap plays it for everyone in your voice channel), and Add sounds'
  // search. Names render as text; the player is core.svelte.js's.
  import { core, send, boardSounds, setBoardSounds } from './core.svelte.js';
  import Sheet from './ui/Sheet.svelte';
  import Icon from './Icon.svelte';

  let { onclose } = $props();
  let adding = $state(false);
  let q = $state('');
  const board = $derived(core.room.board ?? []);
  const found = $derived(core.room.sounds);
  const search = () => send('sounds', { q });
  const on = (b) => b.url.startsWith('https://') && board.some((s) => s.url === b.url);
  let removing = $state(null); // the sound asked about
</script>

<Sheet label="Soundboard" title="Soundboard" sub="Everyone in your voice channel hears what you tap." {onclose}>
  <div class="mixer board">
    <div class="seg" role="group" aria-label="View">
      <button aria-pressed={!adding} onclick={() => (adding = false)}>Board</button>
      <button aria-pressed={adding} onclick={() => (adding = true)}>Add sounds</button>
    </div>
    <button class="toggle" aria-pressed={boardSounds.on} onclick={() => setBoardSounds(!boardSounds.on)}>Friends' sounds</button>

    {#if !adding}
      <ul class="chips">
        {#each board as s (s.url + s.name)}
          <li>
            <button class="chip play" onclick={() => send('playSound', { url: s.url })}>{s.name}</button>
            <button class="chip icon" aria-label={`Remove ${s.name}`} onclick={() => (removing = s)}><Icon name="x" /></button>
          </li>
        {:else}
          <li class="empty">No sounds yet. Add some.</li>
        {/each}
      </ul>
    {:else}
      <form class="row" onsubmit={(e) => (e.preventDefault(), search())}>
        <input type="search" aria-label="Search sounds" placeholder="Search sounds" bind:value={q} />
        <button class="icon" aria-label="Search"><Icon name="search" /></button>
      </form>
      {#if found?.loading}<p class="empty">Searching…</p>{:else if found?.error}<p class="empty">{found.error}</p>{/if}
      <ul class="chips">
        {#each found?.results ?? [] as s (s.url)}
          <li>
            <button class="chip play" disabled={on(s)} onclick={() => send('board', { do: 'add', name: s.name, url: s.url })}>{s.name}</button>
          </li>
        {/each}
      </ul>
    {/if}
  </div>
</Sheet>

{#if removing}
  <Question text={`Remove ${removing.name} for everyone?`} action="Remove" onaction={() => (send('board', { do: 'remove', name: removing.name, url: removing.url }), (removing = null))} oncancel={() => (removing = null)} />
{/if}
