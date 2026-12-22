<script>
  import Icon from './Icon.svelte';
  import { baby } from './effects.svelte.js';
  // Who's here, then the Offline group. A tap opens a person's card; a long press opens their menu.
  import { core, inbox } from './core.svelte.js';
  import { ui, message, openEars } from './page.svelte.js';
  import { longpress } from './longpress.js';
  import Sheet from './ui/Sheet.svelte';
  import Delay from './Delay.svelte';
  import LiveTag from './LiveTag.svelte';

  let menu = $state(null);
  // Block holds in every room (#625)
  const blockKey = $derived(menu && !menu.isMe ? inbox('key', menu.id) : null);
  const blocked = $derived(core.inbox.blocked.some((b) => b.key === blockKey));
  const toggleBlock = () => (blocked ? inbox('unblock', blockKey) : inbox('block', { key: blockKey, name: menu.name }), (menu = null));
  // Invisible, or only their app watching in the background (pf-core marks both), reads as Offline (#550)
  const here = $derived(core.people.members.filter((p) => p.presence !== 'invisible'));
  const away = $derived(core.people.members.filter((p) => p.presence === 'invisible'));
</script>

<section class="people" aria-label="People">
  <h3>Here — {here.length}</h3>
  <ul>
    {#each here as p (p.id)}
      <li class:ghost={p.ghost}>
        <button
          class="person"
          use:longpress={() => (menu = p)}
          onclick={() => (ui.card = p)}
        >
          <span class="avatar" {@attach baby(p.name)} aria-hidden="true">{#if p.pic}<img src={p.pic} alt="" />{:else}{p.name.slice(0, 1).toUpperCase()}{/if}</span>
          <span class="who">{p.name}{p.isMe ? ' (you)' : ''}</span>
          {#if p.voice !== false}<span class="state" title="In voice"><Icon name="volume-2" /></span>{/if}
          {#if p.voice !== false && !p.isMe}<Delay id={p.callId} />{/if}
          <LiveTag member={p} />
          {#if p.status}<span class="status">{p.emoji ?? ''} {p.status}</span>{/if}
        </button>
      </li>
    {/each}
  </ul>
  {#if away.length || core.people.offline.length}
    <h3>Offline — {away.length + core.people.offline.length}</h3>
    <ul>
      {#each away as p (p.id)}
        <li class="offline">
          <button class="person" use:longpress={() => (menu = p)} onclick={() => (ui.card = p)}>
            <span class="avatar" {@attach baby(p.name)} aria-hidden="true">{#if p.pic}<img src={p.pic} alt="" />{:else}{p.name.slice(0, 1).toUpperCase()}{/if}</span>
            <span class="who">{p.name}{p.isMe ? ' (you)' : ''}</span>
          </button>
        </li>
      {/each}
      {#each core.people.offline as o (o.who)}
        <li class="offline"><span class="avatar" {@attach baby(o.name)} aria-hidden="true">{o.name.slice(0, 1).toUpperCase()}</span> <span class="who">{o.name}</span></li>
      {/each}
    </ul>
  {/if}
</section>

{#if menu}
  <Sheet label={menu.name} onclose={() => (menu = null)}>
    <div class="rows">
      <button onclick={() => ((ui.card = menu), (menu = null))}>Profile</button>
      {#if !menu.isMe}<button onclick={() => (message(menu), (menu = null))}>Message</button>{/if}
      {#if blockKey}<button onclick={toggleBlock}>{blocked ? 'Unblock' : 'Block'}</button>{/if}
      {#if !menu.isMe && menu.voice}<button onclick={() => (openEars(menu), (menu = null))}>Voice and instrument</button>{/if}
    </div>
  </Sheet>
{/if}

<style>
  /* a row that opens a card lines up with the rows above it */
  li.offline:has(.person) { padding: 0; }
</style>
