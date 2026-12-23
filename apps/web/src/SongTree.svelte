<script>
  // The songs in the sidebar and the phone drawer (#631): each with its Chat and Jam voice under it. What starts open,
  // the counts, who is in voice and what the arrow keys do are pf-core's (`jam::tree`, as the desktop app's).
  import { core, session, send, myVoice, notice, put, songTree, songKey } from './core.svelte.js';
  import { ui, joinVoice } from './page.svelte.js';
  import { rec } from './record.svelte.js';
  import VoiceList from './VoiceList.svelte';
  import Icon from './Icon.svelte';

  let { inSong = false, onpick } = $props(); // inSong: the open song is in the main column; onpick: a song or chat was opened

  // the songs you opened or closed yourself, kept on this device (a song's id is its room's)
  const key = $derived(`jamTree:${session.url}`);
  const kept = (k) => {
    try {
      return JSON.parse(localStorage[k] ?? '{}');
    } catch {
      return {};
    }
  };
  let changed = $state(0);
  const fold = $derived((changed, kept(key)));
  const setFold = (id, open) => (put(key, JSON.stringify({ ...kept(key), [id]: open })), changed++);
  const nv = $derived(core.notifyVm);
  const muted = $derived(core.chat.songs.filter((c) => nv.muted != null || nv.channels[c.name]?.muted != null).map((c) => c.name));
  const tree = $derived((core.jam, core.chat, core.people, songTree(fold, muted)));

  let cursor = $state(''); // the row Tab lands on (`song:<id>`, `chat:<id>`, `voice:<id>`); the arrows move it
  const tabRow = $derived.by(() => {
    const [kind, id] = cursor.split(':');
    const s = tree.find((s) => s.id === id) ?? tree[0];
    return s ? `${s.id === id && s.expanded ? kind : 'song'}:${s.id}` : '';
  });
  const at = (row) => ({ role: 'treeitem', tabindex: tabRow === row ? 0 : -1, onfocus: () => (cursor = row), 'data-row': row });

  function openSong(id, chat) {
    if (core.jam.open?.id !== id) {
      if (rec.state) return notice('Stop the take first, then open another song.');
      send('jam', { Open: id });
    }
    ui.songChat = chat ? id : '';
    ui.tab = 'jams';
    ui.jam = true;
    ui.call = false;
    onpick?.();
  }
  const voice = (id) => (myVoice() === `jam:${id}` ? send('leaveJamVoice') : joinVoice(`jam:${id}`));
  function keys(e) {
    const dir = { ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right' }[e.key];
    const items = [...e.currentTarget.querySelectorAll('[role="treeitem"]')];
    const i = items.indexOf(e.target); // a friend's row inside the tree takes its own keys
    if (!dir || i < 0 || e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    e.preventDefault();
    const step = songKey(fold, muted, i, dir);
    if (step?.fold !== undefined) setFold(step.fold, step.open);
    else if (step) items[step.to]?.focus();
  }
  const said = (s, mentions, unread) => (mentions ? `, ${mentions} mentioning you` : unread ? ', unread' : '');
</script>

<!-- svelte-ignore a11y_interactive_supports_focus (the rows take the focus) -->
<div class="song-tree" role="tree" aria-label="Songs" onkeydown={keys}>
  {#each tree as s (s.id)}
    <div class="song-node" data-node={s.id}>
      <div class="song-line">
        <button class="icon fold" tabindex="-1" aria-label={`${s.expanded ? 'Close' : 'Open'} ${s.name}'s chat and voice`} onclick={() => setFold(s.id, !s.expanded)}><Icon name={s.expanded ? 'chevron-down' : 'chevron-right'} /></button>
        <button
          {...at(`song:${s.id}`)}
          class="chan song-item"
          class:here={inSong && core.jam.open?.id === s.id}
          class:unread={s.news || s.unread}
          aria-level="1"
          aria-expanded={s.expanded}
          aria-selected={core.jam.open?.id === s.id}
          aria-label={s.name + (s.expanded ? (s.news ? ', changed since you looked' : '') : said(s, s.mentions, s.news || s.unread) + (s.voice.length ? `, ${s.voice.length} in jam voice` : ''))}
          onclick={() => openSong(s.id, false)}
        >
          <span class="song-title">{s.name}</span>
          <span class="jam-count" aria-hidden="true">{core.jam.songs.find((x) => x.id === s.id)?.tracks}</span>
          {#if !s.expanded}
            {#if s.voice.length}<span class="in-count"><Icon name="volume-2" /> {s.voice.length}</span>{/if}
            {#if s.mentions}<span class="badge">{s.mentions}</span>{:else if s.unread}<i class="song-dot"></i>{/if}
          {/if}
        </button>
      </div>
      {#if s.expanded}
        <button {...at(`chat:${s.id}`)} class="chan sub song-chat-row" class:unread={s.unread} aria-level="2" aria-selected="false" aria-label={`${s.name} chat${said(s, s.mentions, s.unread)}`} onclick={() => openSong(s.id, true)}>
          <Icon name="message-square" /> Chat
          {#if s.mentions}<span class="badge">{s.mentions}</span>{:else if s.unread}<i class="song-dot"></i>{/if}
        </button>
        <button {...at(`voice:${s.id}`)} class="chan sub song-voice-row" class:here={s.here} aria-level="2" aria-selected="false" aria-label={`${s.here ? 'Leave' : 'Join'} ${s.name} jam voice`} onclick={() => voice(s.id)}>
          <Icon name="volume-2" /> Jam voice
        </button>
        {#if s.voice.length}<div class="song-people"><VoiceList channel={`jam:${s.id}`} /></div>{/if}
      {/if}
    </div>
  {/each}
</div>

<style>
  .song-line { display: flex; align-items: center; }
  .fold { flex: none; width: 28px; min-height: 28px; padding: 0; display: grid; place-items: center; background: none; color: var(--muted); }
  .fold :global(svg), .chan :global(svg) { width: 16px; height: 16px; flex: none; }
  .song-item { flex: 1; min-width: 0; padding-left: 4px; }
  .song-title { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .sub { padding-left: 36px; }
  .song-people { padding-left: 24px; }
  .in-count { margin-left: auto; display: inline-flex; align-items: center; gap: 2px; font-size: 12px; font-weight: 400; color: var(--muted); flex: none; }
  .jam-count { margin-left: auto; order: 1; flex: none; padding: 0 6px; border-radius: var(--r-md); background: var(--bg-3); color: var(--muted); font-size: var(--fs-xs); font-weight: 400; font-variant-numeric: tabular-nums; }
  .song-dot { margin-left: auto; flex: none; width: 8px; height: 8px; border-radius: 50%; background: var(--fg); }
  .in-count + .song-dot, .in-count + .badge { margin-left: 0; }
  /* phones and touch screens: finger-sized rows and arrow */
  @media (max-width: 700px), (pointer: coarse) {
    .fold { width: 44px; min-height: 44px; }
    .jam-count { font-size: 12px; } /* the phone floor */
    .chan { min-height: var(--tap); }
    .sub { padding-left: 48px; }
  }
</style>
