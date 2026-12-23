<script>
  let { names = [] } = $props();
</script>

<p class="typing" aria-live="polite">
  {#if names.length}<strong>{names.join(', ')}</strong> {names.length > 1 ? 'are' : 'is'} typing…{/if}
</p>
