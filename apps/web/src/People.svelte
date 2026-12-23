<script>
  import Icon from './Icon.svelte';
  import Avatar from './Avatar.svelte';
  import { badgeOf, nameOf } from './me.js';
  import { memberGroups } from './member-groups.js';
  // Today's groups, folding. A tap opens a person's card; a long press opens their menu.
  import { core, inbox } from './core.svelte.js';
  import { ui, message, openEars } from './page.svelte.js';
  import { longpress } from './longpress.js';
  import Sheet from './ui/Sheet.svelte';
  import Delay from './Delay.svelte';
  import LiveTag from './LiveTag.svelte';

  // me, onsettings: a phone's People tab starts with your own row and the gear
  let { me = null, onsettings = null } = $props();
  let menu = $state(null);
  // Block holds in every room (#625)
  const blockKey = $derived(menu && !menu.isMe ? inbox('key', menu.id) : null);
  const blocked = $derived(core.inbox.blocked.some((b) => b.key === blockKey));
  const toggleBlock = () => (blocked ? inbox('unblock', blockKey) : inbox('block', { key: blockKey, name: menu.name }), (menu = null));
  // Invisible, or only their app watching in the background (pf-core marks both), reads as Offline (#550)
  const groups = $derived(memberGroups(core.people.members, core.people.offline));
</script>

<section class="people" aria-label="People">
  {#if me}
    <div class="people-me" role="group" aria-label="You">
      <Avatar name={me.name} pic={me.pic} presence={badgeOf(me.presence)} />
      <span class="me-name" {...nameOf(me.profile)}>{me.name}</span>
      <button class="icon" aria-label="Settings" onclick={onsettings}><Icon name="settings" /></button>
    </div>
  {/if}
  {#each groups as [title, rows] (title)}
    <details class="member-group" open>
      <summary><h3>{title} — {rows.length}</h3></summary>
      <ul>
        {#each rows as p (p.id ?? p.who)}
          {@const off = title === 'Offline'}
          <li class:offline={off} class:ghost={p.ghost}>
            {#if p.id == null}
              <Avatar name={p.name} pic={p.pic} presence="offline" /> <span class="who">{p.name}</span>
            {:else}
              <button class="person" use:longpress={() => (menu = p)} onclick={() => (ui.card = p)}>
                <Avatar name={p.name} pic={p.pic} presence={off ? 'offline' : badgeOf(p.presence)} />
                <span class="person-who">
                  <span class="who" {...off ? {} : nameOf(p.profile)}>{p.name}</span>
                  {#if (p.status || p.emoji) && !off}<span class="status">{p.emoji ?? ''} {p.status}</span>{/if}
                </span>
                {#if p.isMe}<span class="you-tag">you</span>{/if}
                {#if p.admin}<span class="tag-icon admin" role="img" aria-label="Admin" title="Admin"><Icon name="crown" /></span>{/if}
                {#if !off && p.voice !== false}<span class="tag-icon voice" role="img" aria-label="In voice" title="In voice"><Icon name="volume-2" /></span>{/if}
                {#if !off && p.voice !== false && !p.isMe}<Delay id={p.callId} />{/if}
                {#if !off}<LiveTag member={p} />{/if}
              </button>
            {/if}
          </li>
        {/each}
      </ul>
    </details>
  {/each}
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
