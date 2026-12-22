<script>
  // A song's notes and markers (#1168, pf-core's `comment` and `marker` ops): the note list (Open / Resolved / Mine / @me)
  // with reply, resolve, edit, delete and Share this spot, and the markers (jump, rename, delete). Everything here is the
  // room's: the page sends the op and the song comes back changed (the room checks limits and who may change what).
  import { core, send } from './core.svelte.js';
  import { player, seek } from './jam-play.svelte.js';
  import Icon from './Icon.svelte';

  let { open } = $props();
  const RATE = 48000;
  const song = $derived(open.song);
  const me = $derived(core.jam.me ?? '');
  const beat = $derived((RATE * 60) / (song.bpm || 120)); // samples
  const bar = (samples) => Math.floor(samples / beat / (song.beats || 4)) + 1;
  const time = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
  const op = (o) => send('jam', { Op: o });
  const pings = (t) => !!me && t.toLowerCase().includes(`@${me.toLowerCase()}`);

  // a note on a region counts from the region's start (the song's JSON)
  const startOf = (id) => song.tracks.flatMap((t) => t.clips ?? []).find((c) => c.id === id)?.start ?? 0;
  const notes = $derived(
    (song.comments ?? []).map((c) => ({ ...c, from: (c.at ?? 0) + (c.clip !== undefined ? startOf(c.clip) : 0), mine: (song.mine ?? []).includes(c.id) }))
  );
  const marks = $derived(song.markers ?? []);

  const FILTERS = [
    ['open', 'Open'],
    ['resolved', 'Resolved'],
    ['mine', 'Mine'],
    ['me', '@me']
  ];
  let filter = $state('open');
  const shown = $derived(
    notes.filter((n) => (filter === 'open' ? !n.done : filter === 'resolved' ? !!n.done : filter === 'mine' ? n.mine : pings(n.text) || (n.replies ?? []).some((r) => pings(r.text))))
  );

  let text = $state('');
  let mode = $state({ k: 'new' }); // new | reply | edit | rename, with the id
  let dropping = $state(null); // the note or marker asked about deleting
  const readOnly = $derived(open.offline);
  const label = $derived({ new: 'Add a note at the playhead', reply: 'Reply to the note', edit: 'Edit the note', rename: 'Marker name' }[mode.k]);
  const reset = () => ((mode = { k: 'new' }), (text = ''));
  function submit(e) {
    e.preventDefault();
    const t = text.trim();
    if (!t || readOnly) return;
    if (mode.k === 'new') op({ do: 'comment', at: Math.round(player.pos * RATE), text: t });
    else if (mode.k === 'reply') op({ do: 'comment', comment: mode.id, reply: t });
    else if (mode.k === 'edit') op({ do: 'comment', comment: mode.id, text: t });
    else op({ do: 'marker', marker: mode.id, name: t });
    reset();
  }
  // the song's lyrics / chords: plain text (rendered as text, line breaks kept), up to 4000 characters, anyone edits
  let lyrics = $state(null); // the draft while editing, else null
  const saveLyrics = () => (op({ do: 'edit', text: lyrics }), (lyrics = null));
  const addMarker = () => op({ do: 'marker', at: Math.max(0, Math.round((player.pos * RATE) / beat)), name: `Marker ${marks.length + 1}` });
  const share = (what, samples) => send('sendChat', { channel: `jam:${open.id}`, text: `📍 ${what} in “${song.name}” jam:${open.id}@${bar(samples)}` });
  const drop = () => {
    op(dropping.marker ? { do: 'marker', marker: dropping.id, del: true } : { do: 'comment', comment: dropping.id, del: true });
    dropping = null;
  };
</script>

