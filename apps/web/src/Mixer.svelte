<script>
  import Slider from './ui/Slider.svelte';
  import Rename from './ui/Rename.svelte';
  import Question from './ui/Question.svelte';
  import { colorOf } from './pkg/pf_wasm.js';
  // The phone's mixer (mixer.md): a card per strip in a sheet, dB everywhere. Inputs: To call (your mic: its meter, peak
  // readout, Mute). Friends: your own mix of each friend, kept by their name (My ears), and Deafen.
  // The web has one input (the mic), so its card is the strip, as the computer's phone card (#650): Trim's fader and level, then
  // Adjust (Auto level, Pan, Gate, Solo), Send, Hear and Mute. The header's ⋯ holds To call (Protect) and Scenes (the mix as
  // pf-core keeps it); Friends adds the Output picker. The graph is mic-chain.js.
  // Signed in, the scenes follow the account.
  // shortcut: a scene only ever mutes, never un-mutes; add it if someone asks.
  import { core, send, me, iphone, speaker, micPeak, mixer, setTrim, setAuto, setMix, meterWake, outputDevices, setOutputDevice, scenes, saveScene, renameScene, deleteScene, loadScene, mixUnsaved, put, pickMic } from './core.svelte.js';
  import { onDestroy, onMount } from 'svelte';
  import Sheet from './ui/Sheet.svelte';
  import Icon from './Icon.svelte';
  import { FLOOR, toDb, toVol, dbText as text } from './db.js';
  import { ui } from './page.svelte.js';

  let { onclose } = $props();
  let view = $state(['friends', 'scenes', 'call'].includes(localStorage.mixerTab) ? localStorage.mixerTab : 'inputs');
  $effect(() => put('mixerTab', view));

  const self = $derived(me());
  const call = $derived(core.room.call);
  const friends = $derived(core.people.members.filter((m) => !m.isMe && self?.voice && m.voice === self.voice && !core.people.elsewhere));
  const ears = (m, change) => send('setEars', { name: m.name, ears: { ...m.ears, ...change } });

  // the meter: peak since the card opened, a tap on the readout resets it. 30 frames a second is plenty for a meter; hidden,
  // it stops. A peak at full scale lights the clip warning for 3 s.
  let level = $state(0);
  let peak = $state(0);
  let clipAt = $state(0);
  let now = $state(Date.now());
  const clipping = $derived(now - clipAt < 3000);
  $effect(() => {
    if (view !== 'inputs' && view !== 'call') return; // a computer's Inputs has To call beside it
    let frame;
    let last = 0;
    const tick = (t) => {
      frame = requestAnimationFrame(tick);
      if (t - last < 33 || document.hidden) return;
      last = t;
      level = micPeak();
      peak = Math.max(peak, level);
      now = Date.now();
      if (level >= 0.98) clipAt = now;
    };
    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  });
  // the mic's meter sleeps with the mixer, unless the auto level is reading it
  onMount(() => meterWake(true));
  onDestroy(() => meterWake(false));
  // today's device picker on the Voice card (the names show once the mic was allowed: it is, in a call)
  let inputs = $state([]);
  let micId = $state(localStorage.micId ?? '');
  $effect(() => {
    const list = async () => (inputs = ((await navigator.mediaDevices?.enumerateDevices().catch(() => [])) ?? []).filter((d) => d.kind === 'audioinput' && d.deviceId !== 'default'));
    list();
    navigator.mediaDevices?.addEventListener('devicechange', list);
    return () => navigator.mediaDevices?.removeEventListener('devicechange', list);
  });
  let adjust = $state(false); // the card's Adjust: its settings open under Trim
  let more = $state(false); // the ⋯ menu
  const go = (v) => ((view = v), (more = false));
  let sceneName = $state('');
  let status = $state('');
  const save = () => {
    const ok = saveScene(sceneName);
    status = ok ? 'Saved' : 'Up to 12 scenes: delete one first';
    if (ok) sceneName = '';
  };
  let asking = $state(null); // a scene waiting for your OK, over a mix that isn't saved
  const load = (s) => ((asking = null), loadScene(s.id), (status = `Loaded ${s.name}`));
  let dropping = $state(null); // the scene asked about
  let renaming = $state(null); // the scene being renamed: { id, name }
  const meterPct = $derived(Math.max(0, ((toDb(level) - FLOOR) / -FLOOR) * 100));
  const thresholdPct = $derived(((Math.max(FLOOR, mixer.threshold) - FLOOR) / -FLOOR) * 100);
  const panText = $derived(mixer.pan === 0 ? 'C' : mixer.pan < 0 ? `L ${Math.round(-mixer.pan * 100)}` : `R ${Math.round(mixer.pan * 100)}`);
  const trimDb = $derived(mixer.auto ? mixer.rider : mixer.trim);
  // Output: where you hear friends (and Hear), where the browser can move it (setSinkId); hidden where it can't
  const canSink = typeof HTMLMediaElement.prototype.setSinkId === 'function';
  let outputs = $state([]);
  let outId = $state(localStorage.outId ?? '');
  $effect(() => {
    if (!canSink || view !== 'friends') return;
    const list = async () => (outputs = await outputDevices());
    list();
    navigator.mediaDevices?.addEventListener('devicechange', list);
    return () => navigator.mediaDevices?.removeEventListener('devicechange', list);
  });
  const pickOut = (id) => ((outId = id), id ? put('outId', id) : localStorage.removeItem('outId'), setOutputDevice(id));
