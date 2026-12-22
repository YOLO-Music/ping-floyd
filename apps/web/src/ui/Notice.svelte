<script>
  // ADR-027: the one notice, over every view and sheet. News fades after 5 s; an error stays until it's closed.
  import { core, dismissNotice } from '../core.svelte.js';
  import Icon from '../Icon.svelte';
</script>

{#if core.notice}
  <div class="toast" class:bad={core.noticeBad} role={core.noticeBad ? 'alert' : 'status'}><span>{core.notice}</span>{#if core.noticeBad}<button type="button" class="icon" aria-label="Dismiss" onclick={dismissNotice}><Icon name="x" /></button>{/if}</div>
{/if}
