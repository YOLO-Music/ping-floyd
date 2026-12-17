<script>
  // Keeps the other saved rooms live while we are in one (see lite.svelte.js).
  import { session, saved } from './core.svelte.js';
  import { syncLite, endLite } from './lite.svelte.js';

  $effect(() => syncLite(session.address, saved.rooms, localStorage.name));
  $effect(() => endLite);
</script>
