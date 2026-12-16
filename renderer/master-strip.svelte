<!-- To call, the end of the console laid out like a strip: what friends get from you (S7 #506, the first Svelte island).
     mixer.js mounts it after #strips and passes its state through `set`; the meters, the peak readout's number and Mute's
     aria-pressed stay mixer.js's, app.ts's and voice.js's (drawn by id, at 30 fps, outside Svelte). -->
<script module lang="ts">
  export type Master = {
    protect: boolean; // rtc.protect
    protectError: string; // rtc.protectError: its module didn't load
    live: boolean; // a mix is on air (rtc.mic): the peak readout has a meter to read
    guitarStereo: boolean; // a Low latency or DAW input put the call in music mode
    echo: boolean; // ...with a talking mic in the mix: it lost echo cancelling
  };
</script>

<script lang="ts">
  let { onprotect }: { onprotect: () => void } = $props();
  let m: Master = $state({ protect: true, protectError: '', live: false, guitarStereo: false, echo: false });
  export function set(patch: Partial<Master>) {
    Object.assign(m, patch);
  }
  const STEREO = 'Turns off echo cancellation and noise suppression and sends stereo (at the Audio quality\'s rate). Use headphones.';
</script>

<section class="strip master" aria-label="To call: what friends get from you">
  <div class="tape fixed" title="What friends get from you: each input's To call on is in it">To call</div>
  <div class="master-notes">
    <!-- only what needs saying (this, and voice.js showUpload's #quality-hint) -->
    <p class="hint">To call on: friends hear that input. Off: only you do (Hear).</p>
    <!-- touch screens only: no tooltips there -->
    <p
      id="mixer-hint"
      class="mixer-hint"
      hidden={!m.echo}
      title="A Low latency or DAW input put you in music mode, so the other inputs have no echo cancellation or auto gain, and their noise suppression is music mode's (Off unless you pick one)."
    >No echo cancelling: use headphones.</p
    >
    <p id="quality-hint" class="mixer-hint" hidden title="Audio quality is in User settings, under Voice and audio"></p>
  </div>
  <div class="readouts">
    <button id="master-pk" type="button" class="peak" class:idle={!m.live} tabindex={m.live ? 0 : -1} title="Highest peak since reset, in dBFS. Click to reset.">−∞</button>
    <output class="db ghost" aria-hidden="true">0.0 dB</output>
    <!-- the strips' dB pill's place: the meter sits level with theirs -->
  </div>
  <div class="strip-body">
    <div class="meter" id="master-meter" aria-hidden="true"><i></i></div>
    <div class="meter gr" id="master-gr" aria-hidden="true" title="Protect: how much it turns loud peaks down"><i></i></div>
  </div>
  <div class="lamps">
    <label class="lamp" title={(m.guitarStereo ? 'On because a Low latency or DAW input is in the mix. ' : '') + STEREO}>
      <input id="stereo" type="checkbox" /><span>Stereo</span>
    </label>
    <button id="master-mute" type="button" class="lamp mute" aria-pressed="false">Mute</button>
    <button
      id="protect"
      type="button"
      class="lamp protect"
      aria-pressed={m.protect && !m.protectError}
      disabled={!!m.protectError}
      title={m.protectError
        ? `Protect from clipping couldn't load here (${m.protectError}). The soft clip still keeps friends from hearing hard clipping.`
        : "Protect from clipping: turns loud peaks down before friends hear them, with no added delay. It can't fix a signal that clipped in your interface."}
      onclick={onprotect}>Protect</button
    >
  </div>
  <div class="cs-name" aria-hidden="true">To call</div>
</section>
