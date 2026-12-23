<script>
  import Switch from './ui/Switch.svelte';
  import Avatar from './Avatar.svelte';
  import Segments from './ui/Segments.svelte';
  import { version } from './whats-new.js';
  // Settings, the parts that apply to a browser: profile, account, notifications, sounds, voice and audio, appearance, app. Choices are chips,
  // segments and swatches (no dropdowns). Check for updates, Host and zoom are the desktop app's.
  import { core, signin, maxAll, setMaxAll, send, me, pickMic, setOutputDevice } from './core.svelte.js';
  import { themes, accents, theme, accent, setTheme, setAccent } from './appearance.js';
  import { PRESENCE, COLORS, FONTS, nameOf, presence, statusText, profile, setPresence, setStatusText, setProfile, avatar, avatarFrom, setAvatar } from './me.js';
  import AudioQuality from './AudioQuality.svelte';
  import { ui } from './page.svelte.js';
  import Sheet from './ui/Sheet.svelte';
  import NotifySheet from './NotifySheet.svelte';
  import SoundSettings from './SoundSettings.svelte';
  import Info from './ui/Info.svelte';
  import RoomSettings from './RoomSettings.svelte';
  import { GROUPS, ROOM, labelOf, search } from './settings-nav.js';
  import Icon from './Icon.svelte';

  let { onclose, onleave, start = 'profile' } = $props();
  const self = $derived(me());

  // a computer: the list beside the section; narrower, the list, then a section as a page with Back
  const wide = matchMedia('(min-width: 900px)');
  let at = $state(start);
  let paged = $state(false);
  let q = $state('');
  const groups = $derived(GROUPS.filter((g) => !g.admin || self?.admin));
  const hits = $derived(search(q, !!self?.admin));
  const go = (k) => ((at = k), (paged = true), (q = ''), pane?.scrollTo(0, 0));
  let pane;

  // pressed state lives here, so a tap shows at once
  let pres = $state(presence());
  let themeKey = $state(theme());
  let acc = $state(accent());
  // the first swatch is the theme's own accent: it carries the theme's tokens (me.ts paintAppearance)
  const ownAccent = (el) => {
    themeKey;
    const { theme, scheme } = document.documentElement.dataset;
    Object.assign(el.dataset, { theme: theme ?? 'dark', scheme: scheme ?? 'dark' });
  };
  let color = $state(profile().color ?? null);
  let name = $state(self?.name ?? localStorage.name ?? '');
  let status = $state(statusText());
  let about = $state(profile().about ?? '');
  let font = $state(profile().font ?? null);
  let pic = $state(avatar());
  let picFailed = $state(false);
  let picker;
  async function pickPic(e) {
    const file = e.target.files[0];
    e.target.value = '';
    if (!file) return;
    try {
      setAvatar((pic = await avatarFrom(file)));
      picFailed = false;
    } catch {
      picFailed = true;
    }
  }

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
  const pickOut = (id) => ((outId = id), id ? (localStorage.outId = id) : delete localStorage.outId, setOutputDevice(id));
  const label = (d, i, what) => d.label || `${what} ${i + 1}`;
</script>

