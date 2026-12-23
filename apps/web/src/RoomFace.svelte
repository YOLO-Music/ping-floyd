<script>
  // A room's face (#622), today's rail icon (renderer/rooms.ts railLabel): its picture, else up to two words' first
  // letters and the last digits ("band2" is "B2"), on the colour of its name.
  import { core, looks, titleOf } from './core.svelte.js';
  import { colorOf } from './pkg/pf_wasm.js';
  import { onColor } from './appearance.js';
  import { railLabel } from './room-label.js';

  let { address } = $props();
  const tint = $derived(core.ready ? colorOf(address) : null); // no wasm to ask until ready
</script>

{#if looks[address]?.pic}<img class="room-face" src={looks[address].pic} alt="" />{:else}<span class="room-face letters" style:background={tint} style:color={tint && onColor(tint)}>{looks[address]?.name ? titleOf(address).slice(0, 2).toUpperCase() : railLabel(address)}</span>{/if}

<style>
  .room-face { display: grid; place-items: center; width: 100%; height: 100%; border-radius: inherit; object-fit: cover; font-weight: 700; }
</style>
