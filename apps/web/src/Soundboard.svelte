<script>
  import Question from './ui/Question.svelte';
  // The soundboard (#1060), today's dialog: Board (a tile per sound, a tap plays it for your voice channel; Edit takes them
  // off) and Add sounds (MyInstants: ▶ only for you, + Add). Names render as text; the player is core.svelte.js's.
  import { core, send, sounding, stopSounds, previewSound, boardVolume, setBoardVolume } from './core.svelte.js';
  import { colorOf } from './pkg/pf_wasm.js';
  import Sheet from './ui/Sheet.svelte';
  import Slider from './ui/Slider.svelte';
  import Icon from './Icon.svelte';

  let { onclose } = $props();
  let adding = $state(false);
  let editing = $state(false);
  let q = $state('');
  const board = $derived(core.room.board ?? []);
  const found = $derived(core.room.sounds);
  const search = () => send('sounds', { q });
  const openAdd = () => ((adding = true), found?.results || found?.loading || search()); // MyInstants' top list
  const on = (b) => board.some((s) => s.url === b.url);
  let removing = $state(null); // the sound asked about
</script>

<Sheet label="Soundboard" title="Soundboard" sub="Everyone in your voice channel hears what you tap." kind="w-sound" {onclose}>
  <div class="mixer board">
    <div class="seg" role="group" aria-label="View">
      <button aria-pressed={!adding} onclick={() => (adding = false)}>Board</button>
      <button aria-pressed={adding} onclick={openAdd}>Add sounds</button>
    </div>

    <div class="view">
      {#if !adding}
        <div class={['grid-sounds', editing && board.length && 'editing']}>
          {#each board as s (s.url + s.name)}
            <div class="sound" style:--c={colorOf(s.name)}>
              <button class={['sound-play', sounding.urls.includes(s.url) && 'playing']} title={`Play ${s.name} for your voice channel`} onclick={() => editing || send('playSound', { url: s.url })}>{s.name}</button>
              {#if editing}<button class="sound-remove" aria-label={`Remove ${s.name} from the board`} onclick={() => (removing = s)}><Icon name="x" /></button>{/if}
            </div>
          {:else}
            <div class="nothing"><p class="empty">No sounds yet.</p><button onclick={openAdd}>Find sounds</button></div>
          {/each}
        </div>
        <div class="foot">
          <label class="volume" title="Soundboard volume (only for you)"><Icon name="volume-2" /><Slider def={1} min="0" max="1" step="0.01" aria-label="Soundboard volume" value={boardVolume.v} oninput={(e) => setBoardVolume(+e.currentTarget.value)} /></label>
          {#if sounding.urls.length}<button class="stop" onclick={stopSounds}>Stop</button>{/if}
          {#if board.length}<button class="edit" aria-pressed={editing} onclick={() => (editing = !editing)}>{editing ? 'Done' : 'Edit'}</button>{/if}
        </div>
      {:else}
        <form class="find" onsubmit={(e) => (e.preventDefault(), search())}>
          <Icon name="search" />
          <input type="search" aria-label="Search MyInstants" placeholder="Search MyInstants" maxlength="50" autocomplete="off" enterkeyhint="search" bind:value={q} />
        </form>
        <ul class="results" aria-label="Sounds found">
          {#if found?.loading}<li class="empty">Searching…</li>{:else if found?.error}<li class="empty">{found.error}</li>{/if}
          {#each found?.results ?? [] as s (s.url)}
            <li>
              <button class={['preview', sounding.urls.includes(s.url) && 'playing']} title={`Preview ${s.name} (only you hear it)`} aria-label={`Preview ${s.name}`} onclick={() => previewSound(s.url)}><Icon name={sounding.urls.includes(s.url) ? 'pause' : 'play'} /></button>
              <span>{s.name}</span>
              <button class={['add', on(s) && 'added']} disabled={on(s)} onclick={() => send('board', { do: 'add', name: s.name, url: s.url })}>{on(s) ? 'Added' : '+ Add'}</button>
            </li>
          {/each}
        </ul>
        <p class="powered">Sounds from MyInstants · ▶ previews play only for you</p>
      {/if}
    </div>
  </div>
</Sheet>

{#if removing}
  <Question text={`Remove ${removing.name} for everyone?`} action="Remove" onaction={() => (send('board', { do: 'remove', name: removing.name, url: removing.url }), (removing = null))} oncancel={() => (removing = null)} />
{/if}

<style>
  .view { display: flex; flex-direction: column; height: min(360px, 52dvh); }
  .grid-sounds { flex: 1; display: grid; grid-template-columns: repeat(auto-fill, minmax(116px, 1fr)); grid-auto-rows: 64px; gap: var(--s-2); overflow-y: auto; padding: var(--s-2); align-content: start; }
  .sound { position: relative; min-width: 0; }
  .sound-play { width: 100%; height: 100%; padding: 6px 10px; border: 1px solid color-mix(in srgb, var(--c) 45%, transparent); border-radius: var(--r-md); background: color-mix(in srgb, var(--c) 22%, var(--surface)); color: var(--text); font-size: var(--fs-ui); font-weight: 600; line-height: var(--lh-tight); display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; overflow: hidden; overflow-wrap: anywhere; text-align: center; }
  .sound-play:hover { filter: none; background: color-mix(in srgb, var(--c) 34%, var(--surface)); }
  .sound-play.playing { background: color-mix(in srgb, var(--c) 55%, var(--surface)); box-shadow: 0 0 0 2px var(--c); }
  /* a playing sound's ring breathes: opacity only (outside the tile, whose overflow is clipped) */
  .sound:has(.playing)::after { content: ""; position: absolute; inset: 0; border-radius: var(--r-md); pointer-events: none; box-shadow: 0 0 0 4px color-mix(in srgb, var(--c) 40%, transparent); opacity: 0; animation: sb-pulse 1s ease-in-out infinite; }
  @keyframes sb-pulse { 50% { opacity: 1; } }
  .editing .sound-play { cursor: default; opacity: .75; }
  .board .sound-remove { position: absolute; top: -6px; right: -6px; display: grid; place-items: center; width: 24px; height: 24px; min-height: 0; padding: 0; border-radius: 50%; background: var(--red); color: var(--on-accent); box-shadow: var(--elev-1); animation: pf-pop var(--t-2) var(--ease); }
  .sound-remove :global(svg) { width: 14px; height: 14px; }
  .nothing { grid-column: 1 / -1; display: grid; justify-items: center; gap: 10px; padding: 40px 0; }
  .nothing p { margin: 0; }
  .foot { display: flex; align-items: center; gap: var(--s-2); padding-top: var(--s-3); margin-top: 8px; border-top: 1px solid var(--line); }
  .volume { flex: 1; display: flex; align-items: center; gap: var(--s-2); color: var(--muted); }
  .volume :global(svg) { width: 18px; height: 18px; flex: none; }
  .volume :global(input) { flex: 1; min-width: 0; }
  .stop { background: var(--red); color: var(--on-accent); }
  .find { position: relative; }
  .find > :global(svg) { position: absolute; left: 12px; top: 50%; translate: 0 -50%; width: 16px; height: 16px; color: var(--muted); pointer-events: none; }
  .find input { width: 100%; box-sizing: border-box; padding-left: 36px; border-radius: var(--r-md); }
  .results { flex: 1; overflow-y: auto; margin: 8px 0 4px; padding: 0; list-style: none; }
  .results li { display: flex; align-items: center; gap: 10px; padding: 6px var(--s-2); border-radius: var(--r-md); }
  .results li:hover { background: var(--surface); }
  .results span { flex: 1; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .results li.empty { justify-content: center; padding: var(--s-5) 0; }
  .preview { flex: none; display: grid; place-items: center; width: 32px; height: 32px; min-height: 0; padding: 0; border-radius: 50%; background: var(--secondary); }
  .preview :global(svg) { width: 14px; height: 14px; }
  .board .preview.playing { background: var(--accent); }
  .add { flex: none; padding: 5px var(--s-3); background: var(--accent); color: var(--on-accent); font-size: var(--fs-md); font-weight: 600; }
  .add.added { background: none; color: var(--led-green); opacity: 1; }
  .powered { margin: 0; text-align: center; font-size: var(--fs-sm); color: var(--muted); }
  @media (pointer: coarse) {
    .preview { width: var(--tap); height: var(--tap); }
    .add, .foot button { min-height: var(--tap); min-width: var(--tap); }
    .board .sound-remove { width: var(--tap); height: var(--tap); top: -10px; right: -10px; }
  }
</style>
