<script>
  // The camera dialog: a live preview ("Starting camera…" while it opens), the resolution as chips, Front or Back on a
  // phone (a camera by name on a computer), and Turn on, which sends the preview (the camera opens once). Live, a choice
  // switches the camera in place (friends keep the tile) and a refusal puts the last one back.
  import { camera, myVoice, openCameraStream, sendCamera, switchCamera, stopCamera, setCameraChoice, myCamera, phoneCamera, CAM_SIZES, notice } from './core.svelte.js';
  import Sheet from './ui/Sheet.svelte';
  import Icon from './Icon.svelte';

  let { onclose } = $props();
  let stream = $state(null); // the preview, until Turn on hands it to the calls
  let starting = $state(!camera.on);
  let busy = $state(false);
  let devices = $state([]);
  let sent = false;
  let closed = false;

  // one preview at a time: choosing again while one was opening waits for it (a webcam opened twice at once can time out)
  let chain = Promise.resolve();
  const preview = () =>
    (chain = chain.then(async () => {
      stream?.getTracks().forEach((t) => t.stop());
      stream = null;
      starting = true;
      try {
        const got = await openCameraStream(camera);
        if (closed && !sent) got.getTracks().forEach((t) => t.stop()); // closed while it opened: the light goes out
        else stream = got;
        await list();
      } catch (e) {
        notice(`Camera: ${e?.message || e}`);
      }
      starting = false;
    }));
  async function list() {
    devices = ((await navigator.mediaDevices?.enumerateDevices().catch(() => [])) ?? []).filter((d) => d.kind === 'videoinput');
  }
  $effect(() => {
    closed = false;
    if (camera.on) list();
    else preview();
    return () => {
      closed = true;
      if (!sent) stream?.getTracks().forEach((t) => t.stop()); // closed without Turn on: the light goes out
    };
  });

  async function choose(change) {
    if (camera.on) {
      busy = true;
      await switchCamera(change);
      busy = false;
    } else {
      setCameraChoice(change);
      preview();
    }
  }
  function turnOn() {
    if (!stream) return;
    sent = true;
    sendCamera(stream);
    stream = null;
    onclose();
  }
  const FACING = [['user', 'Front'], ['environment', 'Back']];
  const shown = $derived((camera.rev, camera.on ? myCamera() : stream));
  const mirrored = $derived(camera.facing === 'user' || !phoneCamera);
</script>

<Sheet label="Camera" {onclose}>
  <h2 class="sheet-title">Camera</h2>
  <div class="cam-preview">
    {#if shown}
      <video class="cam-video" class:mine={mirrored} autoplay muted playsinline aria-label="Camera preview" {@attach (v) => { v.srcObject = shown; }}></video>
    {/if}
    {#if starting}<p class="empty cam-starting" role="status">Starting camera…</p>{/if}
  </div>
  {#if phoneCamera}
    <div class="segment" role="group" aria-label="Camera">
      {#each FACING as [k, words] (k)}
        <button aria-pressed={camera.facing === k && !camera.device} disabled={busy} onclick={() => choose({ facing: k, device: '' })}>{words}</button>
      {/each}
    </div>
  {:else if devices.length > 1}
    <div class="chips-row" role="group" aria-label="Camera">
      {#each devices as d, i (d.deviceId)}
        <button class="chip" aria-pressed={camera.device === d.deviceId || (!camera.device && i === 0)} disabled={busy} onclick={() => choose({ device: d.deviceId })}>{d.label || `Camera ${i + 1}`}</button>
      {/each}
    </div>
  {/if}
  <div class="chips-row" role="group" aria-label="Resolution">
    {#each Object.keys(CAM_SIZES) as r (r)}
      <button class="chip" aria-pressed={camera.res === r} disabled={busy} onclick={() => choose({ res: r })}>{r}p</button>
    {/each}
  </div>
  <div class="card-buttons">
    {#if camera.on}
      {#if phoneCamera}
        <button disabled={busy} onclick={() => choose({ facing: camera.facing === 'user' ? 'environment' : 'user', device: '' })}><Icon name="switch-camera" /> Flip</button>
      {/if}
      <button class="stop" onclick={() => (stopCamera(), onclose())}><Icon name="video-off" /> Turn off</button>
    {:else}
      <button class="primary" disabled={!stream || !myVoice()} onclick={turnOn}><Icon name="video" /> Turn on</button>
    {/if}
  </div>
</Sheet>

<style>
  .cam-preview { position: relative; padding: 0 8px 8px; }
  .cam-starting { position: absolute; inset: 0; display: grid; place-items: center; margin: 0; }
  .card-buttons { padding: 0 8px 8px; }
  .stop { background: var(--red); color: #fff; }
  .card-buttons :global(svg) { width: 18px; height: 18px; vertical-align: -4px; }
</style>
