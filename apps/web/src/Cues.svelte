<script>
  // Plays the call's cues from what the room says, and keeps the call's device settings (none while deafened, none out of voice): a blip for your own Mute,
  // Deafen and leaving, a knock when someone joins your channel, a door when someone leaves it.
  import { core, me, myVoice, send } from './core.svelte.js';
  import { watchDelays } from './delays.svelte.js';
  import { cues, playCue, stateCue, blipAllowed, diffVoice } from './cues.svelte.js';

  const muted = $derived(!!me()?.muted);
  const deafened = $derived(!!me()?.deafened);
  const voice = $derived(myVoice());
  const ids = $derived(voice ? core.people.members.filter((m) => m.voice === voice && !m.isMe && !m.ghost).map((m) => m.id).join() : '');
  const joinOn = $derived(core.notifyVm.switches.find((s) => s.key === 'soundJoin')?.on !== false);

  // this device's Audio quality goes to the core once the page is up: it begins on Max
  $effect(() => {
    const q = localStorage.audioQuality;
    if (core.ready && q && q !== core.room.call.quality && ['Max', 'High', 'DataSaver'].includes(q)) send('setAudioQuality', q);
  });
  // each friend's delay is read while we are in a call
  $effect(() => (voice ? watchDelays() : undefined));

  let was = null; // what the last run saw
  $effect(() => {
    const now = { muted, deafened, voice, ids: ids ? ids.split(',').map(Number) : [] };
    const before = was;
    was = now;
    if (!before?.voice) return; // joining voice announces nobody and blips nothing
    if (!now.voice) return blipAllowed('disconnect', before.deafened, cues.blips) && playCue('disconnect');
    if (before.voice !== now.voice) return; // a switch of channel: the new list is not "everyone joined"
    const kind = stateCue(before, now);
    if (kind && blipAllowed(kind, now.deafened, cues.blips)) playCue(kind);
    if (!joinOn || now.deafened) return;
    const { joined, left } = diffVoice(before.ids, now.ids);
    if (joined.length) playCue('join');
    else if (left.length) playCue('leave');
  });
</script>
