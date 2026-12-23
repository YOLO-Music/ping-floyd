<script>
  // A message's actions. `channel` is where it is (none: a direct message, which only copies); each other action shows
  // when its handler is given.
  import Sheet from './ui/Sheet.svelte';
  import Icon from './Icon.svelte';
  import { send } from './core.svelte.js';

  const QUICK = ['👍', '❤️', '😂', '😮', '😢', '🎉'];

  let { m, channel = null, saved = false, onclose, onunread, onreact, onpick, onreply, onforward, other = null, onmessage, onpin, onsave, onedit, ondelete } = $props();
  const song = $derived(!!channel?.startsWith('jam:')); // a song's chat has no links and no read mark (today's menu)
  const there = $derived(!!channel && m.id != null);
  function act(f) {
    const was = m; // `m` is gone once closed
    onclose();
    f(was);
  }
  // `other` is gone once closed too
  function message(to) {
    onclose();
    onmessage(to);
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
      <button class="react" aria-label="More reactions" aria-haspopup="dialog" onclick={() => act(onpick)}><Icon name="plus" /></button>
    </div>
  {/if}
  <div class="rows">
    {#if there && onreply}<button onclick={() => act(onreply)}><Icon name="reply" />Reply</button>{/if}
    {#if there && onforward && !m.file}<button onclick={() => act(onforward)}><Icon name="forward" />Forward</button>{/if}
    <button onclick={() => act((m) => navigator.clipboard?.writeText(m.text))}><Icon name="copy" />Copy text</button>
    {#if there}
      {#if !song}<button onclick={() => act((m) => navigator.clipboard?.writeText(`pf:${channel}/${m.id}`))}><Icon name="link" />Copy link</button>{/if}
      {#if !song}<button onclick={() => act(unread)}><Icon name="message-square" />Mark unread</button>{/if}
      {#if other}<button onclick={() => message(other)}><Icon name="message-square" />Message {other.name}</button>{/if}
      {#if onpin}<button onclick={() => act(onpin)}><Icon name="pin" />{m.pinned ? 'Unpin' : 'Pin'}</button>{/if}
      {#if onsave}<button onclick={() => act(onsave)}><Icon name="bookmark" />{saved ? 'Remove from Saved' : 'Save for later'}</button>{/if}
      {#if onedit}<button onclick={() => act(onedit)}><Icon name="pencil" />Edit</button>{/if}
      {#if ondelete}<button class="danger" onclick={() => act(ondelete)}><Icon name="trash-2" />Delete</button>{/if}
    {/if}
  </div>
</Sheet>
