<script>
  import Segments from './ui/Segments.svelte';
  // The camera dialog (today's): a live preview ("Starting camera…" while it opens), Camera and Quality, Front or Back on a
  // phone, and Turn on, which sends the preview (the camera opens once). Live, a choice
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
        if (closed) got.getTracks().forEach((t) => t.stop()); // closed while it opened: the light goes out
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

<Sheet label="Camera" title={camera.on ? 'Camera' : 'Turn on your camera'} kind="w-camera centred" {onclose}>
  <div class="cam-preview">
    {#if shown}
      <video class="cam-video" class:mine={mirrored} autoplay muted playsinline aria-label="Camera preview" {@attach (v) => { v.srcObject = shown; }}></video>
    {/if}
    {#if starting}<p class="empty cam-starting" role="status">Starting camera…</p>{/if}
  </div>
  <div class="fields">
    {#if phoneCamera}
      <div><span aria-hidden="true">Camera</span><Segments label="Camera" options={FACING} value={camera.device ? '' : camera.facing} disabled={busy} pick={(k) => choose({ facing: k, device: '' })} /></div>
    {:else}
      <label>Camera
        <select aria-label="Camera" disabled={busy} value={camera.device || devices[0]?.deviceId} onchange={(e) => choose({ device: e.currentTarget.value })}>
          {#each devices as d, i (d.deviceId)}<option value={d.deviceId}>{d.label || `Camera ${i + 1}`}</option>{/each}
        </select>
      </label>
    {/if}
    <label>Quality
      <select aria-label="Quality" disabled={busy} value={camera.res} onchange={(e) => choose({ res: e.currentTarget.value })}>
        {#each Object.keys(CAM_SIZES) as r (r)}<option value={r}>{r}p</option>{/each}
      </select>
    </label>
  </div>
  <div class="dialog-buttons">
    {#if camera.on}
      {#if phoneCamera}
        <button class="secondary" disabled={busy} onclick={() => choose({ facing: camera.facing === 'user' ? 'environment' : 'user', device: '' })}><Icon name="switch-camera" /> Flip</button>
      {/if}
      <button class="stop" onclick={() => (stopCamera(), onclose())}><Icon name="video-off" /> Turn off</button>
    {:else}
      <button class="secondary" onclick={onclose}>Cancel</button>
      <button class="primary" disabled={!stream || !myVoice()} onclick={turnOn}>Turn on</button>
    {/if}
  </div>
</Sheet>

<style>
  .cam-preview { position: relative; }
  .cam-preview video { width: 100%; aspect-ratio: 16/9; max-height: 50vh; object-fit: contain; background: var(--video-bg); }
  .cam-starting { position: absolute; inset: 0; display: grid; place-items: center; margin: 0; }
  .dialog-buttons :global(svg) { width: 18px; height: 18px; vertical-align: -4px; }
</style>
