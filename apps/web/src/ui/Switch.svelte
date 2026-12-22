<script>
  // ADR-027: the one switch: the whole row is the button, its words first and the knob at the end.
  let { on, children, ...rest } = $props();
</script>

<button type="button" class="switch-row" role="switch" aria-checked={on} {...rest}>{@render children()}<i class="knob" aria-hidden="true"></i></button>
