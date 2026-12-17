<script>
  // Who's here, then the Offline group. A tap opens a person's card; a long press opens their menu.
  import { core, send, me, myVoice, notice } from './core.svelte.js';
  import { ui } from './page.svelte.js';
  import { longpress } from './longpress.js';
  import Sheet from './Sheet.svelte';
  import Icon from './Icon.svelte';
  import Delay from './Delay.svelte';
  import DelayGraph from './DelayGraph.svelte';
  import LiveTag from './LiveTag.svelte';

  let card = $state(null);
  let menu = $state(null);
  const liveCard = $derived(card ? (core.people.members.find((m) => m.id === card.id) ?? card) : null); // the roster is replaced on every update

  // Ring: while you are in voice and they aren't in your channel. The room limits it (1 per 30 s to the same friend, 5 a
  // minute); the button waits those 30 s as well, and what the room refuses comes back as a notice.
  const RING_WAIT = 30000;
  let rung = $state({}); // id -> when
  let clock = $state(Date.now());
  $effect(() => {
    if (!Object.keys(rung).length) return;
    const t = setInterval(() => (clock = Date.now()), 1000);
    return () => clearInterval(t);
  });
  const canRing = (p) => !!myVoice() && !p.isMe && !p.ghost && p.voice !== myVoice();
  const waiting = (p) => rung[p.id] && clock - rung[p.id] < RING_WAIT;
  function ring(p) {
    if (waiting(p)) return;
    clock = rung[p.id] = Date.now();
    send('ring', { to: p.id });
    notice(`Ringing ${p.name}…`);
  }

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

{#if card}
  <Sheet label={card.name} onclose={() => (card = null)}>
    <div class="person-card">
      <span class="avatar big" aria-hidden="true">{#if card.pic}<img src={card.pic} alt="" />{:else}{card.name.slice(0, 1).toUpperCase()}{/if}</span>
      <h3>{card.name}</h3>
      {#if card.status}<p>{card.emoji ?? ''} {card.status}</p>{/if}
      {#if card.profile?.about}<p class="about">{card.profile.about}</p>{/if}
      {#if liveCard.voice !== false && !card.isMe}<div class="chips-row"><Delay id={card.id} /></div><DelayGraph id={card.id} />{/if}
      <div class="card-buttons">
        {#if !card.isMe}<button class="primary" onclick={() => message(card)}>Message</button>{/if}
        {#if canRing(liveCard)}<button class="ring-btn" disabled={waiting(card)} onclick={() => ring(card)}><Icon name="bell" /> {waiting(card) ? 'Ringing…' : 'Ring'}</button>{/if}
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
