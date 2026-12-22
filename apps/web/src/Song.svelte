<script>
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
  import SongNotes from './SongNotes.svelte';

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

  $effect(() => {
    if (chat?.unread && ui.visible) send('markRead', { channel: chat.name });
  });

  // the sidebar's Chat row: down to the song's chat (a computer types there at once; a phone's keyboard waits for a tap)
  let chatBox = $state();
  $effect(() => {
    if (!chatBox || ui.songChat !== open?.id) return;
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
  const sendChat = (e) => {
    e.preventDefault();
    if (!text.trim()) return;
    send('sendChat', { channel: `jam:${open.id}`, text: text.trim() });
    text = '';
  };
</script>

<div class="song" data-song={open.id}>
  <header class="song-head">
    <button class="icon" aria-label="Back to songs" onclick={onback}><Icon name="chevron-left" /></button>
    <div>
      <h2>{song?.name ?? '…'}</h2>
      {#if song}<p class="hint">{song.by} · {song.bpm} bpm</p>{/if}
    </div>
  </header>
  <SpaceBanner />

  {#if !song}
    <p class="empty" role="status">{core.jam.status ?? 'Opening…'}</p>
  {:else}
    <div class="transport" role="group" aria-label="Transport">
      <button class="icon to-start" aria-label="Back to the start" onclick={() => seek(player.loopOn && player.loop ? player.loop[0] : 0)}><Icon name="skip-back" /></button>
      <button class="primary round" aria-label={player.playing || player.loading ? 'Pause' : 'Play'} onclick={() => (rec.state === 'recording' ? stopTake() : player.playing || player.loading ? pause() : play())}>
        <Icon name={player.playing || player.loading ? 'pause' : 'play'} />
      </button>
      <div class="lcd">
        <span><b class="barbeat">{barBeat}</b><small>Bar · beat</small></span>
        <span><b class="clock">{time(player.pos)}</b><small>Time</small></span>
        <span><b>{song.bpm}</b><small>BPM</small></span>
        <span><b>{song.beats || 4}/4</b><small>Meter</small></span>
      </div>
      <button class="icon mode" aria-label="Loop" title="Loop the cycle on the ruler" aria-pressed={player.loopOn} onclick={toggleLoop}><Icon name="repeat" /></button>
      <button class="icon mode" aria-label="Click" title="The metronome: only you hear it" aria-pressed={player.click} onclick={toggleClick}><Icon name="metronome" /></button>
    </div>
    <Recorder {open} />
    {#if player.loading}<p class="hint" role="status">Loading the takes…</p>{/if}
    {#if player.error}<p class="hint warn" role="alert">{player.error}</p>{/if}

    <div class="chips-row" aria-label="Song state">
      {#if open.offline}<span class="chip">Offline copy</span>{/if}
      {#each open.locks as l (l.name)}<span class="chip rec"><i class="dot-rec"></i> {l.mine ? 'You are' : `${l.name} is`} recording</span>{/each}
      {#if open.news.length}<span class="chip">{open.news.length} new since you were here</span>{/if}
    </div>

    <div class="jam-voice">
      <button class="chip" aria-pressed={inVoice} onclick={talk}><Icon name={inVoice ? 'phone-down' : 'volume-2'} /> {inVoice ? 'Leave song voice' : 'Join song voice'}</button>
      <span class="hint">{talking.length ? `In it: ${talking.join(', ')}` : 'Talk while you listen'}</span>
    </div>

    <Timeline {song} />

    <SongNotes {open} />

    <section class="song-chat" aria-label="Song chat" bind:this={chatBox}>
      <h3><Icon name="message-square" /> Song chat</h3>
      <ul class="found">
        {#each chat?.messages ?? [] as m (m.key)}<li class:system={m.system}>{#if m.system}{m.text}{:else}<b>{m.name}</b> <Linked text={m.text} />{/if}</li>{:else}<li class="empty">No messages about this song yet.</li>{/each}
      </ul>
      <form class="search" onsubmit={sendChat}>
        <input bind:value={text} aria-label="Message about this song" placeholder="Message about this song" autocomplete="off" enterkeyhint="send" />
        <button class="primary" type="submit" disabled={!text.trim()}>Send</button>
      </form>
    </section>
  {/if}
</div>

<style>
  .found li.system { color: var(--muted); font-size: 12px; }
  .song-head { display: flex; align-items: center; gap: 8px; padding: 8px; }
  .song-head h2 { font-size: 17px; margin: 0; overflow-wrap: anywhere; }
  .transport { display: flex; align-items: center; gap: 12px; padding: 8px 12px; }
  .jam-voice { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; padding: 0 12px 8px; }
  .jam-voice button { display: inline-flex; align-items: center; gap: 6px; }
  .jam-voice .hint { margin: 0; }
  .round { width: 52px; height: 52px; border-radius: 50%; display: grid; place-items: center; flex: none; }
  .transport { flex-wrap: wrap; justify-content: center; gap: 8px; }
  .to-start, .mode { width: var(--tap); height: var(--tap); display: grid; place-items: center; flex: none; }
  .mode[aria-pressed='true'] { background: var(--accent); color: var(--on-accent, #fff); }
  .lcd { display: flex; gap: 12px; padding: 4px 12px; background: var(--bg-3); border-radius: 8px; font-variant-numeric: tabular-nums; }
  .lcd span { display: grid; text-align: center; }
  .lcd small { font-size: 12px; color: var(--muted); }
  .clock { min-width: 4.5em; }
  /* a phone: the display on its own row under the keys */
  @media (max-width: 500px) { .lcd { order: 9; width: 100%; justify-content: space-around; } }
  .dot-rec { width: 8px; height: 8px; border-radius: 50%; background: #ed4245; display: inline-block; }
  .warn { color: #f0b232; }
  .song-chat { padding-bottom: 8px; }
  .song-chat h3 { display: flex; align-items: center; gap: 6px; }
  .song-chat :is(h3, li, .search) { padding-inline: 12px; }
  /* tablets and touch screens: a finger-sized transport */
  @media (pointer: coarse) { .round { width: 56px; height: 56px; } }
</style>
