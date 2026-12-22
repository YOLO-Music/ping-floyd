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
    <div class="rows">
      <button onclick={oncancel}>Cancel</button>
      <button class:danger class:primary={!danger} onclick={onaction}>{action}</button>
    </div>
  </div>
</Sheet>
