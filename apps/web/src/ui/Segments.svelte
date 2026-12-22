<script>
  // ADR-027: the one segmented control. `options` is [key, words] pairs; `value` the key pressed (none for a pair of actions).
  let { label, options, value = undefined, pick, disabled = false, class: extra = '' } = $props();
</script>

<div class={['segment', extra]} role="group" aria-label={label}>
  {#each options as [k, words] (k)}
    <button type="button" aria-pressed={value === undefined ? undefined : value === k} {disabled} onclick={() => pick(k)}>{words}</button>
  {/each}
</div>
