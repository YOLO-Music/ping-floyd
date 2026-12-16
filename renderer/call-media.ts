// A call's media: friends' streams as they arrive (voice, their instrument, a screen share, a camera), screen share tiles
// (Watch, Pop out, a share's own volume) and sharing your own screen. Split from voice.ts by job. A page module.
import { MAC } from './sdp.js';
import { rtc } from './rtc.js';
import { $, el, state, setIcon, desktop, nameOf, setPressed, setToggle, iphone, set$shareWin, popOut, shareWin, dock } from './app.js';
import { routeOutput } from './mixer.js';
import { notice } from './admin.js';
import { uiFader, fromDb, gainDb } from './fader.js';
import { renderEars } from './voice-ears.js';
import { watchLevel, renderVoice, applyVolume, showCall, fullScreen, setPerson, person } from './voice.js';
// ---------- remote media ----------
rtc.onRemoteStream = (peerId, stream) => {
  const existing = state.media.get(stream.id);
  const hasVideo = stream.getVideoTracks().length > 0;
  if (existing && (existing.camera || existing.el?.tagName === 'VIDEO' || !hasVideo)) return; // (iPhone audio has no element)
  if (existing) removeMedia(stream.id); // an audio-only stream gained video: show it as a tile
  // their guitar track (labelled before it was offered): played like a voice, but no speaking ring (that's their voice).
  // Older apps don't label it: they play it as another voice stream.
  const guitar = !hasVideo && rtc.remoteKinds.get(stream.id) === 'guitar';
  const meter = hasVideo ? null : new AnalyserNode(rtc.audio(), { fftSize: 512 }); // My ears' meter; the speaking light reads it too
  const level = () => (guitar ? undefined : watchLevel(stream, peerId, meter));

  if (hasVideo && rtc.remoteKinds.get(stream.id) === 'camera') {
    state.media.set(stream.id, { camera: true, stream, peerId }); // shown in their tile in the call grid
    return renderVoice();
  } else if (hasVideo) {
    addTile(stream.id, stream, `${nameOf(peerId)}'s screen`, peerId);
  } else if (iphone && state.speaker) {
    // iPhone/iPad: an <audio> element plays from the earpiece during a call (WebKit bug 230902); Web Audio plays
    // from the loudspeaker. So the Speaker button picks the path. Android has no choice: it uses the loudspeaker.
    const gain = new GainNode(rtc.audio());
    const src = rtc.audio().createMediaStreamSource(stream);
    src.connect(gain).connect(rtc.audio().destination);
    src.connect(meter!);
    const stop = () => {
      src.disconnect();
      gain.disconnect();
    };
    state.media.set(stream.id, { gain, stop, stream, peerId, guitar, meter, stopLevel: level() });
  } else {
    const audio = el('audio', { autoplay: true, srcObject: stream });
    routeOutput(audio);
    $('audio-sink').append(audio);
    const src = rtc.audio().createMediaStreamSource(stream);
    src.connect(meter!);
    state.media.set(stream.id, { el: audio, stream, peerId, guitar, meter, stop: () => src.disconnect(), stopLevel: level() });
  }
  applyVolume(state.media.get(stream.id));
  if (guitar) renderEars(); // their Instrument fader
};
rtc.onRemoteStreamEnded = (_peerId, stream) => removeMedia(stream.id);
rtc.onPeerState = () => renderVoice(); // Connecting… on their tile and the status line
rtc.onPeerClosed = (peerId) => {
  state.media.forEach((m, id) => {
    if (m.peerId === peerId) removeMedia(id);
  });
  showWatchers();
};

