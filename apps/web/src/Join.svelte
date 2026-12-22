<script>
  import FormLine from './ui/FormLine.svelte';
  import Question from './ui/Question.svelte';
  // The join card: a room name, your name and the room's password, and the rooms joined on this device as rows. On a
  // private server, signed out, Sign in with Discord leads and the rest folds under "Join a room another way" (today's #who,
  // #694); signed in, "Signed in as" with Sign out. Names are text, never markup.
  import { core, signin, join, saved, forgetRoom, looks, titleOf, account, discordSignIn, put } from './core.svelte.js';
  import { setTypedPassword } from './page.svelte.js';
  import { version } from './whats-new.js';
  import { invite, pasteInvite, codeFor } from './invite.svelte.js';
  import { untrack } from 'svelte';
  import { colorOf } from './pkg/pf_wasm.js';
  import { onColor } from './appearance.js';
  import Icon from './Icon.svelte';
  import RoomFace from './RoomFace.svelte';

  // what was typed before an account sign-in reloaded the page
  const card = JSON.parse(sessionStorage.card ?? 'null');
  delete sessionStorage.card;
  let address = $state(card?.address ?? localStorage.address ?? '');
  let name = $state(localStorage.name ?? '');
  let password = $state(card?.password ?? saved.rooms.find((r) => r.address === localStorage.address)?.password ?? '');
  let error = $state('');
  let guest = $state(!!localStorage.guest); // "Join a room another way", remembered per device

  const acct = $derived(core.account);
  const me = $derived(acct.signedIn);
  const phase = $derived(core.room.phase);
  // a private server refusing this join: a signed-in account from before its list is asked to confirm with Discord
  const refused = $derived((phase.kind === 'failed' || phase.kind === 'removed') && phase.code === 'privateServer');
  const relink = $derived(refused && !!me?.relink);
  const who = $derived(acct.discordOn && acct.private && !me);
  const pic = $derived(looks[address.trim().toLowerCase()]?.pic); // the room's picture takes the app icon's place
  const tint = $derived(core.ready && name.trim() ? colorOf(name.trim()) : null); // no wasm to ask until ready
  const folded = $derived(who && !guest && !localStorage.name && !name);
  const status = $derived(
    !core.ready
      ? 'Loading…'
      : acct.discordWaiting
        ? 'Signing in with Discord…'
        : phase.kind === 'connecting'
          ? 'Connecting…'
          : relink
            ? 'Sign in with Discord again to confirm your access.'
            : phase.kind === 'failed' || phase.kind === 'removed'
                ? phase.message
                : error || signin.error
  );

  const bad = $derived(core.ready && !acct.discordWaiting && phase.kind !== 'connecting' && !relink && !!status);
  let forgetting = $state(null); // the saved room asked about

  // a new account's name, to change as you like
  $effect(() => {
    if (me && !untrack(() => name)) name = me.user; // not again while you clear the field
  });

  // an invite link, opened or pasted into the Room box: its room, and its password if it has one
  $effect(() => {
    const got = invite.now;
    if (got) (address = got.room), (password = got.password || (untrack(() => saved.rooms).find((r) => r.address === got.room)?.password ?? ''));
  });
  const invited = $derived(!!codeFor(address));

  // a half-typed password holds back an update's reload (a saved one comes back by itself)
  $effect(() => {
    setTypedPassword(() => !!password && password !== saved.rooms.find((r) => r.address === address.trim().toLowerCase())?.password);
    return () => setTypedPassword(() => false);
  });

  function go(e) {
    e?.preventDefault();
    if (!core.ready || !acct.ready || acct.discordWaiting) return; // as the Join button (a saved room's row comes here too)
    error = signin.error = signin.notListed = '';
    if (!name.trim()) return (error = 'Enter your name.');
    try {
      join(address, name.trim(), password);
    } catch (err) {
      error = err.message; // the Room box's reason (an IP address needs the desktop app)
    }
  }
  function pick(r) {
    address = r.address;
    password = r.password ?? '';
    if (name.trim()) go();
  }
  function cancel() {
    delete sessionStorage.discordRejoin; // the room waited on the sign-in: no join now
    account('discordCancel');
  }
  function another() {
    put('guest', '1');
    guest = true;
  }
</script>

