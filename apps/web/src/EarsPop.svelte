<script>
  // The quick popover from a friend's call tile or voice row (before you join too): their faders and Profile. Beside the
  // click on a computer, a bottom sheet on a phone. It closes when they leave voice.
  import { core } from './core.svelte.js';
  import { ui } from './page.svelte.js';
  import Sheet from './ui/Sheet.svelte';
  import Faders from './Faders.svelte';
  import DelayGraph from './DelayGraph.svelte';

  const friend = $derived(core.people.members.find((m) => m.id === ui.ears?.id));
  const close = () => (ui.ears = null);
  $effect(() => {
    if (ui.ears && !friend?.voice) close();
  });
</script>

{#if ui.ears && friend}
  <Sheet label={`${friend.name}'s volume`} at={ui.ears.at} onclose={close}>
    <h2 class="sheet-title">{friend.name}</h2>
    <Faders {friend} />
    <DelayGraph id={friend.callId} />
    <div class="rows"><button class="profile" onclick={() => ((ui.card = friend), close())}>Profile</button></div>
  </Sheet>
{/if}
