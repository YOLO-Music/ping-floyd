<script>
  // A message's markdown as pf-core reads it (formatMessage: blocks of spans), drawn as DOM text nodes and elements, never
  // as markup: names and text come from other people. Only http(s) links open, in a new tab; a room emoji is an <img> only
  // for a PNG or GIF data URL.
  import { core, formatMessage } from './core.svelte.js';
  import { ui } from './page.svelte.js';
  import Linked from './Linked.svelte';
  import Rich from './Rich.svelte';

  let { text, blocks = null } = $props();
  // strings, so a people update that changes neither name nor roster doesn't re-read every message
  const names = $derived(JSON.stringify(core.people.members.map((p) => p.name)));
  const me = $derived(core.people.members.find((p) => p.isMe)?.name ?? '');
  const tree = $derived.by(() => {
    if (blocks) return blocks;
    try {
      return JSON.parse(formatMessage(text, me, names));
    } catch {
      return [{ t: 'para', c: [{ t: 'text', c: text }] }];
    }
  });
  const pic = (name) => {
    const p = core.chat.emoji.find((e) => e.name === name)?.pic;
    return /^data:image\/(png|gif);base64,[A-Za-z0-9+/=]+$/.test(p ?? '') ? p : null;
  };
  // a link whose label reads like an address elsewhere shows where it really goes (the title isn't seen on a phone)
  const host = (u) => { try { return new URL(/^https?:/i.test(u) ? u : `https://${u}`).hostname; } catch { return ''; } };
  const looksLikeUrl = (t) => /^(https?:\/\/)?[\w-]+(\.[\w-]+)+(\/\S*)?$/i.test(t.trim());
  const web = (u) => (/^https?:\/\//i.test(u) ? u : null);
  const go = (channel) => core.chat.channels.some((c) => c.name === channel) && ((ui.view = { kind: 'channel', name: channel }), (ui.tab = 'chat'));
  const reveal = (e) => e.currentTarget.classList.toggle('open');
  const copy = (code) => navigator.clipboard?.writeText(code);
</script>

{#snippet spans(list)}
  {#each list as s, i (i)}
    {#if s.t === 'text'}{s.c}
    {:else if s.t === 'bold'}<strong>{@render spans(s.c)}</strong>
    {:else if s.t === 'italic'}<em>{@render spans(s.c)}</em>
    {:else if s.t === 'underline'}<u>{@render spans(s.c)}</u>
    {:else if s.t === 'strike'}<s>{@render spans(s.c)}</s>
    {:else if s.t === 'spoiler'}<span class="spoiler" role="button" tabindex="0" onclick={reveal} onkeydown={(e) => (e.key === 'Enter' || e.key === ' ') && (e.preventDefault(), reveal(e))}>{@render spans(s.c)}</span>
    {:else if s.t === 'code'}<code>{s.c}</code>
    {:else if s.t === 'codeBlock'}<pre class="code"><code>{s.c.code}</code></pre>
    {:else if s.t === 'link'}
      {#if web(s.c.url)}<a href={web(s.c.url)} target="_blank" rel="noopener noreferrer" title={s.c.url}>{s.c.text}</a>{#if looksLikeUrl(s.c.text) && host(s.c.text) !== host(s.c.url)} <span class="chip-note">({host(s.c.url)})</span>{/if}{:else}{s.c.text}{/if}
    {:else if s.t === 'mention'}<span class="mention" class:me={s.c.me}>@{s.c.name}</span>
    {:else if s.t === 'emoji'}
      {#if pic(s.c)}<img class="emoji" src={pic(s.c)} alt={`:${s.c}:`} title={`:${s.c}:`} />{:else}:{s.c}:{/if}
    {:else if s.t === 'channel'}
      {#if s.c.voice}<span class="chip-note">{s.c.name}</span>{:else}<button type="button" class="chip" onclick={() => go(s.c.name)}>#{s.c.name}</button>{/if}
    {:else if s.t === 'message'}<button type="button" class="chip" onclick={() => go(s.c.channel)}>#{s.c.channel} message</button>
    {:else if s.t === 'jam'}<Linked text={`jam:${s.c.song}@${s.c.bar}`} />
    {/if}
  {/each}
{/snippet}

{#each tree as b, i (i)}
  {#if b.t === 'para'}<p class="para">{@render spans(b.c)}</p>
  {:else if b.t === 'heading'}<svelte:element this={`h${b.c[0] + 2}`} class="head">{@render spans(b.c[1])}</svelte:element>
  {:else if b.t === 'quote'}<blockquote class="quote"><Rich text="" blocks={b.c} /></blockquote>
  {:else if b.t === 'list'}
    <svelte:element this={b.c.start == null ? 'ul' : 'ol'} start={b.c.start ?? undefined}>
      {#each b.c.items as item, j (j)}<li>{@render spans(item)}</li>{/each}
    </svelte:element>
  {:else if b.t === 'code'}
    <div class="code-block">
      <div class="code-head"><span>{b.c.lang}</span><button type="button" class="link" onclick={() => copy(b.c.code)}>Copy</button></div>
      <pre class="code"><code>{b.c.code}</code></pre>
    </div>
  {/if}
{/each}

<style>
  .para, .head { margin: 2px 0; white-space: pre-wrap; overflow-wrap: anywhere; }
  .head { font-size: 1.1em; }
  ul, ol { margin: 2px 0; padding-left: 24px; }
  code { font-family: ui-monospace, Menlo, monospace; font-size: 0.9em; background: var(--bg-2, #2b2d31); padding: 1px 4px; border-radius: 4px; }
  .code { margin: 2px 0; padding: 8px; overflow-x: auto; background: var(--bg-2, #2b2d31); border-radius: 6px; max-width: 100%; }
  .code code { padding: 0; background: none; }
  .code-head { display: flex; justify-content: space-between; color: var(--muted); font-size: 12px; }
  .spoiler { background: var(--muted); color: transparent; border-radius: 4px; cursor: pointer; }
  .spoiler :global(*) { color: transparent; }
  .spoiler:global(.open), .spoiler:global(.open) :global(*) { background: none; color: inherit; }
  .mention { background: rgba(88, 101, 242, 0.25); border-radius: 4px; padding: 0 3px; }
  .mention.me { background: rgba(250, 166, 26, 0.3); }
  .emoji { height: 1.4em; width: 1.4em; vertical-align: -0.3em; }
  .chip-note { color: var(--muted); font-size: 12px; }
  a { color: var(--link, #00a8fc); }
</style>