function addTile(key: string, stream: MediaStream, label: string, peerId: number, { local = false } = {}) {
  // muted: never play our own shared audio back to us; others: applyVolume
  const video = el('video', { autoplay: true, playsInline: true, srcObject: stream, muted: local, title: 'Click for full screen', onclick: () => fullScreen(video) });
  if (local) video.dataset.local = '1';
  else routeOutput(video);
  const cap = el('figcaption', { textContent: label });
  const tile = el('figure', { className: 'tile' }, video, cap);
  if (desktop || document.pictureInPictureEnabled) {
    const pop = el('button', { type: 'button', className: 'share-pop', onclick: () => popShare(tile, label, pop) });
    setIcon(pop, 'external-link', 'Pop out');
    tile.append(pop);
  }
  if (!local) {
    tile.append(shareSound(peerId));
    tile.append(watchCard(tile, peerId));
  } // in turn: the card puts Stop watching in the sound
  else cap.append(el('span', { className: 'watchers' }));
  $('stage').append(tile);
  $('stage').hidden = false;
  showCall();
  state.media.set(key, { el: video, tile, peerId });
  if (local) showWatchers();
  renderVoice(); // their LIVE
  return tile;
}

// Watch, like Discord's Go Live: the call is a mesh, so the sharer uploads the screen once per friend; a friend's share
// comes only while you watch it (rtc.js tune pauses their sender for you; its sound follows). Not watching: a card.
function watchCard(tile: HTMLElement, peerId: number) {
  const watch = (on: boolean) => {
    tile.classList.toggle('unwatched', !on);
    rtc.sendSignal(peerId, { watch: on });
    const video = tile.querySelector('video')!;
    if (on) video.play().catch(() => {});
    else video.pause(); // an older sharer ignores {watch}: its sound mustn't play under the card
    if (tile.ownerDocument.activeElement === (on ? go : stop)) (on ? stop : go).focus(); // the focused one is hidden now
  };
  const go = el('button', { type: 'button', textContent: 'Watch', onclick: () => watch(true) });
  go.setAttribute('aria-label', 'Watch stream');
  const stop = el('button', { type: 'button', className: 'secondary', textContent: 'Stop watching', onclick: () => watch(false) });
  tile.querySelector('.share-sound')!.prepend(stop);
  watch(false);
  return el('div', { className: 'watch-card' }, el('p', { textContent: `${nameOf(peerId)} is sharing their screen` }), go);
}
// on your own share: who watches it (their {watch} signals; an older app never says, so it isn't listed)
function showWatchers() {
  const w = state.media.get('local-share')?.tile.querySelector('.watchers');
  if (!w) return;
  const names = [...rtc.peers.values()].filter((p) => p.watching).map((p) => nameOf(p.id));
  w.textContent = names.length ? ` · Watching: ${names.join(', ')}` : ' · Nobody watching';
}
rtc.onWatchers = showWatchers;

// Pop out (desktop): a share's tile in its own window (popOut in app.js, like the mixer's), one at a time, to watch it
// beside chat, the mixer or another app; its button again or the window's × puts it back. The web app: picture-in-picture.
let shareTile: HTMLElement | null = null; // the tile in shareWin
function popShare(tile: HTMLElement, label: string, btn: HTMLButtonElement) {
  const video = tile.querySelector('video')!;
  if (!desktop) return video.requestPictureInPicture().catch(() => {});
  const was = shareTile;
  dockShare();
  if (was === tile) return;
  set$shareWin(popOut(tile, 'share', label, dockShare));
  if (!shareWin) return;
  shareTile = tile;
  setIcon(btn, 'external-link', 'Put back in the call');
  video.play().catch(() => {}); // moved to another document: keep it playing
  $('stage').hidden = !$('stage').children.length;
  showCall();
}
function dockShare() {
  const t = shareTile,
    w = shareWin;
  shareTile = null;
  set$shareWin(null);
  if (!w) return;
  dock(t!, w);
  $('stage').append(t);
  setIcon(t!.querySelector<HTMLElement>('.share-pop')!, 'external-link', 'Pop out');
  if (!t!.classList.contains('unwatched'))
    t!
      .querySelector('video')!
      .play()
      .catch(() => {}); // Stop watching out there stays stopped
  $('stage').hidden = false;
  showCall();
}

