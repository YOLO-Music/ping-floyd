<script>
  // A poll in a chat: a bar per option, a tap votes, another on your own vote takes it back. Words are other
  // people's: only ever set as text.
  import { send } from './core.svelte.js';

  let { m, channel } = $props();
  const p = $derived(m.poll);
  const total = $derived(p.options.reduce((n, o) => n + o.who.length, 0));
</script>

<div class="poll">
  <b>📊 {p.question}</b>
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
  .poll { display: grid; gap: 4px; max-width: 420px; margin: 4px 0; padding: 8px; border-radius: 6px; background: var(--raised); }
  .poll button { position: relative; display: flex; gap: 8px; min-width: 0; min-height: var(--tap); align-items: center; text-align: left; background: none; border: 1px solid var(--muted); }
  .poll button.on { border-color: var(--accent); border-width: 2px; }
  .poll button:disabled { opacity: 1; }
  .bar { position: absolute; inset: 0 auto 0 0; background: rgba(88, 101, 242, 0.25); }
  .text { position: relative; flex: 1; min-width: 0; overflow-wrap: anywhere; }
  .count { position: relative; }
  small { color: var(--muted); }
</style>
