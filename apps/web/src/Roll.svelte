<script>
  // A MIDI region's notes, to look at (#676): keys down the side, the song's bars along the top, velocity as shade, the
  // playhead. Scroll, pinch (or Ctrl + wheel) to zoom; editing is the desktop app's.
  import { flushSync, untrack } from 'svelte';
  import { player } from './jam-play.svelte.js';
  import { ui } from './page.svelte.js';
  import Icon from './Icon.svelte';

  let { clip, beats, beat, color, onclose } = $props(); // beat: seconds
  const RATE = 48000;
  const PPQ = 480;
  const ROW = 12; // px a key
  const KEYS = 40; // the keyboard's width

  let ppb = $state(48); // px a beat: the zoom
  let view = $state();
  const from = $derived(clip.start / RATE / beat); // the region's start, in the song's beats
  const length = $derived(clip.length / RATE / beat);
  const notes = $derived(Array.from({ length: Math.floor(clip.notes.length / 4) }, (_, i) => clip.notes.slice(i * 4, i * 4 + 4)));
  // the song's bar lines inside the region: [number, px from the region's start]
  const bars = $derived.by(() => {
    const out = [];
    for (let b = Math.ceil(from / beats - 1e-6); b * beats < from + length; b++) out.push([b + 1, (b * beats - from) * ppb]);
    return out;
  });
  const at = $derived((player.pos / beat - from) * ppb);

  // opens on the middle of its notes
  $effect(() => {
    clip.id;
    untrack(() => {
      const keys = notes.map((n) => n[2]);
      const mid = keys.length ? (Math.max(...keys) + Math.min(...keys)) / 2 : 60;
      view.scrollTop = (127.5 - mid) * ROW - view.clientHeight / 2;
      view.scrollLeft = 0;
    });
  });
  // the playing playhead stays in sight
  $effect(() => {
    const x = at;
    untrack(() => {
      if (player.playing && x >= 0 && x <= length * ppb && (x < view.scrollLeft || x > view.scrollLeft + view.clientWidth - KEYS)) view.scrollLeft = x - 20;
    });
  });

  const zoom = (to) => {
    const next = Math.max(12, Math.min(480, to));
    const left = (view.scrollLeft * next) / ppb;
    flushSync(() => (ppb = next)); // wider first, or the scroll stops at the old end
    view.scrollLeft = left;
  };
  let pinch = null;
  const apart = (t) => Math.hypot(t[0].clientX - t[1].clientX, t[0].clientY - t[1].clientY);
  const touchstart = (e) => (pinch = e.touches.length === 2 ? { d: apart(e.touches), ppb } : null);
  const touchmove = (e) => pinch && e.touches.length === 2 && zoom((pinch.ppb * apart(e.touches)) / pinch.d);
  const wheel = (e) => e.ctrlKey && (e.preventDefault(), zoom(ppb * Math.exp(-e.deltaY / 100)));

  // Escape closes it, unless a sheet, the drawer or a text field has the key (seen first, before the drawer shuts itself)
  const esc = (e) => e.key === 'Escape' && !ui.drawer && !e.target.closest?.('input, textarea, [contenteditable]') && !document.querySelector('dialog:modal') && (e.preventDefault(), onclose());
</script>

<svelte:window onkeydowncapture={esc} />

<section class="roll" aria-label="Piano roll" style:--tc={color}>
  <header>
    <b>Notes{clip.by ? ` · ${clip.by}` : ''}</b>
    <span class="hint">Edit in the desktop app.</span>
    <button class="icon" aria-label="Close the piano roll" onclick={onclose}><Icon name="x" /></button>
  </header>
  <!-- svelte-ignore a11y_no_static_element_interactions (pinch zoom; scrolling is the browser's) -->
  <div class="view" bind:this={view} ontouchstart={touchstart} ontouchmove={touchmove} onwheel={wheel}>
    <div class="all" style:width="{KEYS + length * ppb}px">
      <div class="ruler">
        <div class="corner"></div>
        {#each bars as [n, x] (n)}<span style:left="{KEYS + x}px">{n}</span>{/each}
      </div>
      <div class="rows" style:height="{128 * ROW}px">
        <div class="keys" aria-hidden="true">
          {#each { length: 128 } as _, i (i)}
            {@const key = 127 - i}
            <div class:black={[1, 3, 6, 8, 10].includes(key % 12)}>{key % 12 === 0 ? `C${key / 12 - 1}` : ''}</div>
          {/each}
        </div>
        <div class="notes" style:background-size="100% {12 * ROW}px, {ppb}px 100%, {beats * ppb}px 100%" style:background-position="0 {8 * ROW}px, {-(from % 1) * ppb}px 0, {-(from % beats) * ppb}px 0">
          {#each notes as [t, len, key, vel], i (i)}
            <i style:left="{(t / PPQ) * ppb}px" style:width="{Math.max(2, (len / PPQ) * ppb - 1)}px" style:top="{(127 - key) * ROW + 1}px" style:opacity={0.35 + (0.65 * vel) / 127}></i>
          {/each}
          {#if at >= 0 && at <= length * ppb}<div class="at" style:left="{at}px"></div>{/if}
        </div>
      </div>
    </div>
  </div>
</section>

<style>
  .roll { flex: none; display: flex; flex-direction: column; height: min(320px, 45vh); border-block: 1px solid var(--bg-3); background: var(--bg); }
  header { display: flex; align-items: center; gap: 8px; padding-left: 8px; }
  header .hint { flex: 1; margin: 0; font-size: 12px; }
  .view { flex: 1; min-height: 0; overflow: auto; overscroll-behavior: contain; touch-action: pan-x pan-y; }
  .all { min-width: 100%; }
  .ruler { position: sticky; top: 0; z-index: 2; height: 20px; background: var(--bg-2); font-size: 12px; color: var(--muted); }
  .ruler span { position: absolute; top: 2px; padding-left: 3px; border-left: 1px solid var(--muted); }
  .corner { position: sticky; left: 0; z-index: 1; width: 40px; height: 100%; background: var(--bg-2); }
  .rows { display: flex; }
  .keys { position: sticky; left: 0; z-index: 1; width: 40px; flex: none; background: #e8e8ea; color: #222; font-size: 10px; }
  .keys div { height: 12px; line-height: 12px; padding-left: 2px; box-sizing: border-box; border-bottom: 1px solid #b8b8bd; }
  .keys .black { background: #2b2d31; }
  /* a line under each B, then each beat and each bar */
  .notes { position: relative; flex: 1; background-image: linear-gradient(var(--line) 1px, transparent 1px), linear-gradient(90deg, var(--bg-3) 1px, transparent 1px), linear-gradient(90deg, var(--line) 2px, transparent 2px); }
  .notes i { position: absolute; height: 10px; border-radius: 2px; background: var(--tc); }
  .at { position: absolute; top: 0; bottom: 0; width: 2px; margin-left: -1px; background: var(--fg); }
</style>
