<script>
  // The GIF picker (today's chat-media.ts): trending at first, a search after a typing pause, More GIFs for the next
  // page (a button, not endless scrolling: each page is a rationed KLIPY search). A pick sends its link with the size
  // and search as hints (?ww= &hh= &gq=), which Chat draws as the GIF.
  import { core, send } from './core.svelte.js';
  import Sheet from './ui/Sheet.svelte';

  let { onpick, onclose } = $props();
  let q = $state('');
  const gifs = $derived(core.chat.gifs);
  let timer;

  send('gifs', { q: '', pos: null });
  $effect(() => () => clearTimeout(timer)); // closed mid-typing: no search (they're rationed)
  function oninput() {
    clearTimeout(timer);
    timer = setTimeout(() => send('gifs', { q: q.trim(), pos: null }), 400);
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
      link = u.href;
    } catch {}
    onpick(link);
  }
</script>

<Sheet label="GIFs" {onclose}>
  <form class="search" onsubmit={(e) => (e.preventDefault(), clearTimeout(timer), send('gifs', { q: q.trim(), pos: null }))}>
    <input bind:value={q} {oninput} placeholder="Search GIFs" aria-label="Search GIFs" enterkeyhint="search" />
  </form>
  {#if gifs?.error}<p class="empty" role="status">{gifs.error}</p>{/if}
  {#if gifs && !gifs.loading && !gifs.error && !gifs.results.length}<p class="empty">No GIFs found.</p>{/if}
  <div class="gif-grid">
    {#each gifs?.results ?? [] as r}
      <button class="gif-pick" aria-label={r.title || 'GIF'} title={r.title || 'GIF'} onclick={() => pick(r)}>
        <img src={r.preview} alt="" loading="lazy" referrerpolicy="no-referrer" />
      </button>
    {/each}
  </div>
  {#if gifs?.loading}<p class="empty">Searching…</p>{/if}
  {#if gifs?.next && !gifs.loading}
    <button class="more-gifs" onclick={() => send('gifs', { q: gifs.q, pos: gifs.next })}>More GIFs</button>
  {/if}
</Sheet>
