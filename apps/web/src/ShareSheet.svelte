<script>
  import Slider from './ui/Slider.svelte';
  // Screen share (#978), today's dialog. Watching (when someone shares): a chip per friend (a tap watches that one, full screen
  // and the share sound's volume). Sharing: resolution and frame rate, the share's sound, Go live or Stop share (the browser's
  // own picker chooses the screen; none on an iPhone). The mesh sends a share only to friends who watch it.
  import { core, send, share, myVoice, canShare, setShare, startShare, stopShare, watching, watch, myShare, shareOf, shareWatchers } from './core.svelte.js';
  import Sheet from './ui/Sheet.svelte';
  import Icon from './Icon.svelte';

  let { onclose } = $props();
  const here = $derived(myVoice());
  const sharers = $derived(core.people.members.filter((m) => !m.isMe && m.voice === here && core.room.call.shares.includes(m.callId)));
  const watched = $derived(sharers.find((m) => watching.ids.includes(m.callId)));
  let video = $state();
  // who watches our share (their chips): pf-wasm hears it from each friend's watch signal, so ask while we share
  let watchers = $state([]);
  $effect(() => {
    if (!share.on) return void (watchers = []);
    const poll = () => {
      const next = shareWatchers();
      if (next.join() !== watchers.join()) watchers = next;
    };
    poll();
    const t = setInterval(poll, 1000);
    return () => clearInterval(t);
  });
  const watchedBy = $derived(core.people.members.filter((m) => watchers.includes(m.callId)));

  // one viewer at a time (a phone's bandwidth): picking a friend stops watching the last
  const pick = (m) => {
    for (const id of watching.ids) if (id !== m.callId) watch(id, false);
    if (!watching.ids.includes(m.callId)) watch(m.callId, true);
  };
  // shortcut: the fader's floor is -60 dB (silence), as the mixer's
  const FLOOR = -60;
  const toDb = (v) => (v <= 0 ? FLOOR : Math.max(FLOOR, 20 * Math.log10(v)));
  const toVol = (db) => (db <= FLOOR ? 0 : Math.min(1, 10 ** (db / 20)));
  const ears = (m, change) => send('setEars', { name: m.name, ears: { ...m.ears, ...change } });
  const full = () => (video.requestFullscreen?.() ?? video.webkitEnterFullscreen?.())?.catch?.(() => {});
  const RES = [['720', '720p'], ['1080', '1080p'], ['1440', '1440p'], ['source', 'Source']];
  const FPS = ['15', '30', '60'];
</script>

<Sheet label="Screen share" title="Share your screen" kind="w-share centred" {onclose}>
  <div class="mixer share">
    {#if sharers.length || !canShare}
      <section class="card" aria-label="Watch">
        <h3>Watch</h3>
        {#if sharers.length}
          <ul class="chips" aria-label="Sharing">
            {#each sharers as m (m.id)}
              <li><button class="chip" aria-pressed={watched?.id === m.id} onclick={() => pick(m)}><Icon name="monitor" /> {m.name}</button></li>
            {/each}
          </ul>
        {:else}
          <p class="empty">Nobody is sharing their screen.</p>
        {/if}
      {#if watched}
        <!-- the picture only: the share's sound plays on its own element, at the volume below -->
        <video class="share-video" autoplay muted playsinline aria-label={`${watched.name}'s screen`} bind:this={video} {@attach (v) => { v.srcObject = shareOf(watched.callId) ?? null; }}></video>
        <div class="row">
          <button class="icon" aria-label="Full screen" onclick={full}><Icon name="maximize" /></button>
          <Slider def={0} min={FLOOR} max="0" step="1" aria-label={`${watched.name}'s share sound`} value={toDb(watched.ears.share_volume ?? 1)} oninput={(e) => ears(watched, { share_volume: toVol(+e.currentTarget.value), share_muted: false })} />
          <output>{(watched.ears.share_volume ?? 1) <= 0 ? '-inf dB' : `${toDb(watched.ears.share_volume ?? 1).toFixed(1)} dB`}</output>
          <button class="icon" aria-pressed={watched.ears.share_muted} aria-label="Mute the share sound" onclick={() => ears(watched, { share_muted: !watched.ears.share_muted })}
            ><Icon name={watched.ears.share_muted ? 'volume-x' : 'volume-2'} /></button
          >
        </div>
        <button onclick={() => watch(watched.callId, false)}>Stop watching</button>
      {/if}
      </section>
    {/if}

    {#if canShare}
      <div class="fields">
        <label>Resolution
          <select aria-label="Resolution" value={share.res} disabled={share.on} onchange={(e) => setShare({ res: e.currentTarget.value })}>
            {#each RES as [id, text] (id)}<option value={id}>{text}</option>{/each}
          </select>
        </label>
        <label>Frame rate
          <select aria-label="Frame rate" value={share.fps} disabled={share.on} onchange={(e) => setShare({ fps: e.currentTarget.value })}>
            {#each FPS as f (f)}<option value={f}>{f}</option>{/each}
          </select>
        </label>
      </div>
      <label class="share-sound"><input type="checkbox" checked={share.include} disabled={share.on} onchange={(e) => setShare({ include: e.currentTarget.checked })} /> Include computer sound</label>
      <p class="hint">Go live opens your browser's own picker: a whole screen, a window or a tab. To send sound, tick <em>Share audio</em> there (Chrome and Edge offer it for a tab, and on Windows for a whole screen).</p>
      {#if share.on}
        <video class="share-video mine" autoplay muted playsinline aria-label="Your screen" {@attach (v) => { v.srcObject = myShare() ?? null; }}></video>
        {#if share.include && !share.sound}<p class="empty">The browser gave no sound (pick a tab, or the whole screen, and allow it).</p>{/if}
        <ul class="chips" aria-label="Watching you">
          {#each watchedBy as m (m.id)}
            <li><span class="chip"><Icon name="monitor" /> {m.name}</span></li>
          {:else}
            <li class="empty">Nobody is watching yet.</li>
          {/each}
        </ul>
        <div class="dialog-buttons"><button class="stop" onclick={stopShare}><Icon name="monitor-off" /> Stop share</button></div>
      {:else}
        <div class="dialog-buttons"><button class="secondary" onclick={onclose}>Cancel</button><button class="primary" onclick={startShare}>Go live</button></div>
      {/if}
    {:else}
      <p class="empty">This browser can't share its screen.</p>
    {/if}
  </div>
</Sheet>
