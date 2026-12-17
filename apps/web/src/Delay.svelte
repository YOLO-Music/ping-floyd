<script>
  // A friend's delay in ms with 1 to 3 signal bars (green, amber, red); nothing until their call is up.
  import { delays, bars, tip } from './delays.svelte.js';

  let { id } = $props();
  const d = $derived(delays.now[id]);
  const n = $derived(d ? bars(d.ms) : 0);
</script>

{#if d}
  <span class="delay" class:ok={n === 3} class:so={n === 2} class:bad={n === 1} title={tip(d)} aria-label={`${d.ms} milliseconds, ${['bad', 'so-so', 'good'][n - 1]} connection`}>
    <i class="bars" aria-hidden="true"><b></b><b></b><b></b></i>{d.ms} ms
  </span>
{/if}
