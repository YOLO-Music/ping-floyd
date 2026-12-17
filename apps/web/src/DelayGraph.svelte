<script>
  // A friend's delay over the last 2 minutes: a line, and the value under the pointer (or finger), else low, average and
  // high; past 50 ms on average, the jam tip.
  import { delays, average, LOG_MS } from './delays.svelte.js';

  let { id } = $props();
  const W = 296,
    H = 72;
  const log = $derived(delays.log[id] ?? []);
  const all = $derived(log.map((s) => s.ms));
  const top = $derived(Math.max(50, ...all) * 1.2); // room above the highest point; a 50 ms floor keeps small wobbles small
  const now = $derived(log.at(-1)?.t ?? 0);
  const x = (t) => W - ((now - t) / LOG_MS) * W;
  const y = (ms) => H - 2 - (ms / top) * (H - 4);
  const points = $derived(log.map((s) => `${x(s.t).toFixed(1)},${y(s.ms).toFixed(1)}`).join(' '));
  const summary = $derived(`Last 2 min: low ${Math.min(...all)}, avg ${Math.round(average(log))}, high ${Math.max(...all)} ms`);
  let at = $state(null); // the pointer's x in graph units
  const pick = $derived(at === null ? null : log.reduce((a, b) => (Math.abs(x(b.t) - at) < Math.abs(x(a.t) - at) ? b : a)));
  function move(e) {
    const r = e.currentTarget.getBoundingClientRect();
    at = ((e.clientX - r.left) / r.width) * W;
  }
</script>

{#if log.length >= 2}
  <div class="delay-graph">
    <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label={summary} onpointermove={move} onpointerdown={move} onpointerleave={() => (at = null)}>
      <polyline {points} fill="none" stroke="var(--accent)" stroke-width="2" stroke-linejoin="round" />
      {#if pick}<line x1={x(pick.t)} x2={x(pick.t)} y1="0" y2={H} stroke="var(--muted)" /><circle cx={x(pick.t)} cy={y(pick.ms)} r="4" fill="var(--accent)" />{/if}
    </svg>
    <p class="hint">{pick ? `${pick.ms} ms, ${Math.round((now - pick.t) / 1000)} s ago` : summary}</p>
    {#if average(log) > 50}
      <p class="hint jam-tip">Jamming? About 40 ms is the floor, even on one network; the rest is the internet path. To cut it: wired instead of Wi-Fi on both ends, pause other uploads (cloud sync, streams), and play with friends in your region.</p>
    {/if}
  </div>
{/if}
