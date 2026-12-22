<script>
  // A friend rings you into their voice channel: a dialog (Join, Decline, Escape) and a trill every 3 s for 20 s. Do Not
  // Disturb, a muted room or a caller you muted: the dialog only; Deafen: no tone. While the tab is away it also shows a
  // silent system notification (through the service worker); its click shows the tab. It stops on Join, Decline, the time,
  // when the caller leaves that channel or you are in it.
  import { core, deafened, me, myVoice, ringed } from './core.svelte.js';
  import { ui, joinVoice } from './page.svelte.js';
  import { playCue, RING_MS } from './cues.svelte.js';
  import { show } from './notify.svelte.js';
  import Sheet from './ui/Sheet.svelte';

  let ringing = $state(null); // { from, channel, name }
  let tone = null;
  let timer;
  const stop = () => {
    clearTimeout(timer);
    tone?.disconnect();
    tone = null;
    ringing = null;
  };

  $effect(() => stop); // leaving the room silences it

  $effect(() => {
    const c = ringed.call;
    if (!c) return;
    ringed.call = null;
    const caller = core.people.members.find((m) => m.callId === c.from);
    if (!caller || caller.voice !== c.channel || myVoice() === c.channel) return;
    stop();
    const quiet = me()?.presence === 'dnd' || core.notifyVm.muted != null || caller.ears?.muted;
    ringing = { from: c.from, channel: c.channel, name: caller.name };
    timer = setTimeout(stop, RING_MS);
    if (!quiet && !deafened()) tone = playCue('ring');
    if (!quiet && (document.hidden || !document.hasFocus())) show({ title: `${caller.name} is ringing you`, body: `Join them in ${c.channel}`, target: null, silent: true });
  });

  // each roster: the caller left or moved, or you joined them yourself
  $effect(() => {
    if (ringing && (core.people.members.find((m) => m.callId === ringing.from)?.voice !== ringing.channel || myVoice() === ringing.channel)) stop();
  });

  function join() {
    const c = ringing.channel;
    stop();
    ui.tab = 'voice';
    joinVoice(c); // in the tap: the mic and the audio start in it
  }
</script>

{#if ringing}
  <Sheet label="Ring" onclose={stop}>
    <div class="ring">
      <h2 class="sheet-title">{ringing.name} is ringing you</h2>
      <p>Join them in {ringing.channel}?</p>
      <div class="card-buttons">
        <button class="primary" onclick={join}>Join</button>
        <button onclick={stop}>Decline</button>
      </div>
    </div>
  </Sheet>
{/if}
