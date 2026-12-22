<script>
  // Message text with `jam:<song>@<bar>` links (pf-core's chat grammar) as chips that open the song at that bar.
  // Everything is set as text; the link goes through the store, never through markup.
  import { send } from './core.svelte.js';
  import { ui } from './page.svelte.js';
  import { want } from './jam-play.svelte.js';
  import { notesView } from './jam-notes.svelte.js';
  import Icon from './Icon.svelte';

  let { text } = $props();
  const parts = $derived(text.split(/(jam:[\w-]{1,40}@\d{1,4}\b)/));
  function go(link) {
    const [id, bar] = link.slice(4).split('@');
    want.id = id;
    want.bar = Number(bar);
    notesView.peek = { song: id, bar: want.bar }; // that bar's notes show even when notes are hidden
    ui.tab = 'jams';
    ui.jam = true;
    ui.call = false;
    send('jam', { Open: id });
  }
</script>

{#each parts as p, i (i)}{#if i % 2}<button type="button" class="chip" onclick={() => go(p)}><Icon name="music" /> Open at bar {p.split('@')[1]}</button>{:else}{p}{/if}{/each}
