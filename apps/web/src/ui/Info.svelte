<script>
  import Icon from '../Icon.svelte';
  // today's ⓘ (ui.js uiInfo): the longer help in a small popover under its button
  let { about, text } = $props();
  const id = $props.id();
  let button = $state();
  function place(e) {
    if (e.newState !== 'open') return;
    const r = button.getBoundingClientRect();
    e.target.style.left = `${Math.min(Math.max(8, r.left - 8), innerWidth - 268)}px`;
    e.target.style.top = `${r.bottom + 4}px`;
  }
</script>

<button type="button" class="info" popovertarget={id} aria-label={`About ${about}`} aria-describedby={id} bind:this={button}><Icon name="info" /></button>
<div {id} popover="auto" role="note" ontoggle={place}>{text}</div>

<style>
  .info { display: inline-grid; place-items: center; width: 24px; height: 24px; min-height: 0; padding: 0; border-radius: 50%; background: none; color: var(--muted); }
  .info :global(svg) { width: 16px; height: 16px; }
  [popover] { position: fixed; inset: auto; margin: 0; width: 260px; padding: var(--s-3); border: 1px solid var(--line-2); border-radius: var(--r-md); background: var(--float); color: var(--text); font-size: var(--fs-sm); box-shadow: var(--elev-3); }
  @media (pointer: coarse) { .info { width: var(--tap); height: var(--tap); margin: -10px 0; } }
</style>
