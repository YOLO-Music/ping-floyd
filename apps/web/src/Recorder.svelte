<script>
  import Question from './ui/Question.svelte';
  // The record strip of an open song (#868): Record for the armed track, the count-in, the latency, and takes the room
  // doesn't have yet.
  import { onMount } from 'svelte';
  import { core } from './core.svelte.js';
  import { rec, arm, record, stop, cycleCountIn, countIn, measure, unmeasure, upload, save, discard, refresh, phonesSeen } from './record.svelte.js';
  import Sheet from './ui/Sheet.svelte';
  import Icon from './Icon.svelte';

  let { open } = $props();
  const armed = $derived(rec.arm?.song === open.id ? rec.arm : null);
  const name = $derived(open.song.tracks.find((t) => t.id === armed?.track)?.name ?? 'a new track');
  const mine = $derived(rec.pending.filter((p) => p.song === open.id));
  const recording = $derived(rec.state === 'recording');
  const bars = $derived(countIn(open.song));
  let sure = $state(null); // the take asked about
  onMount(refresh);
</script>

<div class="recorder" aria-label="Recording" role="group">
  {#if core.jam.drive}
    <p class="hint">This room keeps takes on Google Drive: record in the desktop app.</p>
  {:else if armed || rec.state}
    <div class="chips-row">
      <button class="chip rec-button" aria-pressed={recording} disabled={rec.state && !recording} onclick={() => (recording ? stop() : record())}><i></i> {recording ? 'Stop' : 'Record'}</button>
      <button class="chip" disabled={!!rec.state || open.song.countIn != null} title={open.song.countIn != null ? 'Set by the song' : undefined} onclick={cycleCountIn}>Count-in: {bars ? `${bars} ${bars === 1 ? 'bar' : 'bars'}` : 'off'}</button>
      <button class="chip" disabled={!!rec.state} title="Play clicks and listen for them: takes are placed by what it measures" onclick={measure}><Icon name="audio-lines" /> {rec.latency === null ? 'Measure latency' : `Latency ${Math.round(rec.latency * 1000)} ms`}</button>
      {#if rec.latency !== null && !rec.state}<button class="icon" aria-label="Forget the measured latency" onclick={unmeasure}><Icon name="x" /></button>{/if}
    </div>
    <p class="hint" role="status">{rec.status || (recording ? `Recording on ${name}.` : rec.state === 'saving' ? 'Saving the take…' : `Armed: ${name}.`)}</p>
  {:else}
    {#if !open.song.tracks.some((t) => !t.sound)}<button class="chip rec-button" onclick={() => arm(open.id, 'new')}><i></i> Record a new track</button>{/if}
    {#if rec.status}<p class="hint" role="status">{rec.status}</p>{/if}
  {/if}

  {#each mine as p (p.id)}
    <div class="pending" role="alert">
      <span>A take on {p.trackName} isn't in the room yet{p.why ? `: ${p.why}` : '.'}</span>
      <span class="chips-row">
        <button class="chip" disabled={p.busy || core.jam.drive} onclick={() => upload($state.snapshot(p))}>Try again</button>
        <button class="chip" onclick={() => save(p)}>Save file</button>
        <button class="chip" disabled={p.busy} onclick={() => (sure = p)}>Discard</button>
      </span>
    </div>
  {/each}
</div>

{#if rec.askPhones}
  <Sheet label="Headphones" onclose={phonesSeen}>
    <h2 class="sheet-title">Wear headphones</h2>
    <p>The mic hears your speakers, so the song would be in your take twice. Wired headphones are best: Bluetooth adds 100 to 300 ms.</p>
    <button class="primary" onclick={phonesSeen}>Got it</button>
  </Sheet>
{/if}

{#if sure}
  <Question text="Discard this take for good?" action="Discard" onaction={() => (discard(sure), (sure = null))} oncancel={() => (sure = null)} />
{/if}

<style>
  .recorder { padding: 0 12px; }
  .recorder:not(:empty) { padding-bottom: 8px; }
  .chips-row { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
  .recorder .hint { margin: 4px 0 0; }
  .chip { display: inline-flex; align-items: center; gap: 6px; }
  .rec-button i { width: 10px; height: 10px; border-radius: 50%; background: var(--red); }
  .rec-button[aria-pressed='true'] { background: var(--red); color: #fff; }
  .rec-button[aria-pressed='true'] i { background: #fff; border-radius: 2px; }
  .pending { display: grid; gap: 6px; border: 1px solid var(--line); border-radius: 8px; padding: 8px; margin-top: 8px; }
</style>
