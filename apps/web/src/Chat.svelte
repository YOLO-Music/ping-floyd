<script>
  // A text channel or a DM: the messages, who's typing, and the message box. Names and text come from other people:
  // they're only ever set as text ({…} in Svelte), never as markup.
  import { tick } from 'svelte';
  import { core, send, me, notice, isSaved, toggleSaved, shareFile, downloadFile, fileLine } from './core.svelte.js';
  import { ui } from './page.svelte.js';
  import { longpress } from './longpress.js';
  import Sheet from './Sheet.svelte';
  import Gifs from './Gifs.svelte';
  import Linked from './Linked.svelte';

  const QUICK = ['👍', '❤️', '😂', '😮', '😢', '🎉'];
  const MORE = '😀 😁 🤣 😊 😍 🤩 😘 😎 🤔 🙄 😴 🥳 😭 😡 🤯 🥺 🙏 👏 🙌 💪 👀 🔥 ✨ 💯 ✅ ❌ 🎸 🥁 🎹 🎤 🎧 🎶 🍕 🍺 ☕ 💜'.split(' ');

  const dm = $derived(ui.view.kind === 'dm' ? core.chat.dms.find((d) => d.with === ui.view.with) : null);
  const channel = $derived(ui.view.kind === 'channel' ? core.chat.channels.find((c) => c.name === ui.view.name) : null);
  const messages = $derived(dm?.messages ?? channel?.messages ?? []);
  const admin = $derived(!!me()?.admin);

  let text = $state('');
  let reply = $state(null); // {id, name, text}
  let editing = $state(null); // the message being edited
  let actions = $state(null); // the message whose action sheet is open
  let more = $state(false);
  let picking = $state(false); // the GIF picker
  let list = $state();
  let box = $state();

  // read while we look at it (and the tab is visible): the dot on ☰ and the Chat tab clears
  $effect(() => {
    if (ui.phone && ui.tab !== 'chat') return;
    if (!ui.visible) return;
    if (channel?.unread) send('markRead', { channel: channel.name });
    if (dm?.unread) send('readDm', { with: dm.with });
  });

  // opens at the newest message and follows new ones, unless we've scrolled up to read (measured before the update,
  // so a tall new message doesn't count as scrolled up). Room remounts this per conversation.
  let stick = true;
  $effect.pre(() => {
    messages.length;
    if (list) stick = list.scrollHeight - list.scrollTop - list.clientHeight < 80;
  });
  $effect(() => {
    messages.length;
    if (stick && list) list.scrollTop = list.scrollHeight;
  });

  let typingAt = 0;
  function oninput() {
    if (!channel || Date.now() - typingAt < 3000) return;
    typingAt = Date.now();
    send('typing', { channel: channel.name });
  }

  function submit(e) {
    e.preventDefault();
    const t = text.trim();
    if (!t) return;
    if (editing) send('edit', { channel: channel.name, id: editing.id, text: t });
    else if (dm) send('sendDm', { to: dm.with, text: t });
    else if (channel) send('sendChat', { channel: channel.name, text: t, reply });
    text = '';
    reply = editing = null;
  }

  // --- the message action sheet (#648): a long press on a phone, right-click or ⋯ on a computer ---
  function open(m, el) {
    el?.focus({ preventScroll: true }); // the sheet gives the focus back to the message
    actions = m;
    more = false;
  }
  function close() {
    actions = null;
  }
  function act(f) {
    const m = actions;
    close();
    f(m);
  }
  const target = () => (dm ? null : channel?.name);
  const react = (m, emoji) => target() && m.id != null && send('react', { channel: target(), id: m.id, emoji });
  const startEdit = (m) => {
    editing = m;
    reply = null;
    text = m.text;
    tick().then(() => box?.focus()); // once the sheet is gone (the page behind it is inert)
  };
  const startReply = (m) => {
    reply = { id: m.id, name: m.name, text: m.text.slice(0, 100) };
    editing = null;
    tick().then(() => box?.focus());
  };
  // A GIF the picker sent: a KLIPY link alone in a message is drawn as the GIF (the link with its ?ww= &hh= &gq=
  // hints). shortcut: only the picker's own links; other image links (pics.ts imageOf) stay text until chat's
  // pictures come to the web (#998).
  function gifOf(text) {
    if (!/^https:\/\/static\.klipy\.com\/ii\/\S+$/.test(text)) return null;
    try {
      const u = new URL(text);
      const n = (k) => (Number(u.searchParams.get(k)) > 0 && Number(u.searchParams.get(k)) < 5000 ? Number(u.searchParams.get(k)) : undefined);
      return { src: u.href, w: n('ww'), h: n('hh'), q: (u.searchParams.get('gq') ?? '').slice(0, 100) };
    } catch {
      return null;
    }
  }
  function sendGif(link) {
    picking = false;
    if (dm) send('sendDm', { to: dm.with, text: link });
    else if (channel) send('sendChat', { channel: channel.name, text: link, reply });
    reply = editing = null;
  }
  // --- files in chat (chat.md "Files in chat"): the paperclip, a drop on the chat, a paste with no text ---
  let picker = $state();
  const mine = $state({}); // file id -> true: ours this page (friends fetch it from us)
  const status = $state({}); // file id -> its status line
  async function sendFile(file) {
    const where = { dm, channel };
    if (where.dm) {
      // a DM is never stored and has no file to download: only a GIF small enough to go whole
      const gif = file.type === 'image/gif' ? await previewOf(file) : {};
      if (!gif.image?.startsWith('data:image/gif')) return notice('Only a GIF under 75 KB goes in a direct message: other files go in a text channel.');
      return send('sendDm', { to: where.dm.with, text: fileLine(file.name, file.size), ...gif });
    }
    if (!where.channel) return;
    let text;
    try {
      text = shareFile(file);
    } catch (e) {
      return notice(e.message);
    }
    mine[text.match(/\[file:([\w-]+)\]$/)[1]] = true;
    const p = await previewOf(file);
    if (p.image) send('sendImage', { channel: where.channel.name, text, image: p.image, w: p.w, h: p.h });
    else send('sendChat', { channel: where.channel.name, text, reply: null });
  }
  // A picture's preview (files.ts previewOf): a GIF under 75 KB as itself, else a JPEG ≤ 800 px under 100 KB
  async function previewOf(file) {
    if (!file.type.startsWith('image/')) return {};
    let bmp;
    try {
      bmp = await createImageBitmap(file);
      const fit = (max) => {
        const k = Math.min(1, max / Math.max(bmp.width, bmp.height));
        return [Math.max(1, Math.round(bmp.width * k)), Math.max(1, Math.round(bmp.height * k))];
      };
      if (file.type === 'image/gif' && file.size < 74980) {
        const image = await new Promise((ok, no) => Object.assign(new FileReader(), { onload: (e) => ok(e.target.result), onerror: no }).readAsDataURL(file));
        const [w, h] = fit(800);
        return { image, w, h };
      }
      for (const [max, q] of [[800, 0.75], [800, 0.55], [600, 0.55], [400, 0.5]]) {
        const [w, h] = fit(max);
        const c = Object.assign(document.createElement('canvas'), { width: w, height: h });
        const g = c.getContext('2d');
        g.fillStyle = '#2b2d31'; // JPEG has no transparency
        g.fillRect(0, 0, w, h);
        g.drawImage(bmp, 0, 0, w, h);
        const image = c.toDataURL('image/jpeg', q);
        if (image.length <= 100000) return { image, w, h };
      }
    } catch {
      // a picture this browser can't read (HEIC): just the file
    } finally {
      bmp?.close();
    }
    return {};
  }
  function onpaste(e) {
    const file = e.clipboardData?.files[0];
    const text = e.clipboardData?.getData('text/plain').trim();
    // text pastes as text (Word copies a picture of it too); a Finder copy's text is just its name
    if (!file || (text && text !== file.name)) return;
    e.preventDefault();
    sendFile(file);
  }
  // files dropped anywhere on the page (a drop that misses would open the file in place of the room); text drops as text
  const dragsFiles = (e) => e.dataTransfer?.types.includes('Files');
  function ondragover(e) {
    if (dragsFiles(e)) e.preventDefault();
  }
  function ondrop(e) {
    if (!dragsFiles(e)) return;
    e.preventDefault();
    const file = e.dataTransfer.files[0];
    if (file) sendFile(file);
  }
  const busy = (id) => /^(Connecting|Downloading)/.test(status[id] ?? '');
  async function download(m) {
    const f = m.file;
    if (busy(f.id)) return;
    if (!core.people.members.some((p) => p.id === m.from && !p.ghost)) return (status[f.id] = 'They left: ask them to send it again');
    status[f.id] = 'Connecting…';
    try {
      const blob = await downloadFile(m.from, f.id, f.name, f.size, (pct) => (status[f.id] = `Downloading ${pct}%`));
      const url = URL.createObjectURL(blob);
      Object.assign(document.createElement('a'), { href: url, download: f.name }).click();
      setTimeout(() => URL.revokeObjectURL(url), 60000);
      status[f.id] = 'Downloaded';
    } catch (why) {
      status[f.id] = `${why}. Try again`;
    }
  }
  const timeOf = (ts) => new Date(ts).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
