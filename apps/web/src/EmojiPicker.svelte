<script>
  // The emoji picker (pf-core's list and search): this room's emoji first, then Unicode's by group (a chip each) or a
  // search. A pick inserts the emoji itself, or `:name:` for a room's. Room pictures draw only as PNG or GIF data URLs.
  import { core, emojiGroups, emojiFind } from './core.svelte.js';
  import Sheet from './ui/Sheet.svelte';

  let { onpick, onclose } = $props();
  let q = $state('');
  let group = $state(0);
  const room = $derived(JSON.stringify(core.chat.emoji.map((x) => [x.name, x.pic ?? ''])));
  const ok = (p) => /^data:image\/(png|gif);base64,[A-Za-z0-9+/=]+$/.test(p ?? '');
  const groups = JSON.parse(emojiGroups()); // [[group, [[emoji, name, code]]]]
  const mine = $derived(core.chat.emoji.filter((x) => ok(x.pic)));
  const tabs = $derived([...(mine.length ? ['This room'] : []), ...groups.map((g) => g[0])]);
  const current = $derived(tabs[group] ?? tabs[0]);
  const found = $derived(q.trim() ? JSON.parse(emojiFind(q, room)) : null);
  const shown = $derived(
    found ??
      (current === 'This room' ? mine.map((x) => ({ e: `:${x.name}:`, name: x.name, pic: x.pic })) : (groups.find((g) => g[0] === current)?.[1] ?? []).map(([e, name]) => ({ e, name, pic: null })))
  );
</script>

<Sheet label="Emoji" {onclose}>
  <h2 class="sheet-title">Emoji</h2>
  <input bind:value={q} placeholder="Search emoji" aria-label="Search emoji" enterkeyhint="search" />
  {#if !found}
    <div class="chips tabs-row" role="group" aria-label="Emoji groups">
      {#each tabs as t, i (t)}<button type="button" class="chip" class:on={t === current} aria-pressed={t === current} onclick={() => (group = i)}>{t}</button>{/each}
    </div>
  {/if}
  {#if found && !found.length}<p class="empty">No emoji found.</p>{/if}
  <div class="emoji-grid">
    {#each shown as x (x.e + x.name)}
      <button type="button" class="react" title={x.name} aria-label={x.name} onclick={() => onpick(x.e)}>
        {#if x.pic && ok(x.pic)}<img class="emoji" src={x.pic} alt="" />{:else if !x.pic}{x.e}{/if}
      </button>
    {/each}
  </div>
</Sheet>

<style>
  .emoji-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(40px, 1fr)); align-content: start; min-height: 120px; max-height: 40vh; overflow-y: auto; margin-top: 8px; }
  .tabs-row { margin-top: 8px; overflow-x: auto; flex-wrap: nowrap; }
  .tabs-row .chip { flex: none; white-space: nowrap; }
  .emoji-grid .react { width: auto; height: 40px; background: none; }
  .emoji-grid .react:hover { background: var(--wash-2); filter: none; }
  @media (pointer: coarse) { .emoji-grid .react { height: 44px; min-width: 0; } }
  .emoji { height: 28px; width: 28px; }
</style>
