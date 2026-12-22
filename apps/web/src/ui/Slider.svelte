<script>
  // ADR-027: the one slider: a double-click puts it back to `def` (ui/reset.js).
  import { reset } from './reset.js';
  let { def, ...rest } = $props();
</script>

<input type="range" {...rest} {@attach reset(def)} />
