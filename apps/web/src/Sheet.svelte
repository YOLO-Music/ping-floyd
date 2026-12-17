<script>
  // Every menu: a bottom sheet with 44 px rows on a phone, a small card on a computer. Escape, Back, a tap outside or a
  // swipe down closes it; the finger that opened it (a long press) picks nothing as it lifts; the focus goes back.
  import { onMount } from 'svelte';

  let { label, onclose, children } = $props();
  let sheet = $state();
  let armed = false; // a press went down on the sheet itself: only then does a click inside count
  let startY = null;
  let outside = false;

  onMount(() => {
    const back = document.activeElement;
    let popped = false;
    history.pushState({ sheet: true }, '');
    const onPop = () => {
      popped = true;
      onclose();
    };
    addEventListener('popstate', onPop);
    sheet.querySelector('button, [href], input, [tabindex]')?.focus({ preventScroll: true });
    return () => {
      removeEventListener('popstate', onPop);
      if (!popped && history.state?.sheet) history.back();
      if (back?.isConnected) back.focus({ preventScroll: true });
    };
  });

  function onkeydown(e) {
    if (e.key === 'Escape') {
      e.stopPropagation();
      onclose();
    }
  }
  function onclickcapture(e) {
    if (armed || e.detail === 0) return; // a key press (Enter, Space) on a focused row counts
    e.preventDefault();
    e.stopPropagation();
  }
</script>

<!-- only a press that starts outside closes it: the lifting finger of the long press that opened it lands here too -->
<div class="scrim" onpointerdown={() => (outside = true)} onclick={() => outside && onclose()} role="presentation"></div>
<div
  class="sheet"
  role="dialog"
  aria-modal="true"
  aria-label={label}
  tabindex="-1"
  bind:this={sheet}
  {onkeydown}
  {onclickcapture}
  onpointerdown={() => (armed = true)}
  ontouchstart={(e) => (startY = e.touches[0].clientY)}
  ontouchmove={(e) => startY !== null && e.touches[0].clientY - startY > 60 && ((startY = null), onclose())}
>
  <div class="grip" aria-hidden="true"></div>
  {@render children()}
</div>