<section class="notes" aria-label="Notes and markers">
  <h3><Icon name="file-text" /> Lyrics <button class="icon" aria-label="Edit the lyrics" disabled={readOnly || lyrics !== null} onclick={() => (lyrics = song.text ?? '')}><Icon name="pencil" /></button></h3>
  {#if lyrics !== null}
    <div class="lyrics">
      <textarea bind:value={lyrics} aria-label="Song lyrics" rows="8" maxlength="4000" placeholder="Lyrics, chords, structure"></textarea>
      <div class="chips-row"><button class="chip" onclick={saveLyrics}><Icon name="check" /> Save</button><button class="chip" onclick={() => (lyrics = null)}>Cancel</button></div>
    </div>
  {:else if song.text}
    <p class="lyrics-text">{song.text}</p>
  {/if}

  <h3><Icon name="message-square" /> Notes <span class="hint">{notes.filter((n) => !n.done).length} open</span></h3>
  <div class="segment" role="group" aria-label="Which notes">
    {#each FILTERS as [k, words] (k)}<button aria-pressed={filter === k} onclick={() => (filter = k)}>{words}</button>{/each}
  </div>
  <ul class="note-list">
    {#each shown as n (n.id)}
      <li class="note" class:done={!!n.done} data-note={n.id}>
        <p><b>{n.by}</b> <span class="hint">{n.len ? `bar ${bar(n.from)}, ${time(n.from / RATE)} for ${time(n.len / RATE)}` : `bar ${bar(n.from)}, ${time(n.from / RATE)}`}{n.edited ? ' · edited' : ''}{n.done ? ` · resolved by ${n.done.by}` : ''}</span></p>
        <p class="note-text">{n.text}</p>
        {#each n.replies ?? [] as r, i (i)}<p class="reply"><b>{r.by}</b> {r.text}</p>{/each}
        <div class="chips-row">
          <button class="chip" onclick={() => seek(n.from / RATE)}><Icon name="play" /> Jump</button>
          <button class="chip" disabled={readOnly} onclick={() => ((mode = { k: 'reply', id: n.id }), (text = ''))}>Reply</button>
          <button class="chip" disabled={readOnly} onclick={() => op({ do: 'comment', comment: n.id, done: !n.done })}><Icon name="circle-check" /> {n.done ? 'Reopen' : 'Resolve'}</button>
          <button class="chip" aria-label="Share this spot in the song's chat" onclick={() => share(`${n.text.slice(0, 24)}${n.text.length > 24 ? '…' : ''}`, n.from)}><Icon name="map-pin" /> Share</button>
          {#if n.mine || core.jam.admin}
            <button class="chip" disabled={readOnly} onclick={() => ((mode = { k: 'edit', id: n.id }), (text = n.text))}><Icon name="pencil" /> Edit</button>
            <button class="chip" disabled={readOnly} onclick={() => (dropping = { id: n.id, what: 'this note' })}><Icon name="trash-2" /> Delete</button>
          {/if}
        </div>
      </li>
    {:else}
      <li class="empty">{filter === 'open' ? 'No open notes.' : 'Nothing here.'}</li>
    {/each}
  </ul>

  <h3><Icon name="map-pin" /> Markers <button class="icon" aria-label="Add a marker at the playhead" disabled={readOnly} onclick={addMarker}><Icon name="plus" /></button></h3>
  <ul class="note-list">
    {#each marks as m (m.id)}
      <li class="marker" data-marker={m.id}>
        <button class="chip" onclick={() => seek((m.at * beat) / RATE)}>{m.name}</button>
        <span class="hint">bar {bar(m.at * beat)}</span>
        <button class="icon" aria-label={`Share ${m.name}`} onclick={() => share(m.name, m.at * beat)}><Icon name="map-pin" /></button>
        <button class="icon" aria-label={`Rename ${m.name}`} disabled={readOnly} onclick={() => ((mode = { k: 'rename', id: m.id }), (text = m.name))}><Icon name="pencil" /></button>
        <button class="icon" aria-label={`Delete ${m.name}`} disabled={readOnly} onclick={() => (dropping = { id: m.id, marker: true, what: m.name })}><Icon name="trash-2" /></button>
      </li>
    {:else}
      <li class="empty">No markers.</li>
    {/each}
  </ul>

  {#if dropping}
    <div class="confirm-bar" role="alertdialog" aria-label="Delete">
      <p class="confirm">Delete {dropping.what}?</p>
      <div class="chips-row"><button class="chip danger" onclick={drop}>Delete</button><button class="chip" onclick={() => (dropping = null)}>Cancel</button></div>
    </div>
  {/if}

  <form class="search" onsubmit={submit}>
    <input bind:value={text} aria-label={label} placeholder={label} maxlength="500" autocomplete="off" enterkeyhint="send" disabled={readOnly} />
    {#if mode.k !== 'new'}<button type="button" class="icon" aria-label="Cancel" onclick={reset}><Icon name="x" /></button>{/if}
    <button class="primary" type="submit" disabled={!text.trim() || readOnly}>{mode.k === 'new' ? 'Add' : 'Save'}</button>
  </form>
</section>

<style>
  .notes { padding-bottom: 8px; }
  .notes h3 { display: flex; align-items: center; gap: 6px; padding: 0 12px; }
  .notes .segment, .confirm-bar { margin-inline: 12px; }
  .notes .search { padding-inline: 12px; }
  .note-list { list-style: none; margin: 0; padding: 0 12px; display: grid; gap: 8px; }
  .note { background: var(--bg-2); border-radius: 10px; padding: 8px; }
  .lyrics, .lyrics-text { margin: 0 12px 8px; }
  .lyrics textarea { width: 100%; box-sizing: border-box; }
  .lyrics-text { white-space: pre-wrap; overflow-wrap: anywhere; max-height: 40vh; overflow-y: auto; }
  .note.done { opacity: 0.65; }
  .note p { margin: 0 0 4px; overflow-wrap: anywhere; }
  .reply { padding-left: 12px; border-left: 2px solid var(--bg-3); }
  .marker { display: flex; align-items: center; gap: 4px; }
  .marker .hint { flex: 1; }
  .confirm-bar { background: var(--bg-3); border-radius: 10px; margin-block: 8px; padding: 8px; }
</style>
