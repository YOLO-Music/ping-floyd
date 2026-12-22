<script>
  // Keeps the other saved rooms live while we are in one (see lite.svelte.js).
  import { core, session, saved } from './core.svelte.js';
  import { syncLite, endLite } from './lite.svelte.js';

  $effect(() => syncLite(session.address, saved.rooms, localStorage.name));
  // someone else signed in or out: they join again, as whoever it is. (derived: the account's view model is new on every
  // change of it, its direct message sync included, and these rooms would end with it)
  const user = $derived(core.account.signedIn?.user);
  $effect(() => {
    user;
    return () => endLite();
  });
</script>
