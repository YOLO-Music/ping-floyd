<script>
  // ADR-027: the one question before something that can't be undone or remade. Cancel, then the action; a tap outside
  // leaves it open. Escape and Back are Cancel.
  import Sheet from './Sheet.svelte';
  let { title = '', text = '', action, danger = true, onaction, oncancel } = $props();
</script>

<Sheet label={title || action} firm onclose={oncancel}>
  <div class="question" role="alertdialog" aria-label={title || text}>
    {#if title}<h2 class="sheet-title">{title}</h2>{/if}
    {#if text}<p class="confirm">{text}</p>{/if}
    <div class="choices">
      <button onclick={oncancel}>Cancel</button>
      <button class:destroys={danger} class:primary={!danger} onclick={onaction}>{action}</button>
    </div>
  </div>
</Sheet>

<style>
  /* desktop's question box: the text, then two buttons at the bottom right; on a phone they share the sheet's width */
  .question { padding: 12px; display: grid; gap: 16px; }
  .question :is(.sheet-title, .confirm) { margin: 0; padding: 0; }
  .sheet-title + .confirm { margin-top: -8px; }
  .choices { display: flex; justify-content: flex-end; gap: 8px; }
  .choices button { min-width: 88px; min-height: 36px; padding-inline: 16px; }
  .destroys { background: var(--red); color: #fff; font-weight: 600; }
  @media (pointer: coarse), (max-width: 700px) {
    .choices button { flex: 1; min-height: var(--tap); }
  }
</style>