// The volume and mute on a share's tile: only what you hear of that share, not their voice.
function shareSound(peerId: number) {
  const name = () => nameOf(peerId);
  const mute = el('button', { type: 'button', className: 'share-mute' });
  const volume = uiFader({
    kind: 'compact',
    label: 'Stream volume',
    oninput: (db: number) => {
      setPerson(name(), { shareVolume: fromDb(db), shareMuted: false });
      show();
    }
  });
  const show = () => {
    const p = person(name());
    volume.set(gainDb(p.shareVolume));
    setIcon(mute, p.shareMuted ? 'volume-x' : 'volume-2', p.shareMuted ? 'Unmute stream' : 'Mute stream');
    setPressed(mute, p.shareMuted);
  };
  mute.onclick = () => {
    setPerson(name(), { shareMuted: !person(name()).shareMuted });
    show();
  };
  show();
  return el('div', { className: 'share-sound' }, mute, volume.node);
}

function removeMedia(key: string) {
  const m = state.media.get(key);
  if (!m) return;
  m.stopLevel?.();
  m.stop?.();
  if (m.guitar) queueMicrotask(renderEars); // after the delete: their Instrument fader goes
  if (m.camera) {
    state.media.delete(key);
    return renderVoice();
  }
  if (!m.el) return state.media.delete(key);
  m.el.srcObject = null;
  if (m.tile && m.tile === shareTile) dockShare(); // its window closes with the share
  (m.tile ?? m.el).remove();
  state.media.delete(key);
  if (m.tile) renderVoice(); // their LIVE goes
  $('stage').hidden = !$('stage').children.length;
  showCall();
}

// ---------- screen share ----------
let selectedSource: { id: string; name: string } | null = null;

$('share-btn').onclick = async () => {
  if (rtc.share) return rtc.stopShare();
  selectedSource = null;
  $('share-start').disabled = true;
  $('share-error').textContent = '';
  $('sources').replaceChildren();
  $('share-dialog').showModal();
  if (!desktop) {
    $('share-start').disabled = false;
    return;
  } // Go live opens the browser's own picker
  try {
    const sources: { id: string; name: string; thumb: string }[] = await window.pingFloyd!.listSources();
    if (!sources.length) {
      $('share-error').textContent = 'No screens or windows to share. If a system picker opened, choose a screen there. On macOS, allow Screen Recording for Ping Floyd in System Settings.';
    }
    $('sources').replaceChildren(
      ...sources.map((s) => {
        const b = el('button', { type: 'button', className: 'source' }, el('img', { src: s.thumb, alt: '' }), el('span', { textContent: s.name }));
        b.setAttribute('role', 'option');
        b.setAttribute('aria-selected', 'false');
        b.onclick = () => {
          selectedSource = { id: s.id, name: s.name };
          $('sources')
            .querySelectorAll('.source')
            .forEach((x: Element) => x.setAttribute('aria-selected', String(x === b)));
          $('share-start').disabled = false;
        };
        return b;
      })
    );
  } catch (e) {
    $('share-error').textContent = `Could not list screens: ${(e as Error).message}. On macOS, allow Screen Recording in System Settings.`;
  }
};

$('share-start').onclick = async () => {
  $('share-start').disabled = true; // a second click would start a second share that Stop never ends
  try {
    const stream = await rtc.startShare(selectedSource, {
      height: Number($('res').value) || null,
      fps: Number($('fps').value),
      motion: $('optimize').value === 'motion',
      sound: $('share-sound').checked
    });
    addTile('local-share', stream, 'Your screen', state.me!, { local: true });

    setToggle($('share-btn'), true, ['screen-share', 'Stop sharing'], ['screen-share', 'Share screen']); // the icon stays the screen (live: the accent)
    $('share-dialog').close();
    // macOS refuses computer sound without permission and says nothing: it arrives ended (dropped in startShare) or ends at once
    if ($('share-sound').checked && desktop && MAC)
      setTimeout(() => {
        if (rtc.share?.stream === stream && !stream.getAudioTracks().some((t) => t.readyState === 'live')) {
          notice("macOS didn't let Ping Floyd record your computer's sound. Allow it in System Settings → Privacy & Security → Screen & System Audio Recording, then share again.");
        }
      }, 1000);
  } catch (e) {
    $('share-error').textContent = `Could not start sharing: ${(e as Error).message}`;

    $('share-start').disabled = false;
  }
};

rtc.onShareEnded = () => {
  removeMedia('local-share');
  setToggle($('share-btn'), false, ['screen-share', 'Stop sharing'], ['screen-share', 'Share screen']);
};

export { removeMedia };
