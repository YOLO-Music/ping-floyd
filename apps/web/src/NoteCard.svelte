<script>
  // One note with its replies and actions: in the Notes list, and in the sheet its pin opens (#836). `onact` runs after
  // an action, with what needs the eye next: 'box' (type a reply or the new text) or 'confirm' (the delete question).
  import { core } from './core.svelte.js';
  import { noteBox, barOf, RATE, op, share, jump } from './jam-notes.svelte.js';
  import Icon from './Icon.svelte';

  let { n, open, onact = () => {} } = $props();
  const song = $derived(open.song);
  const readOnly = $derived(open.offline);
  const waits = $derived(readOnly || open.pending > 0); // until the room answers, a new id is a guess: no box may hold it
  const time = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
  const where = $derived(`bar ${barOf(song, n.from)}, ${time(n.from / RATE)}${n.len ? ` for ${n.len < RATE ? `${(n.len / RATE).toFixed(1)} s` : time(n.len / RATE)}` : ''}`);
  const track = $derived(n.lane === null ? '' : ` · ${song.tracks[n.lane].name}`);
  const ask = (k, text) => ((noteBox.mode = { k, id: n.id }), (noteBox.text = text), onact('box'));
</script>

<p><b>{n.by}</b> <span class="hint">{where}{track}{n.edited ? ' · edited' : ''}{n.done ? ` · resolved by ${n.done.by}` : ''}</span></p>
<p class="note-text">{n.text}</p>
{#each n.replies ?? [] as r, i (i)}<p class="reply"><b>{r.by}</b> {r.text}</p>{/each}
<div class="chips-row">
  <button class="chip small" title="Jump" onclick={() => (jump(n), onact())}><Icon name="play" /> <span class="word">Jump</span></button>
  <button class="chip" disabled={waits} onclick={() => ask('reply', '')}>Reply</button>
  <button class="chip small" title={n.done ? 'Reopen' : 'Resolve'} disabled={readOnly} onclick={() => (op({ do: 'comment', comment: n.id, done: !n.done }), onact())}><Icon name="circle-check" /> <span class="word">{n.done ? 'Reopen' : 'Resolve'}</span></button>
  <button class="chip small" aria-label="Share this spot in the song's chat" title="Share this spot in the song's chat" onclick={() => (share(song, open.id, `${n.text.slice(0, 24)}${n.text.length > 24 ? '…' : ''}`, n.from), onact())}><Icon name="map-pin" /> <span class="word">Share</span></button>
  {#if n.mine || core.jam.admin}
    <button class="chip small" title="Edit" disabled={waits} onclick={() => ask('edit', n.text)}><Icon name="pencil" /> <span class="word">Edit</span></button>
    <button class="chip small" title="Delete" disabled={waits} onclick={() => ((noteBox.dropping = { id: n.id, what: 'this note' }), onact('confirm'))}><Icon name="trash-2" /> <span class="word">Delete</span></button>
  {/if}
</div>

<style>
  p { margin: 0 0 4px; overflow-wrap: anywhere; }
  .reply { padding-left: 12px; border-left: 2px solid var(--bg-3); }
  /* with a mouse the card's actions fit one row, in the 280 px side panel too: all but Reply are their icons, the names in tooltips */
  @media (pointer: fine) and (not (any-pointer: coarse)) {
    .word { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
    .small { min-width: var(--tap); }
    .chips-row { gap: 2px; flex-wrap: nowrap; }
    .chip { padding: 0 6px; }
  }
</style>
