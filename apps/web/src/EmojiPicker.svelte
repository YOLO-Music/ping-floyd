<script>
  // The emoji picker (pf-core's list and search): this room's emoji first, then Unicode's by group (a chip each) or a
  // search. A pick inserts the emoji itself, or `:name:` for a room's. Room pictures draw only as PNG or GIF data URLs.
  import { core, emojiGroups, emojiFind } from './core.svelte.js';
  import Sheet from './ui/Sheet.svelte';
  import Icon from './Icon.svelte';

  let { onpick, onclose } = $props();
  let q = $state('');
  const room = $derived(JSON.stringify(core.chat.emoji.map((x) => [x.name, x.pic ?? ''])));
  const ok = (p) => /^data:image\/(png|gif);base64,[A-Za-z0-9+/=]+$/.test(p ?? '');
  const groups = JSON.parse(emojiGroups()); // [[group, [[emoji, name, code]]]]
  const mine = $derived(core.chat.emoji.filter((x) => ok(x.pic)));
  // one long list with its group headings, today's panel: this room's first
  const list = $derived([
    ...(mine.length ? [['This room', mine.map((x) => ({ e: `:${x.name}:`, name: x.name, pic: x.pic }))]] : []),
    ...groups.map(([g, all]) => [g, all.map(([e, name]) => ({ e, name, pic: null }))])
  ]);
  const found = $derived(q.trim() ? JSON.parse(emojiFind(q, room)) : null);
  // ~1,900 buttons take a slow machine a while: the first screenful is drawn, the rest after it shows
  let all = $state(false);
  $effect(() => {
    const frame = requestAnimationFrame(() => setTimeout(() => (all = true)));
    return () => cancelAnimationFrame(frame);
  });
</script>

<Sheet label="Emoji" kind="w-emoji" {onclose}>
  <header class="sheet-head">
    <h2 class="sheet-title">Emoji</h2>
    <button type="button" class="icon" title="Close" aria-label="Close emoji" onclick={onclose}><Icon name="x" /></button>
  </header>
  <!-- as today: a mouse starts in the search (a phone keeps the keyboard off the grid), Enter picks the first found -->
  <!-- svelte-ignore a11y_autofocus -->
  <div class="search-field"><Icon name="search" /><input bind:value={q} placeholder="Search emoji" aria-label="Search emoji" enterkeyhint="search" autofocus={matchMedia('(pointer: fine)').matches} onkeydown={(e) => e.key === 'Enter' && found?.length && (e.preventDefault(), onpick(found[0].e))} /></div>
  {#if found && !found.length}<p class="empty">No emoji found.</p>{/if}
  <div class="emoji-grid">
    {#snippet pick(x)}
      <button type="button" class="react" title={x.name} aria-label={x.name} onclick={() => onpick(x.e)}>
        {#if x.pic && ok(x.pic)}<img class="emoji" src={x.pic} alt="" />{:else if !x.pic}{x.e}{/if}
      </button>
    {/snippet}
    {#if found}
      {#each found as x (x.e + x.name)}{@render pick(x)}{/each}
    {:else}
      {#each all ? list : list.slice(0, mine.length ? 2 : 1) as [g, items] (g)}
        <h3 class="emoji-group">{g}</h3>
        {#each items as x (x.e + x.name)}{@render pick(x)}{/each}
      {/each}
    {/if}
  </div>
</Sheet>
