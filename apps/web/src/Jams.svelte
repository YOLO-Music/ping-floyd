<script>
  // The Jams tab: scheduled jams, then the room's songs (pf-core's JamVm). A song opens read-only in the browser (#1134):
  // its tracks and takes, the mix playing with a playhead, and its chat. Recording and editing are the computer app's.
  import { core, send } from './core.svelte.js';
  import { release } from './jam-play.svelte.js';
  import Schedule from './Schedule.svelte';
  import Song from './Song.svelte';
  import { ui } from './page.svelte.js';
  import { longpress } from './longpress.js';
  import Sheet from './ui/Sheet.svelte';
  import Icon from './Icon.svelte';
  import SpaceBanner from './ui/SpaceBanner.svelte';

  // list: a computer's sheet, the songs only (an open song takes the main column); onback: after its Back
  let { list = false, onback = null } = $props();
  const jam = $derived(core.jam);
  const chatOf = (id) => core.chat.songs.find((c) => c.name === `jam:${id}`);
  let name = $state('');
  let sheet = $state(null); // a phone's song sheet: the song
  const ago = (ms) => new Date(ms).toLocaleDateString([], { month: 'short', day: 'numeric' });
  function create(e) {
    e.preventDefault();
    send('jam', { New: { name: name.trim() || null, bpm: null, beats: null } });
    name = '';
  }
  function close() {
    release();
    send('jam', 'Close');
    onback?.();
  }
</script>

<section class="jams" aria-label="Jams">
  {#if jam.open && !list}
    {#key jam.open.id}<Song onback={close} />{/key}
  {:else}
    <SpaceBanner />
    <Schedule />
    <h3>Songs</h3>
    <form class="search new-song" onsubmit={create}>
      <input bind:value={name} aria-label="Song name" placeholder="New song" maxlength="60" autocomplete="off" />
      <button class="primary" type="submit"><Icon name="plus" /> New song</button>
    </form>
    <ul class="songs">
      {#each jam.songs as s (s.id)}
        <li class="song-li" use:longpress={() => ui.phone && (sheet = s)}>
          <button class="song-row" class:news={s.news} onclick={() => send('jam', { Open: s.id })}>
            <Icon name="music" />
            <span class="song-name">{s.name}{#if chatOf(s.id)?.mentions}<span class="badge">{chatOf(s.id).mentions}</span>{/if}{#if s.news || chatOf(s.id)?.unread}<i class="new-dot" role="img" aria-label={s.news ? 'Changed since you looked' : 'Unread messages'}></i>{/if}</span>
            <span class="hint">{s.by} · {s.tracks} {s.tracks === 1 ? 'track' : 'tracks'} · {ago(s.changed)}</span>
            <Icon name="chevron-right" />
          </button>
          {#if ui.phone}<button class="icon more" aria-label={`${s.name}: options`} aria-haspopup="dialog" onclick={() => (sheet = s)}><Icon name="ellipsis" /></button>{/if}
        </li>
      {:else}
        <li class="empty">No songs yet. Start one above.</li>
      {/each}
    </ul>
    {#if jam.status}<p class="hint" role="status">{jam.status}</p>{/if}
  {/if}
</section>

{#if sheet}
  <Sheet label={sheet.name} onclose={() => (sheet = null)}>
    <h2 class="sheet-title">{sheet.name}</h2>
    <p class="hint">{sheet.by} · {sheet.tracks} {sheet.tracks === 1 ? 'track' : 'tracks'} · {ago(sheet.changed)}{sheet.news ? ' · changed since you looked' : ''}</p>
    <div class="rows">
      <button onclick={() => (send('jam', { Open: sheet.id }), (sheet = null))}><Icon name="music" /> Open</button>
    </div>
  </Sheet>
{/if}

<style>
  .songs { list-style: none; padding: 0; margin: 0; }
  .song-row { display: grid; grid-template-columns: auto 1fr auto; grid-template-areas: 'i n c' 'i m c'; column-gap: 12px; align-items: center; width: 100%; min-height: 56px; text-align: left; background: none; }
  .song-row :global(svg:first-child) { grid-area: i; }
  .song-name { grid-area: n; font-weight: 600; display: flex; align-items: center; gap: 6px; }
  .song-row .hint { grid-area: m; }
  .song-row :global(svg:last-child) { grid-area: c; }
  .new-dot { width: 8px; height: 8px; border-radius: 50%; background: var(--accent); display: inline-block; }
  .new-song input { flex: 1; min-width: 0; }
  .song-li { display: flex; align-items: center; }
  .song-li .song-row { flex: 1; min-width: 0; }
  .song-li .more { flex: none; }
  /* tablets and touch screens: a finger-sized row */
  @media (pointer: coarse) { .song-row { min-height: 64px; } }
</style>
