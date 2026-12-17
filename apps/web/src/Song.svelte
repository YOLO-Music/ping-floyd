<script>
  // An open song (#1134): the mix with a playhead, its tracks and takes, who is recording, and the song's chat.
  // Everything is pf-core's `JamVm.open` (the song as the room will have it); the page only draws it and plays it.
  import { untrack, onDestroy } from 'svelte';
  import { core, send } from './core.svelte.js';
  import { player, use, play, pause, seek, want } from './jam-play.svelte.js';
  import { ui } from './page.svelte.js';
  import Sheet from './Sheet.svelte';
  import Icon from './Icon.svelte';
  import Linked from './Linked.svelte';
  import SongNotes from './SongNotes.svelte';

  let { onback } = $props();
  const RATE = 48000;
  const open = $derived(core.jam.open);
  const song = $derived(open?.song);
  const chat = $derived(core.chat.songs.find((c) => c.name === `jam:${open?.id}`));
  const time = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;

  $effect(() => {
    const s = song;
    if (s) untrack(() => use(s, core.jam.blobUrl));
  });

  // a chat link's bar: once its song is open, the playhead goes there
  $effect(() => {
    const s = song;
    if (s && want.id === s.id && player.song === s.id) {
      seek(((want.bar - 1) * (s.beats || 4) * 60) / (s.bpm || 120));
      want.id = '';
    }
  });

  onDestroy(pause); // leaving the tab or the song stops the mix (it would play over the call)
  let shown = $state({}); // track id -> its takes are listed (a computer)
  let sheet = $state(null); // the track whose bottom sheet is open (a phone)
  const sheeted = $derived(song?.tracks.find((t) => t.id === sheet));
  let text = $state('');
  const sendChat = (e) => {
    e.preventDefault();
    if (!text.trim()) return;
    send('sendChat', { channel: `jam:${open.id}`, text: text.trim() });
    text = '';
  };
  // a take folder (several passes on one region) lists its passes
  const takes = (t) => (t.clips ?? []).map((c) => ({ id: c.id, by: c.by, at: c.start / RATE, len: c.length / RATE, passes: c.lanes?.length ?? 0, midi: Array.isArray(c.notes) }));
</script>

