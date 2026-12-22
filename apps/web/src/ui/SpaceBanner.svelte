<script>
  // The admins' "running out of space" banner (#644), in the jam room and Room settings. Dismissed is kept per room in
  // this browser, for good; one Dismiss hides every copy.
  import { core, send, session, driveSignIn } from '../core.svelte.js';
  import { dismissed } from './space.svelte.js';

  const key = $derived(`space-dismissed:${session.url}`);
  const show = $derived(core.jam.admin && core.room.drive.space.low && !dismissed.has(key));
</script>

{#if show}
  <div class="space-banner" role="status">
    <p>This room is running out of space. Link your Google Drive for up to 10 GB more.</p>
    {#if driveSignIn.url}
      <a class="primary btn" href={driveSignIn.url} target="_blank" rel="noopener noreferrer">Continue to Google</a>
    {:else}
      <button class="primary" onclick={() => send('drive', { do: 'link' })}>Link Google Drive</button>
    {/if}
    <button onclick={() => dismissed.add(key)}>Dismiss</button>
  </div>
{/if}

<style>
  .space-banner { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; margin: 8px; padding: 8px 12px; background: var(--bg-3); border-left: 4px solid #f0b232; }
  p { flex: 1 1 200px; margin: 0; }
</style>
