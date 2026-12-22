<script>
  // After an update the web app says so quietly, by your room's name: "Updated · What's new" until you open or dismiss it.
  // The notes are the desktop's whats-new.json, shipped beside the page; text only.
  import { launchNote, notesSince, version } from './whats-new.js';
  import { ui } from './page.svelte.js';
  import { core, put } from './core.svelte.js';
  import Sheet from './ui/Sheet.svelte';
  import Icon from './Icon.svelte';

  const build = document.querySelector('meta[name="build"]')?.content;
  const what = launchNote(build, localStorage.lastBuild);
  const from = localStorage.lastVersion;
  if (what === 'store') (put('lastBuild', build), put('lastVersion', version()));
  let pill = $state(what === 'pill');
  let notes = $state(null);
  const seen = () => ((pill = false), put('lastBuild', build), put('lastVersion', version()));
  // Settings asks for them any time
  $effect(() => {
    if (ui.whatsNew) ((ui.whatsNew = false), open());
  });
  async function open() {
    seen();
    try {
      notes = (await (await fetch('/whats-new.json', { cache: 'no-cache' })).json());
      notes = notesSince(notes, from);
    } catch {
      notes = [];
    }
  }
</script>

{#if pill && core.room.phase.kind === 'joined'}
  <div class="whats-new">
    <button class="chip" onclick={open}>Updated · What's new</button>
    <button class="icon" aria-label="Dismiss" onclick={seen}><Icon name="x" /></button>
  </div>
{/if}
{#if notes}
  <Sheet label="What's new" onclose={() => (notes = null)}>
    <h2 class="sheet-title">What's new</h2>
    {#each notes as n (n.version)}
      <section class="whats-new-rel">
        <h3>{n.version} <small>{n.date}</small></h3>
        {#each Object.entries(n.groups) as [group, items] (group)}
          {#if group}<h4>{group}</h4>{/if}
          <ul class="notes">{#each items as t (t)}<li>{t}</li>{/each}</ul>
        {/each}
      </section>
    {:else}
      <p class="hint">No release notes here yet.</p>
    {/each}
  </Sheet>
{/if}
