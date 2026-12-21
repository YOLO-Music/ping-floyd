<script>
  // The red LIVE tag by whoever is sharing their screen; a tap opens the call to watch.
  import { core, me, share } from './core.svelte.js';
  import { ui } from './page.svelte.js';

  let { member } = $props();
  const live = $derived(member.isMe ? share.on && !!me()?.voice : core.room.call.shares.includes(member.id));
  function open(e) {
    e.stopPropagation();
    ui.tab = 'voice';
    ui.call = true;
    ui.drawer = false;
  }
</script>

{#if live}<button class="live-tag" aria-label={`${member.name} is sharing their screen: open the call`} onclick={open}>LIVE</button>{/if}
