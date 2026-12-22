<script>
  import Icon from './Icon.svelte';
  // Who's here, then the Offline group. A tap opens a person's card; a long press opens their menu.
  import { core } from './core.svelte.js';
  import { ui, message, openEars } from './page.svelte.js';
  import { longpress } from './longpress.js';
  import Sheet from './ui/Sheet.svelte';
  import Delay from './Delay.svelte';
  import LiveTag from './LiveTag.svelte';

  let menu = $state(null);
</script>

<section class="people" aria-label="People">
  <h3>Here — {core.people.members.length}</h3>
  <ul>
    {#each core.people.members as p (p.id)}
      <li class:ghost={p.ghost}>
        <button
          class="person"
          use:longpress={() => (menu = p)}
          onclick={() => (ui.card = p)}
        >
          <span class="avatar" aria-hidden="true">{#if p.pic}<img src={p.pic} alt="" />{:else}{p.name.slice(0, 1).toUpperCase()}{/if}</span>
          <span class="who">{p.name}{p.isMe ? ' (you)' : ''}</span>
          {#if p.voice !== false}<span class="state" title="In voice"><Icon name="volume-2" /></span>{/if}
          {#if p.voice !== false && !p.isMe}<Delay id={p.id} />{/if}
          <LiveTag member={p} />
          {#if p.status}<span class="status">{p.emoji ?? ''} {p.status}</span>{/if}
        </button>
      </li>
    {/each}
  </ul>
  {#if core.people.offline.length}
    <h3>Offline — {core.people.offline.length}</h3>
    <ul>
      {#each core.people.offline as o (o.who)}
        <li class="offline"><span class="avatar" aria-hidden="true">{o.name.slice(0, 1).toUpperCase()}</span> <span class="who">{o.name}</span></li>
      {/each}
    </ul>
  {/if}
</section>

{#if menu}
  <Sheet label={menu.name} onclose={() => (menu = null)}>
    <div class="rows">
      <button onclick={() => ((ui.card = menu), (menu = null))}>Profile</button>
      {#if !menu.isMe}<button onclick={() => (message(menu), (menu = null))}>Message</button>{/if}
      {#if !menu.isMe && menu.voice}<button onclick={() => (openEars(menu), (menu = null))}>Voice and instrument</button>{/if}
    </div>
  </Sheet>
{/if}
