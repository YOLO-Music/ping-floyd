<script>
  // A room's face (#622): its picture, else the first letters of what it's called.
  import { looks, titleOf } from './core.svelte.js';

  let { address } = $props();
</script>

{#if looks[address]?.pic}<img class="room-face" src={looks[address].pic} alt="" />{:else}{titleOf(address).slice(0, 2).toUpperCase()}{/if}

<style>
  .room-face { display: block; width: 100%; height: 100%; border-radius: inherit; object-fit: cover; }
</style>
