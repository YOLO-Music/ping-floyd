// Your camera: the dialog (device or front/back, resolution, a preview that is the stream sent), flipping it from your
// tile. Split from voice.ts by job. A page module.
import { MAC } from './sdp.js';
import { rtc } from './rtc.js';
import { $, state, desktop, storedJson, setToggle } from './app.js';
import { removeMedia } from './call-media.js';
import { renderVoice, voiceTiles } from './voice.js';
// ---------- camera ----------
// Computers pick a camera by device (a Mac also lists a nearby iPhone: Continuity Camera). Phones pick front or back,
// since they list several back lenses by name. The dialog's preview stream is the one sent, so the camera opens once.
const phoneCameras = !desktop && matchMedia('(pointer: coarse)').matches;
let cameraPrefs: { deviceId?: string; facing?: string; height: number } = storedJson('camera', {});
if (![480, 720, 1080].includes(cameraPrefs.height)) cameraPrefs.height = 720;
$('camera-res').value = cameraPrefs.height;
let preview: MediaStream | null = null; // the dialog's camera, until Turn on hands it to rtc
let previewTurn = 0; // only the newest open wins when the choice changes quickly

const stopPreview = () => {
  preview?.getTracks().forEach((t) => t.stop());
  preview = null;
  $('camera-preview').srcObject = null;
};
const isBack = (track?: MediaStreamTrack) => track?.getSettings().facingMode === 'environment';
function cameraError(e: Error) {
  if (e.name === 'NotAllowedError')
    return desktop && MAC
      ? 'Camera access is off. Allow Ping Floyd in System Settings → Privacy & Security → Camera.'
      : "Camera access was blocked. Allow the camera for this site in your browser's settings.";
  if (e.name === 'NotFoundError' || e.name === 'OverconstrainedError') return 'No camera found.';
  if (e.name === 'NotReadableError') return 'The camera is busy in another app, or turned off.';
  if (e.name === 'AbortError') return "The camera didn't start in time. Close other apps that use it, then pick it again.";
  return `Could not open the camera: ${e.message}`;
}
function cameraChoice() {
  const v = $('camera-device').value;
  const height = Number($('camera-res').value);
  if (phoneCameras) return { facing: v || cameraPrefs.facing || 'user', height };
  return { deviceId: v || cameraPrefs.deviceId || '', height };
}

async function fillCameras() {
  if (phoneCameras) {
    const facing = isBack(preview?.getVideoTracks()[0]) ? 'environment' : (cameraPrefs.facing ?? 'user');
    return $('camera-device').replaceChildren(new Option('Front', 'user', false, facing === 'user'), new Option('Back', 'environment', false, facing === 'environment'));
  }
  const current = preview?.getVideoTracks()[0]?.getSettings().deviceId;
  const cams = (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === 'videoinput');
  $('camera-device').replaceChildren(...cams.map((d, i) => new Option(d.label || `Camera ${i + 1}`, d.deviceId, false, d.deviceId === current)));
}

// One open at a time: opening a webcam again before the last open finished timed out ("Timeout starting video source",
// Logitech BRIO on Windows); queued opens that a newer choice replaced are skipped.
let cameraQueue = Promise.resolve();
function showPreview() {
  const turn = ++previewTurn;
  return (cameraQueue = cameraQueue.then(() => openPreview(turn)));
}
async function openPreview(turn: number) {
  if (turn !== previewTurn || !$('camera-dialog').open) return;
  stopPreview(); // phones can't open a second camera while one is open
  $('camera-preview').classList.add('starting'); // "Starting camera…" until its first frame (a BRIO takes seconds)
  $('camera-start').disabled = true;
  $('camera-error').textContent = '';
  try {
    const stream = await rtc.openCamera(cameraChoice());
    if (turn !== previewTurn || !$('camera-dialog').open) return stream.getTracks().forEach((t) => t.stop());
    preview = stream;
    $('camera-preview').srcObject = stream;
    $('camera-preview').classList.toggle('back', isBack(stream.getVideoTracks()[0]));
    $('camera-start').disabled = false;
    await fillCameras(); // device names show only once the camera is allowed
  } catch (e) {
    if (turn === previewTurn) {
      $('camera-error').textContent = cameraError(e as Error);
      $('camera-preview').classList.remove('starting');
    }
  }
}

$('camera-btn').onclick = async () => {
  if (rtc.camera) return rtc.stopCamera();
  $('camera-device').replaceChildren();
  $('camera-dialog').showModal();
  await fillCameras();
  showPreview();
};
$('camera-preview').onplaying = () => $('camera-preview').classList.remove('starting');
$('camera-device').onchange = showPreview;
$('camera-res').onchange = showPreview;
$('camera-dialog').onclose = () => {
  previewTurn++;
  stopPreview();
};

$('camera-start').onclick = () => {
  if (!preview) return;
  const track = preview.getVideoTracks()[0];
  cameraPrefs = phoneCameras
    ? { facing: isBack(track) ? 'environment' : 'user', height: Number($('camera-res').value) }
    : { deviceId: track.getSettings().deviceId ?? '', height: Number($('camera-res').value) };
  localStorage.camera = JSON.stringify(cameraPrefs);
  const stream = rtc.startCamera(preview);
  preview = null; // rtc owns it now
  showLocalCamera(stream);
  setToggle($('camera-btn'), true, ['video', 'Stop camera'], ['video', 'Camera']);
  $('camera-dialog').close();
};

function showLocalCamera(stream: MediaStream) {
  state.media.set('local-camera', { camera: true, local: true, stream, peerId: state.me }); // your own tile shows it
  state.canFlip = phoneCameras;
  if (!phoneCameras)
    navigator.mediaDevices.enumerateDevices().then((ds) => {
      state.canFlip = ds.filter((d) => d.kind === 'videoinput').length > 1;
      renderVoice();
    });
  renderVoice();
}

// Phones: front <-> back. Computers: the next camera in the list.
async function flipCamera(btn: HTMLButtonElement) {
  const height = cameraPrefs.height;
  const track = rtc.camera?.stream.getVideoTracks()[0];
  const now = phoneCameras ? { facing: isBack(track) ? 'environment' : 'user', height } : { deviceId: track?.getSettings().deviceId, height };
  let next;
  if (phoneCameras) next = { facing: now.facing === 'user' ? 'environment' : 'user', height };
  else {
    const cams = (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === 'videoinput');
    const i = cams.findIndex((d) => d.deviceId === now.deviceId);
    next = { deviceId: cams[(i + 1) % cams.length]?.deviceId ?? '', height };
  }
  btn.disabled = true;
  try {
    const stream = await rtc.switchCamera(next, now);
    if (stream) {
      cameraPrefs = { ...next };
      localStorage.camera = JSON.stringify(cameraPrefs);
    }
  } catch (e) {
    alert(cameraError(e as Error));
  } finally {
    btn.disabled = false;
  }
  const own = voiceTiles.get(state.me!);
  if (own) own.video.srcObject = null; // same stream, new track: renderVoice sets it again so every browser picks it up
  renderVoice();
}

rtc.onCameraEnded = () => {
  removeMedia('local-camera');
  setToggle($('camera-btn'), false, ['video', 'Stop camera'], ['video', 'Camera']);
};

export { phoneCameras, isBack, flipCamera, preview };
