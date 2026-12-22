<script>
  // Who is in a voice (a channel's, or a song's jam voice), under its row in the sidebar.
  import { core } from './core.svelte.js';
  import { openEars } from './page.svelte.js';
  import Delay from './Delay.svelte';
  import LiveTag from './LiveTag.svelte';
  import Icon from './Icon.svelte';

  let { channel } = $props();
</script>

<ul class="in-voice-list">
  {#each core.people.members.filter((m) => m.voice === channel) as m (m.id)}
    <li>
      {#if m.isMe}{m.name}{core.people.elsewhere === channel ? ' (on another device)' : ''}{:else}<button class="voice-row" aria-haspopup="dialog" onclick={(e) => openEars(m, e.currentTarget)}>{m.name}</button><Delay id={m.callId} />{/if}
      {#if !m.isMe && m.ears.muted}<span class="ears-muted" role="img" aria-label="Muted for you" title="Muted for you"><Icon name="volume-x" /></span>{/if}
      <LiveTag member={m} />
    </li>
  {/each}
</ul>
