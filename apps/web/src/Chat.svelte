<script>
  // A text channel or a DM: the messages, who's typing, and the message box. Names and text come from other people:
  // they're only ever set as text ({…} in Svelte), never as markup.
  import { tick } from 'svelte';
  import { core, send, me } from './core.svelte.js';
  import { ui } from './page.svelte.js';
  import Sheet from './Sheet.svelte';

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
  let list = $state();
  let box = $state();

  // read while we look at it (and the tab is visible): the dot on ☰ and the Chat tab clears
  $effect(() => {
    if (ui.phone && ui.tab !== 'chat') return;
    if (document.visibilityState !== 'visible') return;
    if (channel?.unread) send('markRead', { channel: channel.name });
    if (dm?.unread) send('readDm', { with: dm.with });
  });

  // the newest message in view as they come, unless we've scrolled up to read
  $effect(() => {
    messages.length;
    if (!list) return;
    const atEnd = list.scrollHeight - list.scrollTop - list.clientHeight < 80;
    if (atEnd) tick().then(() => list && (list.scrollTop = list.scrollHeight));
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
  let press = null;
  function onpointerdown(e, m) {
    if (e.pointerType !== 'touch') return;
    const { clientX: x, clientY: y, currentTarget: el } = e;
    // 350 ms: before Android starts its own text selection at ~400 ms
    press = { x, y, timer: setTimeout(() => open(m, el), 350) };
  }
  function onpointermove(e) {
    if (press && Math.hypot(e.clientX - press.x, e.clientY - press.y) > 10) cancelPress();
  }
  function cancelPress() {
    clearTimeout(press?.timer);
    press = null;
  }
  function open(m, el) {
    cancelPress();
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
    box?.focus();
  };
  const startReply = (m) => {
    reply = { id: m.id, name: m.name, text: m.text.slice(0, 100) };
    editing = null;
    box?.focus();
  };
  const timeOf = (ts) => new Date(ts).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
</script>

<section class="chat" aria-label={dm ? `Messages with ${dm.name}` : `#${channel?.name ?? ''}`}>
  {#if channel?.topic}<p class="topic">{channel.topic}</p>{/if}
  <ol class="messages" bind:this={list}>
    {#each messages as m (m.key)}
      <li
        class="msg"
        class:mine={m.mine}
        class:mention={m.mentionsMe}
        tabindex="-1"
        onpointerdown={(e) => onpointerdown(e, m)}
        {onpointermove}
        onpointerup={cancelPress}
        onpointercancel={cancelPress}
        oncontextmenu={(e) => (e.preventDefault(), open(m, e.currentTarget))}
      >
        <div class="msg-head">
          <span class="who">{m.name}</span>
          <time>{timeOf(m.ts)}</time>
          {#if m.pinned}<span class="tag">pinned</span>{/if}
        </div>
        {#if m.reply}<blockquote class="quote"><b>{m.reply.name}</b> {m.reply.text}</blockquote>{/if}
        {#if m.fwd}<p class="fwd">Forwarded from {m.fwd.name}</p>{/if}
        {#if m.text}<p class="text">{m.text}{#if m.edited}<span class="edited"> (edited)</span>{/if}</p>{/if}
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
      <button class="primary" type="submit" aria-label="Send">➤</button>
    </form>
  {/if}
</section>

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
