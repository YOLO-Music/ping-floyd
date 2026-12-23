<script>
  import Rename from './ui/Rename.svelte';
  import Question from './ui/Question.svelte';
  // The room. A computer shows the rail, the channels, the conversation and the people side by side. A phone (like
  // Discord's mobile app) shows one tab at a time under a top bar, with the rail and channels in a drawer (web.md).
  import { tick, untrack } from 'svelte';
  import { core, session, send, notifyChange, me, myVoice, join, saved, forgetRoom, looks, titleOf, iphone, speaker, setSpeaker, camera, stopSounds, share } from './core.svelte.js';
  import { ui, joinVoice, channelName, voiceIcon, showInbox } from './page.svelte.js';
  import EarsPop from './EarsPop.svelte';
  import PersonCard from './PersonCard.svelte';
  import { copyLink } from './clip.js';
  import Chat from './Chat.svelte';
  import Inbox from './Inbox.svelte';
  import { draftOf, renameDraft } from './drafts.svelte.js';
  import Voice from './Voice.svelte';
  import People from './People.svelte';
  import Sheet from './ui/Sheet.svelte';
  import Mixer from './Mixer.svelte';
  import Soundboard from './Soundboard.svelte';
  import Saved from './Saved.svelte';
  import NotifySheet from './NotifySheet.svelte';
  import Settings from './Settings.svelte';
  import Jams from './Jams.svelte';
  import ShareSheet from './ShareSheet.svelte';
  import Camera from './Camera.svelte';
  import Cues from './Cues.svelte';
  import AutoLevel from './AutoLevel.svelte';
  import LiteRooms from './LiteRooms.svelte';
  import WhatsNew from './WhatsNew.svelte';
  import { lite, dropLite, markRead } from './lite.svelte.js';
  import Ring from './Ring.svelte';
  import Invited from './Invited.svelte';
  import SongTree from './SongTree.svelte';
  import RoomFace from './RoomFace.svelte';
  import Avatar from './Avatar.svelte';
  import { badgeOf, nameOf } from './me.js';
  import VoiceList from './VoiceList.svelte';
  import ShareStage from './ShareStage.svelte';
  import Icon from './Icon.svelte';
  import { longpress } from './longpress.js';
  import { invite, copyInvite } from './invite.svelte.js';

  const self = $derived(me());
  const here = $derived(myVoice());
  $effect(() => {
    if (self?.deafened) stopSounds(); // Deafen stops the soundboard
  });
  let mixer = $state(false);
  let jams = $state(false); // a computer's Jams, in a sheet (phones have the tab)
  let sharing = $state(false);
  let board = $state(false);
  let cam = $state(false); // the camera dialog
  // a reconnect drops us out of voice for a moment and the page puts us back: the sheets stay open through it
  $effect(() => {
    if (here) return;
    const t = setTimeout(() => (mixer = board = sharing = cam = false), 3000); // a moment out of voice is a reconnect, not a leave
    return () => clearTimeout(t);
  });
  // a friend in our channel whose call isn't up yet: the voice bar turns amber
  const connecting = $derived(!!here && core.people.members.some((m) => !m.isMe && !m.ghost && m.voice === here && !core.room.call.up.includes(m.callId)));
  const channels = $derived(core.chat.channels);
  const news = $derived(channels.some((c) => c.unread > 0) || core.inbox.unread > 0);
  const inbox = $derived(ui.view.kind === 'dm');
  function openInbox() {
    showInbox(ui.phone ? null : ui.dm);
    closeDrawer();
  }
  const nv = $derived(core.notifyVm);
  // amber while the channel (or the room) is muted (#998); a muted channel never looks unread
  const muted = (name) => nv.muted != null || nv.channels[name]?.muted != null;
  const roomMuted = $derived(ui.view.kind === 'channel' && muted(ui.view.name));

  // a computer's main column is the call, the open song or the conversation: picking any conversation shows it
  $effect(() => {
    ui.view;
    ui.call = false;
    ui.jam = false;
  });
  const calling = $derived(!ui.phone && ui.call && !!(here || ui.preview));
  const onCall = $derived(calling || (ui.phone && ui.tab === 'voice')); // the call is what's on screen
  const inSong = $derived(!ui.phone && ui.jam && !!core.jam.open && !calling);
  $effect(() => {
    if (calling) ui.jam = false;
  });
  // a song opened from the sheet moves to the main column
  const opened = $derived(core.jam.open?.id);
  $effect(() => {
    if (opened && untrack(() => jams)) {
      jams = false;
      ui.jam = true;
      ui.call = false;
    }
  });
  function jamRoom() {
    if (inSong) return (ui.jam = false);
    if (!core.jam.open) return (jams = true);
    ui.jam = true;
    ui.call = false;
  }
  // its chat view keeps the call's controls in the sidebar; the call view docks them under the tiles
  const side = $derived(!ui.phone && !!here && !calling);

  // an admin's rename (#667): the open channel, its draft and its bell follow it (the core says where it was)
  let names = [];
  $effect.pre(() => {
    const now = channels.map((c) => c.name);
    for (const { name, was } of channels) {
      // `was`: every earlier name, oldest first, one per line: the latest we still hold (as the desktop's `moves`)
      const from = !names.includes(name) && was?.split('\n').findLast((n) => names.includes(n));
      if (!from) continue;
      untrack(() => {
        renameDraft(from, name);
        notifyChange('rename', { url: session.url, from, to: name });
        if (ui.view.kind === 'channel' && ui.view.name === from) ui.view = { kind: 'channel', name };
      });
    }
    names = now;
  });
  // renaming in place (ADR-027): a field where the name was; Enter or tapping away saves, Escape cancels, empty keeps
  let renaming = $state(null); // { voice, name }
  let channelMenu = $state(null); // a text channel's menu (admins)
  async function rename(voice, name) {
    channelMenu = voiceMenu = null;
    await tick(); // the menu hands focus back first
    renaming = { voice, name };
  }
  // a channel that's gone (or none picked yet): the first one
  $effect(() => {
    if (ui.view.kind === 'channel' && channels.length && !channels.some((c) => c.name === ui.view.name)) ui.view = { kind: 'channel', name: channels[0].name };
  });

  const title = $derived(
    ui.phone && ui.tab !== 'chat' ? (ui.tab === 'voice' ? (here ? channelName(here) : 'Voice') : ui.tab === 'jams' ? 'Jams' : 'People') : inbox ? 'Direct messages' : `# ${ui.view.name}`
  );

  // --- the drawer (phones): ☰ or a swipe right from the left edge opens it; the scrim, a swipe left, Escape or a pick
  // closes it. Open, it has the focus and what's behind it is inert; closed with the focus inside, ☰ gets it back.
  let menuBtn = $state();
  let drawer = $state();
  async function openDrawer() {
    ui.drawer = true;
    await tick();
    drawer?.querySelector('button')?.focus();
  }
  function closeDrawer() {
    const inside = drawer?.contains(document.activeElement);
    ui.drawer = false;
    if (inside) tick().then(() => menuBtn?.focus());
  }
  let edge = null;
  function ontouchstart(e) {
    const t = e.touches[0];
    edge = ui.phone && (ui.drawer || t.clientX < 24) ? { x: t.clientX, y: t.clientY } : null;
  }
  function ontouchmove(e) {
    if (!edge) return;
    const t = e.touches[0],
      dx = t.clientX - edge.x;
    if (Math.abs(t.clientY - edge.y) > Math.abs(dx)) return (edge = null); // a scroll
    if (e.cancelable) e.preventDefault(); // the browser's own Back swipe must not take it
    if (!ui.drawer && dx > 40) (edge = null), openDrawer();
    else if (ui.drawer && dx < -40) (edge = null), closeDrawer();
  }
  $effect(() => {
    addEventListener('touchstart', ontouchstart, { passive: true });
    addEventListener('touchmove', ontouchmove, { passive: false });
    const esc = (e) => e.key === 'Escape' && ui.drawer && !document.querySelector('dialog:modal') && closeDrawer(); // a sheet's Escape is its own
    addEventListener('keydown', esc);
    return () => {
      removeEventListener('touchstart', ontouchstart);
      removeEventListener('touchmove', ontouchmove);
      removeEventListener('keydown', esc);
    };
  });

  // picks in the drawer (or the sidebar on a computer)
  function pickChannel(name) {
    ui.view = { kind: 'channel', name };
    ui.tab = 'chat';
    closeDrawer();
  }
  // a voice channel: in a call it switches; out of one it only previews (its Join focused on the Voice tab)
  function pickVoice(c) {
    ui.jam = false;
    if (here) send('setVoice', c);
    else ui.preview = c;
    ui.tab = 'voice';
    ui.call = true;
    closeDrawer();
  }
  let asking = $state(null); // { name, go }: you're in a call, so leaving this room asks first (today's)
  // desktop's words
  const unlessInCall = (text, action, go) => (myVoice() ? (asking = { text: `You're in a call. ${text}`, action, go }) : go());
  function switchRoom(r) {
    closeDrawer();
    if (r.address === session.address) return;
    unlessInCall(`Leave it and switch to ${titleOf(r.address)}?`, 'Switch', () => open(r));
  }
  function open(r) {
    dropLite(r.address); // its background session must be gone before we join it ourselves
    try {
      join(r.address, localStorage.name ?? '', r.password ?? '');
    } catch {
      forgetRoom(r.address, false); // saved by an older app and not joinable from a browser
    }
  }
  $effect(() => {
    if (!invite.go) return; // an invite link opened while in a room (App.svelte has the rest)
    invite.go = false;
    const { room, password } = invite.now;
    untrack(() => switchRoom({ address: room, password: password || saved.rooms.find((r) => r.address === room)?.password }));
  });
  function leaveRoom() {
    closeDrawer();
    unlessInCall('Leave it and the room?', 'Leave room', () => send('leave'));
  }
  // a room's menu in the rail (a long press or right-click; today's menu.ts roomItems, less what the web can't do yet)
  let roomMenu = $state(null); // { room, forgetting }
  let voiceMenu = $state(null); // a voice channel's menu in the drawer
  const markOther = (address) => ((roomMenu = null), markRead(address));
  const markRoomRead = () => {
    channels.forEach((c) => c.unread && send('markRead', { channel: c.name }));
    core.chat.dms.forEach((d) => d.unread && send('readDm', { with: d.with }));
  };
  function forget(r) {
    roomMenu = null;
    forgetRoom(r.address);
    if (r.address === session.address) send('leave'); // Forget asked already
  }

  // the message box on a phone or a tablet: the app fits above the keyboard (iPhone Safari doesn't shrink the page for it, and scrolls
  // the page up to show the box: pinned back to the top, else the top bar is off screen and the box sits at the top)
  let height = $state(null);
  $effect(() => {
    const vv = window.visualViewport;
    if (!vv || !(ui.phone || matchMedia('(pointer: coarse)').matches) || !ui.typing) {
      height = null;
      scrollTo(0, 0); // the keyboard closed: Safari may leave the page scrolled
      return;
    }
    const fit = () => {
      height = `${vv.height}px`;
      if (vv.scale === 1) scrollTo(0, 0); // zoomed in, a pan is the user's own
    };
    fit();
    vv.addEventListener('resize', fit);
    vv.addEventListener('scroll', fit);
    return () => {
      vv.removeEventListener('resize', fit);
      vv.removeEventListener('scroll', fit);
    };
  });

  // ⋯ (Pinned messages, Mentions) and Search
  let more = $state(null); // null | 'menu' | 'pins' | 'mentions'
  let searching = $state(false);
  let q = $state('');
  const pins = $derived(channels.find((c) => c.name === ui.view.name)?.pins ?? []);
  const mentions = $derived(channels.flatMap((c) => c.messages.filter((m) => m.mentionsMe).map((m) => ({ ...m, channel: c.name }))));
  function showPins() {
    send('pins', { channel: ui.view.name });
    more = 'pins';
  }
  function search(e) {
    e.preventDefault();
    if (q.trim().length >= 2) send('search', { q: q.trim() });
  }
  const mic = (muted, deafened) => send('setMic', { muted, deafened });
  const tabs = [
    ['chat', 'Chat'],
    ['voice', 'Voice'],
    ['jams', 'Jams'],
    ['people', 'People']
  ];
