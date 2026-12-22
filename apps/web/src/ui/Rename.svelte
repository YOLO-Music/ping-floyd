<script>
  // ADR-027: rename in place, a field where the name was. Enter or tapping away saves, Escape cancels, an empty or
  // unchanged name keeps the old one. `done` closes the field; `save` gets only a real new name.
  let { value, label, max, save, done } = $props();
  let closed = false; // the field's blur as it leaves the page is not a second save
  function end(input, keep) {
    if (closed) return;
    closed = true;
    const to = input.value.trim();
    done();
    if (keep && to && to !== value) save(to);
  }
  function onkeydown(e) {
    if (e.isComposing || (e.key !== 'Enter' && e.key !== 'Escape')) return;
    e.preventDefault();
    e.stopPropagation(); // the sheet or song under it keeps its Escape
    end(e.currentTarget, e.key === 'Enter');
  }
</script>

<input class="rename" aria-label={label} {value} maxlength={max} autocomplete="off" enterkeyhint="done" {@attach (i) => { i.focus(); i.select(); }} onblur={(e) => end(e.currentTarget, true)} {onkeydown} />

<style>
  .rename { flex: 1; min-width: 0; width: 100%; min-height: var(--tap); font-size: 16px; }
</style>
