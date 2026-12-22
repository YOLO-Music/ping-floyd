<script>
  // Saved for later (pf-core's Saved list): the messages you bookmarked, each with an optional reminder.
  import { later, session, removeSaved, remindSaved } from './core.svelte.js';
  import { ui } from './page.svelte.js';
  import { refreshLater } from './core.svelte.js';
  import Sheet from './ui/Sheet.svelte';
  import Icon from './Icon.svelte';

  let { onclose } = $props();
  $effect(() => refreshLater()); // an account sync may have changed it
  const REMIND = [
    ['none', 'No reminder'],
    ['inAnHour', 'In 1 hour'],
    ['inThreeHours', 'In 3 hours'],
    ['tomorrow', 'Tomorrow morning']
  ];
  const when = (s) => (s.done ? 'Reminder sent' : s.remindAt ? `Reminder ${new Date(s.remindAt).toLocaleString([], { dateStyle: 'short', timeStyle: 'short' })}` : '');
  function jump(s) {
    onclose();
    ui.view = { kind: 'channel', name: s.channel };
    ui.tab = 'chat';
  }
</script>

<Sheet label="Saved messages" {onclose}>
  <h2 class="sheet-title">Saved for later</h2>
  <ul class="saved">
    {#each later.list as s (`${s.room}/${s.channel}/${s.id}`)}
      {@const here = s.room === session.url}
      <li>
        <button class="hit" disabled={!here} title={here ? 'Open the channel' : 'Saved in another room'} onclick={() => jump(s)}>
          <b>{s.name} · #{s.channel}</b> {s.snippet}
        </button>
        <div class="chips-row" role="group" aria-label={`Remind me about the message from ${s.name}`}>
          {#each REMIND as [v, label] (v)}
            <button class="chip" aria-pressed={v === 'none' && !s.remindAt} onclick={() => remindSaved(s, v)}>{label}</button>
          {/each}
          <button class="chip icon" aria-label="Remove from Saved" onclick={() => removeSaved(s)}><Icon name="x" /></button>
        </div>
        {#if when(s)}<p class="hint">{when(s)}</p>{/if}
      </li>
    {:else}
      <li class="empty">Nothing saved yet. Save a message from its ⋯ menu.</li>
    {/each}
  </ul>
</Sheet>
