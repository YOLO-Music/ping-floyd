<script>
  import Switch from './ui/Switch.svelte';
  import Segments from './ui/Segments.svelte';
  import Question from './ui/Question.svelte';
  // Room settings for an admin (the computer app's Room settings, plus the room emoji and the room effects): a section
  // list, then one page with Back. Every change is an admin command to the room, which checks it and answers with the new
  // list; nothing here decides who may. Names come from other people: only ever shown as text.
  import { core, send, session, notice, driveSignIn } from './core.svelte.js';
  import { MAGIC, MAGIC_STYLES, MAGIC_SOUNDS } from '../../../renderer/magic.ts';
  import { magicParty, magicMini } from './effects.svelte.js';
  import { emojiPic, roomPic } from './emoji-pic.js';
  import Sheet from './ui/Sheet.svelte';
  import Meter from './ui/Meter.svelte';
  import SpaceBanner from './ui/SpaceBanner.svelte';
  import Icon from './Icon.svelte';

  let { onclose } = $props();
  const SECTIONS = [
    ['room', 'Name and picture', 'image'],
    ['channels', 'Channels', 'hash'],
    ['people', 'People', 'users'],
    ['access', 'Access', 'lock'],
    ['drive', 'Google Drive', 'cloud'],
    ['emoji', 'Emoji', 'smile'],
    ['effects', 'Room effects', 'sparkles'],
    ['danger', 'Delete room', 'trash-2']
  ];
  let page = $state(null);
  let ask = $state(null); // { text, label, run }: a destructive step waits for its confirm
  const admin = (c) => send('admin', c);
  // the room answers these with a notice only: ask for the access list again
  const access = (c) => (admin(c), admin({ do: 'access' }));
  const confirm = (text, label, run) => (ask = { text, label, run });
  const room = $derived(core.room);
  const keeps = $derived(room.fileMax != null); // a room server's room keeps who has access; a host or an older server has only its password
  const members = $derived(core.people.members);
  // as pf-core's `access_name`: who is here or was seen here, else the account's name or the start of a guest's id
  const who = (g) => {
    const here = members.find((m) => m.who === g.who);
    if (here) return here.name + (g.who.startsWith('g:') ? ' (guest)' : '');
    return core.people.offline.find((o) => o.who === g.who)?.name ?? (g.who.startsWith('a:') ? g.who.slice(2) : `Guest ${g.who.slice(2, 6)}`);
  };
  let roomName = $state('');
  const go = (k) => {
    page = k;
    if (k === 'room') roomName = core.room.name ?? '';
    ask = null;
    if (k === 'access' && keeps) admin({ do: 'access' });
    if (k === 'drive') (driveSignIn.url = ''), send('drive', { do: 'status' });
    if (k === 'effects') admin({ do: 'magic', op: 'get' });
  };

  // Link waits for the room's answer; a room with no Google set up only sends a notice, so the wait ends after 20 s
  let asked = $state(false);
  function askLink() {
    asked = true;
    send('drive', { do: 'link' });
    setTimeout(() => (asked = false), 20000);
  }
  let topic = $state(null); // { name, text }: a channel's topic being edited (the room keeps 200 characters, '' clears)
  const saveTopic = (e) => (e.preventDefault(), admin({ do: 'topic', name: topic.name, text: topic.text.trim() }), (topic = null));
  let textName = $state('');
  let voiceName = $state('');
  const addText = (e) => (e.preventDefault(), textName.trim() && (admin({ do: 'newchannel', name: textName.trim() }), (textName = '')));
  const addVoice = (e) => (e.preventDefault(), voiceName.trim() && (admin({ do: 'newvoice', name: voiceName.trim() }), (voiceName = '')));

  let pw = $state('');
  let pw2 = $state('');
  function setPassword(e) {
    e.preventDefault();
    if (!pw) return notice('Type the new password.');
    if (pw !== pw2) return notice("The two passwords don't match.");
    admin({ do: 'password', password: pw });
    pw = pw2 = '';
  }

  // emoji
  let eName = $state('');
  let ePic = $state('');
  async function pick(e) {
    const input = e.currentTarget; // gone after an await
    const f = input.files[0];
    if (!f) return;
    try {
      ePic = await emojiPic(f);
      if (!eName) eName = f.name.replace(/\.[^.]*$/, '').toLowerCase().replace(/[^a-z0-9_]+/g, '_').slice(0, 32);
    } catch (err) {
      ePic = '';
      notice(err.message);
    }
    input.value = '';
  }
  const nameOk = $derived(/^[a-z0-9_]{2,32}$/.test(eName));
  function addEmoji(e) {
    e.preventDefault();
    if (!ePic || !nameOk) return;
    send('emoji', { do: 'add', name: eName, pic: ePic });
    ePic = eName = '';
  }

  const saveName = (e) => (e.preventDefault(), admin({ do: 'roomname', name: roomName.trim() }));
  async function pickRoomPic(e) {
    const input = e.currentTarget; // gone after an await
    const f = input.files[0];
    if (!f) return;
    try {
      admin({ do: 'roompic', pic: await roomPic(f) });
    } catch (err) {
      notice(err.message);
    }
    input.value = '';
  }

  // room effects
  const magic = $derived(room.magic ?? { off: [], custom: [] });
  let word = $state('');
  let style = $state('rain');
  let icons = $state('');
  let sound = $state('');
  const emoji = $derived([...new Intl.Segmenter().segment(icons.trim())].map((s) => s.segment).filter((s) => s.trim()).slice(0, 3));
  // only you see it: the word's own marker, or the look as picked
  const preview = (marker) => magicParty(marker, true);
  const mini = (k) => (node) => (node.append(magicMini(k, emoji.length ? emoji : ['✨'])), () => node.replaceChildren());
  function addWord(e) {
    e.preventDefault();
    if (word.trim().length < 2 || !emoji.length) return;
    admin({ do: 'magic', op: 'save', word: word.trim(), style, emoji, sound });
    word = icons = '';
  }
  const title = $derived(SECTIONS.find(([k]) => k === page)?.[1] ?? 'Room settings');
