<script>
  import { Highlight } from '../../../renderer/highlight.ts';
  // A message's markdown as pf-core reads it (formatMessage: blocks of spans), drawn as DOM text nodes and elements, never
  // as markup: names and text come from other people. Only http(s) links open, in a new tab; a room emoji is an <img> only
  // for a PNG or GIF data URL.
  import { core, formatMessage } from './core.svelte.js';
  import { ui } from './page.svelte.js';
  import Linked from './Linked.svelte';
  import Icon from './Icon.svelte';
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

{#snippet colored({ code, lang })}{#each Highlight.tokens(code, lang) as [cls, text], i (i)}{#if cls}<span class="tok-{cls}">{text}</span>{:else}{text}{/if}{/each}{/snippet}

{#snippet spans(list)}
  {#each list as s, i (i)}
    {#if s.t === 'text'}{s.c}
    {:else if s.t === 'bold'}<strong>{@render spans(s.c)}</strong>
    {:else if s.t === 'italic'}<em>{@render spans(s.c)}</em>
    {:else if s.t === 'underline'}<u>{@render spans(s.c)}</u>
    {:else if s.t === 'strike'}<s>{@render spans(s.c)}</s>
    {:else if s.t === 'spoiler'}<span class="spoiler" role="button" tabindex="0" onclick={reveal} onkeydown={(e) => (e.key === 'Enter' || e.key === ' ') && (e.preventDefault(), reveal(e))}>{@render spans(s.c)}</span>
    {:else if s.t === 'code'}<code>{s.c}</code>
    {:else if s.t === 'codeBlock'}<pre class="code"><code>{@render colored(s.c)}</code></pre>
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
      <div class="code-head"><span>{b.c.lang}</span><button type="button" class="code-copy" title="Copy" aria-label="Copy" onclick={() => copy(b.c.code)}><Icon name="copy" /></button></div>
      <pre class="code"><code>{@render colored(b.c)}</code></pre>
    </div>
  {/if}
{/each}

<style>
  /* today's text blocks (renderer/style.css: code, .code-block, blockquote, .spoiler, .mention) */
  .para, .head { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; } /* today's lines are one <p> */
  .head { margin: 6px 0 2px; padding: 0; line-height: 1.3; font-weight: 700; letter-spacing: normal; text-transform: none; color: inherit; } /* not the app's h3 */
  h3.head { font-size: 1.5em; } h4.head { font-size: 1.25em; } h5.head { font-size: 1.1em; }
  ul, ol { margin: 2px 0; padding-left: 24px; }
  ul { list-style: disc; } ol { list-style: decimal; }
  blockquote { margin: 2px 0; padding: 0 0 0 var(--s-3); box-shadow: inset 4px 0 var(--secondary); border-radius: var(--r-2xs); }
  code { font-family: var(--mono); font-size: .9em; background: var(--bg-3); padding: 1px 4px; border-radius: var(--r-xs); }
  .code-block { margin: 4px 0; border: 1px solid var(--well); border-radius: var(--r-md); background: var(--bg-3); max-width: 100%; overflow: hidden; }
  .code-head { display: flex; justify-content: space-between; align-items: center; padding: 2px 2px 2px 10px; font-size: var(--fs-xs); color: var(--muted); border-bottom: 1px solid var(--well); }
  .code-copy { display: grid; place-items: center; width: 28px; height: 28px; min-height: 0; padding: 0; background: none; color: var(--muted); }
  .code-copy:hover { background: var(--line-2); color: var(--text); filter: none; }
  .code-copy :global(svg) { width: 16px; height: 16px; }
  @media (pointer: coarse) { .code-copy { width: 44px; height: 44px; } }
  .code { margin: 2px 0; padding: var(--s-2) 10px; overflow-x: auto; background: var(--bg-3); border-radius: var(--r-md); max-width: 100%; }
  .code-block .code { margin: 0; border-radius: 0; }
  .code code { padding: 0; background: none; font: var(--fs-md)/var(--lh-read) var(--mono); }
  .spoiler { background: var(--secondary); color: transparent; border-radius: var(--r-xs); cursor: pointer; }
  .spoiler :global(*) { color: transparent; }
  .spoiler:global(.open), .spoiler:global(.open) :global(*) { background: var(--line); color: inherit; }
  .mention { background: rgba(88, 101, 242, .3); color: var(--mention-text); border-radius: var(--r-xs); padding: 0 2px; font-weight: 600; }
  :global([data-scheme="light"]) .mention { color: var(--accent-text); }
  .emoji { height: 1.375em; width: 1.375em; object-fit: contain; vertical-align: -0.3em; }
  .chip-note { color: var(--muted); font-size: var(--fs-sm); }
  a { color: var(--link); }
</style>
