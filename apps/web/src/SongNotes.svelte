<script>
  import Segments from './ui/Segments.svelte';
  import Rename from './ui/Rename.svelte';
  import Question from './ui/Question.svelte';
  // A song's notes and markers (#1168, pf-core's `comment` and `marker` ops): the note list (Open / Resolved / Mine / @me)
  // with reply, resolve, edit, delete and Share this spot, and the markers (jump, rename, delete). Everything here is the
  // room's: the page sends the op and the song comes back changed (the room checks limits and who may change what).
  import { onDestroy } from 'svelte';
  import { noteBox, songNotes, pingsMe, barOf, op, share, here, RATE } from './jam-notes.svelte.js';
  import { player, seek } from './jam-play.svelte.js';
  import NoteCard from './NoteCard.svelte';
  import Icon from './Icon.svelte';

  let { open, part = 'all' } = $props(); // a phone stacks all; a computer's panel has Lyrics apart
  const song = $derived(open.song);
  const beat = $derived((RATE * 60) / (song.bpm || 120)); // samples
  const bar = (samples) => barOf(song, samples);
  const notes = $derived(songNotes(song));
  const marks = $derived(song.markers ?? []);

  const FILTERS = [
    ['open', 'Open'],
    ['resolved', 'Resolved'],
    ['mine', 'Mine'],
    ['me', '@me']
  ];
  let filter = $state('open');
  let renaming = $state(null); // the marker being renamed
  const shown = $derived(notes.filter((n) => (filter === 'open' ? !n.done : filter === 'resolved' ? !!n.done : filter === 'mine' ? n.mine : pingsMe(n))));

  const readOnly = $derived(open.offline);
  const waits = $derived(readOnly || open.pending > 0); // until the room answers, a new id is a guess: no box may hold it
  const mode = $derived(noteBox.mode);
  const label = $derived({ new: 'Add a note at the playhead', reply: 'Reply to the note', edit: 'Edit the note' }[mode.k]);
  const reset = () => ((noteBox.mode = { k: 'new' }), (noteBox.text = ''));
  onDestroy(() => (reset(), (noteBox.dropping = null))); // these name a note or marker of this song
  function submit(e) {
    e.preventDefault();
    const t = noteBox.text.trim();
    if (!t || readOnly) return;
    if (mode.k === 'new') op({ do: 'comment', at: here(), text: t });
    else if (mode.k === 'reply') op({ do: 'comment', comment: mode.id, reply: t });
    else op({ do: 'comment', comment: mode.id, text: t });
    reset();
  }
  // the song's lyrics / chords: plain text (rendered as text, line breaks kept), up to 4000 characters, anyone edits
  let lyrics = $state(null); // the draft while editing, else null
  const saveLyrics = () => (op({ do: 'edit', text: lyrics }), (lyrics = null));
  const addMarker = () => op({ do: 'marker', at: Math.max(0, Math.round((player.pos * RATE) / beat)), name: `Marker ${marks.length + 1}` });
  const drop = () => {
    const d = noteBox.dropping;
    op(d.marker ? { do: 'marker', marker: d.id, del: true } : { do: 'comment', comment: d.id, del: true });
    noteBox.dropping = null;
  };
</script>