</script>

<Sheet label="Room settings" {onclose}>
  {#snippet tile(label, icon, marker)}
    <button type="button" class="mw-tile" title="Preview (only you see it)" aria-label={`Preview ${label}`} onclick={() => preview(marker)}>{icon}<span class="mw-tile-play"><Icon name="play" /></span></button>
  {/snippet}
  <header class="rs-head">
    {#if page}<button class="icon" aria-label="Back to room settings" onclick={() => (page = null)}><Icon name="chevron-left" /></button>{/if}
    <h2 class="sheet-title">{title}</h2>
  </header>

  <SpaceBanner />

  {#if !page}
    <div class="rows sections">
      {#each SECTIONS as [k, words, icon] (k)}
        <button data-section={k} onclick={() => go(k)}><Icon name={icon} /> {words} <Icon name="chevron-right" /></button>
      {/each}
    </div>
  {:else if page === 'room'}
    <h3>Room name</h3>
    <form class="rs-form" onsubmit={saveName}>
      <input bind:value={roomName} aria-label="Room name" placeholder="up to 40 characters" maxlength="40" autocomplete="off" />
      <p class="hint room-address">Address: {session.address}. Invite links and passwords keep using it. Leave the name empty to show it.</p>
      <button class="primary" type="submit">Save name</button>
    </form>
    <h3>Room picture</h3>
    <div class="rs-form">
      {#if core.room.pic}<img class="room-now" src={core.room.pic} alt="The room's picture" width="64" height="64" />{/if}
      <p class="hint room-address">Shown in the rail and by the room's name. A PNG, JPEG or GIF, cut to a square and made small.</p>
      <label class="chip file-chip"><Icon name="image" /> Choose picture…<input type="file" accept="image/png,image/gif,image/jpeg,image/webp" hidden onchange={pickRoomPic} /></label>
      {#if core.room.pic}<button class="chip file-chip" onclick={() => admin({ do: 'roompic', pic: null })}>Remove picture</button>{/if}
    </div>
  {:else if page === 'drive'}
    {@const d = room.drive}
    <p class="hint">Keep chat files in the room's own Google Drive, so friends can still get them after you leave. The room only sees files it keeps.</p>
    {#if d.space.server}<Meter use={d.space.server} />{/if}
    {#if d.space.drive}<Meter use={d.space.drive} />{/if}
    {#if d.linked}
      <p class="drive-state" role="status"><Icon name="circle-check" /> <span>{d.email ? `Linked to ${d.email}` : 'Linked'}</span></p>
      <button class="danger" onclick={() => confirm('Unlink the Drive? Files already kept stay in it, but friends can no longer download them from the room.', 'Unlink', () => send('drive', { do: 'unlink' }))}>Unlink</button>
    {:else if d.space.unset}
      <p class="hint">This server isn't set up for Google Drive.</p>
    {:else}
      {#if d.error}<p class="drive-state err" role="alert"><Icon name="triangle-alert" /> {d.error}</p>{/if}
      {#if driveSignIn.url && !d.error}
        <a class="primary btn" href={driveSignIn.url} target="_blank" rel="noopener noreferrer">Continue to Google</a>
        <p class="hint">Sign in there, then come back: this page updates when the room is linked.</p>
      {:else}
        <button class="primary" disabled={asked} onclick={askLink}>{asked ? 'Waiting for Google…' : d.error ? 'Link it again' : 'Link Google Drive'}</button>
      {/if}
    {/if}
  {:else if page === 'channels'}
    <h3>Text channels</h3>
    <ul class="rs-list">
      {#each core.chat.channels as c (c.name)}
        <li><span># {c.name}{#if c.topic}<small class="hint"> {c.topic}</small>{/if}</span><span><button class="icon" aria-label={`Edit the topic of ${c.name}`} onclick={() => (topic = { name: c.name, text: c.topic ?? '' })}><Icon name="pencil" /></button><button class="icon" aria-label={`Delete ${c.name}`} onclick={() => confirm(`Delete # ${c.name}? Its messages go too.`, 'Delete', () => admin({ do: 'deletechannel', name: c.name }))}><Icon name="trash-2" /></button></span></li>
      {/each}
    </ul>
    {#if topic}
      <form class="search" onsubmit={saveTopic}>
        <input bind:value={topic.text} aria-label={`Topic of ${topic.name}`} placeholder={`Topic of #${topic.name}`} maxlength="200" autocomplete="off" />
        <button class="primary" type="submit">{topic.text.trim() ? 'Save' : 'Clear'}</button>
        <button type="button" class="icon" aria-label="Cancel" onclick={() => (topic = null)}><Icon name="x" /></button>
      </form>
    {/if}
    <form class="search" onsubmit={addText}><input bind:value={textName} aria-label="New text channel" placeholder="New text channel" maxlength="32" autocomplete="off" /><button class="primary" type="submit" disabled={!textName.trim()}><Icon name="plus" /> Add</button></form>
    <h3>Voice channels</h3>
    <ul class="rs-list">
      {#each room.voiceChannels as v (v)}
        <li><span><Icon name="volume-2" /> {v}</span><button class="icon" aria-label={`Delete ${v}`} onclick={() => confirm(`Delete ${v}? Its people leave voice.`, 'Delete', () => admin({ do: 'deletevoice', name: v }))}><Icon name="trash-2" /></button></li>
      {/each}
    </ul>
    <form class="search" onsubmit={addVoice}><input bind:value={voiceName} aria-label="New voice channel" placeholder="New voice channel" maxlength="32" autocomplete="off" /><button class="primary" type="submit" disabled={!voiceName.trim()}><Icon name="plus" /> Add</button></form>
    <Switch on={room.babytalk} onclick={() => admin({ do: 'babytalk', on: !room.babytalk })}><span>Babytalk<br /><small class="hint">Turns every new message into baby talk.</small></span></Switch>
  {:else if page === 'people'}
    <ul class="rs-list people-list">
      {#each members as m (m.id)}
        <li>
          <span>{m.name}{m.isMe ? ' (you)' : ''}</span>
          <span class="chips-row">
            <button class="chip" aria-pressed={m.admin} onclick={() => (m.admin ? (m.isMe ? confirm('Remove your own admin? You will lose admin in this room.', 'Remove my admin', () => admin({ do: 'unadmin', id: m.id })) : admin({ do: 'unadmin', id: m.id })) : admin({ do: 'admin', id: m.id }))}><Icon name="shield" /> Admin</button>
            {#if !m.isMe}
              <button class="chip" onclick={() => confirm(`Kick ${m.name}? They can rejoin with the password.`, 'Kick', () => admin({ do: 'kick', id: m.id }))}>Kick</button>
              <button class="chip" onclick={() => confirm(`Ban ${m.name}? Nobody on their internet connection can join until you let everyone banned back in.`, 'Ban', () => admin({ do: 'ban', id: m.id }))}><Icon name="ban" /> Ban</button>
            {/if}
          </span>
        </li>
      {/each}
    </ul>
    <div class="chips-row"><button class="chip" onclick={() => admin({ do: 'unban' })}>Let everyone banned back in</button></div>
  {:else if page === 'access'}
    <form class="rs-form" onsubmit={setPassword}>
      <input type="password" bind:value={pw} aria-label="New password" placeholder="New password" autocomplete="new-password" />
      <input type="password" bind:value={pw2} aria-label="New password again" placeholder="New password again" autocomplete="new-password" />
      <p class="hint">People here stay; people with access still get in.</p>
      <div class="chips-row"><button class="primary" type="submit">Change password</button>{#if keeps}<button class="danger" type="button" onclick={() => confirm('Remove the room password? People without access will need an invite.', 'Remove password', () => admin({ do: 'password', password: '' }))}>Remove password</button>{/if}</div>
    </form>
    <Switch on={room.open} onclick={() => (room.open ? admin({ do: 'open', open: false }) : confirm('Let anyone join without a password?', 'Open the room', () => admin({ do: 'open', open: true })))}><span>Anyone can join without a password<br /><small class="hint">Off again brings the password back.</small></span></Switch>
    {#if keeps}
    <h3>Who can invite</h3>
    <Segments label="Who can invite" options={[['members', 'Members'], ['admins', 'Only admins']]} value={room.invites} pick={(k) => access({ do: 'invites', invites: k })} />
    <h3>People with access</h3>
    <p class="hint">They get in without the password.</p>
    <ul class="rs-list">
      {#each room.grants as g (g.who)}
        <li class="grant"><span>{who(g)}<small class="hint">{g.by === 'password' ? 'joined with the password' : g.by === 'admin' ? 'admin' : 'invited'}, {new Date(g.at).toLocaleDateString([], { month: 'short', day: 'numeric' })}</small></span><button class="icon" aria-label={`Remove access for ${who(g)}`} onclick={() => confirm(`Remove ${who(g)}'s access? They'll need the password or a new invite to come back.`, 'Remove access', () => access({ do: 'revoke', who: g.who }))}><Icon name="x" /></button></li>
      {:else}{#if room.invites}<li class="empty">Nobody yet.</li>{/if}{/each}
    </ul>
    <div class="chips-row"><button class="chip" onclick={() => confirm("Remove everyone's access? They'll need the password or a new invite, and open invite links stop working.", 'Remove access', () => access({ do: 'revokeall' }))}>Remove everyone's access</button></div>
    {/if}
  {:else if page === 'emoji'}
    <p class="hint rs-pad">Use one as <b>:name:</b> in a message. A picture up to 8 KB.</p>
    <ul class="rs-list emoji-list">
      {#each core.chat.emoji as e (e.name)}
        <li><span>{#if /^data:image\/(png|gif);base64,/.test(e.pic)}<img src={e.pic} alt="" width="28" height="28" />{/if} :{e.name}:</span><button class="icon" aria-label={`Remove :${e.name}:`} onclick={() => confirm(`Remove :${e.name}: for everyone?`, 'Remove', () => send('emoji', { do: 'remove', name: e.name }))}><Icon name="trash-2" /></button></li>
      {:else}<li class="empty">No room emoji yet.</li>{/each}
    </ul>
    <form class="rs-form" onsubmit={addEmoji}>
      <label class="chip file-chip"><Icon name="plus" /> {ePic ? 'Another picture' : 'Choose a picture'}<input type="file" accept="image/png,image/gif,image/jpeg,image/webp" hidden onchange={pick} /></label>
      {#if ePic}<img class="emoji-preview" src={ePic} alt="Preview" width="48" height="48" />{/if}
      <input bind:value={eName} aria-label="Emoji name" placeholder="name (letters, numbers, _)" maxlength="32" autocomplete="off" autocapitalize="none" />
      <button class="primary" type="submit" disabled={!ePic || !nameOk}>Add emoji</button>
    </form>
  {:else if page === 'effects'}
    <p class="hint rs-pad">A word in chat sets off an effect for everyone looking.</p>
    <Switch on={magic.off.length === 0} onclick={() => admin({ do: 'magic', op: 'all', on: magic.off.length > 0 })}><span>All built-in room effects</span></Switch>
    <div class="chips-row" role="group" aria-label="Built-in room effects">
      {#each MAGIC as { id, icon, says } (id)}
        <span class="word">
          {@render tile(id, icon, { id })}
          <button class="chip" title={says} aria-pressed={!magic.off.includes(id)} onclick={() => admin({ do: 'magic', op: 'toggle', id, on: magic.off.includes(id) })}>{id}</button>
        </span>
      {/each}
    </div>
    <h3>Your room's words</h3>
    <ul class="rs-list">
      {#each magic.custom as w (w.word)}
        <li>
          <span>{@render tile(w.word, w.emoji.join(''), w)} {w.word} <small class="hint">{MAGIC_STYLES.find(([k]) => k === w.style)?.[1]}</small></span>
          <span class="chips-row">
            <button class="chip" aria-pressed={w.on} aria-label={`${w.word} on`} onclick={() => admin({ do: 'magic', op: 'toggle', word: w.word, on: !w.on })}>{w.on ? 'On' : 'Off'}</button>
            <button class="icon" aria-label={`Delete ${w.word}`} onclick={() => confirm(`Delete the magic word ${w.word}?`, 'Delete', () => admin({ do: 'magic', op: 'remove', word: w.word }))}><Icon name="trash-2" /></button>
          </span>
        </li>
      {:else}<li class="empty">No words of your own yet.</li>{/each}
    </ul>
    <form class="rs-form" onsubmit={addWord}>
      <input bind:value={word} aria-label="Word" placeholder="Word" maxlength="40" autocomplete="off" />
      <input bind:value={icons} aria-label="One to three emoji" placeholder="One to three emoji" autocomplete="off" />
      <div class="mw-styles" role="group" aria-label="Look">
        {#each MAGIC_STYLES as [k, name, desc] (k)}
          <button type="button" class="mw-style" aria-pressed={style === k} onclick={() => (style = k)}><span aria-hidden="true" {@attach mini(k)}></span><b>{name}</b><small>{desc}</small></button>
        {/each}
      </div>
      <div class="chips-row" role="group" aria-label="Sound">{#each MAGIC_SOUNDS as [k, words] (k)}<button type="button" class="chip" title={MAGIC_SOUNDS.find(([s]) => s === k)[2]} aria-pressed={sound === k} onclick={() => (sound = k)}>{words}</button>{/each}</div>
      <div class="chips-row">
        <button class="primary" type="submit" disabled={word.trim().length < 2 || !emoji.length}>Add word</button>
        <button type="button" class="chip" title="Only you see it" disabled={!emoji.length} onclick={() => preview({ style, emoji, sound })}>Preview</button>
      </div>
    </form>
  {:else if page === 'danger'}
    <p class="hint rs-pad">Deletes {session.address} for everyone: its chat and its password.</p>
    <div class="rows"><button class="danger" onclick={() => confirm(`Delete ${session.address} for everyone? Its chat and password are lost.`, 'Delete room', () => admin({ do: 'deleteroom' }))}><Icon name="trash-2" /> Delete room</button></div>
  {/if}
</Sheet>

{#if ask}
  <Question text={ask.text} action={ask.label} onaction={() => (ask.run(), (ask = null))} oncancel={() => (ask = null)} />
{/if}

<style>
  a.btn { display: inline-flex; align-items: center; justify-content: center; min-height: 44px; padding: 0 16px; border-radius: 8px; background: var(--accent); color: var(--on-accent, #fff); text-decoration: none; }
  .drive-state { display: flex; align-items: center; gap: 8px; margin: 8px 0; }
  .drive-state.err { color: var(--danger, #f87171); }
  .rs-head { display: flex; align-items: center; }
  .rs-list { list-style: none; margin: 0; padding: 0 8px; display: grid; gap: 4px; }
  .rs-list li { display: flex; align-items: center; justify-content: space-between; gap: 8px; min-height: var(--tap); overflow-wrap: anywhere; }
  .rs-list li { flex-wrap: wrap; }
  .rs-list li > span:first-child { display: inline-flex; flex: 1; min-width: 8em; flex-wrap: wrap; align-items: center; gap: 6px; }
  .rs-list li > :last-child:not(:first-child) { flex: none; margin-left: auto; }
  .rs-list .chips-row { padding: 0; }
  .rs-list li.grant > span:first-child { flex-direction: column; align-items: flex-start; gap: 0; }
  .grant small { padding: 0; }
  .rs-form { display: grid; gap: 8px; padding: 8px; }
  .rs-pad { padding: 0 8px; }
  .sections button { justify-content: space-between; }
  .file-chip { display: inline-flex; align-items: center; gap: 6px; min-height: var(--tap); cursor: pointer; justify-self: start; }
  .room-now { border-radius: 16px; }
  .emoji-preview { image-rendering: pixelated; }
  .word { display: inline-flex; align-items: center; gap: 4px; }
</style>