<Sheet label={ROOM.has(at) ? 'Room settings' : 'Settings'} kind={paged ? 'set-2p paged' : 'set-2p'} {onclose}>
  <nav class="set-nav" aria-label="Settings sections">
    <input type="search" class="set-search" placeholder="Search" aria-label="Search settings" autocomplete="off" bind:value={q} />
    <div class="set-items">
      {#if q.trim()}
        {#each hits as h (h.section + h.control)}
          <button type="button" data-section={h.section} onclick={() => go(h.section)}>{h.control}<small>{labelOf(h.section)}</small></button>
        {:else}
          <p class="hint" role="status">No setting matches</p>
        {/each}
      {:else}
        {#each groups as g (g.name)}
          <h3>{g.name}</h3>
          {#each g.items as [k, words] (k)}
            <button type="button" data-section={k} aria-current={(paged || wide.matches) && at === k ? 'page' : undefined} onclick={() => go(k)}>{words}</button>
          {/each}
        {/each}
      {/if}
    </div>
    <p class="set-nav-foot">Ping Floyd {version() ?? ''} · <button type="button" class="link" onclick={() => ((ui.whatsNew = true), onclose())}>What's new</button></p>
  </nav>
  <div class="set-pane" bind:this={pane}>
    <header class="settings-head">
      <button type="button" class="icon set-back" title="Back" aria-label="Back to all settings" onclick={() => (paged = false)}><Icon name="chevron-left" /></button>
      <h2 class="sheet-title">{ROOM.has(at) ? 'Room settings' : 'User settings'}</h2>
      <button type="button" class="icon set-close" title="Close" aria-label="Close settings" onclick={onclose}><Icon name="x" /></button>
    </header>
    <section class="set-section" aria-labelledby="set-at">
      <h3 id="set-at">{labelOf(at)}</h3>
      {#if at === 'profile'}
    <div class="pic-row">
      <Avatar class="big" name={name.trim() || '?'} {pic} />
      <button class="chip" onclick={() => picker.click()}><Icon name="image" /> {pic ? 'Change picture' : 'Choose a picture'}</button>
      {#if pic}<button class="chip" onclick={() => setAvatar((pic = null))}>Remove</button>{/if}
      <input type="file" accept="image/*" hidden bind:this={picker} onchange={pickPic} />
    </div>
    {#if picFailed}<p class="hint">Couldn't read that picture. Try a JPEG or PNG.</p>{/if}
    <form class="search" onsubmit={rename}>
      <input bind:value={name} aria-label="Your name" maxlength="32" autocomplete="off" />
      <button class="primary" type="submit" disabled={!name.trim() || name.trim() === self?.name}>Rename</button>
    </form>
    <Segments class="pres" label="Status" options={PRESENCE} value={pres} pick={(k) => setPresence((pres = k))} />
    <form class="search" onsubmit={(e) => (e.preventDefault(), setStatusText(status))}>
      <input bind:value={status} aria-label="What are you up to?" placeholder="What are you up to?" maxlength="60" />
      <button type="submit">Set</button>
    </form>
    <p class="field-name" aria-hidden="true">Name color</p>
    <div class="chips-row swatches" role="group" aria-label="Name colour">
      <button class="chip" aria-pressed={!color} onclick={() => setProfile({ color: (color = null) })}>Default</button>
      {#each COLORS as c (c)}
        <button class="swatch" data-name-color={c} aria-label={`Name colour ${c}`} aria-pressed={color === c} onclick={() => setProfile({ color: (color = c) })}></button>
      {/each}
    </div>
    <p class="field-name" aria-hidden="true">Name font</p>
    <div class="chips-row" role="group" aria-label="Name font">
      <button class="chip" aria-pressed={!font} onclick={() => setProfile({ font: (font = null) })}>Default</button>
      {#each FONTS as [k, words] (k)}
        <button class="chip" data-font={k} aria-pressed={font === k} onclick={() => setProfile({ font: (font = k) })}>{words}</button>
      {/each}
    </div>
    <form class="search" onsubmit={(e) => (e.preventDefault(), setProfile({ about: about.trim().slice(0, 190) }))}>
      <input bind:value={about} aria-label="About me" placeholder="About me" maxlength="190" />
      <button type="submit">Set</button>
    </form>
    <p class="hint">Everyone in the room sees these.</p>

      {:else if at === 'account'}
    <div class="rows">
      <button data-account onclick={() => (signin.dialog = core.account.signedIn ? 'manage' : 'in')}><Icon name="user" /> {core.account.signedIn ? `Signed in as ${core.account.signedIn.user}. Manage` : 'Sign in to keep your settings on every device'} <Icon name="chevron-right" /></button>
    </div>

      {:else if at === 'appearance'}
    <div class="row-head"><span id="set-theme">Theme</span><Info about="Theme" text="Follow system switches between Dark and Light with your computer." /></div>
    <p class="hint">Applies at once, on every device you sign in on</p>
    <!-- today's gallery (me.ts): each card a mini app drawn in that theme's tokens; Follow system's split Dark and Light -->
    <div class="theme-gallery" role="group" aria-labelledby="set-theme">
      {#each themes() as [k, words] (k)}
        <button class="theme-card theme-chip" aria-pressed={themeKey === k} onclick={() => setTheme((themeKey = k))}>
          <span class="theme-minis" aria-hidden="true">
            {#each k === 'system' ? ['dark', 'light'] : [k] as t (t)}
              <span class="theme-mini" data-theme={t} data-scheme={t === 'light' || t === 'aubergine' ? 'light' : 'dark'}>
                <span class="theme-side"><i></i><i></i><i></i></span>
                <span class="theme-chat"><i class="theme-av"></i><i class="theme-bubble"></i><i class="theme-btn"></i></span>
              </span>
            {/each}
          </span>
          {words}
        </button>
      {/each}
    </div>
    <div class="row-head"><span>Accent colour</span><Info about="Accent colour" text="A colour too light or too dark for the theme is adjusted, so text on it and links stay readable." /></div>
    <p class="hint">Buttons, links and focus rings</p>
    <div class="chips-row swatches" role="group" aria-label="Accent colour">
      <button class="swatch" style:background="var(--accent)" aria-label="Accent Theme default" title="Theme default" aria-pressed={!acc} onclick={() => setAccent((acc = null))} {@attach ownAccent}></button>
      {#each accents() as [k, c] (k)}
        {@const words = k[0].toUpperCase() + k.slice(1)}
        <button class="swatch" style:background={c} aria-label={`Accent ${words}`} title={words} aria-pressed={acc === c} onclick={() => setAccent((acc = c))}></button>
      {/each}
      <label class={['swatch accent-custom', acc && !accents().some(([, c]) => c === acc) && 'on']} style:--swatch={acc} title="Any color">
        <input type="color" aria-label="Any accent color" value={acc ?? '#5865f2'} onchange={(e) => setAccent((acc = e.target.value))} />
      </label>
    </div>

      {:else if at === 'notifications'}
        <NotifySheet embedded />
      {:else if at === 'sounds'}
        <SoundSettings />
      {:else if at === 'voice'}
    <p class="hint">Microphone</p>
    <div class="chips-row" role="group" aria-label="Microphone">
      <button class="chip" aria-pressed={!micId} onclick={async () => (micId = await pickMic(''))}>Default</button>
      {#each inputs.filter((d) => d.deviceId !== 'default') as d, i (d.deviceId)}
        <button class="chip" aria-pressed={micId === d.deviceId} onclick={async () => (micId = await pickMic(d.deviceId))}>{label(d, i, 'Microphone')}</button>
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
    <Switch on={maxAll.on} onclick={() => setMaxAll(!maxAll.on)}><span>Max everything<br /><small class="hint">Speech at the music rate too (510 kbps on Max). Off by default: speech already sounds like the original.</small></span></Switch>

    <AudioQuality />

      {:else if at === 'app'}
    {#if version()}<p class="hint">Version {version()}</p>{/if}
    {#if __LICENSES__}<p class="hint"><a href="/licenses.txt" target="_blank" rel="noreferrer">Licenses</a></p>{/if}
      {:else}
        <RoomSettings page={at} {onleave} />
      {/if}
    </section>
  </div>
</Sheet>

<style>
  .row-head { display: flex; align-items: center; gap: var(--s-1); padding: var(--s-2) var(--s-2) 0; font-weight: 600; }
  .field-name { margin: var(--s-2) var(--s-2) 0; font-size: var(--fs-sm); font-weight: 600; color: var(--text-2); }
  .pic-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; margin-bottom: 8px; }
</style>
