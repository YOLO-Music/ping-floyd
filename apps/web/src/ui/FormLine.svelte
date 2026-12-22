<script>
  // ADR-027: a form's one line, above its button: what went wrong in red, or what's happening. It stays in the page
  // while empty, so a screen reader hears the first message.
  let { text = '', bad = true, class: extra = '' } = $props();
</script>

<p class={['form-line', extra, { bad }]} role="status">{text}</p>

<style>
  .form-line { margin: 0; min-height: 1.4em; color: var(--muted); }
  .form-line.bad { color: color-mix(in srgb, var(--red) 75%, var(--fg)); }
  .form-line:empty { min-height: 0; margin-top: -12px; }
</style>
