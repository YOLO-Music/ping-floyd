<script>
  // ADR-027: the one notice, over every view and sheet. News fades after 5 s; an error stays until it's closed.
  import { core, dismissNotice } from '../core.svelte.js';
  import Icon from '../Icon.svelte';

  // an error stays, so the page makes room for it: it covers no button, under it or in the header (#1464)
  const room = (el) => {
    if (el.closest('dialog')) return; // a sheet's copy lies over its backdrop
    const sized = new ResizeObserver(() => document.body.style.setProperty('--notice', `${el.offsetHeight}px`));
    sized.observe(el);
    document.body.classList.add('noticed');
    return () => (sized.disconnect(), document.body.classList.remove('noticed'));
  };
</script>

{#if core.notice}
  <div class="toast" class:bad={core.noticeBad} {@attach core.noticeBad && room} role={core.noticeBad ? 'alert' : 'status'}><span>{core.notice}</span>{#if core.noticeBad}<button type="button" class="icon" aria-label="Dismiss" onclick={dismissNotice}><Icon name="x" /></button>{/if}</div>
{/if}
