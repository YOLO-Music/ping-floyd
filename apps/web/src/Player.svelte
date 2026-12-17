<script module>
  const now = { stop: null }; // the page's one playing player
</script>

<script>
  // An audio player for a riff or an audio file in chat (today's audioPlayer): play/pause, a waveform from `peaks` (a plain
  // bar without them) and a seek slider. `src` is a URL the element streams (HTTP range requests); `load` (async, gives a URL)
  // fetches it on the first Play. Sound starts only from a tap, one player at a time, and never while deafened. Safari plays
  // only what starts inside the tap, so Play calls `play()` at once: on the audio, or, while `load` still waits, on a silent
  // loop the element is given first (it is then allowed to play the real audio when that arrives).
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

  // 0.1 s of silence as a blob: URL (the page's CSP allows media from blob: only)
  let quiet = '';
  const silence = () => {
    if (!quiet) {
      const w = new Uint8Array(44 + 800).fill(128);
      const v = new DataView(w.buffer);
      [...'RIFF'].forEach((c, i) => (w[i] = c.charCodeAt(0)));
      v.setUint32(4, 36 + 800, true);
      [...'WAVEfmt '].forEach((c, i) => (w[8 + i] = c.charCodeAt(0)));
      [[16, 16, 4], [20, 1, 2], [22, 1, 2], [24, 8000, 4], [28, 8000, 4], [32, 1, 2], [34, 8, 2]].forEach(([at, n, size]) => (size === 4 ? v.setUint32(at, n, true) : v.setUint16(at, n, true)));
      [...'data'].forEach((c, i) => (w[36 + i] = c.charCodeAt(0)));
      v.setUint32(40, 800, true);
      quiet = URL.createObjectURL(new Blob([w], { type: 'audio/wav' }));
    }
    return quiet;
  };

  const stop = () => audio?.pause();
  $effect(() => {
    if (deaf) stop(); // Deafen pauses it
  });
  $effect(() => () => (now.stop === stop && (now.stop = null), audio?.pause()));

  function toggle() {
    if (deaf) return;
    if (playing) return audio.pause();
    why = '';
    if (now.stop && now.stop !== stop) now.stop();
    now.stop = stop;
    const go = () => audio.play().catch(() => (why = "This browser couldn't play it"));
    if (url) return go();
    audio.play().catch(() => {}); // inside the tap: the silent loop (src below) unlocks this element
    wait = true;
    load()
      .then(async (u) => {
        url = u;
        await tick();
        await go();
      })
      .catch((e) => {
        audio.pause();
        why = `${e?.message || e}. Try again`;
      })
      .finally(() => (wait = false));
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
  <audio
    bind:this={audio}
    src={url || silence()}
    loop={!url}
    preload={url ? 'metadata' : 'none'}
    onplay={() => (playing = true)}
    onpause={() => (playing = false)}
    onended={() => ((playing = false), (at = 0))}
    ontimeupdate={() => url && (at = audio.currentTime)}
    onloadedmetadata={() => url && Number.isFinite(audio.duration) && (dur = audio.duration)}
    onerror={() => url && (why = "This browser couldn't play it")}
  ></audio>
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
