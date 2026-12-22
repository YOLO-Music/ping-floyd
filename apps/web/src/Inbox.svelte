<script>
  // One inbox for direct messages across rooms (#625): the conversations, beside the open one where there's room for
  // both, else one screen at a time (a phone: the whole screen). The rules are pf-core's (pf-wasm's inbox.rs).
  import { onDestroy } from 'svelte';
  import { baby } from './effects.svelte.js';
  import { core, inbox } from './core.svelte.js';
  import { ui, showInbox } from './page.svelte.js';
  import { longpress } from './longpress.js';
  import Chat from './Chat.svelte';
  import Icon from './Icon.svelte';
  import Question from './ui/Question.svelte';
  import Sheet from './ui/Sheet.svelte';

  inbox('pull'); // what your other devices added
  const vm = $derived(core.inbox);
  const key = $derived(ui.view.with);
  const thread = $derived(vm.thread?.key === key ? vm.thread : null);
  // the conversation on screen is read; only while the tab is visible
  $effect(() => {
    inbox('look', { key, seen: !!key && ui.visible });
  });
  onDestroy(() => inbox('look', { key: null, seen: false }));

  const person = (id) => (id == null ? null : core.people.members.find((p) => p.id === id));
  const leave = () => (ui.view = { kind: 'channel', name: ui.view.from ?? '' });
  let menu = $state(null); // a conversation's menu
  let deleting = $state(null);
  function remove() {
    inbox('close', deleting.key);
    if (key === deleting.key) (ui.dm = null), showInbox();
    deleting = null;
  }
</script>

{#snippet face(name, member)}
  <span class="avatar" {@attach baby(name)} aria-hidden="true">{#if person(member)?.pic}<img src={person(member).pic} alt="" />{:else}{name.slice(0, 1).toUpperCase()}{/if}</span>
{/snippet}

<div class="inbox" class:one={thread}>
  {#if ui.phone}
    <header class="top">
      <button class="icon" aria-label="Back" onclick={() => (thread ? showInbox() : leave())}><Icon name="chevron-left" /></button>
      <h1 class="title">{thread ? `@${thread.name}` : 'Direct messages'}</h1>
    </header>
  {/if}
  <div class="panes">
    <div class="convs">
      {#if !vm.convs.length}
        <p class="hint">{vm.off ? 'Direct messages are off (Settings, Notifications).' : `No conversations yet. ${ui.phone ? 'Tap' : 'Click'} someone and choose Message.`}</p>
      {/if}
      <ul aria-label="Conversations">
        {#each vm.convs as c (c.key)}
          <li>
            <button class="chan" class:here={key === c.key} class:unread={c.unread > 0} aria-label={c.unread ? `${c.name}, ${c.unread} unread` : c.name} use:longpress={() => (menu = c)} onclick={() => showInbox(c.key)}>
              {@render face(c.name, c.member)}<span class="name">{c.name}</span>{#if c.unread}<span class="badge">{c.unread}</span>{/if}
            </button>
            <button class="icon" aria-label={`Delete the conversation with ${c.name}`} onclick={() => (deleting = c)}><Icon name="x" /></button>
          </li>
        {/each}
      </ul>
      {#if vm.blocked.length}
        <h3>Blocked</h3>
        <ul>
          {#each vm.blocked as b (b.key)}
            <li><span class="name">{b.name}</span><button aria-label={`Unblock ${b.name}`} onclick={() => inbox('unblock', b.key)}>Unblock</button></li>
          {/each}
        </ul>
      {/if}
    </div>
    {#if thread}
      <div class="thread">
        {#if !ui.phone}
          <header>
            <button class="icon back" aria-label="Back" onclick={() => ((ui.dm = null), showInbox())}><Icon name="chevron-left" /></button>
            {@render face(thread.name, thread.member)}<h2>@{thread.name}</h2>
          </header>
        {/if}
        {#key thread.key}<Chat />{/key}
      </div>
    {/if}
  </div>
</div>

{#if menu}
  <Sheet label={menu.name} onclose={() => (menu = null)}>
    <div class="rows">
      {#if person(menu.member)}<button onclick={() => ((ui.card = person(menu.member)), (menu = null))}>Profile</button>{/if}
      <button onclick={() => (inbox('block', { key: menu.key, name: menu.name }), (menu = null))}>Block</button>
    </div>
  </Sheet>
{/if}

{#if deleting}
  <Question text={`Delete the conversation with ${deleting.name}? Its history on this device goes.`} action="Delete" onaction={remove} oncancel={() => (deleting = null)} />
{/if}

<style>
  .inbox { flex: 1; min-height: 0; display: flex; flex-direction: column; container-type: inline-size; background: var(--bg); }
  :global(body.phone .behind) { position: relative; }
  :global(body.phone) .inbox { position: absolute; inset: 0; z-index: 5; }
  .panes { flex: 1; min-height: 0; display: flex; }
  .convs { width: 224px; flex: none; overflow-y: auto; padding: 8px; border-right: 1px solid var(--line); }
  .convs p { margin: 0; padding: 8px; }
  li { display: flex; align-items: center; gap: 4px; }
  li > .name { padding-left: 12px; }
  .chan { min-width: 0; min-height: var(--tap); }
  .name { flex: 1; min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .thread { flex: 1; min-width: 0; min-height: 0; display: flex; flex-direction: column; }
  .thread header { display: flex; align-items: center; gap: 8px; padding: 8px 16px; min-height: 48px; border-bottom: 1px solid var(--line); }
  h2 { font-size: 15px; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .back { display: none; }
  /* narrow: the list, or the conversation */
  @container (max-width: 560px) {
    .convs { width: 100%; border: 0; padding-bottom: max(8px, env(safe-area-inset-bottom)); }
    .one .convs { display: none; }
    .back { display: block; }
  }
</style>
