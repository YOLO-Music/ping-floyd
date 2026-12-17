<script module>
  const now = { stop: null }; // the page's one playing player
</script>

<script>
  // An audio player for a riff or an audio file in chat (today's audioPlayer): play/pause, a waveform from `peaks` (a plain
  // bar without them) and a seek slider. `src` is a URL; `load` (async, gives a URL) fetches it on the first Play. Sound starts
  // only from a tap, one player at a time, and never while deafened.
  import { tick } from 'svelte';
  import { me } from './core.svelte.js';
  import Icon from './Icon.svelte';

  let { src = '', load = null, peaks = [], length = 0, label = 'Audio' } = $props();
  let url = $state(src);
  let audio = $state();
  let playing = $state(false);
  let at = $state(0);
  let dur = $state(length);
  let wait = $state(false);
  let why = $state('');
  const deaf = $derived(!!me()?.deafened);
  const bars = $derived(peaks.length ? peaks.map((p) => Math.max(0.08, Math.min(1, Number(p) || 0))) : []);
  const fmt = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;

  const stop = () => audio?.pause();
  $effect(() => {
    if (deaf) stop(); // Deafen pauses it
  });
  $effect(() => () => (now.stop === stop && (now.stop = null), audio?.pause()));

  async function toggle() {
    if (deaf) return;
    if (playing) return audio.pause();
    why = '';
    if (!url) {
      wait = true;
      try {
        url = await load();
      } catch (e) {
        why = `${e?.message || e}. Try again`;
        return;
      } finally {
        wait = false;
      }
      await tick();
    }
    if (now.stop && now.stop !== stop) now.stop();
    now.stop = stop;
    try {
      await audio.play();
    } catch {
      why = "This browser couldn't play it";
    }
  }
  function seek(e) {
    const step = { ArrowLeft: -5, ArrowRight: 5 }[e.key];
    if (step !== undefined && audio && dur) audio.currentTime = Math.max(0, Math.min(dur, audio.currentTime + step));
    else if (e.key === 'Home' && audio) audio.currentTime = 0;
    else if (e.key === 'End' && audio && dur) audio.currentTime = dur;
    else return;
    e.preventDefault();
  }
  function click(e) {
    if (!audio || !dur) return;
    const r = e.currentTarget.getBoundingClientRect();
    audio.currentTime = dur * Math.max(0, Math.min(1, (e.clientX - r.left) / r.width));
  }
</script>

<div class="player">
  <button type="button" class="icon play" aria-label={playing ? `Pause ${label}` : `Play ${label}`} disabled={wait || deaf} title={deaf ? "You're deafened" : ''} onclick={toggle}>
    <Icon name={playing ? 'pause' : 'play'} />
  </button>
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_click_events_have_key_events -->
  <div
    class="wave"
    role="slider"
    tabindex="0"
    aria-label={`${label} position`}
    aria-valuemin="0"
    aria-valuemax={Math.round(dur)}
    aria-valuenow={Math.round(at)}
    aria-valuetext={`${fmt(at)} of ${fmt(dur)}`}
    onclick={click}
    onkeydown={seek}
  >
    {#if bars.length}
      {#each bars as p, i (i)}<i class:done={dur && i / bars.length < at / dur} style:height={`${Math.round(p * 100)}%`}></i>{/each}
    {:else}
      <b style:width={dur ? `${(at / dur) * 100}%` : '0'}></b>
    {/if}
  </div>
  <span class="time">{wait ? 'Loading…' : fmt(playing || at ? at : dur)}</span>
  {#if why}<span class="why" role="status">{why}</span>{/if}
  {#if url}
    <audio
      bind:this={audio}
      src={url}
      preload="metadata"
      onplay={() => (playing = true)}
      onpause={() => (playing = false)}
      onended={() => ((playing = false), (at = 0))}
      ontimeupdate={() => (at = audio.currentTime)}
      onloadedmetadata={() => Number.isFinite(audio.duration) && (dur = audio.duration)}
      onerror={() => (why = "This browser couldn't play it")}
    ></audio>
  {/if}
</div>

<style>
  .player { display: flex; align-items: center; gap: 8px; max-width: 360px; flex-wrap: wrap; }
  .play { background: var(--accent); color: var(--on-accent, #fff); display: grid; place-items: center; border-radius: 50%; width: 40px; height: 40px; padding: 0; }
  .play:disabled { opacity: 0.5; }
  .wave { flex: 1; min-width: 120px; height: 36px; display: flex; align-items: center; gap: 1px; cursor: pointer; position: relative; background: var(--bg-2, transparent); border-radius: 4px; }
  .wave i { flex: 1; min-width: 1px; background: var(--muted); border-radius: 1px; }
  .wave i.done { background: var(--accent); }
  .wave b { display: block; height: 4px; background: var(--accent); border-radius: 2px; }
  .time, .why { color: var(--muted); font-size: 12px; font-variant-numeric: tabular-nums; }
</style>
