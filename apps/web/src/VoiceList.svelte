<script>
  // Who is in a voice (a channel's, or a song's jam voice), under its row in the sidebar.
  import { core, myVoice } from './core.svelte.js';
  import { badgeOf, nameOf } from './me.js';
  import MicBadge from './MicBadge.svelte';
  import { openEars } from './page.svelte.js';
  import Delay from './Delay.svelte';
  import LiveTag from './LiveTag.svelte';
  import Icon from './Icon.svelte';
  import Avatar from './Avatar.svelte';

  let { channel } = $props();
</script>

<ul class="in-voice-list">
  {#each core.people.members.filter((m) => m.voice === channel) as m (m.id)}
    <!-- today's row: in your own channel the status badge, name color and font, their own mute, dimmed until the call is up; other channels just picture and name -->
    <li class:speaking={core.room.call.speaking.includes(m.callId)} class:connecting={channel === myVoice() && !m.isMe && !m.ghost && !core.room.call.up.includes(m.callId)}>
      <Avatar name={m.name} pic={m.pic} presence={channel === myVoice() ? badgeOf(m.presence) : undefined} />
      {#if m.isMe}<span class="voice-name" {...channel === myVoice() ? nameOf(m.profile) : {}}>{m.name}{core.people.elsewhere === channel ? ' (on another device)' : ''}</span>{:else}<button class="voice-row voice-name" {...channel === myVoice() ? nameOf(m.profile) : {}} aria-haspopup="dialog" onclick={(e) => openEars(m, e.currentTarget)}>{m.name}</button><Delay id={m.callId} />{/if}
      {#if channel === myVoice()}<MicBadge member={m} />{/if}
      {#if !m.isMe && m.ears.muted}<span class="ears-muted" role="img" aria-label="Muted for you" title="Muted for you"><Icon name="volume-x" /></span>{/if}
      <LiveTag member={m} />
    </li>
  {/each}
</ul>
