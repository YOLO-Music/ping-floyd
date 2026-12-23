<script module>
  // Sheets share one history entry: one that replaces another (⋯ → Pinned messages) must not take Back's entry away
  // from the new one. Back takes only the one on top (a question over Settings leaves Settings open).
  const stack = [];
</script>

<script>
  // Every menu: a bottom sheet with 44 px rows on a phone, a small card on a computer. A modal <dialog>, so what's
  // behind it is inert and Tab stays inside. Escape, Back, a tap outside or a swipe down closes it; the finger that
  // opened it (a long press) picks nothing as it lifts; the focus goes back where it was.
  import { onMount } from 'svelte';
  import Notice from './Notice.svelte';
  import Icon from '../Icon.svelte';

  // at: a computer opens it beside this rect; keep: only its own buttons close it; firm: a tap outside or a swipe doesn't
  let { label, onclose, children, at = null, keep = false, firm = false, kind = '', title = '', sub = '' } = $props();
  let dialog = $state();
  let body = $state();
  let armed = false; // a press went down on the sheet itself: only then does a click inside count
  let outside = false; // a press went down outside it (on the backdrop, which is the dialog element itself)
  let startY = null;
  let leaving = $state(false);
  // today's dialogs sink out: style.css plays .leaving, then it closes (reduced motion: at once)
  function sink() {
    if (leaving) return;
    if (matchMedia('(prefers-reduced-motion: reduce)').matches) return onclose();
    leaving = true;
    // shortcut: a modal dialog holds the page for these 140 ms (--t-out); one still here after onclose said no, so it comes back
    setTimeout(() => ((leaving = false), onclose()), 140);
  }

  onMount(() => {
    const back = document.activeElement;
    let popped = false;
    const me = {};
    if (stack.push(me) === 1 && !history.state?.sheet) history.pushState({ sheet: true }, '');
    const onPop = () => {
      if (stack.at(-1) !== me) return;
      if (keep) return history.pushState({ sheet: true }, ''); // Back again must not leave the page
      popped = true;
      sink();
      if (stack.length > 1) history.pushState({ sheet: true }, ''); // the ones under it still want Back
    };
    addEventListener('popstate', onPop);
    dialog.showModal();
    // below it, else above, else over its middle; kept on screen (a phone keeps its bottom sheet)
    if (at && !matchMedia('(max-width: 700px), (pointer: coarse) and (max-height: 500px)').matches) {
      const w = dialog.offsetWidth,
        h = dialog.offsetHeight,
        fit = (v, room) => Math.min(Math.max(8, v), room - 8);
      const top = at.bottom + 8 + h <= innerHeight - 8 ? at.bottom + 8 : at.top - 8 - h >= 8 ? at.top - 8 - h : at.top + at.height / 2 - h / 2;
      Object.assign(dialog.style, { margin: '0', left: `${fit(at.left + at.width / 2 - w / 2, innerWidth - w)}px`, top: `${fit(top, innerHeight - h)}px` });
    }
    return () => {
      removeEventListener('popstate', onPop);
      stack.splice(stack.indexOf(me), 1);
      // later: a sheet that replaces this one mounts first and keeps the entry
      // the entry's mark comes off first: two sheets gone at once must not go back twice (off the page)
      queueMicrotask(() => !stack.length && !popped && history.state?.sheet && (history.replaceState(null, ''), history.back()));
      // only if nothing took it meanwhile (Reply focuses the message box)
      const now = document.activeElement;
      if (back?.isConnected && (!now || now === document.body || dialog?.contains(now))) back.focus({ preventScroll: true });
    };
  });

  function oncancel(e) {
    e.preventDefault(); // Escape: we close it ourselves, so the page's state says so
    if (keep) onclose(); // it stays: nothing to sink
    else sink();
  }
  function onpointerdown(e) {
    if (e.target === dialog) outside = true;
    else armed = true;
  }
  function onclickcapture(e) {
    if (e.target === dialog) {
      if (outside && !firm) sink();
      return;
    }
    if (armed || e.detail === 0) return; // a key press (Enter, Space) on a focused row counts
    e.preventDefault();
    e.stopPropagation();
  }
</script>

<dialog
  class={['sheet', kind, leaving && 'leaving']}
  aria-label={label}
  bind:this={dialog}
  {oncancel}
  onclose={() => keep && dialog?.isConnected && dialog.showModal()}
  {onpointerdown}
  {onclickcapture}
  ontouchstart={(e) => (startY = body.scrollTop > 0 ? null : e.touches[0].clientY)}
  ontouchmove={(e) => startY !== null && !firm && e.touches[0].clientY - startY > 60 && ((startY = null), sink())}
>
  <div class="sheet-body" bind:this={body}>
    <div class="grip" aria-hidden="true"></div>
    {#if title}
      <!-- today's dialog head: the title, what it's for, × -->
      <header class="sheet-head">
        <div><h2 class="sheet-title">{title}</h2>{#if sub}<p class="hint">{sub}</p>{/if}</div>
        <button type="button" class="icon" title="Close" aria-label="Close" onclick={sink}><Icon name="x" /></button>
      </header>
    {/if}
    {@render children()}
  </div>
  <div class="toasts"><Notice /></div><!-- the shell's is behind a modal dialog -->
</dialog>
