<script>
  let { names = [] } = $props();
</script>

<p class="typing" aria-live="polite">
  {#if names.length}{names.join(', ')} {names.length > 1 ? 'are' : 'is'} typing…{/if}
</p>
