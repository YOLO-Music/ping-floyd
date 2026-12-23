<script>
  // A poll in a chat: a bar per option, a tap votes, another on your own vote takes it back. Words are other
  // people's: only ever set as text.
  import { send } from './core.svelte.js';

  let { m, channel } = $props();
  const p = $derived(m.poll);
  const total = $derived(p.options.reduce((n, o) => n + o.who.length, 0));
</script>

<div class="poll">
  <b>{p.question}</b>
  {#each p.options as o, i (i)}
    <button type="button" class:on={p.myVote === i} aria-pressed={p.myVote === i} title={o.who.join(', ')} disabled={p.closed || m.id == null} onclick={() => send('vote', { channel, id: m.id, option: p.myVote === i ? null : i })}>
      <span class="bar" style:width="{total ? (100 * o.who.length) / total : 0}%"></span>
      <span class="text">{o.text}</span>
      <span class="count">{o.who.length}</span>
    </button>
  {/each}
  <small>{p.closed ? 'Poll closed' : p.ends ? `Closes ${new Date(p.ends).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' })}` : `${total} vote${total === 1 ? '' : 's'}`}</small>
</div>

<style>
  /* today's .poll */
  .poll { max-width: 420px; margin-top: 4px; padding: 10px var(--s-3); background: var(--raised); border: 1px solid var(--line); border-radius: var(--r-md); }
  b { display: block; margin-bottom: 8px; font-weight: 600; }
  .poll button { position: relative; display: flex; justify-content: space-between; align-items: center; gap: var(--s-2); width: 100%; min-width: 0; min-height: var(--tap); margin-top: 4px; padding: 6px 10px; text-align: left; background: var(--well); color: var(--text); border: 1px solid transparent; border-radius: var(--r-sm); overflow: hidden; }
  .poll button:hover { border-color: var(--line-2); filter: none; }
  .poll button.on { border-color: var(--accent); }
  .poll button:disabled { opacity: 1; cursor: default; }
  .bar { position: absolute; inset: 0 auto 0 0; background: color-mix(in srgb, var(--accent) 25%, transparent); pointer-events: none; }
  .text { position: relative; flex: 1; min-width: 0; overflow-wrap: anywhere; }
  .count { position: relative; }
  small { display: block; margin-top: 6px; font-size: var(--fs-sm); color: var(--muted); }
</style>