</script>

<svelte:window {ondragover} {ondrop} />

<section class="chat" aria-label={dm ? `Messages with ${dm.name}` : `#${channel?.name ?? ''}`}>
  {#if channel?.topic}<p class="topic">{channel.topic}</p>{/if}
  <ol class="messages" bind:this={list}>
    {#each messages as m (m.key)}
      {@const g = gifOf(m.text)}
      <li
        class="msg"
        class:mine={m.mine}
        class:mention={m.mentionsMe}
        tabindex="-1"
        use:longpress={(el) => open(m, el)}
      >
        <div class="msg-head">
          <span class="who">{m.name}</span>
          <time>{timeOf(m.ts)}</time>
          {#if m.pinned}<span class="tag">pinned</span>{/if}
        </div>
        {#if m.reply}<blockquote class="quote"><b>{m.reply.name}</b> {m.reply.text}</blockquote>{/if}
        {#if m.fwd}<p class="fwd">Forwarded from {m.fwd.name}</p>{/if}
        {#if g}
          <img class="pic gif" src={g.src} width={g.w} height={g.h} alt={g.q ? `GIF: ${g.q}` : 'GIF'} loading="lazy" referrerpolicy="no-referrer" />
        {:else if m.text && !m.file}<p class="text"><Linked text={m.text} />{#if m.edited}<span class="edited"> (edited)</span>{/if}</p>{/if}
        {#if m.image && /^data:image\/(jpeg|gif);/.test(m.image.src)}
          <img class="pic" src={m.image.src} width={m.image.w} height={m.image.h} alt="" />
        {/if}
        {#if m.file}
          <div class="file-card" class:pic-file={!!m.image} title={m.mine ? 'Friends download it from you while you stay in the room.' : `Downloads straight from ${m.name} while they're in the room.`}>
            <div class="file-meta">
              <span class="file-name">{m.file.name}</span>
              <span class="file-size">{m.file.size}</span>
              <span class="file-status" role="status">{status[m.file.id] ?? (m.mine && mine[m.file.id] ? "Stays available while you're in the room" : '')}</span>
            </div>
            {#if !m.mine}
              <button type="button" class="file-get icon" aria-label={`Download ${m.file.name}`} disabled={busy(m.file.id)} onclick={() => download(m)}>
                <svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"
                  ><path d="M12 15V3" /><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" /><path d="m7 10 5 5 5-5" /></svg
                >
              </button>
            {/if}
          </div>
        {/if}
        {#if m.reactions.length}
          <div class="reactions">
            {#each m.reactions as r (r.emoji)}
              <button class="chip" class:on={r.mine} title={r.who.join(', ')} onclick={() => react(m, r.emoji)}>{r.emoji} {r.who.length}</button>
            {/each}
          </div>
        {/if}
        {#if m.delivery === 'failed'}
          <p class="failed">
            Not sent
            <button class="link" onclick={() => (dm ? send('retryDm', { to: dm.with, key: m.key }) : send('retry', { channel: channel.name, key: m.key }))}>Retry</button>
          </p>
        {:else if m.delivery === 'pending'}
          <p class="pending">Sending…</p>
        {/if}
        <button class="tools-toggle icon" aria-label="Message actions" onclick={(e) => open(m, e.currentTarget.closest('li'))}>⋯</button>
      </li>
    {/each}
  </ol>
  <p class="typing" aria-live="polite">
    {#if channel?.typing.length}{channel.typing.join(', ')} {channel.typing.length > 1 ? 'are' : 'is'} typing…{/if}
  </p>
  {#if dm?.gone}
    <p class="gone">{dm.name} left the room.</p>
  {:else}
    <form class="composer" onsubmit={submit}>
      {#if reply || editing}
        <div class="replying">
          <span>{editing ? 'Editing your message' : `Replying to ${reply.name}`}</span>
          <button type="button" class="icon" aria-label="Cancel" onclick={() => ((text = editing ? '' : text), (reply = editing = null))}>×</button>
        </div>
      {/if}
      <!-- Lucide's paperclip (ISC) -->
      <button type="button" class="clip-btn icon" title="Send a file" aria-label="Send a file" onclick={() => picker.click()}>
        <svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"
          ><path d="m16 6-8.414 8.586a2 2 0 0 0 2.829 2.829l8.414-8.586a4 4 0 1 0-5.657-5.657l-8.379 8.551a6 6 0 1 0 8.485 8.485l8.379-8.551" /></svg
        >
      </button>
      <input
        {onpaste}
        bind:this={box}
        bind:value={text}
        {oninput}
        onfocus={() => (ui.typing = true)}
        onblur={() => (ui.typing = false)}
        enterkeyhint="send"
        maxlength="4000"
        aria-label="Message"
        placeholder={dm ? `Message ${dm.name}` : `Message #${channel?.name ?? ''}`}
      />
      <!-- after the message box: `.composer input` stays the message box -->
      <input type="file" hidden bind:this={picker} onchange={(e) => (e.target.files[0] && sendFile(e.target.files[0]), (e.target.value = ''))} />
      <!-- as today's composer: GIF is a word, Send is Lucide's send-horizontal (ISC) -->
      <button type="button" class="gif-btn" title="Send a GIF" aria-label="Send a GIF" onclick={() => (picking = true)}>GIF</button>
      <button class="primary send" type="submit" aria-label="Send">
        <svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"
          ><path d="M3.714 3.048a.498.498 0 0 0-.683.627l2.843 7.627a2 2 0 0 1 0 1.396l-2.842 7.627a.498.498 0 0 0 .682.627l18-8.5a.5.5 0 0 0 0-.904z" /><path
            d="M6 12h16"
          /></svg
        >
      </button>
    </form>
  {/if}
</section>

{#if picking}
  <Gifs onpick={sendGif} onclose={() => (picking = false)} />
{/if}

{#if actions}
  <Sheet label="Message actions" onclose={close}>
    {#if !dm && actions.id != null}
      <div class="msg-reacts" role="group" aria-label="React">
        {#each QUICK as e (e)}<button class="react" onclick={() => act((m) => react(m, e))}>{e}</button>{/each}
        <button class="react" aria-label="More reactions" aria-expanded={more} onclick={() => (more = !more)}>＋</button>
      </div>
      {#if more}
        <div class="msg-reacts more" role="group" aria-label="More reactions">
          {#each MORE as e (e)}<button class="react" onclick={() => act((m) => react(m, e))}>{e}</button>{/each}
        </div>
      {/if}
    {/if}
    <div class="rows">
      {#if !dm && actions.id != null}<button onclick={() => act(startReply)}>Reply</button>{/if}
      <button onclick={() => act((m) => navigator.clipboard?.writeText(m.text))}>Copy text</button>
      {#if !dm && actions.id != null}
        <button onclick={() => act((m) => send('pin', { channel: channel.name, id: m.id, pinned: !m.pinned }))}>{actions.pinned ? 'Unpin' : 'Pin'}</button>
        <button onclick={() => act((m) => send('markUnread', { channel: channel.name, id: m.id }))}>Mark unread</button>
        <button onclick={() => act((m) => toggleSaved(channel.name, m))}>{isSaved(channel.name, actions.id) ? 'Remove from Saved' : 'Save for later'}</button>
        {#if actions.mine && !actions.file}<button onclick={() => act(startEdit)}>Edit</button>{/if}
        {#if actions.mine || admin}
          <button class="danger" onclick={() => act((m) => send('delete', { channel: channel.name, id: m.id }))}>Delete</button>
        {/if}
      {/if}
    </div>
  </Sheet>
{/if}

<style>
  .gif-btn { background: none; color: var(--muted); font-size: 13px; font-weight: 600; letter-spacing: 0.5px; }
  .gif-btn:hover { color: var(--fg); }
  .send { display: grid; place-items: center; }
  .clip-btn { background: none; color: var(--muted); display: grid; place-items: center; }
  .clip-btn svg, .file-get svg { width: 20px; height: 20px; }
  .file-card { display: flex; align-items: center; gap: 8px; max-width: 440px; padding: 8px; border: 1px solid var(--line, #3f4147); border-radius: 8px; }
  .file-card.pic-file { border: none; padding: 2px 0; }
  .file-meta { display: flex; flex-direction: column; min-width: 0; flex: 1; }
  .file-name { font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .file-size, .file-status { color: var(--muted); font-size: 12px; }
  .file-get { background: none; color: var(--muted); display: grid; place-items: center; }
  .send svg { width: 20px; height: 20px; }
</style>
