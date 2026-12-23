<script>
  // A message's actions. `channel` is where it is (none: a direct message, which only copies); each other action shows
  // when its handler is given.
  import Sheet from './ui/Sheet.svelte';
  import Icon from './Icon.svelte';
  import { send } from './core.svelte.js';

  const QUICK = ['👍', '❤️', '😂', '😮', '😢', '🎉'];
  const MORE = '😀 😁 🤣 😊 😍 🤩 😘 😎 🤔 🙄 😴 🥳 😭 😡 🤯 🥺 🙏 👏 🙌 💪 👀 🔥 ✨ 💯 ✅ ❌ 🎸 🥁 🎹 🎤 🎧 🎶 🍕 🍺 ☕ 💜'.split(' ');

  let { m, channel = null, saved = false, onclose, onunread, onreact, onreply, onpin, onsave, onedit, ondelete } = $props();
  let more = $state(false);
  const there = $derived(!!channel && m.id != null);
  function act(f) {
    const was = m; // `m` is gone once closed
    onclose();
    f(was);
  }
  function unread(was) {
    onunread(channel);
    send('markUnread', { channel, id: was.id });
  }
</script>

<Sheet label="Message actions" {onclose}>
  {#if there && onreact}
    <div class="msg-reacts" role="group" aria-label="React">
      {#each QUICK as e (e)}<button class="react" onclick={() => act((m) => onreact(m, e))}>{e}</button>{/each}
      <button class="react" aria-label="More reactions" aria-expanded={more} onclick={() => (more = !more)}><Icon name="plus" /></button>
    </div>
    {#if more}
      <div class="msg-reacts more" role="group" aria-label="More reactions">
        {#each MORE as e (e)}<button class="react" onclick={() => act((m) => onreact(m, e))}>{e}</button>{/each}
      </div>
    {/if}
  {/if}
  <div class="rows">
    {#if there && onreply}<button onclick={() => act(onreply)}><Icon name="reply" />Reply</button>{/if}
    <button onclick={() => act((m) => navigator.clipboard?.writeText(m.text))}><Icon name="copy" />Copy text</button>
    {#if there}
      {#if onpin}<button onclick={() => act(onpin)}><Icon name="pin" />{m.pinned ? 'Unpin' : 'Pin'}</button>{/if}
      <button onclick={() => act(unread)}><Icon name="message-square" />Mark unread</button>
      {#if onsave}<button onclick={() => act(onsave)}><Icon name="bookmark" />{saved ? 'Remove from Saved' : 'Save for later'}</button>{/if}
      {#if onedit}<button onclick={() => act(onedit)}><Icon name="pencil" />Edit</button>{/if}
      {#if ondelete}<button class="danger" onclick={() => act(ondelete)}><Icon name="trash-2" />Delete</button>{/if}
    {/if}
  </div>
</Sheet>
