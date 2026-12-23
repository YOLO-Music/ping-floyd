<script>
  // A person's card: who they are, their connection, your mix of them while they're in voice, their camera (Full screen),
  // Message and Ring.
  import { core, send, me, myVoice, notice, camera, cameraOf, alsoIn, titleOf } from './core.svelte.js';
  import Avatar from './Avatar.svelte';
  import { badgeOf, nameOf } from './me.js';
  import { colorOf } from './pkg/pf_wasm.js';
  import { ui, message, mention, openEars, channelName } from './page.svelte.js';
  import { copyText } from './clip.js';
  import Question from './ui/Question.svelte';
  import { lite } from './lite.svelte.js';
  import Sheet from './ui/Sheet.svelte';
  import Icon from './Icon.svelte';
  import Delay from './Delay.svelte';
  import DelayGraph from './DelayGraph.svelte';
  import Faders from './Faders.svelte';
  import { isBlocked, roomsFor, inviteTo, setBlocked } from './inviting.svelte.js';

  let { onroom } = $props();
  const card = $derived(ui.card);
  // asked again as either roster changes, so the line goes when they leave with the card open
  const rooms = $derived((lite.rev, core.people, card ? alsoIn(card.id) : []));
  const live = $derived(core.people.members.find((m) => m.id === card.id) ?? card); // the roster is replaced on every update
  const inVoice = $derived(!live.isMe && !!live.voice);
  const hasCamera = $derived(!live.isMe && core.room.call.cameras.includes(live.callId));
  // iPhone Safari can put only a video itself in full screen
  const full = (v) => (v.requestFullscreen?.() ?? v.webkitEnterFullscreen?.())?.catch?.(() => {});
  let video = $state();

  // Ring: while you are in voice and they aren't in your channel. The room limits it (1 per 30 s to the same friend, 5 a
  // minute); the button waits those 30 s as well, and what the room refuses comes back as a notice.
  const RING_WAIT = 30000;
  let clock = $state(Date.now());
  $effect(() => {
    const t = setInterval(() => (clock = Date.now()), 1000);
    return () => clearInterval(t);
  });
  const canRing = $derived(!!myVoice() && !live.isMe && !live.ghost && live.voice !== myVoice());
  const waiting = $derived(!!ui.rung[card.id] && clock - ui.rung[card.id] < RING_WAIT);
  function ring() {
    if (waiting) return;
    clock = ui.rung[card.id] = Date.now();
    send('ring', { to: card.id });
    notice(`Ringing ${card.name}…`, true);
  }
  const close = () => (ui.card = null);

  // today's ⋯ (people.ts cardItems): a menu beside it; what can't be undone asks first
  let menu = $state(null); // { id, at }: whose ⋯ is open
  let ask = $state(null);
  const pick = (fn) => (e) => {
    const { at } = menu;
    menu = null;
    fn(at, e);
  };
  const admin = (what, after) => (send('admin', { do: what, id: live.id }), after?.());
  function moderate(what) {
    const [text, label] =
      what === 'kick'
        ? [`Kick ${live.name}? They can rejoin with the password.`, 'Kick']
        : what === 'ban'
          ? [`Ban ${live.name}? Nobody on their internet connection can join until you let everyone banned back in.`, 'Ban']
          : what === 'unadmin' && live.isMe
            ? ["Remove your own admin? You'll lose admin in this room.", 'Remove my admin']
            : [];
    const run = () => admin(what, what === 'kick' || what === 'ban' ? close : null);
    if (text) ask = { text, label, run };
    else run();
  }
  const inviteRooms = $derived(card ? roomsFor(live) : []); // Invite to… (#547): where you may invite and they aren't
</script>