<section class="notes" aria-label={part === 'lyrics' ? 'Lyrics' : 'Notes and markers'}>
  {#if part !== 'notes'}
  <h3><Icon name="file-text" /> Lyrics <button class="icon" aria-label="Edit the lyrics" disabled={readOnly || lyrics !== null} onclick={() => (lyrics = song.text ?? '')}><Icon name="pencil" /></button></h3>
  {#if lyrics !== null}
    <div class="lyrics">
      <textarea bind:value={lyrics} aria-label="Song lyrics" rows="8" maxlength="4000" placeholder="Lyrics, chords, structure"></textarea>
      <div class="chips-row"><button class="chip" onclick={saveLyrics}><Icon name="check" /> Save</button><button class="chip" onclick={() => (lyrics = null)}>Cancel</button></div>
    </div>
  {:else if song.text}
    <p class="lyrics-text">{song.text}</p>
  {:else if part === 'lyrics'}
    <p class="lyrics-text hint">No lyrics yet.</p>
  {/if}
  {/if}

  {#if part !== 'lyrics'}

  <h3 class="notes-title"><Icon name="message-square" /> Notes <span class="hint">{notes.filter((n) => !n.done).length} open</span></h3>
  <Segments label="Which notes" options={FILTERS} value={filter} pick={(k) => (filter = k)} />
  <ul class="note-list">
    {#each shown as n (n.id)}
      <li class="note" class:done={!!n.done} data-note={n.id}>
        <NoteCard {n} {open} />
      </li>
    {:else}
      <li class="empty">{filter === 'open' ? 'No open notes.' : 'Nothing here.'}</li>
    {/each}
  </ul>

  <h3><Icon name="map-pin" /> Markers <button class="icon" aria-label="Add a marker at the playhead" disabled={readOnly} onclick={addMarker}><Icon name="plus" /></button></h3>
  <ul class="note-list">
    {#each marks as m (m.id)}
      <li class="marker" data-marker={m.id}>
        {#if renaming === m.id}<Rename value={m.name} label="Marker name" max={40} done={() => (renaming = null)} save={(name) => op({ do: 'marker', marker: m.id, name })} />{:else}<button class="chip" onclick={() => seek((m.at * beat) / RATE)}>{m.name}</button>{/if}
        <span class="hint">bar {bar(m.at * beat)}</span>
        <button class="icon" aria-label={`Share ${m.name}`} onclick={() => share(song, open.id, m.name, m.at * beat)}><Icon name="map-pin" /></button>
        <button class="icon" aria-label={`Rename ${m.name}`} disabled={waits} onclick={() => (renaming = m.id)}><Icon name="pencil" /></button>
        <button class="icon" aria-label={`Delete ${m.name}`} disabled={waits} onclick={() => (noteBox.dropping = { id: m.id, marker: true, what: m.name })}><Icon name="trash-2" /></button>
      </li>
    {:else}
      <li class="empty">No markers.</li>
    {/each}
  </ul>

  {#if noteBox.dropping}
    <Question text={`Delete ${noteBox.dropping.what}?`} action="Delete" onaction={drop} oncancel={() => (noteBox.dropping = null)} />
  {/if}

  <form class="search" onsubmit={submit}>
    <input bind:value={noteBox.text} onkeydown={(e) => e.key === 'Escape' && !e.isComposing && mode.k !== 'new' && (e.preventDefault(), e.stopPropagation(), reset())} aria-label={label} placeholder={label} maxlength="500" autocomplete="off" enterkeyhint="send" disabled={readOnly} />
    {#if mode.k !== 'new'}<button type="button" class="icon" aria-label="Cancel" onclick={reset}><Icon name="x" /></button>{/if}
    <button class="primary" type="submit" disabled={!noteBox.text.trim() || readOnly}>{mode.k === 'new' ? 'Add' : 'Save'}</button>
  </form>
  {/if}
</section>

<style>
  .notes { padding-bottom: 8px; }
  .notes h3 { display: flex; align-items: center; gap: 6px; padding: 0 12px; }
  .notes :global(.segment) { margin-inline: 12px; }
  /* in a computer's side panel the box stays at the bottom while the notes scroll */
  :global(.side) .notes-title { font-size: 12px; margin-block: 4px; }
  @media (max-width: 999px) { :global(.side) .notes-title { display: none; } }
  /* a 280 px panel: the four filters fit */
  :global(.side) .notes :global(.segment) { max-width: calc(100% - 24px); }
  :global(body:not(.phone) .side) .notes :global(.segment button) { padding-inline: 8px; }
  :global(.side) .notes .search { position: sticky; bottom: 0; background: var(--bg); padding-block: 8px; }
  .notes .search { padding-inline: 12px; }
  .note-list { list-style: none; margin: 0; padding: 0 12px; display: grid; gap: 8px; }
  .note { background: var(--bg-2); border-radius: 10px; padding: 8px; }
  .lyrics, .lyrics-text { margin: 0 12px 8px; }
  .lyrics textarea { width: 100%; box-sizing: border-box; }
  .lyrics-text { white-space: pre-wrap; overflow-wrap: anywhere; max-height: 40vh; overflow-y: auto; }
  .note.done { opacity: 0.65; }
  .marker { display: flex; align-items: center; gap: 4px; }
  .marker .hint { flex: 1; }
</style>