{#snippet mark()}
  <svg class="mark" viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" d="M20.317 4.37a19.79 19.79 0 0 0-4.885-1.515.074.074 0 0 0-.079.037c-.21.375-.444.865-.608 1.25a18.27 18.27 0 0 0-5.487 0 12.64 12.64 0 0 0-.617-1.25.077.077 0 0 0-.079-.037A19.74 19.74 0 0 0 3.677 4.37a.07.07 0 0 0-.032.027C.533 9.046-.32 13.58.099 18.058a.082.082 0 0 0 .031.056 19.9 19.9 0 0 0 5.993 3.03.078.078 0 0 0 .084-.028c.462-.63.874-1.295 1.226-1.994a.076.076 0 0 0-.041-.106 13.1 13.1 0 0 1-1.872-.892.077.077 0 0 1-.008-.128c.126-.094.252-.192.372-.291a.074.074 0 0 1 .078-.01c3.927 1.793 8.18 1.793 12.061 0a.074.074 0 0 1 .079.009c.12.1.246.198.373.292a.077.077 0 0 1-.007.128 12.3 12.3 0 0 1-1.873.891.077.077 0 0 0-.041.107c.36.698.772 1.363 1.225 1.993a.076.076 0 0 0 .084.029 19.84 19.84 0 0 0 6.002-3.03.077.077 0 0 0 .032-.054c.5-5.177-.838-9.674-3.549-13.66a.061.061 0 0 0-.031-.03zM8.02 15.33c-1.183 0-2.157-1.085-2.157-2.419 0-1.333.956-2.419 2.157-2.419 1.21 0 2.176 1.095 2.157 2.42 0 1.333-.956 2.418-2.157 2.418zm7.975 0c-1.183 0-2.157-1.085-2.157-2.419 0-1.333.955-2.419 2.157-2.419 1.21 0 2.176 1.095 2.157 2.42 0 1.333-.946 2.418-2.157 2.418z" /></svg>
{/snippet}

{#snippet discordButton(link, quiet)}
  <button type="button" class="discord-btn" class:quiet disabled={signin.going || acct.busy} aria-busy={signin.going} onclick={() => discordSignIn(link, address, password)}>
    {@render mark()}
    <span>Sign in with Discord</span>
  </button>
{/snippet}

<main class="join">
  <form class="join-card" onsubmit={go}>
    <header class="brand">
      <img class="logo" class:join-pic={pic} src={pic ?? '/icon-192.png'} alt="" />
      <div>
        <h1>Ping Floyd</h1>
        <p class="note">Is there anybody out there?</p>
      </div>
    </header>
    {#if who}
      <div class="who">
        {@render discordButton(false, !folded)}
        <p class="note centre">This server is for invited members. Anyone can run their own: Host in the desktop app.</p>
        {#if folded}<button type="button" class="text-link" onclick={another}>Join a room another way</button>{/if}
      </div>
    {/if}
    {#if signin.notListed}
      <section class="not-listed" role="alert">
        <p>You're not on this server's list. Ask an admin to add <strong>{signin.notListed}</strong>, or host your own room.</p>
      </section>
    {/if}
    {#if me}
      <p class="acct-line">
        {#if me.discord}{@render mark()}{/if}
        <span>Signed in as <strong>{me.user}</strong></span>
        <button type="button" class="text-link" onclick={() => (signin.dialog = 'manage')}>Manage</button>
        <button type="button" class="text-link" disabled={acct.busy} onclick={() => account('signOut', { everywhere: false })}>Sign out</button>
      </p>
    {/if}
    {#if acct.discordWaiting}
      <button type="button" onclick={cancel}>Cancel</button>
    {/if}
    {#if !folded}
      <div class="named">
        <span class="face big" aria-hidden="true" style:background={tint} style:color={tint ? onColor(tint) : null}>{name.trim().slice(0, 1).toUpperCase() || '?'}</span>
        <label>Your name <input bind:value={name} autocomplete="nickname" maxlength="32" /></label>
      </div>
      {#if saved.rooms.length}
        <h2>Your rooms</h2>
        <ul class="rooms">
          {#each saved.rooms as r (r.address)}
            <li>
              <button type="button" class="room-row" onclick={() => pick(r)}>
                <span class="face" aria-hidden="true"><RoomFace address={r.address} /></span>
                <span class="row-name">{titleOf(r.address)}{#if looks[r.address]?.name}<small>{r.address}</small>{/if}</span>
              </button>
              <button type="button" class="icon" aria-label={`Forget ${titleOf(r.address)}`} onclick={() => (forgetting = r.address)}><Icon name="x" /></button>
            </li>
          {/each}
        </ul>
      {/if}
      <label>Room <input bind:value={address} oninput={() => address.includes('#join=') && pasteInvite(address)} autocomplete="off" autocapitalize="none" spellcheck="false" placeholder="a room name" /></label>
      <label>Room password <input type="password" bind:value={password} autocomplete="current-password" placeholder={invited ? 'not needed: you have an invite' : 'a new room: pick one'} /></label>
      {@render line()}
      <button class="primary" type="submit" disabled={!core.ready || !acct.ready || phase.kind === 'connecting' || acct.discordWaiting}>{core.ready && acct.ready ? 'Join' : 'Loading…'}</button>
    {:else}
      {@render line()}
    {/if}
    {#if relink}{@render discordButton(true, true)}{/if}
    {#if !me && core.ready}
      {#if acct.discordOn && !acct.private}
        {@render discordButton(false, true)}
        <p class="note centre">Optional: you can join without an account.</p>
      {/if}
      <button type="button" class="quiet" id="account-open" onclick={() => ((signin.card = { address, password }), (signin.dialog = 'in'))}>{folded ? 'Sign in with a username' : 'Sign in or create an account'}</button>
    {/if}
    {#if version() || __LICENSES__}
      <p class="hint foot">{version() ? `Version ${version()}` : ''} {#if __LICENSES__}<a href="/licenses.txt" target="_blank" rel="noreferrer">Licenses</a>{/if}</p>
    {/if}
  </form>
</main>

{#if forgetting}
  <Question text={`Forget ${titleOf(forgetting)}? Its saved password goes too.`} action="Forget room" onaction={() => (forgetRoom(forgetting), (forgetting = null))} oncancel={() => (forgetting = null)} />
{/if}

{#snippet line()}<FormLine class="join-status" text={status || (invited ? "Invite added: you don't need a password." : '')} {bad} />{/snippet}

<style>
  /* the desktop app's join screen (#1478): a soft accent backdrop, one card, one main button, the rest quiet */
  .join { background: linear-gradient(color-mix(in srgb, var(--accent) 28%, var(--bg)), var(--bg) 70%); }
  .join-card { background: var(--bg-2); border: 1px solid var(--bg-3); border-radius: 16px; box-shadow: 0 16px 48px rgb(0 0 0 / 0.3); width: min(420px, 100%); margin: 16px 0; }
  .brand { display: flex; align-items: center; justify-content: center; gap: 16px; }
  .brand h1 { margin: 0; font-size: 24px; }
  .logo { width: 52px; height: 52px; border-radius: 12px; }
  .named { display: flex; align-items: end; gap: 10px; }
  .named label { flex: 1; }
  h2 { margin: 0; font-size: 12px; color: var(--muted); }
  .rooms { background: var(--bg); border: 1px solid var(--bg-3); border-radius: 10px; padding: 4px; margin: -6px 0 0; }
  .rooms li { align-items: center; }
  .room-row { flex: 1; display: flex; align-items: center; gap: 10px; min-width: 0; min-height: 48px; background: none; text-align: left; }
  .face { flex: none; width: 32px; height: 32px; border-radius: 50%; display: grid; place-items: center; background: var(--accent); color: var(--on-accent, #fff); font-size: 12px; font-weight: 700; }
  .face.big { width: 42px; height: 42px; font-size: 16px; }
  .row-name { min-width: 0; overflow-wrap: anywhere; }
  .row-name small { display: block; color: var(--muted); font-size: 12px; }
  .join-card button.primary, .quiet { min-height: var(--tap); }
  /* Discord's blurple, the card's one main button on a private server (today's .discord-btn) */
  .discord-btn { display: flex; align-items: center; justify-content: center; gap: 10px; width: 100%; min-height: 52px; background: #5865f2; color: #fff; font-weight: 600; font-size: 16px; }
  .discord-btn .mark { width: 24px; height: 24px; color: #fff; }
  .discord-btn.quiet { min-height: var(--tap); background: var(--raised); color: var(--fg); font-weight: 400; font-size: inherit; }
  .discord-btn.quiet .mark { width: 18px; height: 18px; color: currentColor; }
  .discord-btn:disabled { opacity: 0.7; }
  .who { display: grid; gap: 8px; }
  .note { margin: 0; color: var(--muted); font-size: 13px; }
  .centre { text-align: center; }
  .foot { margin: 0; padding-top: 10px; border-top: 1px solid var(--bg-3); text-align: center; }
  .text-link { background: none; color: #00a8fc; min-height: var(--tap); padding: 0 4px; justify-self: start; }
  .who .text-link { justify-self: center; }
  .not-listed { background: var(--bg-3); border-left: 4px solid #f0b232; border-radius: 6px; padding: 10px 12px; }
  .not-listed p { margin: 0; }
  .acct-line { display: flex; align-items: center; gap: 6px; margin: 0; color: var(--muted); font-size: 13px; }
  .acct-line strong { color: var(--fg); }
  .acct-line .text-link:first-of-type { margin-left: auto; }
  .mark { width: 14px; height: 14px; color: #5865f2; }
</style>