<div class="song" data-song={open.id}>
  <header class="song-head">
    <button class="icon" aria-label="Back to songs" onclick={onback}><Icon name="chevron-left" /></button>
    <div>
      <h2>{song?.name ?? '…'}</h2>
      {#if song}<p class="hint">{song.by} · {song.bpm} bpm</p>{/if}
    </div>
  </header>

  {#if !song}
    <p class="empty" role="status">{core.jam.status ?? 'Opening…'}</p>
  {:else}
    <div class="transport" role="group" aria-label="Transport">
      <button class="primary round" aria-label={player.playing ? 'Pause' : 'Play'} disabled={player.loading} onclick={() => (player.playing ? pause() : play())}>
        <Icon name={player.playing ? 'pause' : 'play'} />
      </button>
      <input class="playhead" type="range" min="0" max={Math.max(player.len, 0.1)} step="0.05" value={player.pos} disabled={!player.len} aria-label="Playhead" aria-valuetext={`${time(player.pos)} of ${time(player.len)}`} onchange={(e) => seek(+e.currentTarget.value)} />
      <span class="lcd" aria-hidden="true">{time(player.pos)} / {time(player.len)}</span>
    </div>
    {#if player.loading}<p class="hint" role="status">Loading the takes…</p>{/if}
    {#if player.error}<p class="hint warn" role="alert">{player.error}</p>{/if}

    <div class="chips-row" aria-label="Song state">
      {#if open.offline}<span class="chip">Offline copy</span>{/if}
      {#each open.locks as l (l.name)}<span class="chip rec"><i class="dot-rec"></i> {l.mine ? 'You are' : `${l.name} is`} recording</span>{/each}
      {#if open.news.length}<span class="chip">{open.news.length} new since you were here</span>{/if}
    </div>

    <ul class="tracks" aria-label="Tracks">
      {#each song.tracks as t (t.id)}
        <li class="track" class:muted={t.mute}>
          <button class="track-row" aria-expanded={ui.phone ? undefined : !!shown[t.id]} aria-haspopup={ui.phone ? 'dialog' : undefined} onclick={() => (ui.phone ? (sheet = t.id) : (shown[t.id] = !shown[t.id]))}>
            <span class="track-name">{t.name}</span>
            <span class="hint">{t.by}{t.mute ? ' · muted' : ''} · {t.clips?.length ?? 0} {t.clips?.length === 1 ? 'take' : 'takes'}</span>
            <Icon name={ui.phone ? 'chevron-right' : shown[t.id] ? 'chevron-up' : 'chevron-down'} />
          </button>
          {#if shown[t.id] && !ui.phone}
            <ul class="takes">
              {#each takes(t) as k (k.id)}
                <li><span>{k.midi ? 'Notes' : k.passes ? `${k.passes} passes` : 'Take'} · {k.by}</span> <span class="hint">{time(k.at)} for {time(k.len)}</span></li>
              {:else}
                <li class="empty">Nothing recorded.</li>
              {/each}
            </ul>
          {/if}
        </li>
      {:else}
        <li class="empty">No tracks yet.</li>
      {/each}
    </ul>

    <SongNotes {open} />

    <section class="song-chat" aria-label="Song chat">
      <h3><Icon name="message-square" /> Song chat</h3>
      <ul class="found">
        {#each chat?.messages ?? [] as m (m.key)}<li><b>{m.name}</b> <Linked text={m.text} /></li>{:else}<li class="empty">No messages about this song yet.</li>{/each}
      </ul>
      <form class="search" onsubmit={sendChat}>
        <input bind:value={text} aria-label="Message about this song" placeholder="Message about this song" autocomplete="off" enterkeyhint="send" />
        <button class="primary" type="submit" disabled={!text.trim()}>Send</button>
      </form>
    </section>
  {/if}
</div>

{#if ui.phone && sheeted}
  <!-- a phone's track: its takes in a bottom sheet, rows a finger can hit -->
  <Sheet label={sheeted.name} onclose={() => (sheet = null)}>
    <h2 class="sheet-title">{sheeted.name}</h2>
    <p class="hint">{sheeted.by}{sheeted.mute ? ' · muted' : ''} · {sheeted.clips?.length ?? 0} {sheeted.clips?.length === 1 ? 'take' : 'takes'}</p>
    <ul class="takes sheet-takes">
      {#each takes(sheeted) as k (k.id)}
        <li><span>{k.midi ? 'Notes' : k.passes ? `${k.passes} passes` : 'Take'} · {k.by}</span> <span class="hint">{time(k.at)} for {time(k.len)}</span></li>
      {:else}
        <li class="empty">Nothing recorded.</li>
      {/each}
    </ul>
  </Sheet>
{/if}

<style>
  .song-head { display: flex; align-items: center; gap: 8px; padding: 8px; }
  .song-head h2 { font-size: 17px; margin: 0; overflow-wrap: anywhere; }
  .transport { display: flex; align-items: center; gap: 12px; padding: 8px 12px; }
  .round { width: 52px; height: 52px; border-radius: 50%; display: grid; place-items: center; flex: none; }
  .playhead { flex: 1; min-width: 0; height: var(--tap); accent-color: var(--accent); }
  .lcd { font-variant-numeric: tabular-nums; font-size: 13px; color: var(--muted); flex: none; }
  .track { background: var(--bg-2); border-radius: 10px; margin: 8px; list-style: none; }
  .tracks { padding: 0; margin: 0; }
  .track.muted { opacity: 0.6; }
  .track-row { display: grid; grid-template-columns: 1fr auto; grid-template-areas: 'n c' 'm c'; width: 100%; min-height: 52px; align-items: center; text-align: left; background: none; padding: 4px 12px; }
  .track-name { grid-area: n; font-weight: 600; overflow-wrap: anywhere; }
  .track-row .hint { grid-area: m; }
  .track-row :global(svg) { grid-area: c; }
  .takes { list-style: none; margin: 0; padding: 0 12px 8px; display: grid; gap: 4px; }
  .takes li { display: flex; justify-content: space-between; gap: 8px; }
  .dot-rec { width: 8px; height: 8px; border-radius: 50%; background: #ed4245; display: inline-block; }
  .warn { color: #f0b232; }
  .song-chat { padding-bottom: 8px; }
  .song-chat h3 { display: flex; align-items: center; gap: 6px; }
  .sheet-takes li { min-height: var(--tap); align-items: center; }
  /* tablets and touch screens: a finger-sized transport, playhead and track rows */
  @media (pointer: coarse) {
    .round { width: 56px; height: 56px; }
    .playhead { height: 56px; }
    .track-row { min-height: 56px; }
  }
</style>
