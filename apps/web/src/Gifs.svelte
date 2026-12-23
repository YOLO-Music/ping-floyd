<script>
  import Segments from './ui/Segments.svelte';
  // The GIF picker (today's chat-media.ts): trending at first, a search after a typing pause, More GIFs for the next
  // page (a button, not endless scrolling: each page is a rationed KLIPY search). A pick sends its link with the size
  // and search as hints (?ww= &hh= &gq=), which Chat draws as the GIF.
  import { core, send } from './core.svelte.js';
  import Sticker from './Sticker.svelte';
  import Sheet from './ui/Sheet.svelte';

  let { onpick, onclose } = $props();
  let q = $state('');
  let stickers = $state(false); // the Stickers tab (#623): the room's own over KLIPY's
  const gifs = $derived(core.chat.gifs?.stickers === stickers ? core.chat.gifs : null);
  const own = $derived(stickers ? (core.chat.stickers ?? []).filter((s) => s.name.includes(q.trim().toLowerCase())) : []);
  const search = (q, pos = null) => send('gifs', { q, pos, stickers });
  function tab(want) {
    clearTimeout(timer);
    stickers = want;
    q = '';
    search('');
  }
  let timer;

  send('gifs', { q: '', pos: null, stickers: false });
  $effect(() => () => clearTimeout(timer)); // closed mid-typing: no search (they're rationed)
  function oninput() {
    clearTimeout(timer);
    timer = setTimeout(() => search(q.trim()), 400);
  }
  function pick(r) {
    let link = r.url;
    try {
      const u = new URL(r.url);
      if (r.w && r.h) {
        u.searchParams.set('ww', r.w);
        u.searchParams.set('hh', r.h);
      }
      if (gifs?.q) u.searchParams.set('gq', gifs.q);
      if (stickers) u.searchParams.set('st', '1');
      link = u.href;
    } catch {}
    onpick(link);
  }
</script>

<Sheet label={stickers ? 'Stickers' : 'GIFs'} title={stickers ? 'Send a sticker' : 'Send a GIF'} {onclose}>
  <Segments options={[[false, 'GIFs'], [true, 'Stickers']]} value={!!stickers} pick={tab} />
  <form class="search" onsubmit={(e) => (e.preventDefault(), clearTimeout(timer), search(q.trim()))}>
    <input bind:value={q} {oninput} placeholder={stickers ? 'Search stickers' : 'Search GIFs'} aria-label={stickers ? 'Search stickers' : 'Search GIFs'} enterkeyhint="search" />
  </form>
  {#if own.length}
    <div class="gif-grid">
      {#each own as s (s.name)}
        <button class="gif-pick" aria-label={`Sticker: ${s.name}`} title={s.name} onclick={() => onpick(`[sticker: ${s.name}]`)}><Sticker sticker={s} size={96} /></button>
      {/each}
    </div>
  {/if}
  {#if gifs?.error}<p class="empty" role="status">{gifs.error}</p>{/if}
  {#if gifs && !gifs.loading && !gifs.error && !gifs.results.length}<p class="empty">No {stickers ? 'stickers' : 'GIFs'} found.</p>{/if}
  <div class="gif-grid">
    {#each gifs?.results ?? [] as r}
      <button class="gif-pick" aria-label={r.title || 'GIF'} title={r.title || 'GIF'} onclick={() => pick(r)}>
        <img src={r.preview} alt="" loading="lazy" referrerpolicy="no-referrer" />
      </button>
    {/each}
  </div>
  {#if gifs?.loading}<p class="empty">Searching…</p>{/if}
  {#if gifs?.next && !gifs.loading}
    <button class="more-gifs" onclick={() => search(gifs.q, gifs.next)}>More {stickers ? 'stickers' : 'GIFs'}</button>
  {/if}
  <p class="hint klipy">Powered by KLIPY</p>
</Sheet>

<style>
  .klipy { margin: var(--s-2) 0 0; text-align: right; }
</style>
