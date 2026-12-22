<script>
  // Notifications: this channel's bell and mute, the room's, and this device's switches (pf-core's Notifier keeps them).
  // The browser's permission is asked only here, in the tap that turns browser notifications on.
  import { core, session, notifyChange, inbox } from './core.svelte.js';
  import { ui } from './page.svelte.js';
  import { permission, askPermission, testNotification } from './notify.svelte.js';
  import { cues, setBlips } from './cues.svelte.js';
  import { presence, setPresence } from './me.js';
  import Sheet from './ui/Sheet.svelte';
  import Icon from './Icon.svelte';

  let { onclose } = $props();
  const vm = $derived(core.notifyVm);
  const url = $derived(session.url);
  const channel = $derived(ui.view.kind === 'channel' ? ui.view.name : null);
  const chan = $derived(channel ? vm.channels[channel] : null);
  // only what a browser can do: Desktop notifications (here, browser ones) and the unread badge
  const switches = $derived(vm.switches.filter((s) => s.key === 'notifyToast' || s.key === 'notifyBadge' || s.key === 'soundJoin'));
  const words = { notifyToast: 'Notifications when this tab is in the background', notifyBadge: 'Unread count on the tab and app icon', soundJoin: 'Knock and door when someone joins or leaves voice' };

  let dnd = $state(presence() === 'dnd');
  const until = (t) => (t === 0 ? 'until you turn it back on' : `until ${new Date(t).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })}`);
  async function flip(s) {
    const on = !s.on;
    if (on && s.key === 'notifyToast') await askPermission();
    notifyChange('switch', { key: s.key, on });
  }
</script>

<Sheet label="Notifications" {onclose}>
  <h2 class="sheet-title">Notifications</h2>
  {#snippet bell(level, set)}
    <div class="segment" role="group" aria-label="Notify me about">
      {#each vm.levels as l (l.key)}<button aria-pressed={level === l.key} onclick={() => set(l.key)}>{l.name}</button>{/each}
    </div>
  {/snippet}
  {#snippet mutes(muted, set)}
    <div class="chips-row" role="group" aria-label="Mute">
      {#if muted != null}
        <button class="chip" onclick={() => set(null)}><Icon name="bell" /> Unmute · muted {until(muted)}</button>
      {:else}
        {#each vm.mutes as [label, ms] (ms)}<button class="chip" onclick={() => set(ms)}><Icon name="bell-off" /> {label}</button>{/each}
      {/if}
    </div>
  {/snippet}

  {#if chan}
    <h3>#{channel}</h3>
    {@render bell(chan.level, (level) => notifyChange('level', { url, channel, level }))}
    {#if vm.muted != null}
      <p class="hint">Muted with the room.</p>
    {:else}
      {@render mutes(chan.muted, (ms) => notifyChange('mute', { url, channel, ms }))}
    {/if}
  {/if}
  <h3>This room</h3>
  {@render bell(vm.level, (level) => notifyChange('roomLevel', { url, level }))}
  {@render mutes(vm.muted, (ms) => notifyChange('mute', { url, channel: null, ms }))}

  <h3>Song chats</h3>
  {@render bell(vm.songLevel, (level) => notifyChange('songLevel', { level }))}

  <h3>On this device</h3>
  <button class="switch-row" role="switch" aria-checked={!core.inbox.off} onclick={() => inbox('off', !core.inbox.off)}>
    <span>Direct messages<br /><small class="hint">Off: nothing anyone sends you is shown or kept, in any room, and nothing of yours is sent.</small></span><i class="knob" aria-hidden="true"></i>
  </button>
  <button class="switch-row" role="switch" aria-checked={dnd} onclick={() => setPresence((dnd = !dnd) ? 'dnd' : 'online')}>
    <span>Do Not Disturb<br /><small class="hint">No toasts or notifications from any room.</small></span><i class="knob" aria-hidden="true"></i>
  </button>
  {#each switches as s (s.key)}
    {@const blocked = s.key === 'notifyToast' && permission.v === 'denied'}
    <button class="switch-row" role="switch" aria-checked={s.on && !blocked} disabled={blocked} onclick={() => flip(s)}>
      <span>{words[s.key] ?? s.label}</span><i class="knob" aria-hidden="true"></i>
    </button>
  {/each}
  <button class="switch-row" role="switch" aria-checked={cues.blips} onclick={() => setBlips(!cues.blips)}>
    <span>Blips for mute, deafen and leaving voice</span><i class="knob" aria-hidden="true"></i>
  </button>
  {#if permission.v === 'denied'}
    <p class="hint">Your browser blocks notifications for this site. Allow them in its site settings to get them in the background.</p>
  {:else if permission.v === 'unsupported'}
    <p class="hint">This browser can't show notifications. You still get the unread count and in-app alerts.</p>
  {:else if permission.v === 'default'}
    <div class="chips-row"><button class="chip" onclick={askPermission}><Icon name="bell" /> Allow in this browser</button></div>
    <p class="hint">Your browser asks only when you tap this.</p>
  {:else}
    <div class="chips-row"><button class="chip" onclick={testNotification}><Icon name="bell" /> Send a test notification</button></div>
  {/if}
</Sheet>
