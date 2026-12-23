<script>
  import Segments from './ui/Segments.svelte';
  import { partied, partyKey } from './effects.svelte.js';
  // An open song (#1134): the mix with a playhead, its tracks and takes, who is recording, and the song's chat.
  // Everything is pf-core's `JamVm.open` (the song as the room will have it); the page only draws it and plays it.
  import { untrack, onDestroy, tick } from 'svelte';
  import { core, send, myVoice } from './core.svelte.js';
  import { player, use, play, pause, release, seek, want, toggleLoop, toggleClick } from './jam-play.svelte.js';
  import Timeline from './Timeline.svelte';
  import { ui, joinVoice } from './page.svelte.js';
  import { rec, stop as stopTake } from './record.svelte.js';
  import Recorder from './Recorder.svelte';
  import Icon from './Icon.svelte';
  import SpaceBanner from './ui/SpaceBanner.svelte';
  import Linked from './Linked.svelte';
  import MessageMenu from './MessageMenu.svelte';
  import PollCard from './PollCard.svelte';
  import TypingLine from './TypingLine.svelte';
  import { typer, reader } from './chatting.js';
  import { longpress } from './longpress.js';
  import SongNotes from './SongNotes.svelte';
  import { notesView, toggleNotes, sidePanel, showSide, songNotes } from './jam-notes.svelte.js';

  let { onback } = $props();
  const RATE = 48000;
  const open = $derived(core.jam.open);
  const song = $derived(open?.song);
  const chat = $derived(core.chat.songs.find((c) => c.name === `jam:${open?.id}`));
  const time = (s) => `${Math.floor(s / 60)}:${(s % 60).toFixed(1).padStart(4, '0')}`;
  const spb = $derived(((song?.beats || 4) * 60) / (song?.bpm || 120));
  const barBeat = $derived(`${Math.floor(player.pos / spb + 1e-6) + 1}.${Math.floor((player.pos % spb) / (spb / (song?.beats || 4)) + 1e-6) + 1}`);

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

  const reading = reader();
  $effect(() => {
    if (desk && sidePanel.tab !== 'chat') return reading.leave();
    if (chat && ui.visible) reading.see(chat);
  });

  const desk = $derived(!ui.phone); // a computer (and a wide tablet): one header row, the timeline, a panel beside it
  let zoom = $state(1);
  const openNotes = $derived(song ? songNotes(song).filter((n) => !n.done).length : 0);
  const TABS = [
    ['notes', 'Notes'],
    ['chat', 'Chat'],
    ['lyrics', 'Lyrics']
  ];

  // the sidebar's Chat row: down to the song's chat (a computer types there at once; a phone's keyboard waits for a tap)
  let chatBox = $state();
  $effect(() => {
    if (ui.songChat !== open?.id) return;
    if (desk && sidePanel.tab !== 'chat') return showSide('chat'); // then again, with the chat there
    if (!chatBox) return;
    ui.songChat = '';
    tick().then(() => {
      chatBox?.scrollIntoView();
      if (!ui.phone) chatBox?.querySelector('input').focus({ preventScroll: true });
    });
  });

  // the song's own voice channel: talk while you listen (core's `voices` says who's in it)
  const talking = $derived(core.jam.voices?.[open?.id] ?? []);
  const inVoice = $derived(myVoice() === `jam:${open?.id}`);
  async function talk() {
    if (inVoice) return send('leaveJamVoice');
    await joinVoice(`jam:${open.id}`);
  }

  onDestroy(release); // leaving the tab or the song stops the mix (it would play over the call) and frees its takes
  let text = $state('');
  const typed = typer();
  let actions = $state(null); // the message whose menu is open
  function actionsFor(m, el) {
    el.focus({ preventScroll: true }); // the sheet gives the focus back to the message
    actions = m;
  }
  const sendChat = (e) => {
    e.preventDefault();
    if (!text.trim()) return;
    send('sendChat', { channel: `jam:${open.id}`, text: text.trim() });
    text = '';
  };
</script>

