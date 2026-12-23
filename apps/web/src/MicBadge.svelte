<script>
  // A friend's own Mute or Deafen (today's .mic-badge).
  import Icon from './Icon.svelte';

  let { member } = $props();
</script>

{#if member.deafened || member.muted}<span class="mic-badge" role="img" aria-label={member.deafened ? 'Deafened' : 'Muted'} title={member.deafened ? 'Deafened' : 'Muted'}><Icon name={member.deafened ? 'headphone-off' : 'mic-off'} /></span>{/if}

<style>
  .mic-badge { display: inline-flex; flex: none; color: var(--danger-text); }
  .mic-badge :global(svg) { width: 14px; height: 14px; }
</style>