</script>

{#snippet voiceBar(side)}
      <div class="voice-bar" class:connecting class:side class:dock={calling} role="group" aria-label={connecting ? 'Voice, connecting' : 'Voice'}>
        <button class="icon mute" aria-pressed={self.muted} aria-label={self.muted ? 'Unmute' : 'Mute'} onclick={() => mic(!self.muted, self.deafened)}><Icon name={self.muted ? 'mic-off' : 'mic'} /></button>
        <button class="icon deafen" aria-pressed={self.deafened} aria-label={self.deafened ? 'Undeafen' : 'Deafen'} onclick={() => mic(self.muted, !self.deafened)}
          ><Icon name={self.deafened ? 'headphone-off' : 'headphones'} /></button
        >
        <button class="icon cam" aria-haspopup="dialog" aria-pressed={camera.on} aria-label="Camera" onclick={() => (cam = true)}><Icon name="video" /></button>
        <button class="icon share-btn" class:live={share.on} class:dot={core.room.call.shares.length > 0} aria-haspopup="dialog" aria-pressed={share.on} aria-label="Screen share" onclick={() => (sharing = true)}
          ><Icon name="screen-share" /></button
        >
        <button class="icon board-btn" aria-haspopup="dialog" aria-label="Soundboard" onclick={() => (board = true)}><Icon name="audio-lines" /></button>
        <button class="icon mixer-btn" aria-haspopup="dialog" aria-label="Mixer" onclick={() => (mixer = true)}><Icon name="sliders-vertical" /></button>
        {#if iphone}
          <!-- iPhone: the loudspeaker (pressed, the default) or the earpiece -->
          <button class="icon speaker" aria-pressed={speaker.on} aria-label="Speaker" onclick={() => setSpeaker(!speaker.on)}><Icon name={speaker.on ? 'volume-2' : 'ear'} /></button>
        {/if}
        <button class="icon leave" aria-label="Leave voice" onclick={() => send('setVoice', null)}><Icon name="phone-off" /></button>
        {#if side}<div class="voice-head"><Icon name="signal" /><span class="voice-status"><span aria-live="polite">{connecting ? 'Connecting…' : 'Voice connected'}</span><span class="voice-where">{channelName(here)} / {titleOf(session.address)}</span></span></div>{/if}
      </div>
{/snippet}

{#snippet field(voice, name)}
  <Rename value={name} label={voice ? 'Voice channel name' : 'Channel name'} max={24} done={() => (renaming = null)} save={(to) => send('admin', { do: voice ? 'renamevoice' : 'renamechannel', name, to })} />
{/snippet}

<div class="app" style:height>
  {#if ui.phone && ui.drawer}<div class="scrim drawer-scrim" onclick={closeDrawer} role="presentation"></div>{/if}
  <div class="drawer" class:open={ui.drawer} bind:this={drawer} inert={ui.phone && !ui.drawer} aria-label="Rooms and channels">
    <nav class="rail" aria-label="Rooms">
      <button class="room-icon dms" class:here={inbox} aria-label={core.inbox.unread ? `Direct messages, ${core.inbox.unread} unread` : 'Direct messages'} title="Direct messages" onclick={openInbox}
        ><Icon name="message-square" />{#if core.inbox.unread}<span class="badge room-mentions">{core.inbox.unread}</span>{/if}</button
      >
      {#each saved.rooms as r (r.address)}
        <button
          class="room-icon"
          class:here={r.address === session.address}
          aria-label={titleOf(r.address) + (r.address !== session.address && lite.rooms[r.address]?.unread ? ', unread' : '')}
          title={titleOf(r.address)}
          use:longpress={() => (roomMenu = { room: r, forgetting: false })}
          onclick={() => switchRoom(r)}
          ><RoomFace address={r.address} />{#if r.address !== session.address && lite.rooms[r.address]?.unread}<i class="room-unread" aria-hidden="true"></i>{/if}{#if r.address !== session.address && lite.rooms[r.address]?.mentions}<span class="badge room-mentions">{lite.rooms[r.address].mentions}</span>{/if}</button
        >
      {/each}
      <button class="room-icon add" aria-label="Join another room" onclick={leaveRoom}>+</button>
    </nav>
    <aside class="sidebar">
      <h2 class="room-name">{#if looks[session.address]?.pic}<img class="room-pic" src={looks[session.address].pic} alt="" />{/if}<span class="room-title">{titleOf(session.address)}</span><!-- today's header: Room settings, Scheduled jams, Invite people, Leave -->{#if !ui.phone && self?.admin}<button class="icon" aria-label="Room settings" title="Room settings" onclick={() => (more = 'room')}><Icon name="settings" /></button>{/if}{#if !ui.phone}<button class="icon" aria-label="Scheduled jams" title="Scheduled jams" onclick={() => (jams = true)}><Icon name="calendar" /></button>{/if}<button class="icon" aria-label="Copy invite link" title="Invite people: copy a link to this room" onclick={copyInvite}><Icon name="user-plus" /></button>{#if ui.phone}<button class="icon" aria-label="Settings" onclick={() => (closeDrawer(), (more = 'settings'))}><Icon name="settings" /></button>{:else}<button class="icon" aria-label="Leave this room" title="Leave this room" onclick={leaveRoom}><Icon name="log-out" /></button>{/if}</h2>
      <WhatsNew />
      <h3>Text channels</h3>
      <ul>
        {#each channels as c (c.name)}
          <li>
            {#if renaming && !renaming.voice && renaming.name === c.name}{@render field(false, c.name)}{:else}<button class="chan" class:here={!onCall && !inSong && ui.view.kind === 'channel' && ui.view.name === c.name} class:unread={c.unread > 0 && !muted(c.name)} class:muted={muted(c.name)} use:longpress={() => self?.admin && (channelMenu = c.name)} onclick={() => pickChannel(c.name)}>
              <Icon name="hash" /><span class="sr-only">{'# '}</span>{c.name}{#if draftOf(c.name)}<span class="draft-mark" title="You have an unsent draft here">✎</span>{/if}{#if c.mentions}<span class="badge">{c.mentions}</span>{/if}
            </button>{/if}
          </li>
        {/each}
      </ul>
      <h3>Voice channels</h3>
      <ul>
        {#each core.room.voiceChannels as c (c)}
          <li>
            {#if renaming?.voice && renaming.name === c}{@render field(true, c)}{:else}<button class="chan voice-chan" class:here={onCall && here === c} use:longpress={() => (voiceMenu = c)} onclick={() => pickVoice(c)}><Icon name="volume-2" /> {channelName(c)}</button>{/if}
            <VoiceList channel={c} />
          </li>
        {/each}
      </ul>
      {#if !ui.phone || core.jam.songs.length}
        <h3>Jams <span class="head-flask" title="Experimental"><Icon name="flask-conical" /><span class="sr-only">experimental</span></span></h3>
        {#if !ui.phone}<button class="chan" onclick={jamRoom}><Icon name={inSong ? 'chevron-left' : 'guitar'} /> {inSong ? 'Back to chat' : 'Jam room'}</button>{/if}
        <SongTree {inSong} onpick={closeDrawer} />
      {/if}
      {#if side}{@render voiceBar(true)}{/if}
      {#if !ui.phone && self}
        <div class="me-row" class:alone={!side} role="group" aria-label="You">
          <Avatar name={self.name} pic={self.pic} presence={badgeOf(self.presence)} />
          <span class="me-who"><span class="me-name" {...nameOf(self.profile)}>{self.name}</span>{#if side && here}<small>In {channelName(here)}</small>{/if}</span>
          {#if side}
            <button class="icon" aria-pressed={self.muted} aria-label={self.muted ? 'Unmute' : 'Mute'} onclick={() => mic(!self.muted, self.deafened)}><Icon name={self.muted ? 'mic-off' : 'mic'} /></button>
            <button class="icon" aria-pressed={self.deafened} aria-label={self.deafened ? 'Undeafen' : 'Deafen'} onclick={() => mic(self.muted, !self.deafened)}><Icon name={self.deafened ? 'headphone-off' : 'headphones'} /></button>
          {/if}
          <button class="icon" aria-label="Settings" onclick={() => (more = 'settings')}><Icon name="settings" /></button>
        </div>
      {/if}
    </aside>
  </div>

  <div class="behind" class:calling={calling || inSong || inbox} inert={ui.phone && ui.drawer}>
    <header class="top" class:bare={inSong}>
      {#if ui.phone}
        <button class="icon menu-btn" class:dot={news} bind:this={menuBtn} aria-label="Rooms and channels" aria-expanded={ui.drawer} onclick={openDrawer}><Icon name="menu" /></button>
      {/if}
      {#if ui.phone && looks[session.address]?.pic}<img class="room-pic" src={looks[session.address].pic} alt="" />{/if}
      {#if !inSong}<h1 class="title" class:muted={roomMuted && !calling}>{#if calling}<Icon name={voiceIcon(here ?? ui.preview)} /> {channelName(here ?? ui.preview)}{:else}{#if ui.phone && ui.tab === 'voice' && here?.startsWith('jam:')}<Icon name="music" /> {/if}{title}{/if}{#if ui.phone && looks[session.address]?.name}<small class="title-room">{looks[session.address].name}</small>{/if}</h1>{/if}
      {#if core.room.babytalk && !inbox && !inSong && !calling}<span class="baby-chip" title="Baby talk is on: new messages come out as baby talk">🍼{ui.phone ? '' : ' Baby talk'}</span>{/if}
      {#if calling && here}<span class="connected">Voice connected</span>{/if}
      {#if core.room.phase.kind === 'reconnecting'}<span class="pill" role="status">Reconnecting…</span>{/if}
      <span class="spring topic">{!calling && !inSong && !inbox && (!ui.phone || ui.tab === 'chat') ? (channels.find((c) => c.name === ui.view.name)?.topic ?? '') : ''}</span>
      {#if !inSong && !calling && !inbox && (!ui.phone || ui.tab === 'chat')}<!-- today's call view has no header buttons -->
        {#if !ui.phone}
          <button class="icon" aria-label="Pinned messages" title="Pinned messages" onclick={showPins}><Icon name="pin" /></button>
          <button class="icon" aria-label="Mentions" title="Mentions" onclick={() => (more = 'mentions')}><Icon name="at-sign" /></button>
          <button class="icon" aria-label="Saved messages" title="Saved messages" onclick={() => (more = 'saved')}><Icon name="bookmark" /></button>
          <button class="icon" aria-label="Notifications" title="Notifications" onclick={() => (more = 'notify')}><Icon name="bell" /></button>
        {/if}
        <button class="icon" aria-label="Search" onclick={() => (searching = true)}><Icon name="search" /></button>
        {#if ui.phone}<button class="icon" aria-label="More" onclick={() => (more = 'menu')}><Icon name="ellipsis" /></button>{/if}
      {/if}
    </header>

    <main class="main">
      <!-- one Chat per conversation: its scroll, reply and edit never carry over to another -->
      {#if ui.phone && ui.tab === 'chat' && here}<ShareStage compact />{/if}
      {#if ui.phone ? ui.tab === 'chat' : !calling && !inSong}
        {#if inbox}<Inbox />{:else}{#key ui.view.name}<Chat />{/key}{/if}
      {/if}
      {#if ui.phone && ui.tab === 'voice'}<Voice />{/if}
      {#if calling}<Voice />{/if}
      {#if inSong}<Jams onback={() => ((ui.jam = false), (jams = true))} />{/if}
      {#if ui.phone && ui.tab === 'jams'}
        <Jams />
      {/if}
      {#if ui.phone && ui.tab === 'people'}<People me={self} onsettings={() => (more = 'settings')} />{/if}
    </main>
    {#if !ui.phone && !calling && !inSong && !inbox}<aside class="members"><People /></aside>{/if}

    {#if here && !side}{@render voiceBar(false)}{/if}

    {#if ui.phone}
      <nav class="tabs" aria-label="Sections">
        {#each tabs as [id, label] (id)}
          <button class="tab" class:dot={(id === 'chat' && news) || (id === 'jams' && core.jam.songs.some((s) => s.news))} class:live={id === 'voice' && here} aria-current={ui.tab === id ? 'page' : undefined} onclick={() => (ui.tab = id)}
            ><Icon name={{ chat: 'message-circle', voice: 'volume-2', jams: 'music', people: 'users' }[id]} /><span>{label}</span></button
          >
        {/each}
      </nav>
    {/if}
  </div>
</div>

{#if mixer}
  <Mixer onclose={() => (mixer = false)} />
{/if}

{#if jams}
  <Sheet label="Jams" onclose={() => (jams = false)}><Jams list /></Sheet>
{/if}

{#if cam}
  <Camera onclose={() => (cam = false)} />
{/if}

<EarsPop />
{#if ui.card}<PersonCard onroom={(r) => ((ui.card = null), switchRoom(r))} />{/if}

<Cues />
<AutoLevel />
<LiteRooms />
<Ring />
<Invited onaccept={(room) => switchRoom(saved.rooms.find((r) => r.address === room) ?? { address: room })} />

{#if sharing}
  <ShareSheet onclose={() => (sharing = false)} />
{/if}

{#if board}
  <Soundboard onclose={() => (board = false)} />
{/if}

{#if asking}
  <Question text={asking.text} action={asking.action} onaction={() => { const { go } = asking; asking = null; go(); }} oncancel={() => (asking = null)} />
{/if}

{#if roomMenu?.forgetting}
  {@const r = roomMenu.room}
  <Question text={`Forget ${titleOf(r.address)}? Its saved password goes too.${r.address === session.address ? ' You leave it.' : ''}`} action="Forget room" onaction={() => forget(r)} oncancel={() => (roomMenu = null)} />
{/if}

{#if roomMenu && !roomMenu.forgetting}
  {@const r = roomMenu?.room ?? { address: "" }} <!-- null while the sheet closes -->
  {@const current = r.address === session.address}
  <Sheet label={titleOf(r.address)} onclose={() => (roomMenu = null)}>
    <h2 class="sheet-title">{titleOf(r.address)}</h2>
    {#if looks[r.address]?.name}<p class="hint room-address">Address: {r.address}</p>{/if}
      <div class="rows">
        {#if current}
          <button onclick={() => ((roomMenu = null), markRoomRead())}>Mark as read</button>
          <button onclick={() => ((roomMenu = null), copyInvite())}>Copy invite link</button>
          <button class="danger" onclick={() => ((roomMenu = null), leaveRoom())}>Leave room</button>
        {:else}
          <button onclick={() => ((roomMenu = null), switchRoom(r))}>Open</button>
          {#if lite.rooms[r.address]?.reads}<button onclick={() => markOther(r.address)}>Mark as read</button>{/if}
        {/if}
        <button class="danger" onclick={() => (roomMenu.forgetting = true)}>Forget room</button>
      </div>
  </Sheet>
{/if}

{#if voiceMenu}
  <Sheet label={voiceMenu} onclose={() => (voiceMenu = null)}>
    <div class="rows">
      {#if here === voiceMenu}
        <button onclick={() => (send('setVoice', null), (voiceMenu = null))}>Leave voice</button>
      {:else}
        <button onclick={() => (joinVoice(voiceMenu), (ui.tab = 'voice'), (voiceMenu = null), closeDrawer())}>{core.people.elsewhere === voiceMenu ? 'Join here' : `Join ${voiceMenu}`}</button>
      {/if}
      <button onclick={() => copyLink(voiceMenu)}><Icon name="link" /> Copy link</button>
      {#if self?.admin}<button onclick={() => rename(true, voiceMenu)}><Icon name="pencil" /> Rename channel</button>{/if}
    </div>
  </Sheet>
{/if}

{#if channelMenu}
  <Sheet label={`# ${channelMenu}`} onclose={() => (channelMenu = null)}>
    <div class="rows">
      <button onclick={() => rename(false, channelMenu)}><Icon name="pencil" /> Rename channel</button>
    </div>
  </Sheet>
{/if}

{#if more === 'menu'}
  <Sheet label="More" onclose={() => (more = null)}>
    <div class="rows">
      <button onclick={showPins}>Pinned messages</button>
      <button onclick={() => (more = 'mentions')}>Mentions</button>
      <button onclick={() => (more = 'saved')}>Saved messages</button>
      <button onclick={() => (more = 'notify')}>Notifications</button>
      <button onclick={() => (more = 'settings')}>Settings</button>
      {#if self?.admin}<button onclick={() => (more = 'room')}><Icon name="shield" /> Room settings</button>{/if}
    </div>
  </Sheet>
{:else if more === 'saved'}
  <Saved onclose={() => (more = null)} />
{:else if more === 'settings'}
  <Settings onclose={() => (more = null)} onleave={() => ((more = null), leaveRoom())} />
{:else if more === 'room'}
  <Settings start="room" onclose={() => (more = null)} onleave={() => ((more = null), leaveRoom())} />
{:else if more === 'notify'}
  <NotifySheet onclose={() => (more = null)} />
{:else if more === 'pins' || more === 'mentions'}
  <Sheet label={more === 'pins' ? 'Pinned messages' : 'Mentions'} onclose={() => (more = null)}>
    <h2 class="sheet-title">{more === 'pins' ? 'Pinned messages' : 'Mentions'}</h2>
    <ul class="found">
      {#each more === 'pins' ? pins : mentions as m (m.key)}
        <li><b>{m.name}</b> {m.text}</li>
      {:else}
        <li class="empty">{more === 'pins' ? 'Nothing pinned here.' : 'No mentions.'}</li>
      {/each}
    </ul>
  </Sheet>
{/if}

{#if searching}
  <Sheet label="Search" onclose={() => (searching = false)}>
    <form class="search" onsubmit={search}>
      <input bind:value={q} placeholder="Search messages" aria-label="Search messages" enterkeyhint="search" />
      <button class="primary" type="submit">Search</button>
    </form>
    {#if core.chat.search}
      <ul class="found">
        {#if core.chat.search.loading}<li class="empty">Searching…</li>{/if}
        {#if core.chat.search.error}<li class="empty">{core.chat.search.error}</li>{/if}
        {#each core.chat.search.hits as h, i (i)}
          <li><button class="hit" onclick={() => ((searching = false), pickChannel(h.channel))}><b>#{h.channel} · {h.name}</b> {h.text}</button></li>
        {/each}
      </ul>
    {/if}
  </Sheet>
{/if}
