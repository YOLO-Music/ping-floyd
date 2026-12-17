<script>
  // Who's here, then the Offline group. A tap opens a person's card; a long press opens their menu.
  import { core, send } from './core.svelte.js';
  import { ui } from './page.svelte.js';
  import { longpress } from './longpress.js';
  import Sheet from './Sheet.svelte';

  let card = $state(null);
  let menu = $state(null);

  function message(p) {
    card = menu = null;
    send('readDm', { with: p.id }); // opens the conversation
    ui.view = { kind: 'dm', with: p.id };
    ui.tab = 'chat';
    ui.drawer = false;
  }
</script>

<section class="people" aria-label="People">
  <h3>Here — {core.people.members.length}</h3>
  <ul>
    {#each core.people.members as p (p.id)}
      <li class:ghost={p.ghost}>
        <button
          class="person"
          use:longpress={() => (menu = p)}
          onclick={() => (card = p)}
        >
          <span class="avatar" aria-hidden="true">{#if p.pic}<img src={p.pic} alt="" />{:else}{p.name.slice(0, 1).toUpperCase()}{/if}</span>
          <span class="who">{p.name}{p.isMe ? ' (you)' : ''}</span>
          {#if p.voice !== false}<span class="state">🔊</span>{/if}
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

{#if card}
  <Sheet label={card.name} onclose={() => (card = null)}>
    <div class="person-card">
      <span class="avatar big" aria-hidden="true">{#if card.pic}<img src={card.pic} alt="" />{:else}{card.name.slice(0, 1).toUpperCase()}{/if}</span>
      <h3>{card.name}</h3>
      {#if card.status}<p>{card.emoji ?? ''} {card.status}</p>{/if}
      {#if card.profile?.about}<p class="about">{card.profile.about}</p>{/if}
      <div class="card-buttons">
        {#if !card.isMe}<button class="primary" onclick={() => message(card)}>Message</button>{/if}
        <button onclick={() => (card = null)}>Close</button>
      </div>
    </div>
  </Sheet>
{/if}

{#if menu}
  <Sheet label={menu.name} onclose={() => (menu = null)}>
    <div class="rows">
      <button onclick={() => ((card = menu), (menu = null))}>Profile</button>
      {#if !menu.isMe}<button onclick={() => message(menu)}>Message</button>{/if}
    </div>
  </Sheet>
{/if}
