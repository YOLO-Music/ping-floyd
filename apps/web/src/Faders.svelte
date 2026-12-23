<script>
  import Slider from './ui/Slider.svelte';
  // Your own mix of one friend (My ears), kept by their name: their voice, and their instrument while they send one, each
  // in dB with its mute and the live level of what they send. The quick popover and the person card share it.
  import { core, send, friendLevels, iphone, speaker } from './core.svelte.js';
  import { ui } from './page.svelte.js';
  import { FLOOR, toDb, toVol, dbText } from './db.js';
  import Icon from './Icon.svelte';

  let { friend } = $props();
  const set = (change) => send('setEars', { name: friend.name, ears: { ...friend.ears, ...change } });
  const channels = $derived([
    ['Voice', 'volume', 'muted', 0],
    ...(core.room.call.instruments.includes(friend.callId) ? [['Instrument', 'instrument_volume', 'instrument_muted', 1]] : [])
  ]);
  let levels = $state([0, 0]);
  // iOS ignores an <audio>'s volume, the earpiece's path: only mute works there
  const fixed = $derived(iphone && !speaker.on);
  $effect(() => {
    if (!ui.visible) return;
    const t = setInterval(() => (levels = friendLevels()[friend.callId] ?? [0, 0]), 100);
    return () => clearInterval(t);
  });
</script>

<div class="ears">
  {#each channels as [label, vol, mute, i] (label)}
    <div class="ear" role="group" aria-label={label} style:--fill="{(1 - toDb(friend.ears[vol]) / FLOOR) * 100}%">
      <span>{label}</span> <output>{dbText(friend.ears[vol])}</output>
      <Slider def={0} disabled={fixed} min={FLOOR} max="0" step="1" aria-label={`${friend.name}'s ${label.toLowerCase()}`} value={toDb(friend.ears[vol])} oninput={(e) => set({ [vol]: toVol(+e.currentTarget.value), [mute]: false })} />
      <button class="icon" aria-pressed={friend.ears[mute]} aria-label={i ? `Mute ${friend.name}'s instrument` : `Mute ${friend.name} for me`} onclick={() => set({ [mute]: !friend.ears[mute] })}><Icon name={friend.ears[mute] ? 'volume-x' : 'volume-2'} /></button>
      <div class="ear-meter" aria-hidden="true"><i style:width="{Math.max(0, (1 - toDb(levels[i]) / FLOOR) * 100)}%"></i></div>
    </div>
  {/each}
  {#if fixed}<p class="ears-hint">Turn Speaker on to change volume.</p>{/if}
</div>
