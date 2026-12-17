<script module>
  // Sheets share one history entry: one that replaces another (⋯ → Pinned messages) must not take Back's entry away
  // from the new one.
  let open = 0;
</script>

<script>
  // Every menu: a bottom sheet with 44 px rows on a phone, a small card on a computer. A modal <dialog>, so what's
  // behind it is inert and Tab stays inside. Escape, Back, a tap outside or a swipe down closes it; the finger that
  // opened it (a long press) picks nothing as it lifts; the focus goes back where it was.
  import { onMount } from 'svelte';

  let { label, onclose, children } = $props();
  let dialog = $state();
  let body = $state();
  let armed = false; // a press went down on the sheet itself: only then does a click inside count
  let outside = false; // a press went down outside it (on the backdrop, which is the dialog element itself)
  let startY = null;

  onMount(() => {
    const back = document.activeElement;
    let popped = false;
    if (open++ === 0 && !history.state?.sheet) history.pushState({ sheet: true }, '');
    const onPop = () => {
      popped = true;
      onclose();
    };
    addEventListener('popstate', onPop);
    dialog.showModal();
    return () => {
      removeEventListener('popstate', onPop);
      open--;
      // later: a sheet that replaces this one mounts first and keeps the entry
      queueMicrotask(() => !open && !popped && history.state?.sheet && history.back());
      // only if nothing took it meanwhile (Reply focuses the message box)
      const now = document.activeElement;
      if (back?.isConnected && (!now || now === document.body || dialog?.contains(now))) back.focus({ preventScroll: true });
    };
  });

  function oncancel(e) {
    e.preventDefault(); // Escape: we close it ourselves, so the page's state says so
    onclose();
  }
  function onpointerdown(e) {
    if (e.target === dialog) outside = true;
    else armed = true;
  }
  function onclickcapture(e) {
    if (e.target === dialog) {
      if (outside) onclose();
      return;
    }
    if (armed || e.detail === 0) return; // a key press (Enter, Space) on a focused row counts
    e.preventDefault();
    e.stopPropagation();
  }
</script>

<dialog
  class="sheet"
  aria-label={label}
  bind:this={dialog}
  {oncancel}
  {onpointerdown}
  {onclickcapture}
  ontouchstart={(e) => (startY = body.scrollTop > 0 ? null : e.touches[0].clientY)}
  ontouchmove={(e) => startY !== null && e.touches[0].clientY - startY > 60 && ((startY = null), onclose())}
>
  <div class="sheet-body" bind:this={body}>
    <div class="grip" aria-hidden="true"></div>
    {@render children()}
  </div>
</dialog>
