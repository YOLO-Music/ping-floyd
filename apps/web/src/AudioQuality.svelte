<script>
  // Audio quality (per device): Max (speech 128 kbps, music and instruments 510), High (96 / 320) or Data saver (64 / 128).
  // The core keeps it for the page's life; this device keeps the choice (Cues.svelte sends it at the start).
  import { core, send, put } from './core.svelte.js';

  const CHOICES = [
    ['Max', 'Max', 'Speech 128 kbps, music 510'],
    ['High', 'High', 'Speech 96 kbps, music 320'],
    ['DataSaver', 'Data saver', 'Speech 64 kbps, music 128']
  ];
  const now = $derived(core.room.call.quality);
  function pick(q) {
    put('audioQuality', q);
    send('setAudioQuality', q);
  }
</script>

<p class="hint">Audio quality</p>
<div class="segment" role="group" aria-label="Audio quality">
  {#each CHOICES as [k, words] (k)}
    <button aria-pressed={now === k} onclick={() => pick(k)}>{words}</button>
  {/each}
</div>
<p class="hint">{CHOICES.find(([k]) => k === now)?.[2] ?? ''}. It follows what you send, never the network.</p>