{#snippet songChat()}
  <section class="song-chat" aria-label="Song chat" bind:this={chatBox}>
    {#if !desk}<h3><Icon name="message-square" /> Song chat</h3>{/if}
    <ul class="found">
      {#each chat?.messages ?? [] as m (m.key)}
        {#if m.system}
          <li class="system">{m.text}</li>
        {:else}
          <li class="msg" class:beth={partied.has(partyKey(m.id))} tabindex="-1" use:longpress={(el) => actionsFor(m, el)}>
            <b>{m.name}</b>
            {#if m.poll}<PollCard {m} channel={chat.name} />{:else}<Linked text={m.text} />{/if}
            <button type="button" class="tools-toggle icon" aria-label="Message actions" onclick={(e) => actionsFor(m, e.currentTarget.closest('li'))}><Icon name="ellipsis" /></button>
          </li>
        {/if}
      {:else}
        <li class="empty">No messages about this song yet.</li>
      {/each}
    </ul>
    <TypingLine names={chat?.typing} />
    <form class="search" onsubmit={sendChat}>
      <input bind:value={text} oninput={(e) => typed(`jam:${open.id}`, e.currentTarget.value)} aria-label="Message about this song" placeholder="Message about this song" autocomplete="off" enterkeyhint="send" />
      <button class="primary" type="submit" disabled={!text.trim()}>Send</button>
    </form>
  </section>
  {#if actions}<MessageMenu m={actions} channel={chat?.name} onclose={() => (actions = null)} onunread={reading.hold} />{/if}
{/snippet}

<div class="song" class:desk data-song={open.id}>
  <div class="bar">
    <header class="song-head">
      <button class="icon" aria-label="Back to songs" onclick={onback}><Icon name="chevron-left" /></button>
      <div class="song-id">
        <h2>{song?.name ?? '…'}</h2>
        {#if song}<p class="hint">{song.by} · {song.bpm} bpm · {song.beats || 4}/4{song.key ? ` · Key ${song.key}` : ''}</p>{/if}
      </div>
    </header>
    {#if song}
      <div class="transport" role="group" aria-label="Transport">
        <button class="icon to-start" aria-label="Back to the start" onclick={() => seek(player.loopOn && player.loop ? player.loop[0] : 0)}><Icon name="skip-back" /></button>
        <button class="primary round" aria-label={player.playing || player.loading ? 'Pause' : 'Play'} onclick={() => (rec.state === 'recording' ? stopTake() : player.playing || player.loading ? pause() : play())}>
          <Icon name={player.playing || player.loading ? 'pause' : 'play'} />
        </button>
        <div class="lcd">
          <span><b class="barbeat">{barBeat}</b><small>Bar · beat</small></span>
          <span><b class="clock">{time(player.pos)}</b><small>Time</small></span>
        </div>
        <button class="icon mode" aria-label="Loop" title="Loop the cycle on the ruler" aria-pressed={player.loopOn} onclick={toggleLoop}><Icon name="repeat" /></button>
        <button class="icon mode" aria-label="Click" title="The metronome: only you hear it" aria-pressed={player.click} onclick={toggleClick}><Icon name="metronome" /></button>
      </div>
      <div class="tools">
        <div class="jam-voice">
          <button class="chip" aria-pressed={inVoice} title={talking.length ? `In it: ${talking.join(', ')}` : 'Talk while you listen'} onclick={talk}
            ><Icon name={inVoice ? 'phone-down' : 'volume-2'} /> <span class="label">{inVoice ? 'Leave jam voice' : core.people.elsewhere === `jam:${open.id}` ? 'Join here' : 'Join jam voice'}</span></button
          >
          <span class="hint" class:idle={!talking.length}>{talking.length ? `In it: ${talking.join(', ')}` : 'Talk while you listen'}</span>
        </div>
        <button class="chip show-notes" aria-pressed={!notesView.hidden} onclick={toggleNotes} title="Pins and flags on the timeline, on this device only"><Icon name="message-square" /> {notesView.hidden ? 'Notes hidden' : 'Notes'}{openNotes ? ` · ${openNotes}` : ''}</button>
        <button class="chip zoom-btn" aria-label="Zoom out" disabled={zoom <= 1} onclick={() => (zoom = Math.max(1, zoom / 2))}>−</button>
        <button class="chip zoom-btn" aria-label="Zoom in" disabled={zoom >= 16} onclick={() => (zoom *= 2)}>+</button>
        {#if desk}<button class="icon side-toggle" aria-label="Notes, chat and lyrics panel" aria-pressed={!!sidePanel.tab} onclick={() => showSide(sidePanel.tab ? '' : 'notes')}><Icon name="panel-right" /></button>{/if}
      </div>
    {/if}
  </div>
  <SpaceBanner />

  {#if !song}
    <p class="empty" role="status">{core.jam.status ?? 'Opening…'}</p>
  {:else}
    <Recorder {open} />
    {#if player.loading}<p class="hint" role="status">Loading the takes…</p>{/if}
    {#if player.error}<p class="hint warn" role="alert">{player.error}</p>{/if}

    {#if open.offline || open.locks.length || open.news.length}
      <div class="chips-row" aria-label="Song state">
        {#if open.offline}<span class="chip">Offline copy</span>{/if}
        {#each open.locks as l (l.name)}<span class="chip rec"><i class="dot-rec"></i> {l.mine ? 'You are' : `${l.name} is`} recording</span>{/each}
        {#if open.news.length}<span class="chip">{open.news.length} new since you were here</span>{/if}
      </div>
    {/if}

    <div class="body">
      <div class="lanes"><Timeline {song} {zoom} /></div>
      {#if !desk}
        <SongNotes {open} />
        {@render songChat()}
      {:else if sidePanel.tab}
        <aside class="side" aria-label="Notes, chat and lyrics">
          <div class="side-head">
            <Segments class="side-tabs" label="Panel" options={TABS.map(([k, words]) => [k, k === 'chat' && chat?.unread ? `${words} · ${chat.unread}` : words])} value={sidePanel.tab} pick={showSide} />
            <button class="icon" aria-label="Close the panel" onclick={() => showSide('')}><Icon name="x" /></button>
          </div>
          {#if sidePanel.tab === 'chat'}{@render songChat()}{:else}<SongNotes {open} part={sidePanel.tab} />{/if}
        </aside>
      {/if}
    </div>
  {/if}
</div>

<style>
  .bar { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 4px 8px; padding: 6px 8px; flex: none; }
  .song-head { display: flex; align-items: center; gap: 4px; min-width: 0; flex: 1 1 140px; }
  .song-id { min-width: 0; }
  .song-head h2 { font-size: 16px; margin: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .song-head .hint { margin: 0; font-size: 12px; white-space: nowrap; }
  .transport, .tools, .jam-voice { display: flex; align-items: center; gap: 4px; }
  .jam-voice { min-width: 0; }
  .jam-voice button, .show-notes { display: inline-flex; align-items: center; justify-content: center; gap: 6px; min-width: var(--tap); white-space: nowrap; }
  .jam-voice .hint { margin: 0; max-width: 130px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .jam-voice .idle { position: absolute; width: 1px; height: 1px; clip-path: inset(50%); }
  .show-notes[aria-pressed='true'] { border-color: var(--accent); }
  .zoom-btn { min-width: var(--tap); }
  .round { width: 48px; height: 48px; border-radius: 50%; display: grid; place-items: center; flex: none; }
  .to-start, .mode, .side-toggle { width: var(--tap); height: var(--tap); display: grid; place-items: center; flex: none; }
  .mode[aria-pressed='true'], .side-toggle[aria-pressed='true'] { background: var(--accent); color: var(--on-accent, #fff); }
  .lcd { display: flex; gap: 10px; padding: 2px 10px; background: var(--bg-3); border-radius: 8px; font-variant-numeric: tabular-nums; }
  .lcd span { display: grid; text-align: center; }
  .lcd small { font-size: 12px; color: var(--muted); white-space: nowrap; }
  .clock { min-width: 4.5em; }
  .dot-rec { width: 8px; height: 8px; border-radius: 50%; background: var(--red); display: inline-block; }
  .warn { color: var(--led-amber-text); }
  .song-chat { padding-bottom: 8px; }
  .found li.system { color: var(--muted); font-size: 12px; }
  .song-chat h3 { display: flex; align-items: center; gap: 6px; }
  .song-chat :is(h3, li, .search) { padding-inline: 12px; }
  /* a phone: the name, then the transport, then the rest, each on its own row */
  .song:not(.desk) :is(.song-head, .transport, .tools) { flex: 1 0 100%; }
  .song:not(.desk) .bar { padding-inline: 12px; } /* one left edge with the notes and chat under it */
  .song:not(.desk) .lcd { gap: 6px; padding-inline: 6px; }
  /* a wider font (Linux) or a longer count: Join jam voice gives way, nothing leaves the screen */
  .song:not(.desk) :is(.jam-voice button, .show-notes) { padding-inline: 8px; }
  .song:not(.desk) .jam-voice button { min-width: var(--tap); max-width: 100%; }
  .song:not(.desk) .jam-voice .label { overflow: hidden; text-overflow: ellipsis; }
  .song:not(.desk) .lanes { display: contents; }
  @media (max-width: 359px) {
    .song:not(.desk) .jam-voice .label { position: absolute; width: 1px; height: 1px; clip-path: inset(50%); }
    .song:not(.desk) .lcd small { display: none; }
    .song:not(.desk) .bar { padding-inline: 8px; }
    .song:not(.desk) .clock { min-width: 3.8em; }
  }
  /* a computer: the page doesn't scroll; the timeline takes what's left, the panel beside it */
  .desk { flex: 1; min-height: 0; display: flex; flex-direction: column; container-type: inline-size; }
  .desk .tools { margin-left: auto; }
  .desk .body { flex: 1; min-height: 0; display: flex; border-top: 1px solid var(--bg-3); }
  .desk .lanes { flex: 1; min-width: 0; min-height: 0; display: flex; flex-direction: column; }
  .side { width: 280px; flex: none; min-height: 0; display: flex; flex-direction: column; border-left: 1px solid var(--bg-3); }
  .side-head { display: flex; align-items: center; justify-content: space-between; padding-right: 4px; }
  .side :global(.notes), .side .song-chat { flex: 1; min-height: 0; overflow-y: auto; }
  .side .song-chat { display: flex; flex-direction: column; }
  .side .song-chat ul { flex: 1; min-height: 0; overflow-y: auto; }
  @container (max-width: 1099px) {
    .jam-voice .label { position: absolute; width: 1px; height: 1px; clip-path: inset(50%); }
  }
  /* narrow: the name and the tools on top, the transport under them: never a third row */
  @container (max-width: 699px) {
    .transport { order: 1; flex: 1 0 100%; justify-content: center; }
  }
  /* a narrow window: the panel under the timeline */
  @media (min-width: 1200px) { .side { width: 320px; } }
  @media (max-width: 999px) {
    .desk .body { flex-direction: column; }
    .side { width: auto; height: max(232px, calc(100% - 520px)); border-left: 0; border-top: 1px solid var(--bg-3); }
  }
  /* tablets and touch screens: a finger-sized transport */
  @media (pointer: coarse) { .round { width: 52px; height: 52px; } }
</style>