</script>

{#snippet toCall()}
      <section class="card" aria-label="To call">
        <h3>To call</h3>
        <div class="meter" class:clip={clipping} role="meter" aria-label="To call level" aria-valuemin="-60" aria-valuemax="0" aria-valuenow={Math.round(toDb(level))}><i style:--l="{meterPct}%"></i></div>
        <button class="peak" class:hot={toDb(peak) > -6} title="Highest peak: tap to reset" onclick={() => (peak = 0)}>Peak {text(peak)}</button>
        <button class="toggle mute" aria-pressed={self?.muted} onclick={() => send('setMic', { muted: !self.muted, deafened: self.deafened })}><Icon name={self?.muted ? 'mic-off' : 'mic'} /> Mute</button>
        <button class="toggle" aria-pressed={mixer.protect && !mixer.protectError} disabled={!!mixer.protectError} title={mixer.protectError} onclick={() => setMix({ protect: !mixer.protect })}><Icon name="shield-check" /> Protect</button>
        <div class="gr" role="meter" aria-label="Protect gain reduction" aria-valuemin="0" aria-valuemax="20" aria-valuenow={Math.round(-mixer.reduction)}><i style:width="{Math.min(100, -mixer.reduction * 5)}%"></i></div>
        <p class="hint">{mixer.protectError ? `Protect is off: ${mixer.protectError.toLowerCase()}` : mixer.protect ? 'Peaks past full scale are turned down before friends hear them (while Trim, Pan or the Gate have your voice in the mixer)' : 'Off: a hot mix only soft-clips'}</p>
      </section>
{/snippet}

<Sheet label="Mixer" kind="w-mixer" {onclose}>
  <div class="mixer">
    <div class="mixer-head">
      <h2 class="sheet-title">Mixer</h2>
      <div class="seg" role="group" aria-label="View">
        <button aria-pressed={view === 'inputs' || (!ui.phone && view === 'call')} onclick={() => go('inputs')}>Inputs</button>
        <button aria-pressed={view === 'friends'} onclick={() => go('friends')}>Friends</button>
      </div>
      {#if ui.phone}
        <button class="icon more" aria-label="Mixer options" aria-haspopup="menu" aria-expanded={more} aria-pressed={view === 'scenes' || view === 'call'} onclick={() => (more = !more)}><Icon name="ellipsis" /></button>
      {:else}
        <button class="scenes" aria-pressed={view === 'scenes'} onclick={() => go(view === 'scenes' ? 'inputs' : 'scenes')}>Scenes</button>
      {/if}
      <button class="icon close" aria-label="Close" onclick={onclose}><Icon name="x" /></button>
    </div>
    {#if more}
      <div class="menu" role="menu" aria-label="Mixer options">
        <button role="menuitem" onclick={() => go('call')}><Icon name="mic" /> To call</button>
        <button role="menuitem" onclick={() => go('scenes')}><Icon name="list" /> Scenes</button>
      </div>
    {/if}

    {#if view === 'inputs' || (!ui.phone && view === 'call')}
      <div class="strips">
      <section class="card" aria-label="Voice">
        <h3>Voice</h3>
        <select class="device" aria-label="Voice input" value={micId} onchange={async (e) => (micId = await pickMic(e.currentTarget.value))}>
          <option value="">Default microphone</option>
          {#each inputs as d, i (d.deviceId)}<option value={d.deviceId}>{d.label || `Microphone ${i + 1}`}</option>{/each}
        </select>
        <div class="fader">
        <div class="meter" class:clip={clipping} role="meter" aria-label="Mic level" aria-valuemin="-60" aria-valuemax="0" aria-valuenow={Math.round(toDb(level))}>
          <i style:--l="{meterPct}%"></i>{#if mixer.gate}<b class="tick" style:--t="{thresholdPct}%"></b>{/if}
        </div>
        {#if clipping}<p class="clip-warning" role="alert"><Icon name="triangle-alert" /> Clipping: turn your interface's gain or Trim down.</p>{/if}
        <div class="row trim" class:hot={toDb(level) > -6}>
          <label for="trim">Trim</label>
          <Slider def={0} id="trim" min="-24" max="24" step="0.5" aria-label="Trim" disabled={mixer.auto} value={trimDb} oninput={(e) => setTrim(+e.currentTarget.value)} />
          <output>{trimDb > 0 ? '+' : ''}{trimDb.toFixed(1)} dB</output>
          <button class="icon" aria-label="Reset trim" disabled={mixer.auto || mixer.trim === 0} onclick={() => setTrim(0)}><Icon name="x" /></button>
        </div>
        </div>
        {#if adjust}
          <div class="adjust" id="adjust" role="group" aria-label="Adjust">
          <button class="toggle" aria-pressed={mixer.auto} onclick={() => setAuto(!mixer.auto)}><Icon name="sparkles" /> Auto level</button>
          {#if mixer.auto}<p class="hint">Rides the gain to about -20 dBFS (-12 to +24 dB) while you talk.</p>{/if}
          <div class="row">
            <label for="pan"><Icon name="move-horizontal" /> Pan</label>
            <Slider def={0} id="pan" min="-100" max="100" step="1" aria-label="Pan" aria-valuetext={panText} value={mixer.pan * 100} oninput={(e) => setMix({ pan: +e.currentTarget.value / 100 })} />
            <output>{panText}</output>
            <button class="icon" aria-label="Centre pan" disabled={mixer.pan === 0} onclick={() => setMix({ pan: 0 })}><Icon name="x" /></button>
          </div>
          <button class="toggle" aria-pressed={mixer.noise} title="The browser's noise suppression: turn it off for an instrument" onclick={() => setMix({ noise: !mixer.noise })}><Icon name="audio-lines" /> Noise suppression</button>
          <button class="toggle" aria-pressed={mixer.gate} disabled={!!mixer.gateError} title={mixer.gateError} onclick={() => setMix({ gate: !mixer.gate })}><Icon name="audio-lines" /> Gate</button>
          {#if mixer.gateError}<p class="hint">Gate is off: this browser could not load it.</p>{/if}
          {#if mixer.gate}
            <div class="row">
              <label for="gate">Threshold</label>
              <Slider def={-50} id="gate" min={FLOOR} max="0" step="1" aria-label="Gate threshold" value={mixer.threshold} oninput={(e) => setMix({ threshold: +e.currentTarget.value })} />
              <output>{mixer.threshold} dB</output>
            </div>
            <p class="hint">Friends hear silence while you are quieter than the line on the meter.</p>
          {/if}
          <button class="toggle" aria-pressed={mixer.solo} onclick={() => setMix({ solo: !mixer.solo })}><Icon name="ear" /> Solo</button>
          </div>
        {/if}
        <div class="row actions">
          <button class="chip" aria-expanded={adjust} aria-controls="adjust" onclick={() => (adjust = !adjust)}><Icon name="sliders-horizontal" /> Adjust</button>
          <button class="chip" aria-pressed={mixer.send} title="To call: friends hear this input. Off: only you hear it (Hear)." onclick={() => setMix({ send: !mixer.send })}><Icon name="send" /> Send</button>
          <button class="chip" aria-pressed={mixer.listen} onclick={() => setMix({ listen: !mixer.listen })}><Icon name="headphones" /> Hear</button>
          <button class="chip mute" aria-pressed={self?.muted} title="Friends stop hearing you (the call's Mute)" onclick={() => send('setMic', { muted: !self.muted, deafened: self.deafened })}><Icon name={self?.muted ? 'mic-off' : 'mic'} /> Mute</button>
        </div>
        {#if !mixer.send}<p class="hint">Send is off: friends don't hear this input. Hear still plays it.</p>
        {:else if mixer.listen || mixer.solo}<p class="hint">{mixer.solo ? 'Solo plays your mic before Trim' : 'Hear plays your mic'} on your output: use headphones. Never kept.</p>{/if}
      </section>
      {#if !ui.phone}{@render toCall()}{/if}
      </div>
    {:else if view === 'call'}
      {@render toCall()}
    {:else if view === 'scenes'}
      <h3>Scenes</h3>
      <form class="row" onsubmit={(e) => (e.preventDefault(), save())}>
        <input type="text" aria-label="Scene name" placeholder="Scene name" maxlength="40" bind:value={sceneName} />
        <button class="primary">Save current</button>
      </form>
      {#if status}<p class="empty" role="status">{status}</p>{/if}
      <ul class="chips">
        {#each scenes.list as s (s.id)}
          <li>
            {#if renaming?.id === s.id}
              <Rename value={s.name} label={`New name for ${s.name}`} max={40} done={() => (renaming = null)} save={(to) => renameScene(s.id, to)} />
            {:else}
            <button class="chip play" onclick={() => (mixUnsaved() ? (asking = s) : load(s))}>{s.name}</button>
            <button class="chip icon" aria-label={`Rename ${s.name}`} onclick={() => (renaming = { id: s.id, name: s.name })}><Icon name="pencil" /></button>
            <button class="chip icon" aria-label={`Delete ${s.name}`} onclick={() => (dropping = s)}><Icon name="x" /></button>
            {/if}
          </li>
        {:else}
          <li class="empty">No scenes yet. Save the mix to bring it back later.</li>
        {/each}
      </ul>
      {#if asking}
        <Question text={`Load ${asking.name}? Your mix isn't saved in a scene.`} action="Load" danger={false} onaction={() => load(asking)} oncancel={() => (asking = null)} />
      {/if}
      {#if dropping}
        <Question text={`Delete the scene ${dropping.name}?`} action="Delete" onaction={() => (deleteScene(dropping.id), (dropping = null))} oncancel={() => (dropping = null)} />
      {/if}
    {:else}
      {#if canSink}
        <div class="chips-row" role="group" aria-label="Output: where you hear friends">
          <button class="chip" aria-pressed={!outId} onclick={() => pickOut('')}><Icon name="volume-2" /> Default</button>
          {#each outputs as d, i (d.deviceId)}
            <button class="chip" aria-pressed={outId === d.deviceId} onclick={() => pickOut(d.deviceId)}>{d.label || `Speakers ${i + 1}`}</button>
          {/each}
        </div>
      {/if}
      <div class="row">
        <button aria-pressed={call.instruments_off} onclick={() => send('setInstrumentsOff', !call.instruments_off)}>Mute friends' instruments</button>
        <button class="icon" aria-pressed={self?.deafened} aria-label={self?.deafened ? 'Undeafen' : 'Deafen'} onclick={() => send('setMic', { muted: self.muted, deafened: !self.deafened })}
          ><Icon name={self?.deafened ? 'headphone-off' : 'headphones'} /></button
        >
      </div>
      {#if iphone && !speaker.on}<p class="ears-hint">Turn Speaker on to change volume.</p>{/if}
      {#each friends as m (m.id)}
        <section class="card" aria-label={m.name} style:--strip={colorOf(m.name, m.profile?.color)}>
          <h3>{m.name}</h3>
          <div class="row">
            <Slider def={0} disabled={iphone && !speaker.on} min={FLOOR} max="0" step="1" aria-label={`${m.name}'s voice`} value={toDb(m.ears.volume)} oninput={(e) => ears(m, { volume: toVol(+e.currentTarget.value), muted: false })} />
            <output>{text(m.ears.volume)}</output>
            <button class="icon" aria-pressed={m.ears.muted} aria-label={`Mute ${m.name} for me`} onclick={() => ears(m, { muted: !m.ears.muted })}><Icon name={m.ears.muted ? 'volume-x' : 'volume-2'} /></button>
          </div>
          {#if call.instruments.includes(m.callId)}
            <div class="row">
              <Slider def={0} disabled={iphone && !speaker.on} min={FLOOR} max="0" step="1" aria-label={`${m.name}'s instrument`} value={toDb(m.ears.instrument_volume)} oninput={(e) => ears(m, { instrument_volume: toVol(+e.currentTarget.value), instrument_muted: false })} />
              <output>{text(m.ears.instrument_volume)}</output>
              <button class="icon" aria-pressed={m.ears.instrument_muted} aria-label={`Mute ${m.name}'s instrument`} onclick={() => ears(m, { instrument_muted: !m.ears.instrument_muted })}
                ><Icon name={m.ears.instrument_muted ? 'volume-x' : 'volume-2'} /></button
              >
            </div>
          {/if}
        </section>
      {:else}
        <p class="empty">Nobody else is in your call.</p>
      {/each}
    {/if}
  </div>
</Sheet>
