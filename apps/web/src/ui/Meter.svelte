<script>
  // How much of something is used: the words say the numbers, the bar shows them (amber past 80%).
  let { use } = $props(); // pf-core's Usage: { full: 0 to 1, text }
</script>

<div class="usage">
  <span>{use.text}</span>
  <meter min="0" max="1" high="0.8" optimum="0" value={use.full} aria-label={use.text}></meter>
</div>

<style>
  .usage { display: grid; gap: 4px; margin: 8px; }
  meter { width: 100%; height: 10px; }
</style>