{#if card}
  <Sheet label={card.name} kind="w-person" onclose={close}>
    <div class="person-card" style:--band={colorOf(card.name, card.profile?.color)}>
      <Avatar class="big" name={card.name} pic={card.pic} presence={badgeOf(card.presence)} />
      <button type="button" class="icon card-x" title="Close" aria-label="Close" onclick={close}><Icon name="x" /></button>
      <h3 {...nameOf(card.profile)}>{card.name}</h3>
      {#if card.status}<p>{card.emoji ?? ''} {card.status}</p>{/if}
      <!-- today's chips: what's true of them now -->
      <div class="tags">
        {#if live.presence === 'idle'}<span class="amber">Idle</span>{:else if live.presence === 'dnd'}<span class="red">Do Not Disturb</span>{/if}
        {#if live.voice}<span class="green">In {channelName(live.voice)}</span>{/if}
        {#if live.admin}<span class="low">Admin</span>{/if}
        {#if live.guest}<span>Guest</span>{/if}
      </div>
      {#if card.profile?.about}<p class="about">{card.profile.about}</p>{/if}
      {#if rooms.length}
        <div class="chips-row also-in">
          <span class="hint">Also in:</span>
          {#each rooms as { room, voice } (room.address)}
            <button onclick={() => onroom(room)}>{titleOf(room.address)}{voice ? ' (in voice)' : ''}</button>
          {/each}
        </div>
      {/if}
      {#if inVoice}
        <div class="chips-row"><Delay id={live.callId} /></div>
        <DelayGraph id={live.callId} />
      {/if}
      {#if hasCamera}
        <video class="cam-video" autoplay muted playsinline aria-label={`${card.name}'s camera`} bind:this={video} {@attach (v) => { camera.rev; v.srcObject = cameraOf(live.callId) ?? null; }}></video>
        <button class="full" onclick={() => full(video)}><Icon name="maximize" /> Full screen</button>
      {/if}
      <div class="card-buttons">
        {#if !card.isMe}<button class="primary" onclick={() => message(card)}><Icon name="message-circle" />Message</button>{/if}
        {#if inVoice && !ui.phone}<div class="card-vol"><Faders friend={live} /></div>{/if}
        {#if canRing}<button class="ring-btn" disabled={waiting} onclick={ring}><Icon name="bell" /> {waiting ? 'Ringing…' : 'Ring'}</button>{/if}
        {#if me()?.admin && inVoice}<button onclick={() => (send('admin', { do: 'disconnect', id: live.callId }), close())}>Disconnect from voice</button>{/if}
        {#if isBlocked(live.who)}<button onclick={() => setBlocked(live.who, live.name, false)}>Unblock</button>{/if}
        <button class="more" title="More" aria-label="More" aria-haspopup="menu" aria-expanded={menu?.id === live.id} onclick={(e) => (menu = { id: live.id, at: e.currentTarget.getBoundingClientRect() })}><Icon name="ellipsis" /></button>
      </div>
      <!-- today's phone card: the volume under the buttons -->
      {#if inVoice && ui.phone}<div class="card-vol"><Faders friend={live} /></div>{/if}
      {#if inviteRooms.length}
        <div class="chips-row invite-to" role="group" aria-label="Invite to">
          <span class="hint">Invite to</span>
          {#each inviteRooms as [room, title] (room)}<button class="chip" title={room} onclick={() => (inviteTo(live, room), close())}>{title}</button>{/each}
        </div>
      {/if}
    </div>
  </Sheet>
  {#if menu?.id === live.id}
    <Sheet label={`More for ${card.name}`} at={menu.at} onclose={() => (menu = null)}>
      {#if ui.phone}<h3>{card.name}</h3>{/if}
      <div class="rows">
        {#if inVoice}
          <button aria-pressed={live.ears.muted} onclick={pick(() => send('setEars', { name: live.name, ears: { ...live.ears, muted: !live.ears.muted } }))}><Icon name="volume-x" />Mute for me{#if live.ears.muted}<Icon name="check" />{/if}</button>
          <button onclick={pick((at) => (close(), openEars(live, { getBoundingClientRect: () => at })))}><Icon name="sliders-vertical" />Voice and instrument</button>
        {/if}
        {#if hasCamera}<button onclick={pick(() => full(video))}><Icon name="maximize" />Full screen</button>{/if}
        <button onclick={pick(() => mention(live.name))}><Icon name="at-sign" />Mention</button>
        <button onclick={pick(async () => notice((await copyText(live.name)) ? 'Copied' : "Couldn't copy.", true))}><Icon name="copy" />Copy name</button>
      </div>
      {#if me()?.admin && !live.ghost}
        <h3>Moderation</h3>
        <div class="rows">
          <button onclick={pick(() => moderate(live.admin ? 'unadmin' : 'admin'))}><Icon name="crown" />{live.admin ? 'Remove admin' : 'Make admin'}</button>
          {#if !live.admin && !live.isMe}
            <button class="danger" onclick={pick(() => moderate('kick'))}><Icon name="user-x" />Kick</button>
            <button class="danger" onclick={pick(() => moderate('ban'))}><Icon name="ban" />Ban…</button>
          {/if}
        </div>
      {/if}
    </Sheet>
  {/if}
  {#if ask}<Question text={ask.text} action={ask.label} onaction={() => (ask.run(), (ask = null))} oncancel={() => (ask = null)} />{/if}
{/if}

<style>
  .card-buttons .more { flex: none; width: var(--tap); }
  .card-buttons :global(svg) { width: 18px; height: 18px; flex: none; }
  .card-buttons .primary { gap: var(--s-2); }
  .also-in, .invite-to { align-items: center; justify-content: center; }
  .invite-to .hint { padding: 0; }
  .person-card { position: relative; }
  .card-x { position: absolute; top: var(--s-3); right: var(--s-3); color: var(--text); }
  :global(.sheet.w-person) { width: min(440px, 94vw); }
  /* today's card: your volume of them in the row with Message and ⋯ */
  .card-vol { flex: none; }
  .card-vol :global(.ears) { padding: 0; gap: 2px; }
  .card-vol :global(.ear) { display: flex; }
  .card-vol :global(:is(.ear > span, .ear-meter, .ears-hint)) { display: none; }
  .card-vol :global(.ear button) { order: -1; min-height: 0; min-width: 0; padding: 2px; }
  .card-vol :global(.ear input) { width: 120px; appearance: none; }
  /* today's .fader-row: a thin well filled up to the value, a white knob */
  .card-vol :global(.ear input::-webkit-slider-runnable-track) { height: 4px; border-radius: var(--r-pill); background: linear-gradient(var(--accent), var(--accent)) 0 / var(--fill) 100% no-repeat, var(--well); }
  .card-vol :global(.ear input::-moz-range-track) { height: 4px; border-radius: var(--r-pill); background: linear-gradient(var(--accent), var(--accent)) 0 / var(--fill) 100% no-repeat, var(--well); }
  .card-vol :global(.ear input::-webkit-slider-thumb) { appearance: none; width: 14px; height: 14px; margin-top: -5px; border-radius: 50%; background: var(--knob); box-shadow: var(--elev-1); }
  .card-vol :global(.ear input::-moz-range-thumb) { width: 14px; height: 14px; border: 0; border-radius: 50%; background: var(--knob); box-shadow: var(--elev-1); }
  @media (pointer: coarse) { .card-vol :global(.ear button) { min-width: 44px; min-height: 44px; } }
  .card-vol :global(.ear output) { order: 1; font-size: var(--fs-xs); color: var(--text-2); min-width: 40px; text-align: right; }
  .tags { display: flex; flex-wrap: wrap; justify-content: center; gap: var(--s-1); }
  .tags:empty { display: none; }
  .tags span { --lc: var(--text-2); --lt: var(--text); display: inline-flex; align-items: center; height: 20px; padding: 0 7px; border-radius: var(--r-pill); background: color-mix(in srgb, var(--lc) 20%, var(--surface)); color: var(--lt); font-size: var(--fs-xs); font-weight: 700; letter-spacing: .04em; white-space: nowrap; }
  .tags .green { --lc: var(--led-green); --lt: var(--led-green-text); }
  .tags .amber { --lc: var(--led-amber); --lt: var(--led-amber-text); }
  .tags .red { --lc: var(--led-red); --lt: var(--led-red-text); }
  .tags .low { --lc: var(--led-low); --lt: var(--led-low-text); }
</style>
