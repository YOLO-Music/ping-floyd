<script>
  // Settings → Sounds (today's section): what makes a noise on this device
  import Switch from './ui/Switch.svelte';
  import { core, notifyChange, boardSounds, setBoardSounds } from './core.svelte.js';
  import { cues, setBlips } from './cues.svelte.js';

  const on = (key) => core.notifyVm.switches.find((s) => s.key === key)?.on !== false;
  const flip = (key) => notifyChange('switch', { key, on: !on(key) });
</script>

{#snippet row(label, line, value, toggle)}
  <Switch on={value} onclick={toggle}><span>{label}<br /><small class="hint">{line}</small></span></Switch>
{/snippet}

{@render row('Message', 'A soft ping for a new message', on('msgSound'), () => flip('msgSound'))}
{@render row('Someone joins or leaves voice', 'A knock and a door', on('soundJoin'), () => flip('soundJoin'))}
{@render row('Mute, deafen and leave', 'A soft blip when you mute, deafen or leave voice', cues.blips, () => setBlips(!cues.blips))}
{@render row('Soundboard sounds from friends', "Off: you don't hear the sounds friends play (yours still play)", boardSounds.on, () => setBoardSounds(!boardSounds.on))}
