<script>
  // Settings, the parts that apply to a browser: profile, appearance, audio devices, notifications. Choices are chips,
  // segments and swatches (no dropdowns). Check for updates, Host and zoom are the desktop app's.
  import { send, me, setInputDevice, setOutputDevice } from './core.svelte.js';
  import { THEMES, ACCENTS, theme, accent, setTheme, setAccent } from './appearance.js';
  import { PRESENCE, COLORS, presence, statusText, profile, setPresence, setStatusText, setProfile } from './me.js';
  import Sheet from './Sheet.svelte';
  import Icon from './Icon.svelte';

  let { onclose, onnotify } = $props();
  const self = $derived(me());

  // pressed state lives here, so a tap shows at once
  let pres = $state(presence());
  let themeKey = $state(theme());
  let acc = $state(accent());
  let color = $state(profile().color ?? null);
  let name = $state(self?.name ?? localStorage.name ?? '');
  let status = $state(statusText());
  let about = $state(profile().about ?? '');

  function rename(e) {
    e.preventDefault();
    const n = name.trim();
    if (!n || n === self?.name) return;
    localStorage.name = n;
    send('rename', n);
  }

  // audio devices: the browser names them only once the mic was allowed (asked here, in a tap)
  let inputs = $state([]);
  let outputs = $state([]);
  let named = $state(true);
  let micId = $state(localStorage.micId ?? '');
  let outId = $state(localStorage.outId ?? '');
  const canSink = 'setSinkId' in HTMLMediaElement.prototype;
  async function list() {
    const all = (await navigator.mediaDevices?.enumerateDevices().catch(() => [])) ?? [];
    inputs = all.filter((d) => d.kind === 'audioinput');
    outputs = all.filter((d) => d.kind === 'audiooutput');
    named = all.length === 0 || all.every((d) => d.label);
  }
  $effect(() => {
    list();
    navigator.mediaDevices?.addEventListener('devicechange', list);
    return () => navigator.mediaDevices?.removeEventListener('devicechange', list);
  });
  async function allowNames() {
    try {
      (await navigator.mediaDevices.getUserMedia({ audio: true })).getTracks().forEach((t) => t.stop());
    } catch {} // refused: they stay unnamed
    list();
  }
  const pickMic = (id) => ((micId = id), id ? (localStorage.micId = id) : delete localStorage.micId, setInputDevice(id));
  const pickOut = (id) => ((outId = id), id ? (localStorage.outId = id) : delete localStorage.outId, setOutputDevice(id));
  const label = (d, i, what) => d.label || `${what} ${i + 1}`;
</script>

<Sheet label="Settings" {onclose}>
  <h2 class="sheet-title">Settings</h2>

  <h3>Profile</h3>
  <form class="search" onsubmit={rename}>
    <input bind:value={name} aria-label="Your name" maxlength="32" autocomplete="off" />
    <button class="primary" type="submit" disabled={!name.trim() || name.trim() === self?.name}>Rename</button>
  </form>
  <div class="segment pres" role="group" aria-label="Status">
    {#each PRESENCE as [k, words] (k)}
      <button aria-pressed={pres === k} onclick={() => setPresence((pres = k))}>{words}</button>
    {/each}
  </div>
  <form class="search" onsubmit={(e) => (e.preventDefault(), setStatusText(status))}>
    <input bind:value={status} aria-label="What are you up to?" placeholder="What are you up to?" maxlength="60" />
    <button type="submit">Set</button>
  </form>
  <div class="chips-row swatches" role="group" aria-label="Name colour">
    <button class="chip" aria-pressed={!color} onclick={() => setProfile({ color: (color = null) })}>Default</button>
    {#each COLORS as c (c)}
      <button class="swatch" style:background={c} aria-label={`Name colour ${c}`} aria-pressed={color === c} onclick={() => setProfile({ color: (color = c) })}></button>
    {/each}
  </div>
  <form class="search" onsubmit={(e) => (e.preventDefault(), setProfile({ about: about.trim().slice(0, 190) }))}>
    <input bind:value={about} aria-label="About me" placeholder="About me" maxlength="190" />
    <button type="submit">Set</button>
  </form>

  <h3>Appearance</h3>
  <div class="chips-row" role="group" aria-label="Theme">
    {#each Object.entries(THEMES) as [k, t] (k)}
      <button class="chip theme-chip" aria-pressed={themeKey === k} onclick={() => setTheme((themeKey = k))}>
        {#if t[1]}<i class="dot" style:background={t[1]} style:border-color={t[4]}></i>{/if}{t[0]}
      </button>
    {/each}
  </div>
  <div class="chips-row swatches" role="group" aria-label="Accent colour">
    <button class="chip" aria-pressed={!acc} onclick={() => setAccent((acc = null))}>Theme's own</button>
    {#each ACCENTS as [words, c] (c)}
      <button class="swatch" style:background={c} aria-label={`Accent ${words}`} aria-pressed={acc === c} onclick={() => setAccent((acc = c))}></button>
    {/each}
  </div>

  <h3>Audio</h3>
  <p class="hint">Microphone (used the next time you join voice)</p>
  <div class="chips-row" role="group" aria-label="Microphone">
    <button class="chip" aria-pressed={!micId} onclick={() => pickMic('')}>Default</button>
    {#each inputs.filter((d) => d.deviceId !== 'default') as d, i (d.deviceId)}
      <button class="chip" aria-pressed={micId === d.deviceId} onclick={() => pickMic(d.deviceId)}>{label(d, i, 'Microphone')}</button>
    {/each}
  </div>
  {#if canSink}
    <p class="hint">Speakers</p>
    <div class="chips-row" role="group" aria-label="Speakers">
      <button class="chip" aria-pressed={!outId} onclick={() => pickOut('')}>Default</button>
      {#each outputs.filter((d) => d.deviceId !== 'default') as d, i (d.deviceId)}
        <button class="chip" aria-pressed={outId === d.deviceId} onclick={() => pickOut(d.deviceId)}>{label(d, i, 'Speakers')}</button>
      {/each}
    </div>
  {:else}
    <p class="hint">This browser plays through your system's output; it can't pick speakers.</p>
  {/if}
  {#if !named}
    <div class="chips-row"><button class="chip" onclick={allowNames}><Icon name="mic" /> Allow the microphone to show device names</button></div>
  {/if}

  <h3>Notifications</h3>
  <div class="rows"><button onclick={onnotify}><Icon name="bell" /> Notifications</button></div>
</Sheet>
