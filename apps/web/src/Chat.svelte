<script>
  // A text channel or a DM: the messages, who's typing, and the message box. Names and text come from other people:
  // they're only ever set as text ({…} in Svelte), never as markup.
  import { tick } from 'svelte';
  import { core, send, me } from './core.svelte.js';
  import { ui } from './page.svelte.js';
  import { longpress } from './longpress.js';
  import Sheet from './Sheet.svelte';
  import Gifs from './Gifs.svelte';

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
  const timeOf = (ts) => new Date(ts).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
</script>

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
        {:else if m.text}<p class="text">{m.text}{#if m.edited}<span class="edited"> (edited)</span>{/if}</p>{/if}
        {#if m.image && /^data:image\/(jpeg|gif);/.test(m.image.src)}
          <img class="pic" src={m.image.src} width={m.image.w} height={m.image.h} alt="" />
        {/if}
        {#if m.file}<p class="file">📎 {m.file.name} ({m.file.size})</p>{/if}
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
      <input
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
        {#if actions.mine}<button onclick={() => act(startEdit)}>Edit</button>{/if}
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
  .send svg { width: 20px; height: 20px; }
</style>
